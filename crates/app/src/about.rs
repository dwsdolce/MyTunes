//! The version, for the title bar and the About box.

use serde::Serialize;
use tauri::menu::{AboutMetadata, PredefinedMenuItem};
use tauri::{AppHandle, State};

use crate::{App, Reply, text};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The number of commits, or empty if it was built without git.
const BUILD: &str = env!("MYTUNES_BUILD");
const PROJECT: &str = "https://github.com/dwsdolce/MyTunes";

#[derive(Serialize)]
pub struct About {
    /// Such as "0.1.0 (37)".
    version: String,
    /// The version of mpv, if there is playback.
    mpv: Option<String>,
    project: &'static str,
}

fn version(base: &str, build: &str) -> String {
    if build.is_empty() { base.into() } else { format!("{base} ({build})") }
}

/// The title of the window, such as "MyTunes 0.1.0 (37)".
pub fn title() -> String {
    format!("MyTunes {}", version(VERSION, BUILD))
}

#[tauri::command(async)]
pub fn about(app: State<App>) -> About {
    let mpv = app.playback.lock().unwrap().as_ref().ok().and_then(|p| p.player().mpv_version());
    About { version: version(VERSION, BUILD), mpv, project: PROJECT }
}

/// Opens the project's page in the browser.
#[tauri::command(async)]
pub fn open_project() -> Reply<()> {
    open::that_detached(PROJECT).map_err(text)
}

/// Gives the About item in a Mac's application menu the build number too.
pub fn update_mac_menu(app: &AppHandle) -> tauri::Result<()> {
    let first = app.menu().map(|m| m.items()).transpose()?.and_then(|i| i.into_iter().next());
    if let Some(menu) = first.as_ref().and_then(|i| i.as_submenu()) {
        let about = AboutMetadata {
            name: Some("MyTunes".into()),
            version: Some(VERSION.into()),
            // The Mac puts this one in parentheses.
            short_version: Some(BUILD.to_string()).filter(|b| !b.is_empty()),
            copyright: app.config().bundle.copyright.clone(),
            ..Default::default()
        };
        menu.remove_at(0)?;
        menu.insert(&PredefinedMenuItem::about(app, None, Some(about))?, 0)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_build_number_if_there_is_one() {
        assert_eq!(version("0.1.0", "37"), "0.1.0 (37)");
        assert_eq!(version("0.1.0", ""), "0.1.0");
    }
}
