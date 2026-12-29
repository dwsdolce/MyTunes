//! Storage and refresh of the cache.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use anyhow::{Result, ensure};
use mytunes_jellyfin::{Track, UserData};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::browse::Field;
use crate::{composer, playlists, text};

const SCHEMA_VERSION: i64 = 5;
const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE track (
  rowid INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  hash INTEGER NOT NULL,
  name TEXT NOT NULL, artist TEXT NOT NULL, album_artist TEXT NOT NULL,
  composer TEXT NOT NULL, album TEXT NOT NULL, album_id TEXT, genre TEXT NOT NULL,
  year INTEGER, disc INTEGER, track_no INTEGER, duration_ms INTEGER,
  plays INTEGER NOT NULL, favorite INTEGER NOT NULL,
  gain REAL,
  server_album_gain REAL, -- as sent by the server
  album_gain REAL,        -- to use for playback
  album_gain_estimated INTEGER NOT NULL DEFAULT 0,
  date_added TEXT, path TEXT, etag TEXT,
  name_sort TEXT NOT NULL, artist_sort TEXT NOT NULL, album_artist_sort TEXT NOT NULL,
  composer_sort TEXT NOT NULL, album_sort TEXT NOT NULL, genre_sort TEXT NOT NULL,
  search TEXT NOT NULL
);
CREATE TABLE value (
  id INTEGER PRIMARY KEY,
  field INTEGER NOT NULL, key TEXT NOT NULL,
  label TEXT NOT NULL, sort TEXT NOT NULL,
  UNIQUE (field, key)
);
CREATE TABLE facet (
  field INTEGER NOT NULL, value INTEGER NOT NULL, track INTEGER NOT NULL,
  PRIMARY KEY (field, value, track)
) WITHOUT ROWID;
";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncStats {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    /// Tracks where only the play count or favourite changed.
    pub play_data: usize,
}

pub struct Cache {
    pub(crate) db: Connection,
}

