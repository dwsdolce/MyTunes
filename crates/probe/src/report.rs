//! Compares what Jellyfin exposes with the tags in the iTunes export.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use mytunes_jellyfin::Track;

use crate::itunes::{ItunesTrack, path_key};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    BothEmpty,
    Same,
    /// Several values that together hold all the original text.
    SplitCleanly,
    /// A value with an unmatched bracket, e.g. split inside "(1557/8-1602)".
    SplitInsideBrackets,
    MissingInJellyfin,
    OnlyInJellyfin,
    Different,
}

fn letters(s: &str) -> Vec<char> {
    let mut v: Vec<char> = s.chars().filter(|c| c.is_alphanumeric()).collect();
    v.sort_unstable();
    v
}

pub fn compare(itunes: &str, jellyfin: &[&str]) -> Match {
    let itunes = itunes.trim();
    let broken = |s: &str| s.matches('(').count() != s.matches(')').count();
    match (itunes.is_empty(), jellyfin.is_empty()) {
        (true, true) => Match::BothEmpty,
        (true, false) => Match::OnlyInJellyfin,
        (false, true) => Match::MissingInJellyfin,
        _ if jellyfin == [itunes] => Match::Same,
        _ if !broken(itunes) && jellyfin.iter().any(|j| broken(j)) => Match::SplitInsideBrackets,
        _ if jellyfin.len() > 1 && letters(itunes) == letters(&jellyfin.concat()) => Match::SplitCleanly,
        _ => Match::Different,
    }
}

fn field(out: &mut String, title: &str, rows: impl Iterator<Item = (String, Vec<String>)>) {
    let mut groups: BTreeMap<Match, (usize, HashMap<String, usize>)> = BTreeMap::new();
    for (it, jf) in rows {
        let refs: Vec<&str> = jf.iter().map(String::as_str).collect();
        let m = compare(&it, &refs);
        let g = groups.entry(m).or_default();
        g.0 += 1;
        if !matches!(m, Match::Same | Match::BothEmpty) {
            *g.1.entry(format!("{it:?} -> {jf:?}")).or_default() += 1;
        }
    }
    let _ = writeln!(out, "\n## {title}");
    for (m, (n, examples)) in groups {
        let _ = writeln!(out, "{n:>7}  {m:?}");
        let mut ex: Vec<_> = examples.into_iter().collect();
        ex.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (e, c) in ex.into_iter().take(8) {
            let _ = writeln!(out, "           {c:>5} x {e}");
        }
    }
}

fn list(v: &Option<Vec<String>>) -> Vec<String> {
    v.clone().unwrap_or_default()
}

