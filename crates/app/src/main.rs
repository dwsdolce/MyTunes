#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about;
mod artwork;
mod playback;
mod queue;
mod settings;
mod worker;

use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use mytunes_library::{Cache, Field, Filter, PaneValue, PlaylistInfo, SortBy, TrackRow};
use serde::{Deserialize, Serialize};
use tauri::{Manager, RunEvent, State, WindowEvent};

use playback::{Levelling, Playback};
use settings::Settings;
use worker::{Message, SharedStatus, Status};

struct App {
    /// Reads only; the worker writes through its own connection.
    cache: Mutex<Cache>,
    /// The track list on screen. `version` tells late requests for an older
    /// list apart.
    list: Mutex<(u64, Vec<i64>)>,
    worker: Mutex<Sender<Message>>,
    status: SharedStatus,
    settings_file: PathBuf,
    store: Arc<queue::Store>,
    connection: playback::Connection,
    /// Why there is no playback, if libmpv can't be used.
    playback: Mutex<Result<Playback, String>>,
}

type Reply<T> = Result<T, String>;

fn text(e: impl Into<anyhow::Error>) -> String {
    format!("{:#}", e.into())
}

#[derive(Deserialize)]
struct Query {
    panes: Vec<(Field, Vec<i64>)>,
    search: String,
    /// The id of the playlist to show, if any.
    playlist: Option<String>,
    sort: SortBy,
    descending: bool,
}

#[derive(Serialize)]
struct Browse {
    version: u64,
    panes: Vec<Vec<PaneValue>>,
    selected: Vec<Vec<i64>>,
    tracks: usize,
    /// The rows where another album starts.
    albums: Vec<usize>,
    duration_ms: i64,
}

#[tauri::command(async)]
fn browse(app: State<App>, query: Query) -> Reply<Browse> {
    let filter = Filter { panes: query.panes, search: query.search, playlist: query.playlist };
    let view = app.cache.lock().unwrap().view(filter, query.sort, query.descending).map_err(text)?;
    let mut list = app.list.lock().unwrap();
    list.0 += 1;
    let tracks = view.rows.len();
    list.1 = view.rows;
    Ok(Browse {
        version: list.0,
        panes: view.panes,
        selected: view.filter.panes.into_iter().map(|(_, s)| s).collect(),
        tracks,
        albums: view.albums,
        duration_ms: view.duration_ms,
    })
}

#[tauri::command(async)]
fn playlists(app: State<App>) -> Reply<Vec<PlaylistInfo>> {
    app.cache.lock().unwrap().playlists().map_err(text)
}

/// Part of the current track list, or nothing if the list has changed since.
#[tauri::command(async)]
fn rows(app: State<App>, version: u64, start: usize, count: usize) -> Reply<Option<Vec<Option<TrackRow>>>> {
    let ids = {
        let list = app.list.lock().unwrap();
        if list.0 != version {
            return Ok(None);
        }
        list.1.iter().skip(start).take(count.min(1000)).copied().collect::<Vec<_>>()
    };
    app.cache.lock().unwrap().rows(&ids).map(Some).map_err(text)
}

/// Single rows of the current track list, or nothing if the list has changed since.
#[tauri::command(async)]
fn rows_at(app: State<App>, version: u64, at: Vec<usize>) -> Reply<Option<Vec<Option<TrackRow>>>> {
    let ids = {
        let list = app.list.lock().unwrap();
        if list.0 != version {
            return Ok(None);
        }
        at.iter().map(|i| list.1.get(*i).copied()).collect::<Option<Vec<_>>>().ok_or("no such row")?
    };
    app.cache.lock().unwrap().rows(&ids).map(Some).map_err(text)
}

#[derive(Serialize)]
struct Start {
    status: Status,
    settings: Settings,
    tracks: usize,
}

#[tauri::command(async)]
fn start(app: State<App>) -> Reply<Start> {
    Ok(Start {
        status: app.status.lock().unwrap().clone(),
        settings: Settings::load(&app.settings_file).map_err(text)?,
        tracks: app.cache.lock().unwrap().track_count().map_err(text)?,
    })
}

fn ask(app: &App, message: impl FnOnce(Sender<Reply<()>>) -> Message) -> Reply<()> {
    let (tx, rx) = channel();
    app.worker.lock().unwrap().send(message(tx)).map_err(text)?;
    rx.recv().map_err(text)?
}

#[tauri::command(async)]
fn sign_in(app: State<App>, server: String, alternate: String, user: String, password: String) -> Reply<()> {
    ask(&app, |reply| Message::SignIn { server, alternate, user, password, reply })
}

