//! Plays a queue of tracks without gaps.
//!
//! mpv is only ever given the current track and the one after it. It opens
//! the next one early, so that playback runs on without a pause.

mod mpv;
mod queue;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use mpv::{End, Event, Mpv};
pub use queue::{Item, Saved};
use queue::Queue;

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
    /// How many tracks come before it.
    pub index: usize,
    pub count: usize,
    pub paused: bool,
    pub position: f64,
    pub duration: f64,
    pub error: Option<String>,
    /// Differs once the queue has changed.
    pub queue: u64,
}

/// Something changed. The position alone is reported about four times a second.
pub type Listener = Box<dyn Fn(&State) + Send>;
/// Finds the source of a track when it is about to be needed.
pub type Resolver = Box<dyn Fn(&str) -> Result<Source> + Send + Sync>;

#[derive(Default)]
struct Inner {
    queue: Queue,
    /// Which places in the queue mpv's playlist entries stand for.
    entries: HashMap<i64, u64>,
    /// The current track was given to mpv, but hasn't started yet.
    starting: bool,
    /// The place in the queue that mpv goes on with by itself.
    prepared: Option<u64>,
    state: State,
    failures: usize,
    /// The HTTP header that mpv sends now.
    header: Option<String>,
    /// The last duration that mpv reported. It only reports one that differs.
    duration: f64,
}

