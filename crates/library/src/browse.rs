//! Queries for the column browser and the track list.

use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{OptionalExtension, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::cache::Cache;
use crate::text;

/// A field that a browser pane can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Genre = 1,
    Composer = 2,
    Artist = 3,
    AlbumArtist = 4,
    Album = 5,
    Year = 6,
}

impl Field {
    pub const ALL: [Field; 6] =
        [Field::Genre, Field::Composer, Field::Artist, Field::AlbumArtist, Field::Album, Field::Year];

    pub(crate) fn column(self) -> &'static str {
        match self {
            Field::Genre => "genre",
            Field::Composer => "composer",
            Field::Artist => "artist",
            Field::AlbumArtist => "album_artist",
            Field::Album => "album",
            Field::Year => "year",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    Name,
    Time,
    Artist,
    AlbumArtist,
    Composer,
    Album,
    Genre,
    Year,
    Disc,
    TrackNo,
    Plays,
    DateAdded,
    /// The order of a playlist.
    Position,
}

impl SortBy {
    fn column(self) -> &'static str {
        match self {
            SortBy::Name => "name_sort",
            SortBy::Time => "duration_ms",
            SortBy::Artist => "artist_sort",
            SortBy::AlbumArtist => "album_artist_sort",
            SortBy::Composer => "composer_sort",
            SortBy::Album => "album_sort",
            SortBy::Genre => "genre_sort",
            SortBy::Year => "year",
            SortBy::Disc => "disc",
            SortBy::TrackNo => "track_no",
            SortBy::Plays => "plays",
            SortBy::DateAdded => "date_added",
            SortBy::Position => "e.position",
        }
    }
}

/// What is selected. An empty selection in a pane means "All".
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub panes: Vec<(Field, Vec<i64>)>,
    /// Every word must occur in the title, artist, composer or album.
    pub search: String,
    /// The id of a playlist, to list only what is in it.
    pub playlist: Option<String>,
}