pub fn build(jf: &[Track], it: &[ItunesTrack]) -> String {
    let mut out = String::new();
    let o = &mut out;
    let ids: HashSet<&str> = jf.iter().map(|t| t.id.as_str()).collect();
    let count = |f: &dyn Fn(&Track) -> bool| jf.iter().filter(|t| f(t)).count();
    let _ = writeln!(o, "## Jellyfin tracks");
    for (label, n) in [
        ("tracks fetched", jf.len()),
        ("unique ids (fewer means paging was unstable)", ids.len()),
        ("with Path", count(&|t| t.path.is_some())),
        ("with composer", count(&|t| !t.composers().is_empty())),
        ("with SortName", count(&|t| t.sort_name.is_some())),
        ("with DateLastSaved", count(&|t| t.date_last_saved.is_some())),
        ("with Etag", count(&|t| t.etag.is_some())),
        ("with UserData", count(&|t| t.user_data.is_some())),
        ("with NormalizationGain", count(&|t| t.normalization_gain.is_some())),
        ("with AlbumNormalizationGain", count(&|t| t.album_normalization_gain.is_some())),
    ] {
        let _ = writeln!(o, "{n:>7}  {label}");
    }
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for p in jf.iter().flat_map(|t| t.people.iter().flatten()) {
        *kinds.entry(p.kind.as_deref().unwrap_or("(none)")).or_default() += 1;
    }
    let _ = writeln!(o, "people by type: {kinds:?}");

    let by_path: HashMap<String, &ItunesTrack> =
        it.iter().filter(|t| !t.location.is_empty()).map(|t| (path_key(&t.location), t)).collect();
    let mut seen = HashSet::new();
    let mut pairs = Vec::new();
    let mut only_jf = Vec::new();
    for t in jf {
        let Some(p) = &t.path else { continue };
        let key = path_key(p);
        match by_path.get(&key) {
            Some(i) => {
                pairs.push((t, *i));
                seen.insert(key);
            }
            None => only_jf.push(p.as_str()),
        }
    }
    let mut only_it: Vec<_> =
        by_path.iter().filter(|(k, _)| !seen.contains(*k)).map(|(_, t)| *t).collect();
    only_it.sort_by(|a, b| a.location.cmp(&b.location));
    let _ = writeln!(o, "\n## Matching by file path");
    let _ = writeln!(o, "{:>7}  matched", pairs.len());
    let _ = writeln!(o, "{:>7}  only in Jellyfin", only_jf.len());
    for p in only_jf.iter().take(8) {
        let _ = writeln!(o, "           {p}");
    }
    let drm = only_it.iter().filter(|t| t.protected).count();
    let _ = writeln!(o, "{:>7}  only in iTunes ({drm} DRM-protected)", only_it.len());
    for t in only_it.iter().take(8) {
        let _ = writeln!(o, "           {}", t.location);
    }
    if pairs.is_empty() {
        let _ = writeln!(o, "\nNothing matched, so tags could not be compared.");
        return out;
    }

    let own = |v: Vec<&str>| v.into_iter().map(String::from).collect::<Vec<_>>();
    field(o, "Composer", pairs.iter().map(|(j, i)| (i.composer.clone(), own(j.composers()))));
    field(o, "Genre", pairs.iter().map(|(j, i)| (i.genre.clone(), list(&j.genres))));
    field(o, "Artist", pairs.iter().map(|(j, i)| (i.artist.clone(), list(&j.artists))));
    field(
        o,
        "Album artist",
        pairs.iter().map(|(j, i)| (i.album_artist.clone(), j.album_artist.iter().cloned().collect())),
    );
    field(o, "Title", pairs.iter().map(|(j, i)| (i.name.clone(), j.name.iter().cloned().collect())));

    let _ = writeln!(o, "\n## Sort name samples (title | iTunes Sort Name | Jellyfin SortName)");
    let with_sort: Vec<_> = pairs.iter().filter(|(_, i)| !i.sort_name.is_empty()).collect();
    for (j, i) in with_sort.iter().step_by((with_sort.len() / 10).max(1)).take(10) {
        let _ = writeln!(o, "  {:?} | {:?} | {:?}", i.name, i.sort_name, j.sort_name.as_deref().unwrap_or(""));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_composer_splits() {
        assert_eq!(compare("", &[]), Match::BothEmpty);
        assert_eq!(compare("Erik Satie (1866-1925)", &["Erik Satie (1866-1925)"]), Match::Same);
        assert_eq!(
            compare("Arthur Sullivan (1842-1900)/W. S. Gilbert (1836-1911)",
                &["W. S. Gilbert (1836-1911)", "Arthur Sullivan (1842-1900)"]),
            Match::SplitCleanly
        );
        assert_eq!(
            compare("Thomas Morley (1557/8-1602)", &["Thomas Morley (1557", "8-1602)"]),
            Match::SplitInsideBrackets
        );
        assert_eq!(compare("Anonymous", &[]), Match::MissingInJellyfin);
        assert_eq!(compare("Bach", &["Handel"]), Match::Different);
    }

    #[test]
    fn report_pairs_tracks_by_path() {
        let jf = Track { id: "1".into(), path: Some("D:\\M\\a.m4a".into()), ..Default::default() };
        let it = ItunesTrack { location: "D:/M/A.m4a".into(), composer: "X".into(), ..Default::default() };
        let r = build(&[jf], &[it]);
        assert!(r.contains("1  matched"), "{r}");
        assert!(r.contains("1  MissingInJellyfin"), "{r}");
    }
}