struct Shared {
    mpv: Mpv,
    inner: Mutex<Inner>,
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
        let shared = Arc::new(Shared { mpv: Mpv::new(&options)?, inner: Default::default(), resolve });
        let events = shared.clone();
        let thread = std::thread::spawn(move || events.run(listener));
        Ok(Self { shared, thread: Some(thread) })
    }

    /// Plays a list from `index` on. Up Next stays as it is.
    pub fn play(&self, tracks: Vec<String>, index: usize) -> Result<()> {
        if index >= tracks.len() {
            bail!("there is no such track in the queue");
        }
        let mut q = self.shared.inner.lock().unwrap();
        q.queue.play(tracks, index);
        q.failures = 0;
        self.shared.start(&mut q)
    }

    /// Goes on with the track that was interrupted, if nothing is playing.
    /// Returns whether there was one.
    pub fn go_on(&self) -> Result<bool> {
        let mut q = self.shared.inner.lock().unwrap();
        if q.queue.current.is_some() || q.queue.interrupted.is_none() {
            return Ok(false);
        }
        q.failures = 0;
        q.queue.advance();
        self.shared.start(&mut q).map(|_| true)
    }

    /// Plays Up Next from this place on. The tracks before it are dropped.
    pub fn play_up_next(&self, number: u64) -> Result<()> {
        let mut q = self.shared.inner.lock().unwrap();
        if !q.queue.play_up_next(number) {
            return Ok(());
        }
        q.failures = 0;
        self.shared.start(&mut q)
    }

    fn edit(&self, change: impl FnOnce(&mut Queue)) {
        let mut q = self.shared.inner.lock().unwrap();
        change(&mut q.queue);
        self.shared.prepare(&mut q, false);
    }

    /// Adds tracks to the end of Up Next.
    pub fn add(&self, tracks: Vec<String>) {
        self.edit(|q| q.add(tracks));
    }

    pub fn remove(&self, numbers: &HashSet<u64>) {
        self.edit(|q| q.remove(numbers));
    }

    /// Moves tracks to before another one, or to the end.
    pub fn shift(&self, numbers: &HashSet<u64>, before: Option<u64>) {
        self.edit(|q| q.shift(numbers, before));
    }

    /// Empties Up Next. If it is playing, this stops it.
    pub fn clear_up_next(&self) -> Result<()> {
        let mut q = self.shared.inner.lock().unwrap();
        if q.queue.clear_up_next() { self.shared.stop(&mut q) } else { Ok(()) }
    }

    /// Stops, and forgets everything.
    pub fn reset(&self) -> Result<()> {
        let mut q = self.shared.inner.lock().unwrap();
        self.shared.stop(&mut q)?;
        q.queue.restore(Saved::default());
        Ok(())
    }

    /// Drops the tracks that are not to be kept, except the current one.
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.edit(|q| q.retain(keep));
    }

    /// The version of the queue, and Up Next.
    pub fn up_next(&self) -> (u64, Vec<Item>) {
        let q = self.shared.inner.lock().unwrap();
        (q.queue.version, q.queue.up_next.iter().cloned().collect())
    }

    /// What to give to [`Self::restore`] when the program starts again.
    pub fn saved(&self) -> Saved {
        self.shared.inner.lock().unwrap().queue.saved()
    }

    /// Sets the lists, without playing them.
    pub fn restore(&self, saved: Saved) {
        self.edit(|q| q.restore(saved));
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        self.shared.mpv.set("pause", if paused { "yes" } else { "no" })
    }

    pub fn next(&self) -> Result<()> {
        let mut q = self.shared.inner.lock().unwrap();
        q.failures = 0;
        if q.queue.current.is_none() {
            return Ok(());
        }
        q.queue.advance();
        if q.queue.current.is_some() { self.shared.start(&mut q) } else { self.shared.stop(&mut q) }
    }

    pub fn previous(&self) -> Result<()> {
        let mut q = self.shared.inner.lock().unwrap();
        q.failures = 0;
        if q.queue.current.is_none() {
            return Ok(());
        }
        if q.state.position > RESTART_AFTER || q.queue.past.is_empty() {
            drop(q);
            return self.seek(0.0);
        }
        q.queue.back();
        self.shared.start(&mut q)
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        self.shared.mpv.command(&["seek", &format!("{seconds:.3}"), "absolute+exact"]).map(|_| ())
    }

    /// 0 to 100.
    pub fn set_volume(&self, percent: f64) -> Result<()> {
        self.shared.mpv.set("volume", &format!("{:.1}", percent.clamp(0.0, 100.0)))
    }

    /// Stops. What comes next stays in the queue.
    pub fn stop(&self) -> Result<()> {
        self.shared.stop(&mut self.shared.inner.lock().unwrap())
    }

    /// Such as "mpv v0.40.0".
    pub fn mpv_version(&self) -> Option<String> {
        self.shared.mpv.get("mpv-version")
    }

    pub fn state(&self) -> State {
        self.shared.inner.lock().unwrap().state.clone()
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
    fn load(&self, q: &mut Inner, item: &Item, how: &str) -> Result<()> {
        let source = (self.resolve)(&item.track)?;
        // It applies to all tracks, so without need it isn't touched: another
        // one may just be opening.
        if q.header != source.header {
            self.mpv.command(&["change-list", "http-header-fields", "clr", ""])?;
            if let Some(h) = &source.header {
                self.mpv.command(&["change-list", "http-header-fields", "append", h])?;
            }
            q.header = source.header;
        }
        let filter = gain_filter(source.gain_db);
        let options = format!("af=%{}%{filter}", filter.len());
        let entry = self.mpv.command(&["loadfile", &source.url, how, "-1", &options])?;
        q.entries.insert(entry.context("mpv did not accept the track")?, item.number);
        Ok(())
    }

    /// Plays the current track of the queue.
    fn start(&self, q: &mut Inner) -> Result<()> {
        let item = q.queue.current.clone().context("there is nothing to play")?;
        q.entries.clear();
        q.prepared = None;
        q.state.position = 0.0;
        let result = self.load(q, &item, "replace").and_then(|_| self.mpv.set("pause", "no"));
        q.starting = result.is_ok();
        if let Err(e) = &result {
            // Keep it, for another try later.
            q.queue.interrupt();
            q.state.error = Some(format!("{e:#}"));
            self.stop(q)?;
        }
        result
    }

    /// Lets mpv open the next track, so that it can go on without a gap. Only
    /// needed if that is another one than before, unless `always`.
    fn prepare(&self, q: &mut Inner, always: bool) {
        let next = q.queue.coming().front().cloned();
        // Once a track starts, this is called again.
        if q.queue.current.is_none() || q.starting || !always && q.prepared == next.as_ref().map(|i| i.number) {
            return;
        }
        q.prepared = None;
        // This leaves the current track alone. The entries stay known, because
        // mpv may just have gone on to one of them.
        let result = self.mpv.command(&["playlist-clear"]).and_then(|_| next.as_ref().map_or(Ok(()), |i| self.load(q, i, "append")));
        match result {
            Ok(()) => q.prepared = next.map(|i| i.number),
            Err(e) => q.state.error = Some(format!("{e:#}")),
        }
    }

    fn stop(&self, q: &mut Inner) -> Result<()> {
        q.entries.clear();
        q.prepared = None;
        q.starting = false;
        let item = q.queue.current.take();
        q.queue.past.extend(item);
        self.mpv.command(&["stop"])?;
        // mpv doesn't say that it is idle if it was just about to play again.
        self.mpv.command(&["script-message", "stopped"]).map(|_| ())
    }

    /// Goes on if mpv has nothing left to play but the queue has: a track failed
    /// before the next one was added, or one was added at the last moment.
    /// Returns whether it did.
    fn resume(&self, q: &mut Inner) -> bool {
        if q.entries.is_empty() || q.queue.coming().is_empty() {
            return false;
        }
        q.queue.advance();
        self.start(q).is_ok()
    }

    fn run(&self, listener: Listener) {
        let mut told = Instant::now();
        loop {
            let event = self.mpv.wait(-1.0);
            let mut q = self.inner.lock().unwrap();
            let before = q.state.clone();
            match event {
                Event::Shutdown => return,
                Event::Start(entry) => {
                    // Entries of an earlier queue are no longer known.
                    let Some(&number) = q.entries.get(&entry) else { continue };
                    q.starting = false;
                    if q.queue.current.as_ref().is_none_or(|i| i.number != number) && !q.queue.pull(number) {
                        // It was removed just when it started.
                        q.queue.advance();
                        let _ = if q.queue.current.is_some() { self.start(&mut q) } else { self.stop(&mut q) };
                        continue;
                    }
                    q.state = State {
                        track: q.queue.current.as_ref().map(|i| i.track.clone()),
                        index: q.queue.past.len(),
                        count: q.queue.past.len() + 1 + q.queue.coming().len(),
                        paused: q.state.paused,
                        position: 0.0,
                        duration: q.duration,
                        error: q.state.error.take().filter(|_| q.failures > 0),
                        queue: 0,
                    };
                    self.prepare(&mut q, true);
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
                // From before the track that is about to start.
                Event::Idle if q.starting => continue,
                Event::Idle if self.resume(&mut q) => {}
                // Something else may have been started since the message was sent.
                Event::Message if !q.entries.is_empty() => continue,
                Event::Idle | Event::Message => {
                    let item = q.queue.current.take();
                    q.queue.past.extend(item);
                    q.state = State { paused: q.state.paused, error: q.state.error.take(), ..Default::default() };
                }
                _ => continue,
            }
            q.state.queue = q.queue.version;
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

    #[test]
    fn changes_what_comes_next_while_playing() {
        let dir = folder("queue");
        let files: Vec<String> = ["a", "b", "c", "x", "y"].iter().map(|n| dir.join(format!("{n}.wav")).to_string_lossy().into_owned()).collect();
        for f in &files {
            wav(Path::new(f), &vec![0; RATE * 3 / 2]);
        }
        let [a, b, c, x, y] = [0, 1, 2, 3, 4].map(|i| files[i].clone());
        let playing = |rx: &Receiver<State>, f: &str| until(rx, f, |s| s.track.as_deref() == Some(f) && s.position > 0.0);
        let (p, rx) = player(0.0, &[("ao", "null")]);
        // Nothing plays until it is asked for.
        p.restore(Saved { current: Some(a.clone()), rest: vec![b.clone(), c.clone()], ..Default::default() });
        assert_eq!(p.state().track, None);
        assert!(p.go_on().unwrap());
        playing(&rx, &a);
        assert!(!p.go_on().unwrap());
        // The list plays on, whatever is in Up Next.
        p.add(vec![x.clone(), y.clone(), c.clone(), a.clone()]);
        playing(&rx, &b);
        let next = p.up_next().1;
        assert_eq!(next.len(), 4);
        p.play_up_next(next[0].number).unwrap();
        playing(&rx, &x);
        // mpv has y ready by now.
        p.remove(&HashSet::from([next[1].number]));
        p.shift(&HashSet::from([next[3].number]), Some(next[2].number));
        playing(&rx, &a);
        p.previous().unwrap();
        playing(&rx, &x);
        assert_eq!(p.up_next().1.len(), 2);
        p.play_up_next(p.up_next().1[1].number).unwrap();
        playing(&rx, &c);
        // It stops when Up Next is empty.
        let s = until(&rx, "the end", |s| s.track.as_ref() != Some(&c));
        assert_eq!((s.track, s.error), (None, None));
        // Clearing stops only what plays from it.
        p.play(vec![a.clone(), b.clone()], 0).unwrap();
        p.add(vec![x.clone()]);
        playing(&rx, &a);
        p.clear_up_next().unwrap();
        playing(&rx, &b);
        p.add(vec![x.clone(), y]);
        p.play_up_next(p.up_next().1[0].number).unwrap();
        playing(&rx, &x);
        p.clear_up_next().unwrap();
        let s = until(&rx, "stopped", |s| s.track.as_ref() != Some(&x));
        assert_eq!(s.track, None);
        p.play(vec![a, b], 0).unwrap();
        p.reset().unwrap();
        assert_eq!(p.saved(), Saved::default());
        drop(p);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The change comes just before, while or after mpv goes on by itself.
    #[test]
    fn survives_changes_between_two_tracks() {
        let dir = folder("between");
        let short = dir.join("short.wav").to_string_lossy().into_owned();
        wav(Path::new(&short), &vec![0; RATE / 5]);
        let (p, rx) = player(0.0, &[("ao", "null")]);
        p.add(vec![short.clone(); 40]);
        p.play_up_next(p.up_next().1[0].number).unwrap();
        let end = Instant::now() + Duration::from_secs(4);
        for n in 0.. {
            if Instant::now() > end {
                break;
            }
            let (_, next) = p.up_next();
            match n % 3 {
                0 => p.add(vec![short.clone()]),
                1 => p.remove(&next.iter().take(1).map(|i| i.number).collect()),
                _ => p.shift(&next.iter().take(1).map(|i| i.number).collect(), None),
            }
            std::thread::sleep(Duration::from_millis(17));
            assert!(p.state().track.is_some() || n < 30, "it stopped after change {n}");
        }
        p.clear_up_next().unwrap();
        until(&rx, "the end", |s| s.track.is_none());
        assert_eq!(p.state().error, None);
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