impl Cache {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut db: Connection) -> Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 3 || version == 4 {
            let tx = db.transaction()?;
            if version == 3 {
                // Only the order of composers differs.
                sort_composers_as_shown(&tx)?;
                rebuild_facets(&tx)?;
            }
            tx.execute_batch(playlists::SCHEMA)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        } else if version != SCHEMA_VERSION {
            // Everything here comes from the server, so an old layout is
            // dropped and filled again by the next sync.
            let tx = db.transaction()?;
            tx.execute_batch("DROP TABLE IF EXISTS meta; DROP TABLE IF EXISTS facet; DROP TABLE IF EXISTS value; DROP TABLE IF EXISTS track;
               DROP TABLE IF EXISTS playlist; DROP TABLE IF EXISTS playlist_entry;")?;
            tx.execute_batch(SCHEMA)?;
            tx.execute_batch(playlists::SCHEMA)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        Ok(Self { db })
    }

    pub fn track_count(&self) -> Result<usize> {
        Ok(self.db.query_row("SELECT count(*) FROM track", [], |r| r.get::<_, i64>(0))? as usize)
    }

    /// Makes the cache equal to a full fetch, in one transaction. `total` is
    /// the count the server reported; an incomplete fetch is refused, so it
    /// can't be mistaken for deleted tracks.
    pub fn replace_all(&mut self, tracks: &[Track], total: usize) -> Result<SyncStats> {
        let ids = self.check_complete(tracks, total)?;
        let tx = self.db.transaction()?;
        let old = existing(&tx)?;
        let mut stats = SyncStats { removed: remove_missing(&tx, &old, &ids)?, ..Default::default() };
        save_tracks(&tx, &old, tracks, &mut stats)?;
        finish(&tx, &stats)?;
        tx.commit()?;
        Ok(stats)
    }

    /// Adds or updates some tracks and leaves all others alone.
    pub fn apply_changes(&mut self, tracks: &[Track]) -> Result<SyncStats> {
        let tx = self.db.transaction()?;
        let old = existing(&tx)?;
        let mut stats = SyncStats::default();
        save_tracks(&tx, &old, tracks, &mut stats)?;
        finish(&tx, &stats)?;
        tx.commit()?;
        Ok(stats)
    }

    /// Compares the cache with a list of all tracks that has only ids, etags
    /// and play data. Removes deleted tracks and updates play data. Returns the
    /// ids of new and changed tracks, which still have to be fetched. If the
    /// list is incomplete, nothing is removed.
    pub fn apply_overview(&mut self, tracks: &[Track], total: usize) -> Result<(SyncStats, Vec<String>)> {
        let ids = self.check_complete(tracks, total).ok();
        let tx = self.db.transaction()?;
        let old = existing(&tx)?;
        let removed = ids.map_or(Ok(0), |ids| remove_missing(&tx, &old, &ids))?;
        let mut stats = SyncStats { removed, ..Default::default() };
        let mut fetch = Vec::new();
        for t in tracks {
            match old.get(&t.id) {
                Some(o) if o.etag.is_some() && o.etag == t.etag => {
                    if save_user_data(&tx, o, t)? {
                        stats.play_data += 1;
                    }
                }
                _ => fetch.push(t.id.clone()),
            }
        }
        finish(&tx, &stats)?;
        tx.commit()?;
        Ok((stats, fetch))
    }

    pub(crate) fn check_complete<'a>(&self, tracks: &'a [Track], total: usize) -> Result<HashSet<&'a str>> {
        ensure!(tracks.len() == total, "incomplete fetch: {} of {total} tracks", tracks.len());
        let ids: HashSet<&str> = tracks.iter().map(|t| t.id.as_str()).collect();
        ensure!(ids.len() == tracks.len(), "the library changed while it was being read; try again");
        ensure!(!tracks.is_empty() || self.track_count()? == 0, "the server returned no tracks; keeping the cache");
        Ok(ids)
    }

    /// Removes everything, for example when the user signs out.
    pub fn clear(&mut self) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute_batch("DELETE FROM facet; DELETE FROM value; DELETE FROM track; DELETE FROM meta;
             DELETE FROM playlist_entry; DELETE FROM playlist;")?;
        Ok(tx.commit()?)
    }

    pub(crate) fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT value FROM meta WHERE key = ?", [key], |r| r.get(0)).optional()?)
    }

    pub(crate) fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)", [key, value])?;
        Ok(())
    }
}

fn sort_composers_as_shown(tx: &Transaction) -> Result<()> {
    let composers: Vec<String> = tx
        .prepare("SELECT DISTINCT composer FROM track")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    // Without an index, one update per composer would read the whole table each time.
    tx.execute_batch("CREATE INDEX by_composer ON track (composer)")?;
    let mut set = tx.prepare("UPDATE track SET composer_sort = ? WHERE composer = ?")?;
    for c in composers {
        set.execute([&text::sort_key(&c), &c])?;
    }
    drop(set);
    Ok(tx.execute_batch("DROP INDEX by_composer")?)
}

struct Existing {
    rowid: i64,
    hash: i64,
    etag: Option<String>,
    user: UserData,
}

