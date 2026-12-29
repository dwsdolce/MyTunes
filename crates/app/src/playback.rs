//! Connects the player to the library, the window and Jellyfin's play history.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use mytunes_jellyfin::{PlayReport, Session};
use mytunes_library::{Cache, TrackRow};
use mytunes_player::{Player, Source, State};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::queue::Store;

/// The connection to use for streaming; set by the worker.
pub type Connection = Arc<Mutex<Option<Arc<Session>>>>;

/// A track counts as played only after this long, so skipping through an
/// album doesn't change its play counts.
const COUNT_AFTER: f64 = 10.0;
const REPORT_EVERY: Duration = Duration::from_secs(10);
/// Changes to the queue often come several at a time.
const SAVE_AFTER: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Levelling {
    Album,
    Track,
    Off,
}

#[derive(Clone, Serialize)]
pub struct NowPlaying {
    #[serde(flatten)]
    state: State,
    /// Details of the current track.
    details: Option<TrackRow>,
}

pub struct Playback {
    player: Arc<Player>,
    store: Arc<Store>,
    changed: Sender<()>,
    levelling: Arc<AtomicU8>,
    reporter: Option<JoinHandle<()>>,
}

impl Playback {
    pub fn new(app: AppHandle, cache: Cache, connection: Connection, store: Arc<Store>) -> Result<Self> {
        let cache = Arc::new(Mutex::new(cache));
        let levelling = Arc::new(AtomicU8::new(Levelling::Album as u8));

        let (tracks, mode, live) = (cache.clone(), levelling.clone(), connection.clone());
        let resolve = Box::new(move |id: &str| {
            let live = live.lock().unwrap().clone().context("not connected to Jellyfin")?;
            let (track, album) = tracks.lock().unwrap().gains(id)?;
            let gain = match mode.load(Ordering::Relaxed) {
                m if m == Levelling::Album as u8 => album,
                m if m == Levelling::Track as u8 => track,
                _ => None,
            };
            Ok(Source {
                url: live.stream_url(id),
                header: Some(live.authorization_header()),
                gain_db: gain.unwrap_or(0.0),
            })
        });

        let (changed, changes) = channel::<()>();
        let (played, window, history) = (changed.clone(), app.clone(), store.clone());
        let (reports, reporter) = spawn_reporter(connection, move |id| {
            history.played(id);
            let _ = window.emit("history", ());
            let _ = played.send(());
        });
        let started = changed.clone();
        let details: Mutex<Option<TrackRow>> = Default::default();
        let listener = Box::new(move |state: &State| {
            let mut details = details.lock().unwrap();
            if details.as_ref().map(|d| &d.id) != state.track.as_ref() {
                *details = state.track.as_ref().and_then(|id| cache.lock().unwrap().track(id).ok().flatten());
                let _ = started.send(());
            }
            let _ = app.emit("player", NowPlaying { state: state.clone(), details: details.clone() });
            let _ = reports.send(state.clone());
        });
        // Lets tests run without making a sound.
        let output = std::env::var("MYTUNES_AUDIO_OUTPUT").ok();
        let extra: Vec<(&str, &str)> = output.as_deref().map(|o| ("ao", o)).into_iter().collect();
        let player = Arc::new(Player::new(resolve, listener, &extra)?);
        let (weak, saved) = (Arc::downgrade(&player), store.clone());
        std::thread::spawn(move || {
            while changes.recv().is_ok() {
                std::thread::sleep(SAVE_AFTER);
                while changes.try_recv().is_ok() {}
                let Some(now) = weak.upgrade().map(|p| p.saved()) else { return };
                let _ = saved.save(now);
            }
        });
        Ok(Self { player, store, changed, levelling, reporter: Some(reporter) })
    }

    /// Saves Up Next and History in a moment.
    pub fn save_soon(&self) {
        let _ = self.changed.send(());
    }

    /// Stops, and forgets Up Next and History.
    pub fn forget(&self) -> Result<()> {
        self.player.stop()?;
        self.player.clear_next();
        self.store.clear_history();
        self.store.save(self.player.saved())
    }

    pub fn player(&self) -> &Player {
        &self.player
    }

    /// Takes effect from the next track that is loaded.
    pub fn set_levelling(&self, l: Levelling) {
        self.levelling.store(l as u8, Ordering::Relaxed);
    }

