//! Up Next and History: what the window can do with them, and the file that
//! keeps them until the next start, together with what was playing.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use mytunes_library::{Filter, SortBy, TrackRow};
use mytunes_player::Saved as Tracks;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::playback::Playback;
use crate::{App, Reply, text, with_playback};

/// How many played tracks to remember.
const HISTORY: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Played {
    id: String,
    /// Seconds since 1970.
    at: u64,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// The track that was playing.
    current: Option<String>,
    from_up_next: bool,
    up_next: Vec<String>,
    /// What comes after it in the list that was playing.
    rest: Vec<String>,
    /// The most recent first.
    history: VecDeque<Played>,
}

pub struct Store {
    file: PathBuf,
    history: Mutex<VecDeque<Played>>,
    /// One at a time.
    saving: Mutex<()>,
}

impl Store {
    /// Also returns the tracks to go on with.
    pub fn load(file: &Path) -> (Self, Tracks) {
        // Not worth an error: without it, both are just empty.
        let saved: Saved = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let store = Self { file: file.into(), history: Mutex::new(saved.history), saving: Default::default() };
        (store, Tracks { current: saved.current, from_up_next: saved.from_up_next, up_next: saved.up_next, rest: saved.rest })
    }

    pub fn save(&self, tracks: Tracks) -> Result<()> {
        let _one = self.saving.lock().unwrap();
        let Tracks { current, from_up_next, up_next, rest } = tracks;
        let saved = Saved { current, from_up_next, up_next, rest, history: self.history.lock().unwrap().clone() };
        let new = self.file.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(&saved)?)?;
        std::fs::rename(&new, &self.file).with_context(|| format!("cannot write {}", self.file.display()))
    }

    pub fn played(&self, id: &str) {
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut history = self.history.lock().unwrap();
        history.push_front(Played { id: id.into(), at });
        history.truncate(HISTORY);
    }

    pub fn clear_history(&self) {
        self.history.lock().unwrap().clear();
    }
}

/// Changes the queue and saves it.
fn change<T>(app: &App, f: impl FnOnce(&Playback) -> Result<T>) -> Reply<T> {
    with_playback(app, |p| {
        let result = f(p);
        p.save_soon();
        result
    })
}

fn add(app: &App, ids: Vec<String>) -> Reply<()> {
    change(app, |p| {
        p.player().add(ids);
        Ok(())
    })
}

/// Adds rows of the track list on screen.
#[tauri::command(async)]
pub fn queue_rows(app: State<App>, version: u64, rows: Vec<usize>) -> Reply<bool> {
    let rows = {
        let list = app.list.lock().unwrap();
        if list.0 != version {
            return Ok(false);
        }
        rows.iter().filter_map(|i| list.1.get(*i).copied()).collect::<Vec<_>>()
    };
    let (ids, _) = app.cache.lock().unwrap().ids(&rows, 0).map_err(text)?;
    add(&app, ids).map(|_| true)
}

#[tauri::command(async)]
pub fn queue_playlist(app: State<App>, playlist: String) -> Reply<()> {
    let ids = {
        let cache = app.cache.lock().unwrap();
        let filter = Filter { playlist: Some(playlist), ..Default::default() };
        let view = cache.view(filter, SortBy::Position, false).map_err(text)?;
        cache.ids(&view.rows, 0).map_err(text)?.0
    };
    add(&app, ids)
}

/// Adds tracks from the history.
#[tauri::command(async)]
pub fn queue_tracks(app: State<App>, tracks: Vec<String>) -> Reply<()> {
    add(&app, tracks)
}

#[derive(Serialize)]
pub struct UpNext {
    version: u64,
    /// The number of each place in Up Next.
    numbers: Vec<u64>,
}

#[tauri::command(async)]
pub fn up_next(app: State<App>) -> Reply<UpNext> {
    with_playback(&app, |p| {
        let (version, items) = p.player().up_next();
        Ok(UpNext { version, numbers: items.into_iter().map(|i| i.number).collect() })
    })
}