fn existing(tx: &Transaction) -> Result<HashMap<String, Existing>> {
    Ok(tx
        .prepare("SELECT id, rowid, hash, etag, plays, favorite FROM track")?
        .query_map([], |r| {
            let user = UserData { play_count: r.get(4)?, is_favorite: r.get(5)? };
            Ok((r.get(0)?, Existing { rowid: r.get(1)?, hash: r.get(2)?, etag: r.get(3)?, user }))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn remove_missing(tx: &Transaction, old: &HashMap<String, Existing>, ids: &HashSet<&str>) -> Result<usize> {
    let mut delete = tx.prepare("DELETE FROM track WHERE rowid = ?")?;
    let mut n = 0;
    for (_, o) in old.iter().filter(|(id, _)| !ids.contains(id.as_str())) {
        n += delete.execute([o.rowid])?;
    }
    Ok(n)
}

fn save_user_data(tx: &Transaction, old: &Existing, t: &Track) -> Result<bool> {
    let Some(user) = t.user_data.as_ref().filter(|u| **u != old.user) else { return Ok(false) };
    tx.prepare_cached("UPDATE track SET plays = ?, favorite = ? WHERE rowid = ?")?
        .execute(params![user.play_count, user.is_favorite, old.rowid])?;
    Ok(true)
}

fn save_tracks(
    tx: &Transaction,
    old: &HashMap<String, Existing>,
    tracks: &[Track],
    stats: &mut SyncStats,
) -> Result<()> {
    for t in tracks {
        let row = Row::new(t);
        let hash = row.hash();
        match old.get(&t.id) {
            Some(o) if o.hash == hash => {
                if save_user_data(tx, o, t)? {
                    stats.play_data += 1;
                } else {
                    stats.unchanged += 1;
                }
                continue;
            }
            Some(_) => stats.updated += 1,
            None => stats.added += 1,
        }
        row.save(tx, hash)?;
    }
    Ok(())
}

/// Brings everything derived from the tracks up to date.
fn finish(tx: &Transaction, stats: &SyncStats) -> Result<()> {
    if stats.added + stats.updated + stats.removed > 0 {
        update_album_gains(tx)?;
        rebuild_facets(tx)?;
    }
    Ok(())
}

#[derive(Debug)]
struct Row<'a> {
    t: &'a Track,
    composer: String,
    artist: String,
    genre: String,
}

impl<'a> Row<'a> {
    fn new(t: &'a Track) -> Self {
        Self {
            t,
            composer: t.composers().join("; "),
            artist: t.artists.as_deref().unwrap_or_default().join("; "),
            genre: t.genres.as_deref().unwrap_or_default().join("; "),
        }
    }

    /// Covers everything except play data, which is compared separately.
    fn hash(&self) -> i64 {
        let mut h = DefaultHasher::new();
        let track = Track { user_data: None, ..self.t.clone() };
        format!("{track:?}").hash(&mut h);
        h.finish() as i64
    }

    fn save(&self, tx: &Transaction, hash: i64) -> Result<()> {
        let t = self.t;
        let name = t.name.as_deref().unwrap_or("");
        let album = t.album.as_deref().unwrap_or("");
        let album_artist = t.album_artist.as_deref().unwrap_or("");
        let search = text::words(&[name, &self.artist, album_artist, &self.composer, album].join(" "));
        let user = t.user_data.clone().unwrap_or_default();
        tx.prepare_cached(
            "INSERT INTO track (id, hash, name, artist, album_artist, composer, album, album_id, genre, year, disc,
               track_no, duration_ms, plays, favorite, gain, server_album_gain, date_added, path, etag,
               name_sort, artist_sort, album_artist_sort, composer_sort, album_sort, genre_sort, search)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27)
             ON CONFLICT (id) DO UPDATE SET hash=?2, name=?3, artist=?4, album_artist=?5, composer=?6, album=?7,
               album_id=?8, genre=?9, year=?10, disc=?11, track_no=?12, duration_ms=?13, plays=?14, favorite=?15,
               gain=?16, server_album_gain=?17, date_added=?18, path=?19, etag=?20, name_sort=?21, artist_sort=?22,
               album_artist_sort=?23, composer_sort=?24, album_sort=?25, genre_sort=?26, search=?27",
        )?
        .execute(params![
            t.id, hash, name, self.artist, album_artist, self.composer, album, t.album_id, self.genre,
            t.production_year, t.parent_index_number, t.index_number, t.run_time_ticks.map(|v| v / 10_000),
            user.play_count, user.is_favorite, t.normalization_gain, t.album_normalization_gain,
            t.date_created, t.path, t.etag,
            text::sort_key(name), text::sort_key(&self.artist), text::sort_key(album_artist),
            text::sort_key(&self.composer), text::sort_key(album), text::sort_key(&self.genre), search,
        ])?;
        Ok(())
    }
}

/// Sets the album gain used for playback. Where the server has none, it is
/// estimated from the average energy of the album's tracks, weighted by length,
/// unless one of them has no gain.
fn update_album_gains(tx: &Transaction) -> Result<()> {
    tx.execute("UPDATE track SET album_gain = server_album_gain, album_gain_estimated = 0", [])?;
    let mut sums: HashMap<String, Option<(f64, f64)>> = HashMap::new();
    let mut q = tx.prepare(
        "SELECT album_id, gain, duration_ms FROM track WHERE server_album_gain IS NULL AND album_id IS NOT NULL",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let sum = sums.entry(r.get(0)?).or_insert(Some((0.0, 0.0)));
        *sum = match (*sum, r.get::<_, Option<f64>>(1)?, r.get::<_, Option<f64>>(2)?) {
            (Some((energy, time)), Some(g), Some(d)) if d > 0.0 => {
                Some((energy + d * 10f64.powf(-g / 10.0), time + d))
            }
            _ => None,
        };
    }
    let mut set = tx.prepare(
        "UPDATE track SET album_gain = ?, album_gain_estimated = 1 WHERE server_album_gain IS NULL AND album_id = ?",
    )?;
    for (album, sum) in sums {
        if let Some((energy, time)) = sum {
            set.execute(params![-10.0 * (energy / time).log10(), album])?;
        }
    }
    Ok(())
}

struct Value {
    key: String,
    label: String,
}

fn values(field: Field, raw: &str) -> Vec<Value> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    if field == Field::Composer {
        return composer::composers(raw)
            .into_iter()
            .map(|p| Value { key: p.key(), label: p.label })
            .filter(|v| !v.key.is_empty())
            .collect();
    }
    vec![Value { key: raw.trim().to_lowercase(), label: raw.trim().to_string() }]
}

