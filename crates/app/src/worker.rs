//! The background thread that owns the connection to Jellyfin and is the only
//! writer to the cache.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use mytunes_jellyfin::{ClientInfo, Login, Session, is_unauthorized, is_unreachable};
use mytunes_library::{Cache, LiveServer, StillChanging, SyncKind, SyncStats, check, check_if_count_differs, sync, sync_playlists};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::playback::Connection;
use crate::settings::{Settings, clean_address, is_tailscale};

/// How often to ask for changes, and to look at every track. The latter also
/// happens as soon as the number of tracks differs.
const POLL: Duration = Duration::from_secs(60);
const CHECK: Duration = Duration::from_secs(30 * 60);
/// Switching to the window asks for changes, but not more often than this.
const MIN_POLL: Duration = Duration::from_secs(10);

pub enum Message {
    Poll,
    SignIn { server: String, alternate: String, user: String, password: String, reply: Sender<Result<(), String>> },
    SignOut { reply: Sender<Result<(), String>> },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Connecting,
    SignedOut,
    Syncing,
    Checking,
    UpToDate,
    /// The server is busy with its library; another try follows.
    Waiting,
    Failed,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    phase: Phase,
    done: usize,
    total: usize,
    message: String,
    /// The technical cause of a failure.
    detail: String,
}

pub type SharedStatus = Arc<Mutex<Status>>;

struct Worker {
    app: AppHandle,
    cache: Cache,
    settings_file: PathBuf,
    status: SharedStatus,
    live: Option<LiveServer>,
    connection: Connection,
    signed_out: bool,
    last_poll: Option<Instant>,
    last_check: Option<Instant>,
    /// See [`check_if_count_differs`].
    unresolved: Option<(usize, usize)>,
}

