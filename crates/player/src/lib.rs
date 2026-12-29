//! Plays a queue of tracks without gaps.
//!
//! mpv is only ever given the current track and the one after it. It opens
//! the next one early, so that playback runs on without a pause.

mod mpv;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use mpv::{End, Event, Mpv};

/// Give up after this many tracks in a row that can't be played.
const MAX_FAILURES: usize = 3;
/// "Previous" goes to the start of the track if it has played this long.
const RESTART_AFTER: f64 = 3.0;

/// Where to get a track, and how loud to play it.
#[derive(Debug, Clone, Default)]
pub struct Source {
    pub url: String,
    /// An HTTP header to send, "Name: value".
    pub header: Option<String>,
    pub gain_db: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct State {
    /// The current track, if any.
    pub track: Option<String>,
    pub index: usize,
    pub count: usize,
    pub paused: bool,
    pub position: f64,
    pub duration: f64,
    pub error: Option<String>,
}

/// Something changed. The position alone is reported about four times a second.
pub type Listener = Box<dyn Fn(&State) + Send>;
/// Finds the source of a track when it is about to be needed.
pub type Resolver = Box<dyn Fn(&str) -> Result<Source> + Send + Sync>;

#[derive(Default)]
struct Queue {
    tracks: Vec<String>,
    /// Which queue positions mpv's playlist entries stand for.
    entries: HashMap<i64, usize>,
    state: State,
    failures: usize,
    /// The last duration that mpv reported. It only reports one that differs.
    duration: f64,
}

struct Shared {
    mpv: Mpv,
    queue: Mutex<Queue>,
    resolve: Resolver,
}

pub struct Player {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// `extra` holds further mpv options, for tests.
    pub fn new(resolve: Resolver, listener: Listener, extra: &[(&str, &str)]) -> Result<Self> {
        let mut options = vec![
            ("config", "no"),
            ("terminal", "no"),
            ("load-scripts", "no"),
            ("ytdl", "no"),
            ("vid", "no"),
            ("idle", "yes"),
            ("gapless-audio", "weak"),
            ("prefetch-playlist", "yes"),
            ("cache", "yes"),
            ("audio-client-name", "MyTunes"),
        ];
        options.extend(extra);
        let shared = Arc::new(Shared { mpv: Mpv::new(&options)?, queue: Default::default(), resolve });
        let events = shared.clone();
        let thread = std::thread::spawn(move || events.run(listener));
        Ok(Self { shared, thread: Some(thread) })
    }

    /// Replaces the queue and plays the track at `index`.
    pub fn play(&self, tracks: Vec<String>, index: usize) -> Result<()> {
        let mut q = self.shared.queue.lock().unwrap();
        q.tracks = tracks;
        q.failures = 0;
        self.shared.start(&mut q, index)
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        self.shared.mpv.set("pause", if paused { "yes" } else { "no" })
    }

    pub fn next(&self) -> Result<()> {
        let mut q = self.shared.queue.lock().unwrap();
        q.failures = 0;
        match q.state.index + 1 {
            _ if q.state.track.is_none() => Ok(()),
            n if n < q.tracks.len() => self.shared.start(&mut q, n),
            _ => self.shared.stop(&mut q),
        }
    }

    pub fn previous(&self) -> Result<()> {
        let mut q = self.shared.queue.lock().unwrap();
        q.failures = 0;
        if q.state.track.is_none() {
            return Ok(());
        }
        if q.state.position > RESTART_AFTER || q.state.index == 0 {
            drop(q);
            return self.seek(0.0);
        }
        let n = q.state.index - 1;
        self.shared.start(&mut q, n)
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        self.shared.mpv.command(&["seek", &format!("{seconds:.3}"), "absolute+exact"]).map(|_| ())
    }

    /// 0 to 100.
    pub fn set_volume(&self, percent: f64) -> Result<()> {
        self.shared.mpv.set("volume", &format!("{:.1}", percent.clamp(0.0, 100.0)))
    }

