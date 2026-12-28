//! Gives the window covers through addresses such as `art://localhost/ID/160`:
//! the cover of a track, no larger than 160 pixels. The window can't ask
//! Jellyfin itself, because it doesn't have the access token.

use anyhow::{Context, Result};
use mytunes_jellyfin::Image;
use tauri::http::{Response, StatusCode, header};
use tauri::{AppHandle, Manager, UriSchemeResponder};

use crate::App;

pub fn answer(app: AppHandle, path: String, responder: UriSchemeResponder) {
    // Waiting for the server must not hold up the window.
    std::thread::spawn(move || {
        let (status, image) = match find(&app, &path) {
            Ok(Some(image)) => (StatusCode::OK, image),
            Ok(None) => (StatusCode::NOT_FOUND, Image { mime: "text/plain".into(), bytes: Vec::new() }),
            Err(e) => (StatusCode::BAD_GATEWAY, Image { mime: "text/plain".into(), bytes: format!("{e:#}").into_bytes() }),
        };
        let response = Response::builder().status(status).header(header::CONTENT_TYPE, image.mime).body(image.bytes);
        responder.respond(response.expect("valid response"));
    });
}

/// The track's own cover, or else the album's.
fn find(app: &AppHandle, path: &str) -> Result<Option<Image>> {
    let (id, size) = parse(path).context("not the address of a cover")?;
    let app = app.try_state::<App>().context("still starting")?;
    let live = app.connection.lock().unwrap().clone().context("not connected to Jellyfin")?;
    if let Some(image) = live.cover(id, size)? {
        return Ok(Some(image));
    }
    let album = app.cache.lock().unwrap().album_id(id)?;
    album.map_or(Ok(None), |a| live.cover(&a, size))
}

fn parse(path: &str) -> Option<(&str, u32)> {
    let (id, size) = path.trim_start_matches('/').split_once('/')?;
    let valid = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    valid.then_some((id, size.parse().ok().filter(|s| (16..=4000).contains(s))?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_ids_and_sizes() {
        assert_eq!(parse("/3f2c65a2/160"), Some(("3f2c65a2", 160)));
        for bad in ["/", "/abc", "/abc/", "/abc/0", "/abc/99999", "/../160", "/a?b/160", "/a/b/160"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