impl Filter {
    fn conditions(&self, panes: &[(Field, Vec<i64>)]) -> (String, Vec<String>) {
        let mut sql = String::from("1");
        for (field, values) in panes.iter().filter(|(_, v)| !v.is_empty()) {
            let ids = values.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            sql += &format!(
                " AND t.rowid IN (SELECT track FROM facet WHERE field = {} AND value IN ({ids}))",
                *field as i64
            );
        }
        let mut values = Vec::new();
        if let Some(p) = &self.playlist {
            sql += " AND t.id IN (SELECT track FROM playlist_entry WHERE playlist = ?)";
            values.push(p.clone());
        }
        for word in text::words(&self.search).split_whitespace() {
            sql += " AND instr(t.search, ?) > 0";
            values.push(word.into());
        }
        (sql, values)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PaneValue {
    pub id: i64,
    pub label: String,
    /// What the list is sorted by; also used to find typed text.
    pub sort: String,
    pub tracks: i64,
}

/// Everything the window shows for one filter, except the track rows.
#[derive(Debug, Default)]
pub struct View {
    pub panes: Vec<Vec<PaneValue>>,
    /// The filter without selected values that no longer occur.
    pub filter: Filter,
    /// Row numbers of the matching tracks, in order; see [`Cache::rows`].
    pub rows: Vec<i64>,
    /// Where in `rows` another album starts than that of the row before.
    pub albums: Vec<usize>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackRow {
    pub id: String,
    pub name: String,
    pub duration_ms: Option<i64>,
    pub artist: String,
    pub album_artist: String,
    pub composer: String,
    pub album: String,
    pub genre: String,
    pub year: Option<i32>,
    pub disc: Option<i32>,
    pub track_no: Option<i32>,
    pub plays: i64,
    pub favorite: bool,
    pub date_added: Option<String>,
    /// Changes whenever the server saves the track, also for a new cover.
    pub etag: Option<String>,
}

#[derive(Default)]
struct Matching {
    rows: Vec<i64>,
    albums: Vec<usize>,
    duration_ms: i64,
}

impl Cache {
    /// The values to list in pane `index`, given the selections in the panes
    /// before it and the search text.
    pub fn pane(&self, filter: &Filter, index: usize) -> Result<Vec<PaneValue>> {
        let (cond, words) = filter.conditions(&filter.panes[..index]);
        let narrowed = if cond == "1" {
            String::new()
        } else {
            format!("AND f.track IN (SELECT t.rowid FROM track t WHERE {cond})")
        };
        let sql = format!(
            "SELECT v.id, v.label, v.sort, c.n FROM
               (SELECT f.value, count(*) AS n FROM facet f WHERE f.field = {} {narrowed} GROUP BY f.value) c
             JOIN value v ON v.id = c.value ORDER BY v.sort, v.label",
            filter.panes[index].0 as i64
        );
        let mut q = self.db.prepare_cached(&sql)?;
        let rows = q.query_map(params_from_iter(words), |r| {
            Ok(PaneValue { id: r.get(0)?, label: r.get(1)?, sort: r.get(2)?, tracks: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The tracks matching all panes and the search text. Equal tracks stay in album order, whichever way the list
    /// is sorted.
    fn matching(&self, filter: &Filter, sort: SortBy, descending: bool) -> Result<Matching> {
        let (cond, mut values) = filter.conditions(&filter.panes);
        // Without a playlist, there is no order of one.
        let sort = if filter.playlist.is_none() && sort == SortBy::Position { SortBy::Album } else { sort };
        let (col, dir) = (sort.column(), if descending { "DESC" } else { "ASC" });
        // A track that is in the playlist twice is listed twice.
        let (join, last) = match &filter.playlist {
            Some(p) => {
                values.insert(0, p.clone());
                ("JOIN playlist_entry e ON e.track = t.id AND e.playlist = ?", ", e.position")
            }
            None => ("", ""),
        };
        let sql = format!(
            "SELECT t.rowid, coalesce(duration_ms, 0), album_sort || char(9) || album_artist_sort FROM track t {join} WHERE {cond}
             ORDER BY {col} IS NULL OR {col} = '', {col} {dir},
               album_sort, album_artist_sort, album_id, disc, track_no, name_sort, id{last}"
        );
        let mut q = self.db.prepare_cached(&sql)?;
        let mut rows = q.query(params_from_iter(values))?;
        let (mut out, mut album) = (Matching::default(), None);
        while let Some(r) = rows.next()? {
            let here: String = r.get(2)?;
            if album.as_ref() != Some(&here) {
                out.albums.push(out.rows.len());
                album = Some(here);
            }
            out.rows.push(r.get(0)?);
            out.duration_ms += r.get::<_, i64>(1)?;
        }
        Ok(out)
    }

    /// All panes and the matching tracks. Selected values that the panes
    /// before them no longer contain are dropped, as in iTunes.
    pub fn view(&self, mut filter: Filter, sort: SortBy, descending: bool) -> Result<View> {
        let mut panes = Vec::new();
        for i in 0..filter.panes.len() {
            let values = self.pane(&filter, i)?;
            filter.panes[i].1.retain(|id| values.iter().any(|v| v.id == *id));
            panes.push(values);
        }
        let Matching { rows, albums, duration_ms } = self.matching(&filter, sort, descending)?;
        Ok(View { panes, filter, rows, albums, duration_ms })
    }

    /// The tracks with these row numbers, in the same order. `None` where a
    /// track has been removed since.
    pub fn rows(&self, rows: &[i64]) -> Result<Vec<Option<TrackRow>>> {
        let mut q = self.db.prepare_cached(
            "SELECT id, name, duration_ms, artist, album_artist, composer, album, genre, year, disc, track_no,
               plays, favorite, date_added, etag FROM track WHERE rowid = ?",
        )?;
        rows.iter()
            .map(|row| {
                let track = q.query_row([row], |r| {
                    Ok(TrackRow {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        duration_ms: r.get(2)?,
                        artist: r.get(3)?,
                        album_artist: r.get(4)?,
                        composer: r.get(5)?,
                        album: r.get(6)?,
                        genre: r.get(7)?,
                        year: r.get(8)?,
                        disc: r.get(9)?,
                        track_no: r.get(10)?,
                        plays: r.get(11)?,
                        favorite: r.get(12)?,
                        date_added: r.get(13)?,
                        etag: r.get(14)?,
                    })
                });
                Ok(track.optional()?)
            })
            .collect()
    }

    /// One track, by its id on the server.
    pub fn track(&self, id: &str) -> Result<Option<TrackRow>> {
        let row = self.db.query_row("SELECT rowid FROM track WHERE id = ?", [id], |r| r.get(0)).optional()?;
        Ok(row.map(|r| self.rows(&[r])).transpose()?.and_then(|mut v| v.remove(0)))
    }

    /// The server's ids of these row numbers, leaving out removed tracks.
    /// Also returns where the track at `index` ended up, if it still exists.
    pub fn ids(&self, rows: &[i64], index: usize) -> Result<(Vec<String>, Option<usize>)> {
        let mut q = self.db.prepare_cached("SELECT id FROM track WHERE rowid = ?")?;
        let (mut out, mut at) = (Vec::with_capacity(rows.len()), None);
        for (i, row) in rows.iter().enumerate() {
            if let Some(id) = q.query_row([row], |r| r.get(0)).optional()? {
                if i == index {
                    at = Some(out.len());
                }
                out.push(id);
            }
        }
        Ok((out, at))
    }

    /// The server's id of the album that a track is on.
    pub fn album_id(&self, track_id: &str) -> Result<Option<String>> {
        let mut q = self.db.prepare_cached("SELECT album_id FROM track WHERE id = ?")?;
        Ok(q.query_row([track_id], |r| r.get(0)).optional()?.flatten())
    }

    /// The ids of all tracks on the same album as this one, itself included.
    pub fn same_album(&self, track_id: &str) -> Result<HashSet<String>> {
        let mut q = self.db.prepare_cached(
            "SELECT o.id FROM track t JOIN track o ON o.id = t.id OR t.album <> '' AND o.album = t.album AND o.album_artist = t.album_artist
             WHERE t.id = ?",
        )?;
        Ok(q.query_map([track_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Those of the given ids that are not in the library.
    pub fn missing<'a>(&self, ids: impl Iterator<Item = &'a str>) -> Result<HashSet<String>> {
        let mut q = self.db.prepare_cached("SELECT 1 FROM track WHERE id = ?")?;
        let mut out = HashSet::new();
        for id in ids {
            if !q.exists([id])? {
                out.insert(id.to_string());
            }
        }
        Ok(out)
    }

    /// All matching tracks at once.
    pub fn tracks(&self, filter: &Filter, sort: SortBy, descending: bool) -> Result<Vec<TrackRow>> {
        let found = self.matching(filter, sort, descending)?;
        Ok(self.rows(&found.rows)?.into_iter().flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SyncStats;
    use mytunes_jellyfin::{Person, Track};

    fn track(id: &str, name: &str, composer: &str, genre: &str, album: &str, no: i32) -> Track {
        Track {
            id: id.into(),
            name: Some(name.into()),
            album: Some(album.into()),
            album_id: Some(album.into()),
            artists: Some(vec!["The Players".into()]),
            genres: Some(vec![genre.into()]),
            people: Some(vec![Person { name: Some(composer.into()), kind: Some("Composer".into()) }]),
            index_number: Some(no),
            run_time_ticks: Some(10_000_000),
            normalization_gain: Some(-3.0),
            ..Default::default()
        }
    }

    fn library() -> Vec<Track> {
        vec![
            track("1", "Overture", "Arthur Sullivan (1842-1900)/W. S. Gilbert (1836-1911)", "Opera", "Mikado", 1),
            track("2", "Finale", "Arthur Sullivan (1842-1900)", "Opera", "Mikado", 2),
            track("3", "Études", "Ludwig van Beethoven (1770-1827)", "Piano", "Sonatas", 1),
            track("4", "Air", "Arthur Sullivan", "Piano", "Airs", 1),
        ]
    }

    fn labels(v: Vec<PaneValue>) -> Vec<(String, i64)> {
        v.into_iter().map(|p| (p.label, p.tracks)).collect()
    }

    #[test]
    fn panes_filter_the_next_ones() {
        let mut c = Cache::in_memory().unwrap();
        c.replace_all(&library(), 4).unwrap();
        let mut f = Filter {
            panes: vec![(Field::Genre, vec![]), (Field::Composer, vec![]), (Field::Album, vec![])],
            ..Default::default()
        };
        assert_eq!(
            labels(c.pane(&f, 1).unwrap()),
            [
                ("Arthur Sullivan (1842-1900)".into(), 3),
                ("Ludwig van Beethoven (1770-1827)".into(), 1),
                ("W. S. Gilbert (1836-1911)".into(), 1),
            ]
        );
        let piano = c.pane(&f, 0).unwrap().into_iter().find(|v| v.label == "Piano").unwrap().id;
        f.panes[0].1 = vec![piano];
        assert_eq!(c.pane(&f, 0).unwrap().len(), 2, "a pane is not narrowed by its own selection");
        assert_eq!(c.pane(&f, 1).unwrap().len(), 2);
        let sullivan = c.pane(&f, 1).unwrap().into_iter().find(|v| v.label.starts_with("Arthur")).unwrap().id;
        f.panes[1].1 = vec![sullivan];
        assert_eq!(labels(c.pane(&f, 2).unwrap()), [("Airs".into(), 1)]);
        assert_eq!(c.tracks(&f, SortBy::Name, false).unwrap().len(), 1);
    }

    #[test]
    fn view_drops_selections_that_disappear() {
        let mut c = Cache::in_memory().unwrap();
        c.replace_all(&library(), 4).unwrap();
        let panes = |g: Vec<i64>, a: Vec<i64>| Filter {
            panes: vec![(Field::Genre, g), (Field::Album, a)],
            ..Default::default()
        };
        let v = c.view(panes(vec![], vec![]), SortBy::Album, false).unwrap();
        assert_eq!((v.rows.len(), v.duration_ms), (4, 4000));
        assert_eq!(v.albums, [0, 1, 3], "Airs, Mikado, Sonatas");
        let by_name = c.view(panes(vec![], vec![]), SortBy::Name, false).unwrap();
        assert_eq!(by_name.albums, [0, 1, 2], "Airs, Sonatas, Mikado");
        let id = |pane: usize, label: &str| v.panes[pane].iter().find(|p| p.label == label).unwrap().id;
        let (piano, mikado, airs) = (id(0, "Piano"), id(1, "Mikado"), id(1, "Airs"));
        let v = c.view(panes(vec![piano], vec![mikado, airs]), SortBy::Album, false).unwrap();
        assert_eq!(v.filter.panes[1].1, [airs]);
        let rows = c.rows(&[v.rows[0], -1]).unwrap();
        assert_eq!(rows[0].as_ref().unwrap().name, "Air");
        assert!(rows[1].is_none());
        assert_eq!(c.ids(&[-1, v.rows[0]], 1).unwrap(), (vec!["4".to_string()], Some(0)));
        assert_eq!(c.ids(&[-1, v.rows[0]], 0).unwrap().1, None);
        assert_eq!(c.track("4").unwrap().unwrap().name, "Air");
        assert!(c.track("x").unwrap().is_none());
        assert_eq!(c.same_album("2").unwrap(), HashSet::from(["1".to_string(), "2".into()]));
        assert_eq!(c.missing(["1", "x"].into_iter()).unwrap(), HashSet::from(["x".to_string()]));
    }

    #[test]
    fn labels_prefer_dates_but_not_other_brackets() {
        let lib = vec![
            track("1", "a", "Anonymous", "x", "x", 1),
            track("2", "b", "Anonymous", "x", "x", 2),
            track("3", "c", "Anonymous (Gregorian Chant)", "x", "x", 3),
        ];
        let mut c = Cache::in_memory().unwrap();
        c.replace_all(&lib, 3).unwrap();
        let f = Filter { panes: vec![(Field::Composer, vec![])], ..Default::default() };
        assert_eq!(labels(c.pane(&f, 0).unwrap()), [("Anonymous".into(), 3)]);
    }

    #[test]
    fn composers_sort_as_shown_also_in_an_older_cache() {
        let lib = vec![
            track("1", "a", "Wolfgang Amadeus Mozart (1756-1791)", "x", "x", 1),
            track("2", "b", "Ancient Poland", "x", "x", 2),
            track("3", "c", "Johann Sebastian Bach (1685-1750)", "x", "x", 3),
            track("4", "d", "The Beatles", "x", "x", 4),
        ];
        let file = std::env::temp_dir().join(format!("mytunes-order-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let f = Filter { panes: vec![(Field::Composer, vec![])], ..Default::default() };
        let order = |c: &Cache| -> (Vec<String>, String) {
            let pane = c.pane(&f, 0).unwrap().into_iter().map(|v| v.label.split(' ').next().unwrap().to_string());
            let rows = c.tracks(&Filter::default(), SortBy::Composer, false).unwrap();
            (pane.collect(), rows.into_iter().map(|t| t.id).collect())
        };
        let want = (["Ancient", "The", "Johann", "Wolfgang"].map(String::from).to_vec(), "2431".to_string());
        let mut c = Cache::open(&file).unwrap();
        c.replace_all(&lib, 4).unwrap();
        assert_eq!(order(&c), want);
        // As version 3 left it.
        c.db.execute_batch("UPDATE track SET composer_sort = 'x'; UPDATE value SET sort = 'x'; PRAGMA user_version = 3").unwrap();
        drop(c);
        let c = Cache::open(&file).unwrap();
        assert_eq!(order(&c), want);
        drop(c);
        ["", "-wal", "-shm"].iter().for_each(|e| drop(std::fs::remove_file(format!("{}{e}", file.display()))));
    }

    #[test]
    fn searches_without_accents_and_sorts() {
        let mut c = Cache::in_memory().unwrap();
        c.replace_all(&library(), 4).unwrap();
        let ids = |search: &str, sort, desc| {
            let f = Filter { search: search.into(), ..Default::default() };
            c.tracks(&f, sort, desc).unwrap().into_iter().map(|t| t.id).collect::<String>()
        };
        assert_eq!(ids("etudes BEETHOVEN", SortBy::Name, false), "3");
        assert_eq!(ids("", SortBy::Album, false), "4123");
        assert_eq!(ids("", SortBy::Album, true), "3124", "tracks stay in album order");
        assert_eq!(ids("", SortBy::Year, false).len(), 4);
    }

    #[test]
    fn sync_applies_changes_and_refuses_partial_fetches() {
        let mut c = Cache::in_memory().unwrap();
        let mut lib = library();
        assert_eq!(c.replace_all(&lib, 4).unwrap(), SyncStats { added: 4, ..Default::default() });
        let f = Filter { panes: vec![(Field::Genre, vec![])], ..Default::default() };
        let before = c.pane(&f, 0).unwrap();

        assert!(c.replace_all(&lib[..2], 4).is_err());
        assert!(c.replace_all(&[], 0).is_err());
        assert_eq!(c.track_count().unwrap(), 4);

        assert_eq!(c.replace_all(&lib, 4).unwrap(), SyncStats { unchanged: 4, ..Default::default() });
        lib[0].name = Some("New".into());
        lib.pop();
        assert_eq!(
            c.replace_all(&lib, 3).unwrap(),
            SyncStats { updated: 1, removed: 1, unchanged: 2, ..Default::default() }
        );
        assert_eq!(c.pane(&f, 0).unwrap()[0].id, before[0].id, "selections survive a sync");
    }

    #[test]
    fn estimates_missing_album_gain() {
        let mut lib = library();
        lib[2].album_normalization_gain = Some(1.5);
        lib[1].normalization_gain = None;
        let mut c = Cache::in_memory().unwrap();
        c.replace_all(&lib, 4).unwrap();
        assert_eq!(c.gains("3").unwrap(), (Some(-3.0), Some(1.5)));
        assert!((c.gains("4").unwrap().1.unwrap() + 3.0).abs() < 0.01);
        assert_eq!(c.gains("1").unwrap(), (Some(-3.0), None), "no guess if a track has no gain");
    }
}
