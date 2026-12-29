//! Keeps the cache equal to the server.
//!
//! [`sync`] is quick: it asks only for tracks saved since the last time.
//! [`check`] looks at every track, but only at its id, etag and play data, so
//! it also finds deletions, plays on other devices and anything `sync` missed.
//! [`check_if_count_differs`] does so only if the number of tracks is wrong,
//! which is how a deleted or renamed file shows soon after a `sync`.

use std::sync::Arc;

use anyhow::{Result, ensure};
use mytunes_jellyfin::{Playlist, PlaylistItem, Session, TRACK_FIELDS, Track};

use crate::cache::{Cache, SyncStats};

/// Changes are requested from this long before the last sync, so that one
/// being saved at that moment isn't missed.
const OVERLAP_MINUTES: i64 = 10;
/// The same after looking at every track. It is short, or else the tracks of a
/// large change would be looked at again and again.
const SHORT_OVERLAP_MINUTES: i64 = 1;
/// More changes than this are found by comparing all tracks. Up to this many
/// come in one answer from the server, which can't change halfway.
const MANY: usize = 1000;
const LAST_SYNC: &str = "last_sync";
const OWNER: &str = "owner";

pub type Progress<'a> = &'a (dyn Fn(usize, usize) + Sync);

/// The requests that syncing needs.
pub trait Server {
    /// Identifies the user on this server; a cache belongs to one.
    fn owner(&self) -> String;
    fn time_minus(&self, minutes: i64) -> Result<String>;
    /// Tracks with the given fields and the total the server reported.
    fn fetch(&self, fields: &str, since: Option<&str>, progress: Progress) -> Result<(Vec<Track>, usize)>;
    fn by_id(&self, ids: &[String]) -> Result<Vec<Track>>;
    /// The number of tracks, or of those saved since a date.
    fn count(&self, since: Option<&str>) -> Result<usize>;
    fn playlists(&self) -> Result<Vec<Playlist>>;
    /// What is in a playlist, or nothing if it is gone.
    fn playlist_items(&self, id: &str) -> Result<Option<Vec<PlaylistItem>>>;
}

pub struct LiveServer {
    pub session: Arc<Session>,
    /// Ids of the music libraries.
    pub views: Vec<String>,
}

impl Server for LiveServer {
    fn owner(&self) -> String {
        self.session.user_id().to_string()
    }

    fn time_minus(&self, minutes: i64) -> Result<String> {
        self.session.server_time_minus(minutes)
    }

    fn fetch(&self, fields: &str, since: Option<&str>, progress: Progress) -> Result<(Vec<Track>, usize)> {
        let (mut all, mut total) = (Vec::new(), 0);
        for v in &self.views {
            let (tracks, n) = self.session.fetch(v, fields, since, MANY, 4, progress)?;
            all.extend(tracks);
            total += n;
        }
        Ok((all, total))
    }

    fn by_id(&self, ids: &[String]) -> Result<Vec<Track>> {
        self.session.tracks_by_id(ids)
    }

    fn count(&self, since: Option<&str>) -> Result<usize> {
        self.views.iter().map(|v| self.session.track_count(v, since)).sum()
    }

    fn playlists(&self) -> Result<Vec<Playlist>> {
        self.session.playlists()
    }