pub fn spawn(app: AppHandle, rx: Receiver<Message>, cache: Cache, settings_file: PathBuf, status: SharedStatus, connection: Connection) {
    std::thread::spawn(move || {
        let mut w = Worker {
            app,
            cache,
            settings_file,
            status,
            live: None,
            connection,
            signed_out: false,
            last_poll: None,
            last_check: None,
            unresolved: None,
        };
        w.poll();
        loop {
            match rx.recv_timeout(POLL) {
                Ok(Message::Poll) if w.last_poll.is_some_and(|t| t.elapsed() < MIN_POLL) => {}
                Ok(Message::Poll) | Err(RecvTimeoutError::Timeout) => w.poll(),
                Ok(Message::SignIn { server, alternate, user, password, reply }) => {
                    let result = w.sign_in(&server, &alternate, &user, &password);
                    let ok = result.is_ok();
                    let _ = reply.send(result.map_err(|e| format!("{e:#}")));
                    if ok {
                        w.poll();
                    }
                }
                Ok(Message::SignOut { reply }) => {
                    let _ = reply.send(w.sign_out().map_err(|e| format!("{e:#}")));
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

fn keychain() -> Result<keyring::Entry> {
    // Test runs have a data folder of their own, and must not use the real login.
    let service = match std::env::var("MYTUNES_DATA_DIR") {
        Ok(dir) => format!("MyTunes test {dir}"),
        Err(_) => "MyTunes".into(),
    };
    keyring::Entry::new(&service, "login").context("cannot use the system keychain")
}

fn info(device_id: &str) -> ClientInfo<'_> {
    ClientInfo { client: "MyTunes", device: "MyTunes desktop", device_id, version: env!("CARGO_PKG_VERSION") }
}

fn live(session: Session) -> Result<LiveServer> {
    let views: Vec<String> = session.music_views()?.into_iter().map(|v| v.id).collect();
    if views.is_empty() {
        bail!("this user can see no music library");
    }
    Ok(LiveServer { session: session.into(), views })
}

/// What to tell the user if the server didn't answer.
fn unreachable(e: &anyhow::Error, settings: &Settings) -> Option<String> {
    let hint = if settings.addresses().any(is_tailscale) { "Is Tailscale running?" } else { "Is the server running?" };
    is_unreachable(e).then(|| format!("Can’t reach Jellyfin. {hint}"))
}

fn show(app: &AppHandle, shared: &SharedStatus, status: Status) {
    *shared.lock().unwrap() = status.clone();
    let _ = app.emit("status", status);
}

impl Worker {
    fn show(&self, phase: Phase, message: &str) {
        show(&self.app, &self.status, Status { phase, message: message.into(), ..Default::default() });
    }

    fn poll(&mut self) {
        if self.signed_out {
            return;
        }
        if let Err(e) = self.try_poll() {
            if e.is::<StillChanging>() {
                let _ = self.app.emit("library-changed", ());
                self.show(Phase::Waiting, "Jellyfin is still updating its library. Trying again soon…");
                self.last_poll = Some(Instant::now());
                return;
            }
            // Connect again next time, perhaps through the other address.
            self.live = None;
            if is_unauthorized(&e) {
                self.signed_out = true;
                self.show(Phase::SignedOut, "Your sign-in has expired.");
            } else {
                let settings = Settings::load(&self.settings_file).unwrap_or_default();
                let message = unreachable(&e, &settings).unwrap_or_else(|| format!("Can’t update: {e:#}"));
                let status = Status { phase: Phase::Failed, message, detail: format!("{e:#}"), ..Default::default() };
                show(&self.app, &self.status, status);
            }
        }
        self.last_poll = Some(Instant::now());
    }

    fn try_poll(&mut self) -> Result<()> {
        if self.live.is_none() {
            self.show(Phase::Connecting, "");
            self.live = self.connect()?;
            self.share_connection();
        }
        let Some(live) = &self.live else {
            self.signed_out = true;
            self.show(Phase::SignedOut, "");
            return Ok(());
        };
        let report = |phase| {
            let (app, status) = (&self.app, &self.status);
            move |done, total| show(app, status, Status { phase, done, total, ..Default::default() })
        };
        let before = self.last_check;
        let (kind, stats) = sync(live, &mut self.cache, &report(Phase::Syncing))?;
        announce(&self.app, &stats);
        if kind != SyncKind::Changes {
            self.last_check = Some(Instant::now());
        }
        if self.last_check.is_none_or(|t| t.elapsed() >= CHECK) {
            let stats = check(live, &mut self.cache, &report(Phase::Checking))?;
            announce(&self.app, &stats);
            self.last_check = Some(Instant::now());
        } else if let Some(stats) =
            check_if_count_differs(live, &mut self.cache, &mut self.unresolved, &report(Phase::Checking))?
        {
            announce(&self.app, &stats);
            self.last_check = Some(Instant::now());
        }
        // Those that look unchanged are read again whenever all tracks are checked.
        if sync_playlists(live, &mut self.cache, self.last_check > before)? {
            let _ = self.app.emit("library-changed", ());
        }
        self.show(Phase::UpToDate, "");
        Ok(())
    }

    /// Lets the player stream through the current connection. It keeps the last
    /// one while the worker is reconnecting.
    fn share_connection(&self) {
        *self.connection.lock().unwrap() = self.live.as_ref().map(|l| l.session.clone());
    }

    /// Continues with the saved login, if there is one.
    fn connect(&self) -> Result<Option<LiveServer>> {
        let login: Login = match keychain()?.get_password() {
            Ok(s) => serde_json::from_str(&s).context("the saved sign-in is damaged")?,
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(e) => return Err(e).context("cannot read the system keychain"),
        };
        let settings = Settings::load(&self.settings_file)?;
        let mut error = None;
        for address in settings.addresses() {
            match live(Session::resume(address, info(&settings.device_id), login.clone())) {
                Ok(l) => return Ok(Some(l)),
                Err(e) if is_unauthorized(&e) => return Err(e),
                Err(e) => error = error.or(Some(e)),
            }
        }
        error.map_or(Ok(None), Err)
    }

    fn sign_in(&mut self, server: &str, alternate: &str, user: &str, password: &str) -> Result<()> {
        let mut settings = Settings::load(&self.settings_file)?;
        settings.server = clean_address(server);
        settings.alternate = clean_address(alternate);
        if settings.device_id.is_empty() {
            settings.device_id = uuid::Uuid::new_v4().to_string();
        }
        let mut result = Err(anyhow::anyhow!("enter the address of your Jellyfin server"));
        for address in settings.addresses() {
            result = Session::login(address, info(&settings.device_id), user.trim(), password);
            match &result {
                Err(e) if !is_unauthorized(e) => continue,
                _ => break,
            }
        }
        let session = result.map_err(|e| {
            if is_unauthorized(&e) {
                anyhow::anyhow!("wrong user name or password")
            } else {
                unreachable(&e, &settings).map_or(e, anyhow::Error::msg)
            }
        })?;
        let login = serde_json::to_string(session.saved_login())?;
        let live = live(session)?;
        self.cache.prepare_for(live.session.user_id())?;
        settings.save(&self.settings_file)?;
        keychain()?.set_password(&login).context("cannot save the sign-in in the system keychain")?;
        self.live = Some(live);
        self.share_connection();
        self.signed_out = false;
        self.last_check = None;
        Ok(())
    }

    fn sign_out(&mut self) -> Result<()> {
        if let Ok(Some(live)) = self.live.take().map_or_else(|| self.connect(), |l| Ok(Some(l))) {
            // If the server can't be reached, the token is still removed here.
            let _ = live.session.logout();
        }
        self.share_connection();
        match keychain()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(e) => return Err(e).context("cannot remove the sign-in from the system keychain"),
        }
        self.cache.clear()?;
        self.signed_out = true;
        let _ = self.app.emit("library-changed", ());
        self.show(Phase::SignedOut, "");
        Ok(())
    }
}

fn announce(app: &AppHandle, s: &SyncStats) {
    if s.added + s.updated + s.removed + s.play_data > 0 {
        let _ = app.emit("library-changed", ());
    }
}