/// The tracks at these places in Up Next, as far as they are still there.
#[tauri::command(async)]
pub fn up_next_rows(app: State<App>, numbers: HashSet<u64>) -> Reply<Vec<(u64, TrackRow)>> {
    let mut items = with_playback(&app, |p| Ok(p.player().up_next().1))?;
    items.retain(|i| numbers.contains(&i.number));
    let cache = app.cache.lock().unwrap();
    items.into_iter().filter_map(|i| cache.track(&i.track).map(|t| t.map(|t| (i.number, t))).transpose()).collect::<Result<_>>().map_err(text)
}

#[derive(Serialize)]
pub struct HistoryRow {
    at: u64,
    track: TrackRow,
}

/// The tracks that were played and are still in the library.
#[tauri::command(async)]
pub fn history(app: State<App>) -> Reply<Vec<HistoryRow>> {
    let played = app.store.history.lock().unwrap().clone();
    let cache = app.cache.lock().unwrap();
    played.into_iter().filter_map(|p| cache.track(&p.id).map(|t| t.map(|track| HistoryRow { at: p.at, track })).transpose()).collect::<Result<_>>().map_err(text)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edit {
    Remove(HashSet<u64>),
    /// Removes all tracks of the album that this one is on.
    RemoveAlbum(u64),
    Move { numbers: HashSet<u64>, before: Option<u64> },
    /// Also stops, if Up Next is playing.
    Clear,
    /// Plays Up Next from here on. Those before it are dropped.
    Play(u64),
    /// Plays just this track from the history.
    PlayOne(String),
    ClearHistory,
}

#[tauri::command(async)]
pub fn edit_queue(app: State<App>, edit: Edit) -> Reply<()> {
    change(&app, |p| {
        let player = p.player();
        match edit {
            Edit::Remove(numbers) => player.remove(&numbers),
            Edit::RemoveAlbum(number) => {
                let items = player.up_next().1;
                if let Some(item) = items.iter().find(|i| i.number == number) {
                    let album = app.cache.lock().unwrap().same_album(&item.track)?;
                    player.remove(&items.iter().filter(|i| album.contains(&i.track)).map(|i| i.number).collect());
                }
            }
            Edit::Move { numbers, before } => player.shift(&numbers, before),
            Edit::Clear => player.clear_up_next()?,
            Edit::Play(number) => player.play_up_next(number)?,
            Edit::PlayOne(id) => player.play(vec![id], 0)?,
            Edit::ClearHistory => app.store.clear_history(),
        }
        Ok(())
    })
}

/// Goes on with what was playing before the restart. Returns whether there was anything.
#[tauri::command(async)]
pub fn go_on(app: State<App>) -> Reply<bool> {
    change(&app, |p| p.player().go_on())
}

/// Drops what would play next but is no longer in the library.
#[tauri::command(async)]
pub fn tidy_queue(app: State<App>) -> Reply<()> {
    let Tracks { current, up_next, rest, .. } = with_playback(&app, |p| Ok(p.player().saved()))?;
    let gone = {
        let cache = app.cache.lock().unwrap();
        // An empty library hasn't been loaded yet.
        if cache.track_count().map_err(text)? == 0 {
            return Ok(());
        }
        cache.missing(current.iter().chain(&up_next).chain(&rest).map(String::as_str)).map_err(text)?
    };
    if gone.is_empty() {
        return Ok(());
    }
    change(&app, |p| {
        p.player().retain(|id| !gone.contains(id));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_both_until_the_next_start() {
        let dir = std::env::temp_dir().join(format!("mytunes-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("queue.json");
        let (store, tracks) = Store::load(&file);
        assert_eq!(tracks, Tracks::default());
        for n in 0..HISTORY + 5 {
            store.played(&n.to_string());
        }
        let tracks = Tracks { current: Some("a".into()), from_up_next: true, up_next: vec!["b".into()], rest: vec!["c".into(), "d".into()] };
        store.save(tracks.clone()).unwrap();
        let (store, loaded) = Store::load(&file);
        assert_eq!(loaded, tracks);
        let history = store.history.lock().unwrap();
        assert_eq!((history.len(), history[0].id.as_str()), (HISTORY, "504"));
        std::fs::write(&file, "{damaged").unwrap();
        assert_eq!(Store::load(&file).1, Tracks::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