    /// Stops, and waits a moment for the last report to reach the server.
    pub fn finish(mut self) {
        let reporter = self.reporter.take();
        let _ = self.store.save(self.player.saved());
        drop(self.player);
        let end = Instant::now() + Duration::from_secs(2);
        while reporter.as_ref().is_some_and(|r| !r.is_finished()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// What to tell the server as the player's state changes.
#[derive(Default)]
struct History {
    /// The track that was reported as started, with its last position.
    current: Option<(String, usize, f64, bool)>,
}

impl History {
    fn update(&mut self, s: &State, tick: bool) -> Vec<PlayReport> {
        let mut out = Vec::new();
        let here = s.track.as_ref().map(|t| (t, s.index));
        if self.current.as_ref().is_some_and(|(t, i, ..)| here != Some((t, *i))) {
            out.extend(self.stop());
        }
        let Some(track) = &s.track else { return out };
        match &mut self.current {
            Some((_, _, position, paused)) => {
                let changed = *paused != s.paused;
                (*position, *paused) = (s.position, s.paused);
                if tick || changed {
                    out.push(PlayReport::Progress { id: track.clone(), seconds: s.position, paused: s.paused });
                }
            }
            None if s.position >= COUNT_AFTER.min(s.duration / 2.0) && s.duration > 0.0 => {
                self.current = Some((track.clone(), s.index, s.position, s.paused));
                out.push(PlayReport::Started { id: track.clone(), seconds: s.position });
            }
            None => {}
        }
        out
    }

    fn stop(&mut self) -> Option<PlayReport> {
        self.current.take().map(|(id, _, seconds, _)| PlayReport::Stopped { id, seconds })
    }
}

/// Reports from its own thread, so a slow server can't disturb the player.
/// `played` is called for each track that counts as played.
fn spawn_reporter(connection: Connection, played: impl Fn(&str) + Send + 'static) -> (Sender<State>, JoinHandle<()>) {
    let (tx, rx) = channel::<State>();
    let thread = std::thread::spawn(move || {
        let mut history = History::default();
        let mut last = Instant::now();
        // Play history is a nicety: if a report fails, playback goes on.
        let send = |reports: Vec<PlayReport>| {
            for r in reports {
                if let PlayReport::Started { id, .. } = &r {
                    played(id);
                }
                if let Some(live) = connection.lock().unwrap().clone() {
                    let _ = live.report(&r);
                }
            }
        };
        loop {
            match rx.recv_timeout(Duration::from_secs(60)) {
                Ok(state) => {
                    let tick = last.elapsed() >= REPORT_EVERY;
                    let reports = history.update(&state, tick);
                    if !reports.is_empty() {
                        last = Instant::now();
                    }
                    send(reports);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    send(history.stop().into_iter().collect());
                    return;
                }
            }
        }
    });
    (tx, thread)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(track: &str, index: usize, position: f64) -> State {
        State { track: Some(track.into()), index, position, duration: 100.0, count: 3, ..Default::default() }
    }

    #[test]
    fn reports_tracks_that_were_really_played() {
        let mut h = History::default();
        assert!(h.update(&at("a", 0, 5.0), false).is_empty());
        assert!(h.update(&at("b", 1, 0.0), false).is_empty(), "a skipped track isn't reported");
        assert_eq!(h.update(&at("b", 1, 11.0), false), [PlayReport::Started { id: "b".into(), seconds: 11.0 }]);
        assert!(h.update(&at("b", 1, 12.0), false).is_empty());
        assert_eq!(h.update(&at("b", 1, 99.0), true).len(), 1);
        // The same track twice in a row counts as two plays.
        assert_eq!(h.update(&at("b", 2, 0.0), false), [PlayReport::Stopped { id: "b".into(), seconds: 99.0 }]);
        assert_eq!(h.update(&at("b", 2, 10.0), false).len(), 1);
        assert_eq!(h.update(&State::default(), false), [PlayReport::Stopped { id: "b".into(), seconds: 10.0 }]);
        let short = State { duration: 4.0, ..at("c", 0, 2.0) };
        assert_eq!(h.update(&short, false).len(), 1, "half of a very short track is enough");
    }
}
