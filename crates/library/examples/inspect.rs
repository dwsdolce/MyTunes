//! Builds a cache from the probe's tracks.json and times the browser queries.
//! Usage: inspect TRACKS_JSON DATABASE

use std::path::Path;
use std::time::Instant;

use mytunes_library::{Cache, Field, Filter, SortBy};

fn timed<T>(what: &str, f: impl Fn() -> T) -> T {
    let mut best = f64::MAX;
    let mut first = 0.0;
    let mut out = None;
    for i in 0..10 {
        let s = Instant::now();
        out = Some(f());
        let ms = s.elapsed().as_secs_f64() * 1000.0;
        if i == 0 {
            first = ms;
        }
        best = best.min(ms);
    }
    println!("{what}: first {first:.1} ms, best {best:.1} ms");
    out.unwrap()
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let tracks: Vec<mytunes_jellyfin::Track> = serde_json::from_slice(&std::fs::read(&args[1])?)?;
    let mut cache = Cache::open(Path::new(&args[2]))?;
    for run in ["build", "refresh"] {
        let s = Instant::now();
        let stats = cache.replace_all(&tracks, tracks.len())?;
        println!("{run}: {stats:?} in {:.2} s", s.elapsed().as_secs_f32());
    }
    let mut f = Filter {
        panes: vec![(Field::Genre, vec![]), (Field::Composer, vec![]), (Field::Album, vec![])],
        ..Default::default()
    };
    let genres = timed("genre pane", || cache.pane(&f, 0).unwrap());
    let composers = timed("composer pane", || cache.pane(&f, 1).unwrap());
    let albums = timed("album pane", || cache.pane(&f, 2).unwrap());
    println!("{} genres, {} composers, {} albums", genres.len(), composers.len(), albums.len());
    let all = timed("all tracks by artist", || cache.tracks(&f, SortBy::Artist, false).unwrap());
    println!("{} tracks", all.len());
    timed("whole window, nothing selected", || cache.view(f.clone(), SortBy::Artist, false).unwrap());
    let v = cache.view(f.clone(), SortBy::Artist, false)?;
    timed("100 visible rows", || cache.rows(&v.rows[15000..15100]).unwrap());
    f.panes[0].1 = genres.iter().filter(|g| g.label.contains("Guitar") || g.label == "Classical").map(|g| g.id).collect();
    let c = timed("composer pane, several genres", || cache.pane(&f, 1).unwrap());
    f.panes[1].1 = c.iter().filter(|c| c.label.contains(" Bach ")).map(|c| c.id).collect();
    timed("album pane, genres + composers", || cache.pane(&f, 2).unwrap());
    let t = timed("tracks, genres + composers", || cache.tracks(&f, SortBy::Album, false).unwrap());
    println!("{} tracks", t.len());
    let s = Filter { search: "bream dowland".into(), panes: f.panes.iter().map(|(p, _)| (*p, vec![])).collect(), ..Default::default() };
    timed("search: composer pane", || cache.pane(&s, 1).unwrap());
    println!("{} tracks", timed("search: tracks", || cache.tracks(&s, SortBy::Name, false).unwrap()).len());

    println!("\ncomposers, every 60th:");
    for c in composers.iter().step_by(60) {
        println!("  {} ({})", c.label, c.tracks);
    }
    let mut top = composers.clone();
    top.sort_by_key(|c| -c.tracks);
    println!("top: {:?}", top.iter().take(12).map(|c| (&c.label, c.tracks)).collect::<Vec<_>>());
    let odd: Vec<_> = composers.iter().filter(|c| c.label.chars().count() < 4 || c.label.matches('(').count() != c.label.matches(')').count()).map(|c| &c.label).collect();
    println!("odd: {odd:?}");
    Ok(())
}