/// Rebuilds the browser values. Value ids stay the same for values that still
/// exist, so selections survive a sync.
fn rebuild_facets(tx: &Transaction) -> Result<()> {
    tx.execute("DELETE FROM facet", [])?;
    for field in Field::ALL {
        let mut raws: HashMap<String, Vec<i64>> = HashMap::new();
        let mut q = tx.prepare(&format!("SELECT rowid, {} FROM track", field.column()))?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let raw = match r.get_ref(1)? {
                rusqlite::types::ValueRef::Null => continue,
                rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                v => v.as_str()?.to_string(),
            };
            raws.entry(raw).or_default().push(r.get(0)?);
        }
        #[derive(Default)]
        struct Group {
            labels: HashMap<String, usize>,
            tracks: Vec<i64>,
        }
        let mut groups: HashMap<String, Group> = HashMap::new();
        for (raw, tracks) in raws {
            for v in values(field, &raw) {
                let g = groups.entry(v.key).or_default();
                *g.labels.entry(v.label).or_default() += tracks.len();
                g.tracks.extend(&tracks);
            }
        }
        for (key, g) in groups {
            // The most common spelling, preferring one with dates.
            let dated = |l: &str| composer::DATE.is_match(l).unwrap_or(false);
            let label = g
                .labels
                .into_iter()
                .max_by(|(a, n), (b, m)| {
                    (dated(a), n, b.as_str()).cmp(&(dated(b), m, a.as_str()))
                })
                .map(|(l, _)| l)
                .unwrap_or_default();
            let id: i64 = tx
                .prepare_cached(
                    "INSERT INTO value (field, key, label, sort) VALUES (?,?,?,?)
                     ON CONFLICT (field, key) DO UPDATE SET label = excluded.label, sort = excluded.sort
                     RETURNING id",
                )?
                .query_row(params![field as i64, key, label, text::sort_key(&label)], |r| r.get(0))?;
            let mut insert = tx.prepare_cached("INSERT OR IGNORE INTO facet (field, value, track) VALUES (?,?,?)")?;
            for t in g.tracks {
                insert.execute([field as i64, id, t])?;
            }
        }
    }
    tx.execute("DELETE FROM value WHERE id NOT IN (SELECT value FROM facet)", [])?;
    Ok(())
}

impl Cache {
    /// The track and album gain in dB, where known.
    pub fn gains(&self, track_id: &str) -> Result<(Option<f64>, Option<f64>)> {
        Ok(self
            .db
            .query_row("SELECT gain, album_gain FROM track WHERE id = ?", [track_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .unwrap_or_default())
    }
}