    pub fn stop(&self) -> Result<()> {
        self.shared.stop(&mut self.shared.queue.lock().unwrap())
    }

    /// Such as "mpv v0.40.0".
    pub fn mpv_version(&self) -> Option<String> {
        self.shared.mpv.get("mpv-version")
    }

    pub fn state(&self) -> State {
        self.shared.queue.lock().unwrap().state.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.shared.mpv.command(&["quit"]);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The filter that applies the gain. Making a track louder could overload its
/// peaks, so then a limiter catches them.
fn gain_filter(db: f64) -> String {
    let db = db.clamp(-40.0, 20.0);
    let limiter = if db > 0.0 { ",alimiter=limit=0.97:level=disabled:latency=enabled" } else { "" };
    format!("lavfi=[volume={db:.2}dB:precision=float{limiter}]")
}

impl Shared {
    fn load(&self, q: &mut Queue, index: usize, how: &str) -> Result<()> {
        let source = (self.resolve)(&q.tracks[index])?;
        self.mpv.command(&["change-list", "http-header-fields", "clr", ""])?;
        if let Some(h) = &source.header {
            self.mpv.command(&["change-list", "http-header-fields", "append", h])?;
        }
        let filter = gain_filter(source.gain_db);
        let options = format!("af=%{}%{filter}", filter.len());
        let entry = self.mpv.command(&["loadfile", &source.url, how, "-1", &options])?;
        q.entries.insert(entry.context("mpv did not accept the track")?, index);
        Ok(())
    }

    fn start(&self, q: &mut Queue, index: usize) -> Result<()> {
        if index >= q.tracks.len() {
            bail!("there is no such track in the queue");
        }
        q.entries.clear();
        self.load(q, index, "replace")?;
        self.mpv.set("pause", "no")
    }

    fn stop(&self, q: &mut Queue) -> Result<()> {
        q.entries.clear();
        self.mpv.command(&["stop"])?;
        // mpv doesn't say that it is idle if it was just about to play again.
        self.mpv.command(&["script-message", "stopped"]).map(|_| ())
    }

    /// Goes on after a track that failed before the next one was added, so that
    /// mpv had nothing left to play. Returns whether it did.
    fn resume(&self, q: &mut Queue) -> bool {
        let next = q.state.index + 1;
        if q.failures == 0 || q.entries.is_empty() || next >= q.tracks.len() {
            return false;
        }
        match self.start(q, next) {
            Ok(()) => true,
            Err(e) => {
                q.state.error = Some(format!("{e:#}"));
                false
            }
        }
    }

    fn run(&self, listener: Listener) {
        let mut told = Instant::now();
        loop {
            let event = self.mpv.wait(-1.0);
            let mut q = self.queue.lock().unwrap();
            let before = q.state.clone();
            match event {
                Event::Shutdown => return,
                Event::Start(entry) => {
                    // Entries of an earlier queue are no longer known.
                    let Some(&index) = q.entries.get(&entry) else { continue };
                    q.state = State {
                        track: Some(q.tracks[index].clone()),
                        index,
                        count: q.tracks.len(),
                        paused: q.state.paused,
                        position: 0.0,
                        duration: q.duration,
                        error: q.state.error.take().filter(|_| q.failures > 0),
                    };
                    if index + 1 < q.tracks.len()
                        && let Err(e) = self.load(&mut q, index + 1, "append")
                    {
                        q.state.error = Some(format!("{e:#}"));
                    }
                }
                Event::End { reason: End::Failed(e), entry } if q.entries.contains_key(&entry) => {
                    q.failures += 1;
                    q.state.error = Some(format!("Can’t play this track: {e}"));
                    if q.failures >= MAX_FAILURES {
                        let _ = self.stop(&mut q);
                    }
                }
                Event::Position(p) if q.state.track.is_some() => {
                    q.state.position = p;
                    if p > 0.0 && q.failures > 0 {
                        q.failures = 0;
                        q.state.error = None;
                    }
                }
                Event::Duration(d) => {
                    q.duration = d;
                    q.state.duration = d;
                }
                Event::Pause(p) => q.state.paused = p,
                Event::Idle if self.resume(&mut q) => {}
                // Something else may have been started since the message was sent.
                Event::Message if !q.entries.is_empty() => continue,
                Event::Idle | Event::Message => {
                    q.state = State { paused: q.state.paused, error: q.state.error.take(), ..Default::default() };
                }
                _ => continue,
            }
            let state = q.state.clone();
            drop(q);
            let only_position = State { position: before.position, ..state.clone() } == before;
            if state != before && (!only_position || told.elapsed() >= Duration::from_millis(250)) {
                told = Instant::now();
                listener(&state);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{Receiver, channel};

    const RATE: usize = 44100;

    fn wav(path: &Path, samples: &[i16]) {
        let n = samples.len() as u32 * 2;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + n).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend([1, 0, 1, 0]);
        b.extend((RATE as u32).to_le_bytes());
        b.extend((RATE as u32 * 2).to_le_bytes());
        b.extend([2, 0, 16, 0]);
        b.extend(b"data");
        b.extend(n.to_le_bytes());
        b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        std::fs::write(path, b).unwrap();
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mytunes-player-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn player(gain: f64, extra: &[(&str, &str)]) -> (Player, Receiver<State>) {
        let (tx, rx) = channel();
        let resolve = Box::new(move |t: &str| Ok(Source { url: t.into(), header: None, gain_db: gain }));
        let p = Player::new(resolve, Box::new(move |s| drop(tx.send(s.clone()))), extra)
            .expect("libmpv is needed for this test; run packaging/setup");
        (p, rx)
    }

    fn until(rx: &Receiver<State>, what: &str, f: impl Fn(&State) -> bool) -> State {
        let end = Instant::now() + Duration::from_secs(10);
        while let Ok(s) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if f(&s) {
                return s;
            }
        }
        panic!("timed out waiting for: {what}");
    }

    /// Splits a tone into three files, plays them and returns what came out.
    fn play_split(name: &str, gain: f64) -> (Vec<i16>, Vec<i16>) {
        let dir = folder(name);
        let tone: Vec<i16> =
            (0..RATE * 3 / 2).map(|i| ((i as f64 * 330.0 * std::f64::consts::TAU / RATE as f64).sin() * 9000.0) as i16).collect();
        let files: Vec<String> = [0..20000, 20000..45001, 45001..tone.len()]
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let f = dir.join(format!("{i}.wav"));
                wav(&f, &tone[r]);
                f.to_string_lossy().into_owned()
            })
            .collect();
        let out = dir.join("out.raw");
        let out_option = out.to_string_lossy().into_owned();
        let (p, rx) = player(gain, &[("ao", "pcm"), ("ao-pcm-file", &out_option), ("ao-pcm-waveheader", "no"), ("audio-format", "s16"), ("audio-channels", "mono")]);
        p.play(files, 0).unwrap();
        until(&rx, "the last track", |s| s.index == 2 && s.track.is_some());
        until(&rx, "the end", |s| s.track.is_none());
        drop(p);
        let bytes = std::fs::read(&out).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        (tone, bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect())
    }

    fn assert_same(tone: &[i16], out: &[i16], factor: f64) {
        assert_eq!(out.len(), tone.len(), "samples were added or lost between tracks");
        for (i, (t, o)) in tone.iter().zip(out).enumerate() {
            let want = f64::from(*t) * factor;
            assert!((want - f64::from(*o)).abs() < 40.0, "sample {i}: {o} instead of {want}");
        }
    }

    #[test]
    fn plays_without_gaps_and_lowers_the_volume() {
        let (tone, out) = play_split("quiet", -6.0);
        assert_same(&tone, &out, 10f64.powf(-6.0 / 20.0));
    }

    #[test]
    fn plays_without_gaps_through_the_limiter() {
        let (tone, out) = play_split("loud", 6.0);
        assert_same(&tone, &out, 10f64.powf(6.0 / 20.0));
        let (_, out) = play_split("too-loud", 18.0);
        assert!(out.iter().all(|s| s.unsigned_abs() < 32500), "peaks are limited");
    }

    #[test]
    fn controls_move_through_the_queue() {
        let dir = folder("controls");
        let file = dir.join("long.wav").to_string_lossy().into_owned();
        wav(Path::new(&file), &vec![0; RATE * 20]);
        let (p, rx) = player(0.0, &[("ao", "null")]);
        p.play(vec![file.clone(); 3], 1).unwrap();
        let s = until(&rx, "playing", |s| s.position > 0.0 && s.duration > 0.0);
        assert_eq!((s.index, s.count, s.duration.round()), (1, 3, 20.0));
        p.next().unwrap();
        until(&rx, "next", |s| s.index == 2 && s.position > 0.0 && s.duration.round() == 20.0);
        p.previous().unwrap();
        until(&rx, "previous", |s| s.index == 1 && s.position > 0.0);
        p.seek(12.0).unwrap();
        until(&rx, "seek", |s| s.position >= 12.0);
        p.previous().unwrap();
        until(&rx, "back to the start", |s| s.index == 1 && s.position < 3.0);
        p.set_paused(true).unwrap();
        until(&rx, "pause", |s| s.paused);
        p.stop().unwrap();
        until(&rx, "stop", |s| s.track.is_none());
        p.play(vec![file], 0).unwrap();
        until(&rx, "playing again", |s| s.position > 0.0 && s.duration.round() == 20.0);
        drop(p);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// mpv has nothing left to play if a track fails before the next one is added.
    #[test]
    fn skips_a_track_that_fails_before_the_next_is_added() {
        let dir = folder("fast-failure");
        let good = dir.join("good.wav").to_string_lossy().into_owned();
        wav(Path::new(&good), &vec![0; RATE * 5]);
        let bad = dir.join("missing.wav").to_string_lossy().into_owned();
        let (tx, rx) = channel();
        let slow = good.clone();
        let resolve = Box::new(move |t: &str| {
            if t == slow {
                std::thread::sleep(Duration::from_millis(300));
            }
            Ok(Source { url: t.into(), header: None, gain_db: 0.0 })
        });
        let p = Player::new(resolve, Box::new(move |s| drop(tx.send(s.clone()))), &[("ao", "null")]).unwrap();
        p.play(vec![bad.clone(), good.clone()], 0).unwrap();
        until(&rx, "the good track", |s| s.index == 1 && s.position > 0.0 && s.error.is_none());
        // Stopping still stops, also after a failure.
        p.play(vec![bad, good], 0).unwrap();
        until(&rx, "an error", |s| s.error.is_some());
        p.stop().unwrap();
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(p.state().track, None);
        drop(p);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn skips_tracks_that_fail_but_not_forever() {
        let dir = folder("failures");
        let good = dir.join("good.wav").to_string_lossy().into_owned();
        wav(Path::new(&good), &vec![0; RATE * 5]);
        let bad = dir.join("missing.wav").to_string_lossy().into_owned();
        let (p, rx) = player(0.0, &[("ao", "null")]);
        p.play(vec![bad.clone(), good.clone()], 0).unwrap();
        until(&rx, "an error", |s| s.error.is_some());
        until(&rx, "the good track", |s| s.index == 1 && s.position > 0.0 && s.error.is_none());
        let mut many = vec![bad; 6];
        many.push(good);
        p.play(many, 0).unwrap();
        let s = until(&rx, "giving up", |s| s.track.is_none());
        assert!(s.error.is_some());
        drop(p);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