    fn playlist_items(&self, id: &str) -> Result<Option<Vec<PlaylistItem>>> {
        self.session.playlist_items(id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncKind {
    Full,
    Changes,
    /// Every track was compared, because there were many changes.
    Checked,
}

impl Cache {
    /// Empties the cache if it belongs to someone else.
    pub fn prepare_for(&mut self, owner: &str) -> Result<()> {
        if self.meta(OWNER)?.is_some_and(|o| o != owner) {
            self.clear()?;
        }
        Ok(())
    }
}

fn check_owner(server: &dyn Server, cache: &Cache) -> Result<()> {
    if let Some(owner) = cache.meta(OWNER)? {
        ensure!(owner == server.owner(), "this cache belongs to another server or user");
    }
    Ok(())
}

/// The library changed while it was being read. What was read has been kept,
/// so trying again takes less time.
#[derive(Debug)]
pub struct StillChanging;

impl std::fmt::Display for StillChanging {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the library changed while it was being read")
    }
}

impl std::error::Error for StillChanging {}

/// Downloads everything.
pub fn full(server: &dyn Server, cache: &mut Cache, progress: Progress) -> Result<SyncStats> {
    check_owner(server, cache)?;
    let since = server.time_minus(SHORT_OVERLAP_MINUTES)?;
    let (tracks, total) = server.fetch(TRACK_FIELDS, None, progress)?;
    cache.set_meta(OWNER, &server.owner())?;
    if cache.check_complete(&tracks, total).is_err() {
        cache.apply_changes(&tracks)?;
        return Err(StillChanging.into());
    }
    let stats = cache.replace_all(&tracks, total)?;
    cache.set_meta(LAST_SYNC, &since)?;
    Ok(stats)
}

/// Fetches what changed since the last sync, or everything the first time.
pub fn sync(server: &dyn Server, cache: &mut Cache, progress: Progress) -> Result<(SyncKind, SyncStats)> {
    sync_up_to(MANY, server, cache, progress)
}

fn sync_up_to(many: usize, server: &dyn Server, cache: &mut Cache, progress: Progress) -> Result<(SyncKind, SyncStats)> {
    check_owner(server, cache)?;
    let last = cache.meta(LAST_SYNC)?;
    if last.is_none() && cache.track_count()? == 0 {
        return Ok((SyncKind::Full, full(server, cache, progress)?));
    }
    // Reading a long list of changes takes minutes, and while the server is
    // busy it grows, which moves tracks from one page to another. The list of
    // all tracks stays the same, so that is used instead.
    let few = match &last {
        Some(last) => server.count(Some(last))? <= many,
        None => false,
    };
    if !few {
        let since = server.time_minus(SHORT_OVERLAP_MINUTES)?;
        let stats = check(server, cache, progress)?;
        cache.set_meta(LAST_SYNC, &since)?;
        return Ok((SyncKind::Checked, stats));
    }
    let since = server.time_minus(OVERLAP_MINUTES)?;
    let (tracks, total) = server.fetch(TRACK_FIELDS, last.as_deref(), progress)?;
    ensure!(tracks.len() == total, "incomplete fetch: {} of {total} changed tracks", tracks.len());
    let stats = cache.apply_changes(&tracks)?;
    cache.set_meta(LAST_SYNC, &since)?;
    Ok((SyncKind::Changes, stats))
}

/// Compares every track with the server and repairs all differences.
pub fn check(server: &dyn Server, cache: &mut Cache, progress: Progress) -> Result<SyncStats> {
    check_owner(server, cache)?;
    let (tracks, total) = server.fetch("Etag", None, progress)?;
    let complete = cache.check_complete(&tracks, total).is_ok();
    let (mut stats, ids) = cache.apply_overview(&tracks, total)?;
    if ids.len() > total / 4 {
        // Fetching this many one by one is slower than fetching everything.
        let f = full(server, cache, progress)?;
        return Ok(SyncStats { removed: stats.removed + f.removed, ..f });
    }
    let changed = cache.apply_changes(&server.by_id(&ids)?)?;
    if !complete {
        return Err(StillChanging.into());
    }
    stats.added = changed.added;
    stats.updated = changed.updated;
    stats.play_data += changed.play_data;
    stats.unchanged = total.saturating_sub(stats.added + stats.updated + stats.play_data);
    Ok(stats)
}

/// Runs [`check`] if the server has a different number of tracks. A difference
/// that a check can't remove is kept in `unresolved`, so that it doesn't cause
/// another check every time.
pub fn check_if_count_differs(
    server: &dyn Server,
    cache: &mut Cache,
    unresolved: &mut Option<(usize, usize)>,
    progress: Progress,
) -> Result<Option<SyncStats>> {
    let before = (server.count(None)?, cache.track_count()?);
    if before.0 == before.1 || *unresolved == Some(before) {
        return Ok(None);
    }
    let stats = check(server, cache, progress)?;
    let after = (server.count(None)?, cache.track_count()?);
    *unresolved = (after == before).then_some(after);
    Ok(Some(stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Filter, SortBy};
    use mytunes_jellyfin::UserData;
    use std::cell::{Cell, RefCell};

    /// Tracks with the "minute" they were saved. Etags follow from it, as on
    /// a real server.
    struct Fake {
        now: Cell<i64>,
        tracks: RefCell<Vec<(i64, Track)>>,
        drop_one: Cell<bool>,
        /// Tracks that are counted but never listed.
        phantom: Cell<usize>,
        requests: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(n: usize) -> Self {
            let f = Fake {
                now: Cell::new(100),
                tracks: Default::default(),
                drop_one: Default::default(),
                phantom: Default::default(),
                requests: Default::default(),
            };
            (0..n).for_each(|i| f.save(&i.to_string(), "old"));
            f.now.set(200);
            f
        }

        fn save(&self, id: &str, name: &str) {
            let mut all = self.tracks.borrow_mut();
            all.retain(|(_, t)| t.id != id);
            let etag = Some(format!("{}-{name}", self.now.get()));
            let user_data = Some(UserData::default());
            all.push((self.now.get(), Track { id: id.into(), name: Some(name.into()), etag, user_data, ..Default::default() }));
        }
    }

    impl Server for Fake {
        fn owner(&self) -> String {
            "me".into()
        }
        fn time_minus(&self, minutes: i64) -> Result<String> {
            Ok((self.now.get() - minutes).to_string())
        }
        fn fetch(&self, fields: &str, since: Option<&str>, _: Progress) -> Result<(Vec<Track>, usize)> {
            self.requests.borrow_mut().push(format!("{} since {since:?}", if fields == "Etag" { "overview" } else { "tracks" }));
            let since: i64 = since.map_or(0, |s| s.parse().unwrap());
            let mut v: Vec<Track> =
                self.tracks.borrow().iter().filter(|(at, _)| *at >= since).map(|(_, t)| t.clone()).collect();
            let total = v.len();
            if self.drop_one.get() {
                v.pop();
            }
            Ok((v, total))
        }
        fn by_id(&self, ids: &[String]) -> Result<Vec<Track>> {
            self.requests.borrow_mut().push(format!("ids {ids:?}"));
            Ok(self.tracks.borrow().iter().map(|(_, t)| t.clone()).filter(|t| ids.contains(&t.id)).collect())
        }
        fn count(&self, since: Option<&str>) -> Result<usize> {
            let since: i64 = since.map_or(0, |s| s.parse().unwrap());
            Ok(self.tracks.borrow().iter().filter(|(at, _)| *at >= since).count() + self.phantom.get())
        }
        fn playlists(&self) -> Result<Vec<Playlist>> {
            Ok(Vec::new())
        }
        fn playlist_items(&self, _: &str) -> Result<Option<Vec<PlaylistItem>>> {
            Ok(None)
        }
    }

    fn quiet(_: usize, _: usize) {}

    fn cached(c: &Cache) -> Vec<(String, String, i64)> {
        let t = c.tracks(&Filter::default(), SortBy::Name, false).unwrap();
        let mut v: Vec<_> = t.into_iter().map(|t| (t.id, t.name, t.plays)).collect();
        v.sort();
        v
    }

    #[test]
    fn first_sync_is_full_and_later_ones_fetch_only_changes() {
        let (f, mut c) = (Fake::new(20), Cache::in_memory().unwrap());
        let (kind, s) = sync(&f, &mut c, &quiet).unwrap();
        assert_eq!((kind, s.added), (SyncKind::Full, 20));
        f.now.set(300);
        f.save("3", "new");
        f.save("99", "added");
        let (kind, s) = sync(&f, &mut c, &quiet).unwrap();
        assert_eq!((kind, s.added, s.updated, s.removed), (SyncKind::Changes, 1, 1, 0));
        assert_eq!(f.requests.borrow().last().unwrap(), "tracks since Some(\"199\")");
        assert_eq!(c.track_count().unwrap(), 21);
    }

    #[test]
    fn check_finds_deletions_plays_and_missed_changes() {
        let (f, mut c) = (Fake::new(20), Cache::in_memory().unwrap());
        sync(&f, &mut c, &quiet).unwrap();
        f.tracks.borrow_mut().retain(|(_, t)| t.id != "5");
        f.save("7", "missed");
        f.tracks.borrow_mut()[0].1.user_data = Some(UserData { play_count: 4, is_favorite: true });
        let s = check(&f, &mut c, &quiet).unwrap();
        assert_eq!(s, SyncStats { added: 0, updated: 1, removed: 1, unchanged: 17, play_data: 1 });
        assert_eq!(f.requests.borrow().last().unwrap(), "ids [\"7\"]");
        let v = cached(&c);
        assert!(v.contains(&("7".into(), "missed".into(), 0)) && v.contains(&("0".into(), "old".into(), 4)));
        // Now a full download has nothing left to change.
        let s = full(&f, &mut c, &quiet).unwrap();
        assert_eq!(s, SyncStats { unchanged: 19, ..Default::default() });
    }

    #[test]
    fn many_changes_survive_a_library_that_keeps_changing() {
        let (f, mut c) = (Fake::new(20), Cache::in_memory().unwrap());
        // The very first download is cut short: what came is kept.
        f.drop_one.set(true);
        assert!(sync(&f, &mut c, &quiet).unwrap_err().is::<StillChanging>());
        assert_eq!(c.track_count().unwrap(), 19);
        f.drop_one.set(false);
        assert_eq!(sync(&f, &mut c, &quiet).unwrap(), (SyncKind::Checked, SyncStats { added: 1, unchanged: 19, ..Default::default() }));
        assert_eq!(f.requests.borrow().last().unwrap(), "ids [\"19\"]", "only the missing one is fetched");
        // Most tracks change, and again the download is cut short.
        f.now.set(300);
        (0..18).for_each(|i| f.save(&i.to_string(), "new"));
        f.drop_one.set(true);
        assert!(sync_up_to(5, &f, &mut c, &quiet).unwrap_err().is::<StillChanging>());
        assert_eq!(c.track_count().unwrap(), 20, "nothing is taken for deleted");
        f.drop_one.set(false);
        f.now.set(302);
        let (kind, s) = sync_up_to(5, &f, &mut c, &quiet).unwrap();
        assert_eq!((kind, s.updated), (SyncKind::Checked, 1));
        assert!(cached(&c).iter().filter(|t| t.1 == "new").count() == 18);
        f.now.set(400);
        assert_eq!(sync_up_to(5, &f, &mut c, &quiet).unwrap().0, SyncKind::Changes, "the date has moved on");
    }

    #[test]
    fn a_renamed_file_is_not_listed_twice() {
        let (f, mut c) = (Fake::new(20), Cache::in_memory().unwrap());
        let mut unresolved = None;
        sync(&f, &mut c, &quiet).unwrap();
        assert_eq!(check_if_count_differs(&f, &mut c, &mut unresolved, &quiet).unwrap(), None);
        // The server gives a renamed file a new id.
        f.now.set(300);
        f.tracks.borrow_mut().retain(|(_, t)| t.id != "5");
        f.save("50", "renamed");
        sync(&f, &mut c, &quiet).unwrap();
        assert_eq!(c.track_count().unwrap(), 21);
        let s = check_if_count_differs(&f, &mut c, &mut unresolved, &quiet).unwrap().unwrap();
        assert_eq!((s.removed, c.track_count().unwrap(), unresolved), (1, 20, None));
    }

    #[test]
    fn a_count_that_stays_wrong_is_checked_once() {
        let (f, mut c) = (Fake::new(20), Cache::in_memory().unwrap());
        let mut unresolved = None;
        sync(&f, &mut c, &quiet).unwrap();
        f.phantom.set(1);
        let mut run = || check_if_count_differs(&f, &mut c, &mut unresolved, &quiet).unwrap();
        assert!(run().is_some() && run().is_none());
        // Another difference is looked at again.
        f.tracks.borrow_mut().pop();
        f.tracks.borrow_mut().pop();
        assert_eq!(run().unwrap().removed, 2);
    }

    #[test]
    fn a_cache_is_not_mixed_up_with_another_users() {
        let (f, mut c) = (Fake::new(8), Cache::in_memory().unwrap());
        sync(&f, &mut c, &quiet).unwrap();
        c.set_meta(OWNER, "someone else").unwrap();
        assert!(sync(&f, &mut c, &quiet).is_err() && check(&f, &mut c, &quiet).is_err());
        c.prepare_for("me").unwrap();
        assert_eq!(c.track_count().unwrap(), 0);
        assert_eq!(sync(&f, &mut c, &quiet).unwrap().0, SyncKind::Full);
    }

    #[test]
    fn many_changes_fall_back_to_a_full_download() {
        let (f, mut c) = (Fake::new(8), Cache::in_memory().unwrap());
        sync(&f, &mut c, &quiet).unwrap();
        (0..5).for_each(|i| f.save(&i.to_string(), "new"));
        assert_eq!(check(&f, &mut c, &quiet).unwrap().updated, 5);
        assert_eq!(f.requests.borrow().last().unwrap(), "tracks since None");
    }

    #[test]
    fn incomplete_answers_change_nothing_and_are_retried() {
        let (f, mut c) = (Fake::new(8), Cache::in_memory().unwrap());
        sync(&f, &mut c, &quiet).unwrap();
        let before = cached(&c);
        f.now.set(300);
        f.save("1", "new");
        f.drop_one.set(true);
        assert!(sync(&f, &mut c, &quiet).is_err());
        assert!(check(&f, &mut c, &quiet).is_err());
        assert_eq!(cached(&c), before);
        f.drop_one.set(false);
        assert_eq!(sync(&f, &mut c, &quiet).unwrap().1.updated, 1, "the failed sync did not move the date");
    }
}
