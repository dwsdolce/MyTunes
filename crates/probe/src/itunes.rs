//! Reads the audio tracks from an iTunes library XML export.

use std::path::Path;

use anyhow::{Context, Result};
use percent_encoding::percent_decode_str;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Default)]
pub struct ItunesTrack {
    pub name: String,
    pub artist: String,
    pub album_artist: String,
    pub composer: String,
    pub genre: String,
    pub sort_name: String,
    pub location: String,
    pub protected: bool,
}

/// A key that is equal for the same file however its path is written.
pub fn path_key(path: &str) -> String {
    path.replace('\\', "/").nfc().collect::<String>().to_lowercase()
}

fn location_path(url: &str) -> String {
    let raw = url.strip_prefix("file://localhost/").or_else(|| url.strip_prefix("file:///"));
    percent_decode_str(raw.unwrap_or(url)).decode_utf8_lossy().into_owned()
}

pub fn read(path: &Path) -> Result<Vec<ItunesTrack>> {
    let v = plist::Value::from_file(path).with_context(|| format!("cannot read {}", path.display()))?;
    from_plist(&v)
}

fn from_plist(v: &plist::Value) -> Result<Vec<ItunesTrack>> {
    let tracks = v
        .as_dictionary()
        .and_then(|d| d.get("Tracks"))
        .and_then(|t| t.as_dictionary())
        .context("no Tracks in the XML; is this an iTunes library export?")?;
    let mut out = Vec::new();
    for t in tracks.values().filter_map(|t| t.as_dictionary()) {
        let s = |k: &str| t.get(k).and_then(|v| v.as_string()).unwrap_or_default().to_string();
        if !s("Kind").contains("audio file") {
            continue;
        }
        out.push(ItunesTrack {
            name: s("Name"),
            artist: s("Artist"),
            album_artist: s("Album Artist"),
            composer: s("Composer"),
            genre: s("Genre"),
            sort_name: s("Sort Name"),
            location: location_path(&s("Location")),
            protected: t.get("Protected").and_then(|v| v.as_boolean()).unwrap_or(false),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_audio_tracks_and_matches_windows_paths() {
        let xml = br#"<?xml version="1.0"?><plist version="1.0"><dict><key>Tracks</key><dict>
<key>1</key><dict><key>Name</key><string>A &#38; B</string><key>Kind</key><string>Apple Lossless audio file</string>
<key>Location</key><string>file://localhost/D:/My%20Music/Dvor%CC%8Ca%CC%81k/01%20A+B.m4a</string></dict>
<key>2</key><dict><key>Name</key><string>V</string><key>Kind</key><string>MPEG-4 video file</string></dict>
</dict></dict></plist>"#;
        let t = from_plist(&plist::Value::from_reader_xml(&xml[..]).unwrap()).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "A & B");
        assert_eq!(path_key(&t[0].location), path_key("d:\\My Music\\Dvořák\\01 A+B.m4a"));
    }
}