#[tauri::command(async)]
fn sign_out(app: State<App>) -> Reply<()> {
    if let Ok(p) = &*app.playback.lock().unwrap() {
        p.forget().map_err(text)?;
    }
    ask(&app, |reply| Message::SignOut { reply })
}

fn with_playback<T>(app: &App, f: impl FnOnce(&Playback) -> anyhow::Result<T>) -> Reply<T> {
    f(app.playback.lock().unwrap().as_ref().map_err(|e| e.clone())?).map_err(text)
}

/// Plays from the given position in the current track list. The queue is the part of
/// the list with `count` tracks from `start` on.
#[tauri::command(async)]
fn play(app: State<App>, version: u64, index: usize, start: usize, count: usize) -> Reply<()> {
    let rows = {
        let list = app.list.lock().unwrap();
        if list.0 != version {
            return Ok(());
        }
        list.1.iter().skip(start).take(count).copied().collect::<Vec<_>>()
    };
    let (ids, at) = app.cache.lock().unwrap().ids(&rows, index.checked_sub(start).ok_or("no such row")?).map_err(text)?;
    let at = at.ok_or("this track is no longer in the library")?;
    with_playback(&app, |p| {
        let result = p.player().play(ids, at);
        p.save_soon();
        result
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Control {
    Pause,
    Resume,
    Next,
    Previous,
    Seek(f64),
    Volume(f64),
    Levelling(Levelling),
}

#[tauri::command(async)]
fn control(app: State<App>, action: Control) -> Reply<()> {
    with_playback(&app, |p| match action {
        Control::Pause => p.player().set_paused(true),
        Control::Resume => p.player().set_paused(false),
        Control::Next => p.player().next(),
        Control::Previous => p.player().previous(),
        Control::Seek(s) => p.player().seek(s),
        Control::Volume(v) => p.player().set_volume(v),
        Control::Levelling(l) => {
            p.set_levelling(l);
            Ok(())
        }
    })
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            // The override keeps test runs away from the real library.
            let dir = match std::env::var_os("MYTUNES_DATA_DIR") {
                Some(d) => PathBuf::from(d),
                None => app.path().app_local_data_dir()?,
            };
            std::fs::create_dir_all(&dir)?;
            let (db, settings_file) = (dir.join("library.db"), dir.join("settings.json"));
            let writer = Cache::open(&db)?;
            let cache = Mutex::new(Cache::open(&db)?);
            if let Some(window) = app.get_webview_window("main") {
                window.set_title(&about::title())?;
            }
            if cfg!(target_os = "macos") {
                about::update_mac_menu(app.handle())?;
            }
            let connection = playback::Connection::default();
            let (store, next, added) = queue::Store::load(&dir.join("queue.json"));
            let store = Arc::new(store);
            let playback = Playback::new(app.handle().clone(), Cache::open(&db)?, connection.clone(), store.clone());
            if let Ok(p) = &playback {
                p.player().restore(next, added);
            }
            let playback = Mutex::new(playback.map_err(|e| format!("Playback isn’t available: {e:#}")));
            let (tx, rx) = channel();
            let status = Arc::new(Mutex::new(Status::default()));
            worker::spawn(app.handle().clone(), rx, writer, settings_file.clone(), status.clone(), connection.clone());
            app.manage(App { cache, list: Default::default(), worker: Mutex::new(tx), status, settings_file, store, connection, playback });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let (WindowEvent::Focused(true), Some(app)) = (event, window.try_state::<App>()) {
                let _ = app.worker.lock().unwrap().send(Message::Poll);
            }
        })
        .register_asynchronous_uri_scheme_protocol("art", |ctx, request, responder| {
            artwork::answer(ctx.app_handle().clone(), request.uri().path().to_string(), responder);
        })
        .invoke_handler(tauri::generate_handler![
            about::about,
            about::open_project,
            start,
            browse,
            playlists,
            rows,
            rows_at,
            sign_in,
            sign_out,
            play,
            control,
            queue::queue_rows,
            queue::queue_playlist,
            queue::queue_tracks,
            queue::up_next,
            queue::up_next_rows,
            queue::history,
            queue::edit_queue,
            queue::play_queue,
            queue::tidy_queue,
        ])
        .build(tauri::generate_context!())
        .expect("cannot start MyTunes")
        .run(|handle, event| {
            if let RunEvent::Exit = event {
                let app = handle.state::<App>();
                let playback = std::mem::replace(&mut *app.playback.lock().unwrap(), Err("closing".into()));
                if let Ok(p) = playback {
                    p.finish();
                }
            }
        });
}
