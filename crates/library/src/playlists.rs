//! The playlists on the server. They are only read, never changed.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use mytunes_jellyfin::{Playlist, PlaylistItem};
use rusqlite::{Transaction, params};
use serde::Serialize;

use crate::cache::Cache;
use crate::sync::Server;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS playlist (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  position INTEGER NOT NULL,
  stamp TEXT -- differs once the playlist has been saved again
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS playlist_entry (
  playlist TEXT NOT NULL, position INTEGER NOT NULL,
  track TEXT NOT NULL, -- the server's id; it may be something other than a track
  PRIMARY KEY (playlist, position)
) WITHOUT ROWID;
";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlaylistInfo {
    pub id: String,
    pub name: String,
    pub tracks: i64,
    /// Entries that are not in the music library, such as videos.
    pub others: i64,
}

fn stamp(p: &Playlist) -> Option<String> {
    (p.etag.is_some() || p.date_last_saved.is_some())
        .then(|| format!("{:?} {:?} {:?}", p.etag, p.date_last_saved, p.child_count))
}

impl Cache {
    /// The playlists in the server's order, without those that have entries
    /// but no music.
    pub fn playlists(&self) -> Result<Vec<PlaylistInfo>> {
        let mut q = self.db.prepare_cached(
            "SELECT p.id, p.name, count(t.id), count(e.track) - count(t.id) FROM playlist p
             LEFT JOIN playlist_entry e ON e.playlist = p.id LEFT JOIN track t ON t.id = e.track
             GROUP BY p.id HAVING count(t.id) > 0 OR count(e.track) = 0 ORDER BY p.position",
        )?;
        let rows = q.query_map([], |r| {
            Ok(PlaylistInfo { id: r.get(0)?, name: r.get(1)?, tracks: r.get(2)?, others: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn known_playlists(&self) -> Result<HashMap<String, Known>> {
        let mut q = self.db.prepare("SELECT id, name, position, stamp FROM playlist")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, Known { name: r.get(1)?, position: r.get(2)?, stamp: r.get(3)? })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

struct Known {
    name: String,
    position: i64,
    stamp: Option<String>,
}

fn entries(tx: &Transaction, playlist: &str) -> Result<Vec<String>> {
    let mut q = tx.prepare_cached("SELECT track FROM playlist_entry WHERE playlist = ? ORDER BY position")?;
    Ok(q.query_map([playlist], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// Fetches the playlists that were saved since the last time, or `all` of
/// them. Returns whether anything is different now.
pub fn sync_playlists(server: &dyn Server, cache: &mut Cache, all: bool) -> Result<bool> {
    let old = cache.known_playlists()?;
    let mut lists: Vec<(Playlist, Option<Vec<PlaylistItem>>)> = Vec::new();
    for p in server.playlists()? {
        let same = stamp(&p).is_some_and(|s| old.get(&p.id).is_some_and(|o| o.stamp.as_ref() == Some(&s)));
        if same && !all {
            lists.push((p, None));
            continue;
        }
        let items = server.playlist_items(&p.id).with_context(|| format!("playlist {:?}", p.name.as_deref().unwrap_or("?")))?;
        // It may have been deleted just now.
        if let Some(items) = items {
            lists.push((p, Some(items)));
        }
    }

    let tx = cache.db.transaction()?;
    let mut changed = false;
    let ids: HashSet<&str> = lists.iter().map(|(p, _)| p.id.as_str()).collect();
    for id in old.keys().filter(|id| !ids.contains(id.as_str())) {
        tx.execute("DELETE FROM playlist_entry WHERE playlist = ?", [id])?;
        tx.execute("DELETE FROM playlist WHERE id = ?", [id])?;
        changed = true;
    }
    for (n, (p, items)) in lists.iter().enumerate() {
        let (name, position) = (p.name.as_deref().unwrap_or(""), n as i64);
        changed |= old.get(&p.id).is_none_or(|o| o.name != name || o.position != position);
        tx.prepare_cached("INSERT OR REPLACE INTO playlist (id, name, position, stamp) VALUES (?, ?, ?, ?)")?
            .execute(params![p.id, name, position, stamp(p)])?;
        let Some(items) = items else { continue };
        if entries(&tx, &p.id)?.iter().eq(items.iter().map(|i| &i.id)) {
            continue;
        }
        changed = true;
        tx.execute("DELETE FROM playlist_entry WHERE playlist = ?", [&p.id])?;
        let mut add = tx.prepare_cached("INSERT INTO playlist_entry (playlist, position, track) VALUES (?, ?, ?)")?;
        for (n, i) in items.iter().enumerate() {
            add.execute(params![p.id, n as i64, i.id])?;
        }
    }
    tx.commit()?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::Progress;
    use crate::{Filter, SortBy};
    use mytunes_jellyfin::Track;
    use std::cell::{Cell, RefCell};

    /// Playlists as name, "saved at" and entries. The name is also the id.
    #[derive(Default)]
    struct Fake {
        lists: RefCell<Vec<(&'static str, u32, &'static str)>>,
        reads: Cell<usize>,
        /// What a playlist contains once it has been read.
        refill: Cell<Option<(&'static str, u32, &'static str)>>,
    }

    impl Server for Fake {
        fn owner(&self) -> String {
            "me".into()
        }
        fn time_minus(&self, _: i64) -> Result<String> {
            unreachable!()
        }
        fn fetch(&self, _: &str, _: Option<&str>, _: Progress) -> Result<(Vec<Track>, usize)> {
            unreachable!()
        }
        fn by_id(&self, _: &[String]) -> Result<Vec<Track>> {
            unreachable!()
        }
        fn count(&self, _: Option<&str>) -> Result<usize> {
            unreachable!()
        }
        fn playlists(&self) -> Result<Vec<Playlist>> {
            let list = |(name, at, _): &(&str, u32, &str)| Playlist {
                id: name.to_string(),
                name: Some(name.to_string()),
                etag: Some(at.to_string()),
                ..Default::default()
            };
            Ok(self.lists.borrow().iter().map(list).collect())
        }
        fn playlist_items(&self, id: &str) -> Result<Option<Vec<PlaylistItem>>> {
            self.reads.set(self.reads.get() + 1);
            let list = self.lists.borrow().iter().copied().find(|(name, _, _)| *name == id);
            if let Some(full) = self.refill.take() {
                self.lists.borrow_mut()[0] = full;
            }
            Ok(list.map(|(_, _, e)| e.chars().map(|c| PlaylistItem { id: c.into(), kind: None }).collect()))
        }
    }

    fn cache() -> Cache {
        let mut c = Cache::in_memory().unwrap();
        // Later letters come first in the alphabet of names.
        let tracks: Vec<Track> = ["a", "b", "c", "d"]
            .iter()
            .zip(["Zoo", "Yes", "Yes", "Air"])
            .map(|(id, name)| Track { id: id.to_string(), name: Some(name.into()), ..Default::default() })
            .collect();
        c.replace_all(&tracks, 4).unwrap();
        c
    }

    fn order(c: &Cache, list: &str, search: &str, sort: SortBy, descending: bool) -> String {
        let f = Filter { playlist: Some(list.into()), search: search.into(), ..Default::default() };
        c.tracks(&f, sort, descending).unwrap().into_iter().map(|t| t.id).collect()
    }

    #[test]
    fn keeps_the_order_and_repeated_tracks() {
        let (f, mut c) = (Fake::default(), cache());
        *f.lists.borrow_mut() = vec![("Mix", 1, "cadcv"), ("Videos", 1, "vw"), ("Empty", 1, "")];
        assert!(sync_playlists(&f, &mut c, false).unwrap());
        let shown: Vec<_> = c.playlists().unwrap().into_iter().map(|p| (p.name, p.tracks, p.others)).collect();
        assert_eq!(shown, [("Mix".to_string(), 4, 1), ("Empty".to_string(), 0, 0)]);
        assert_eq!(order(&c, "Mix", "", SortBy::Position, false), "cadc");
        assert_eq!(order(&c, "Mix", "", SortBy::Position, true), "cdac");
        assert_eq!(order(&c, "Mix", "", SortBy::Name, false), "dcca");
        assert_eq!(order(&c, "Mix", "yes", SortBy::Position, false), "cc");
        assert_eq!(order(&c, "Empty", "", SortBy::Position, false), "");
        assert_eq!(order(&c, "Gone", "", SortBy::Position, false), "");
    }

    /// JellySync, for one, empties a playlist and then fills it again.
    #[test]
    fn a_half_filled_playlist_is_read_again() {
        let (f, mut c) = (Fake::default(), cache());
        *f.lists.borrow_mut() = vec![("Mix", 1, "ab")];
        f.refill.set(Some(("Mix", 2, "abcd")));
        assert!(sync_playlists(&f, &mut c, false).unwrap());
        assert_eq!(order(&c, "Mix", "", SortBy::Position, false), "ab");
        assert!(sync_playlists(&f, &mut c, false).unwrap());
        assert_eq!(order(&c, "Mix", "", SortBy::Position, false), "abcd");
    }

    #[test]
    fn reads_only_playlists_that_were_saved_again() {
        let (f, mut c) = (Fake::default(), cache());
        *f.lists.borrow_mut() = vec![("One", 1, "ab"), ("Two", 1, "cd")];
        assert!(sync_playlists(&f, &mut c, false).unwrap());
        assert!(!sync_playlists(&f, &mut c, false).unwrap());
        assert_eq!(f.reads.get(), 2);
        f.lists.borrow_mut()[1] = ("Two", 2, "dcb");
        assert!(sync_playlists(&f, &mut c, false).unwrap());
        assert_eq!((f.reads.get(), order(&c, "Two", "", SortBy::Position, false).as_str()), (3, "dcb"));
        // A change that left no trace is found when all are read.
        f.lists.borrow_mut()[0].2 = "ba";
        assert!(!sync_playlists(&f, &mut c, false).unwrap());
        assert!(sync_playlists(&f, &mut c, true).unwrap());
        assert_eq!(order(&c, "One", "", SortBy::Position, false), "ba");
        f.lists.borrow_mut().remove(0);
        assert!(sync_playlists(&f, &mut c, false).unwrap());
        assert_eq!(c.playlists().unwrap().len(), 1);
        assert_eq!(order(&c, "One", "", SortBy::Position, false), "");
        c.clear().unwrap();
        assert!(c.playlists().unwrap().is_empty());
    }
}
