//! Jellyfin client. Apart from login, logout and play reports, it only sends
//! GET requests. Nothing it can do changes tags or files.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use time::format_description::well_known::{Rfc2822, Rfc3339};

const MAX_BODY: u64 = 256 * 1024 * 1024;
/// The extra fields that a full fetch asks for.
pub const TRACK_FIELDS: &str = "Genres,People,SortName,DateCreated,DateLastSaved,Path,Etag";

/// How this client introduces itself. `device_id` must stay stable between
/// runs, or Jellyfin lists a new device each time.
#[derive(Clone, Copy)]
pub struct ClientInfo<'a> {
    pub client: &'a str,
    pub device: &'a str,
    pub device_id: &'a str,
    pub version: &'a str,
}

impl ClientInfo<'_> {
    fn header(&self, token: Option<&str>) -> String {
        let mut h = format!(
            r#"MediaBrowser Client="{}", Device="{}", DeviceId="{}", Version="{}""#,
            self.client, self.device, self.device_id, self.version
        );
        if let Some(t) = token {
            h.push_str(&format!(r#", Token="{t}""#));
        }
        h
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AuthResponse {
    access_token: String,
    user: User,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct User {
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct View {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub collection_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(default)]
    pub total_record_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Person {
    pub name: Option<String>,
    #[serde(rename = "Type")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UserData {
    pub play_count: i64,
    pub is_favorite: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Track {
    pub id: String,
    pub name: Option<String>,
    pub sort_name: Option<String>,
    pub path: Option<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub album_artist: Option<String>,
    pub artists: Option<Vec<String>>,
    pub genres: Option<Vec<String>>,
    pub people: Option<Vec<Person>>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub production_year: Option<i32>,
    pub run_time_ticks: Option<i64>,
    pub normalization_gain: Option<f32>,
    pub album_normalization_gain: Option<f32>,
    pub date_created: Option<String>,
    pub date_last_saved: Option<String>,
    pub etag: Option<String>,
    pub user_data: Option<UserData>,
}

impl Track {
    pub fn composers(&self) -> Vec<&str> {
        self.people
            .iter()
            .flatten()
            .filter(|p| p.kind.as_deref() == Some("Composer"))
            .filter_map(|p| p.name.as_deref())
            .collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Playlist {
    pub id: String,
    pub name: Option<String>,
    pub etag: Option<String>,
    pub date_last_saved: Option<String>,
    pub child_count: Option<i64>,
}

/// An entry of a playlist. A track can be in a playlist more than once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PlaylistItem {
    pub id: String,
    /// Such as "Audio" or "MusicVideo".
    #[serde(rename = "Type")]
    pub kind: Option<String>,
}

pub struct Session {
    agent: ureq::Agent,
    base: String,
    auth: String,
    login: Login,
}

/// What is needed to continue a session later. Keep it in the OS keychain.
#[derive(Clone, Serialize, Deserialize)]
pub struct Login {
    pub token: String,
    pub user_id: String,
}

/// A line of play history. Positions are in seconds.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayReport {
    Started { id: String, seconds: f64 },
    Progress { id: String, seconds: f64, paused: bool },
    Stopped { id: String, seconds: f64 },
}

pub struct Image {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// True if the server refused the request because the login is no longer valid.
pub fn is_unauthorized(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<ureq::Error>(), Some(ureq::Error::StatusCode(401)))
}

/// True if the server didn't answer at all.
pub fn is_unreachable(e: &anyhow::Error) -> bool {
    use ureq::Error::{ConnectionFailed, HostNotFound, Io, Timeout};
    match e.downcast_ref::<ureq::Error>() {
        Some(Io(e)) => e.kind() != std::io::ErrorKind::InvalidData,
        Some(HostNotFound | ConnectionFailed | Timeout(_)) => true,
        _ => false,
    }
}

fn new_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .build()
        .into()
}

impl Session {
    pub fn login(base: &str, info: ClientInfo, user: &str, password: &str) -> Result<Self> {
        let agent = new_agent();
        let base = base.trim_end_matches('/').to_string();
        let resp: AuthResponse = agent
            .post(format!("{base}/Users/AuthenticateByName"))
            .header("Authorization", info.header(None))
            .send_json(serde_json::json!({ "Username": user, "Pw": password }))
            .context("login failed")?
            .body_mut()
            .read_json()
            .context("unexpected login response")?;
        Ok(Self {
            agent,
            base,
            auth: info.header(Some(&resp.access_token)),
            login: Login { token: resp.access_token, user_id: resp.user.id },
        })
    }

    /// Continues an earlier session. The login is only checked by the first request.
    pub fn resume(base: &str, info: ClientInfo, login: Login) -> Self {
        Self {
            agent: new_agent(),
            base: base.trim_end_matches('/').to_string(),
            auth: info.header(Some(&login.token)),
            login,
        }
    }

    pub fn saved_login(&self) -> &Login {
        &self.login
    }

    pub fn user_id(&self) -> &str {
        &self.login.user_id
    }

    /// The server's clock minus `minutes`, for use as a "changed since" date.
    pub fn server_time_minus(&self, minutes: i64) -> Result<String> {
        let resp = self
            .agent
            .get(format!("{}/System/Info/Public", self.base))
            .call()
            .context("GET /System/Info/Public failed")?;
        let date = resp.headers().get("date").context("the server sent no date")?.to_str()?;
        let t = time::OffsetDateTime::parse(date, &Rfc2822).context("unexpected server date")?;
        Ok((t - time::Duration::minutes(minutes)).format(&Rfc3339)?)
    }

    /// Revokes the access token.
    pub fn logout(&self) -> Result<()> {
        self.agent
            .post(format!("{}/Sessions/Logout", self.base))
            .header("Authorization", &self.auth)
            .send_empty()
            .context("logout failed")?;
        Ok(())
    }

    /// Where to stream the original file from, without conversion.
    pub fn stream_url(&self, track: &str) -> String {
        format!("{}/Audio/{track}/stream?static=true", self.base)
    }

    /// The header that a request for [`Self::stream_url`] needs. Keep it secret.
    pub fn authorization_header(&self) -> String {
        format!("Authorization: {}", self.auth)
    }

    /// The cover of a track or album, no larger than `size` pixels either way.
    pub fn cover(&self, item: &str, size: u32) -> Result<Option<Image>> {
        let size = size.to_string();
        let answer = self
            .agent
            .get(format!("{}/Items/{item}/Images/Primary", self.base))
            .header("Authorization", &self.auth)
            .query_pairs([("maxWidth", size.as_str()), ("maxHeight", &size), ("quality", "90")])
            .call();
        let mut answer = match answer {
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            r => r.context("cannot get the cover")?,
        };
        let mime = answer.body().mime_type().unwrap_or("image/jpeg").to_string();
        let bytes = answer.body_mut().with_config().limit(30 << 20).read_to_vec().context("cannot read the cover")?;
        Ok(Some(Image { mime, bytes }))
    }

    pub fn report(&self, report: &PlayReport) -> Result<()> {
        let (path, id, seconds, paused) = match report {
            PlayReport::Started { id, seconds } => ("/Sessions/Playing", id, seconds, false),
            PlayReport::Progress { id, seconds, paused } => ("/Sessions/Playing/Progress", id, seconds, *paused),
            PlayReport::Stopped { id, seconds } => ("/Sessions/Playing/Stopped", id, seconds, false),
        };
        let ticks = (seconds * 10_000_000.0) as i64;
        let mut body = serde_json::json!({ "ItemId": id, "PositionTicks": ticks });
        if !matches!(report, PlayReport::Stopped { .. }) {
            body["IsPaused"] = paused.into();
            body["CanSeek"] = true.into();
            body["PlayMethod"] = "DirectPlay".into();
        }
        self.agent
            .post(format!("{}{path}", self.base))
            .header("Authorization", &self.auth)
            .send_json(body)
            .with_context(|| format!("POST {path} failed"))?;
        Ok(())
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        self.agent
            .get(format!("{}{path}", self.base))
            .header("Authorization", &self.auth)
            .query_pairs(query.iter().copied())
            .call()
            .with_context(|| format!("GET {path} failed"))?
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_json()
            .with_context(|| format!("unexpected response from GET {path}"))
    }

    pub fn music_views(&self) -> Result<Vec<View>> {
        let page: Page<View> = self.get("/UserViews", &[("userId", self.user_id())])?;
        Ok(page
            .items
            .into_iter()
            .filter(|v| v.collection_type.as_deref() == Some("music"))
            .collect())
    }

    pub fn tracks_page(
        &self,
        view: &str,
        start: usize,
        limit: usize,
        fields: &str,
        saved_since: Option<&str>,
    ) -> Result<Page<Track>> {
        let (start, limit) = (start.to_string(), limit.to_string());
        let mut q = vec![
            ("userId", self.user_id()),
            ("parentId", view),
            ("includeItemTypes", "Audio"),
            ("recursive", "true"),
            ("sortBy", "DateCreated,SortName"),
            ("fields", fields),
            ("enableImages", "false"),
            ("startIndex", &start),
            ("limit", &limit),
        ];
        if let Some(d) = saved_since {
            q.push(("minDateLastSaved", d));
        }
        self.get("/Items", &q)
    }

    /// How many tracks there are, or how many were saved since a date.
    pub fn track_count(&self, view: &str, saved_since: Option<&str>) -> Result<usize> {
        Ok(self.tracks_page(view, 0, 1, "", saved_since)?.total_record_count)
    }

    /// The given tracks with all fields. Tracks that no longer exist are left out.
    pub fn tracks_by_id(&self, ids: &[String]) -> Result<Vec<Track>> {
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(100) {
            let page: Page<Track> = self.get(
                "/Items",
                &[
                    ("userId", self.user_id()),
                    ("ids", &chunk.join(",")),
                    ("fields", TRACK_FIELDS),
                    ("enableImages", "false"),
                ],
            )?;
            out.extend(page.items);
        }
        Ok(out)
    }

    /// The playlists that the user can see.
    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let page: Page<Playlist> = self.get(
            "/Items",
            &[
                ("userId", self.user_id()),
                ("includeItemTypes", "Playlist"),
                ("recursive", "true"),
                ("sortBy", "SortName"),
                ("fields", "Etag,DateLastSaved,ChildCount"),
                ("enableImages", "false"),
            ],
        )?;
        Ok(page.items)
    }

    /// What is in a playlist, in order. Nothing if it is gone or not for this user.
    pub fn playlist_items(&self, id: &str) -> Result<Option<Vec<PlaylistItem>>> {
        let page: Result<Page<PlaylistItem>> = self.get(
            &format!("/Playlists/{id}/Items"),
            &[("userId", self.user_id()), ("enableImages", "false"), ("enableUserData", "false")],
        );
        let page = match page {
            Err(e) if matches!(e.downcast_ref(), Some(ureq::Error::StatusCode(400 | 403 | 404))) => return Ok(None),
            p => p?,
        };
        Ok(Some(page.items))
    }

    /// Fetches every track with all fields; see [`Self::fetch`].
    pub fn all_tracks(
        &self,
        view: &str,
        page_size: usize,
        workers: usize,
        progress: impl Fn(usize, usize) + Sync,
    ) -> Result<(Vec<Track>, usize)> {
        self.fetch(view, TRACK_FIELDS, None, page_size, workers, progress)
    }

    /// Fetches tracks using a few parallel requests. Returns the tracks in
    /// server order and the total the server reported.
    pub fn fetch(
        &self,
        view: &str,
        fields: &str,
        saved_since: Option<&str>,
        page_size: usize,
        workers: usize,
        progress: impl Fn(usize, usize) + Sync,
    ) -> Result<(Vec<Track>, usize)> {
        if page_size == 0 || workers == 0 {
            bail!("page size and workers must be at least 1");
        }
        let first = self.tracks_page(view, 0, page_size, fields, saved_since)?;
        let total = first.total_record_count;
        let done = AtomicUsize::new(first.items.len());
        progress(first.items.len(), total);
        let next = AtomicUsize::new(1);
        let pages = Mutex::new(vec![(0, first.items)]);
        std::thread::scope(|s| -> Result<()> {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    s.spawn(|| -> Result<()> {
                        loop {
                            let n = next.fetch_add(1, Ordering::Relaxed);
                            if n * page_size >= total {
                                return Ok(());
                            }
                            let page = self.tracks_page(view, n * page_size, page_size, fields, saved_since)?;
                            let so_far = done.fetch_add(page.items.len(), Ordering::Relaxed);
                            progress(so_far + page.items.len(), total);
                            pages.lock().unwrap().push((n, page.items));
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().expect("worker panicked")?;
            }
            Ok(())
        })?;
        let mut pages = pages.into_inner().unwrap();
        pages.sort_by_key(|(n, _)| *n);
        Ok((pages.into_iter().flat_map(|(_, t)| t).collect(), total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    fn answer(stream: TcpStream, log: &Mutex<Vec<String>>) {
        let mut r = BufReader::new(stream);
        let (mut line, mut auth, mut len) = (String::new(), String::new(), 0);
        r.read_line(&mut line).unwrap();
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
                break;
            }
            let (k, v) = h.split_once(':').unwrap();
            match k.to_ascii_lowercase().as_str() {
                "authorization" => auth = v.trim().to_string(),
                "content-length" => len = v.trim().parse().unwrap(),
                _ => {}
            }
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        let target = line.split(' ').nth(1).unwrap().to_string();
        log.lock().unwrap().push(line.clone());
        let mut status = "200 OK";
        let authed = auth.contains(r#"Token="tok""#);
        let json = if target == "/System/Info/Public" {
            "{}".to_string()
        } else if target == "/Users/AuthenticateByName" {
            assert!(!authed);
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["Pw"], "secret");
            r#"{"AccessToken":"tok","User":{"Id":"u1"}}"#.to_string()
        } else {
            assert!(authed, "no token on {target}");
            if target.starts_with("/Items/t1/Images/Primary?maxWidth=160&maxHeight=160") {
                "picture".into()
            } else if target.contains("/Images/") {
                status = "404 Not Found";
                String::new()
            } else if target.starts_with("/UserViews") {
                r#"{"Items":[{"Id":"f","CollectionType":"movies"},{"Id":"m","CollectionType":"music"}]}"#.into()
            } else if target.starts_with("/Items") && target.contains("ids=") {
                assert!(target.contains("ids=t1%2Ct2") || target.contains("ids=t1,t2"), "{target}");
                r#"{"Items":[{"Id":"t2"}]}"#.into()
            } else if target.starts_with("/Items") {
                let arg = |k: &str| -> usize {
                    let q = target.split_once('?').unwrap().1;
                    let v = q.split('&').find_map(|p| p.strip_prefix(&format!("{k}=")));
                    v.unwrap().parse().unwrap()
                };
                let (s, l) = (arg("startIndex"), arg("limit"));
                let items: Vec<_> = (s..(s + l).min(7))
                    .map(|i| format!(r#"{{"Id":"t{i}","People":[{{"Name":"C","Type":"Composer"}},{{"Name":"A","Type":"Artist"}}]}}"#))
                    .collect();
                format!(r#"{{"Items":[{}],"TotalRecordCount":7}}"#, items.join(","))
            } else {
                String::new()
            }
        };
        let mut s = r.into_inner();
        write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nDate: Sun, 27 Dec 2026 04:05:00 GMT\r\nContent-Length: {}\r\n\r\n{json}", json.len()).unwrap();
    }

    #[test]
    fn logs_in_pages_through_everything_and_logs_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let server_log = log.clone();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let log = server_log.clone();
                std::thread::spawn(move || answer(s.unwrap(), &log));
            }
        });
        let info = ClientInfo { client: "t", device: "t", device_id: "t", version: "0" };
        let s = Session::login(&base, info, "me", "secret").unwrap();
        let views = s.music_views().unwrap();
        assert_eq!(views.len(), 1);
        let (tracks, total) = s.all_tracks(&views[0].id, 2, 3, |_, _| {}).unwrap();
        assert_eq!(total, 7);
        let ids: Vec<_> = tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["t0", "t1", "t2", "t3", "t4", "t5", "t6"]);
        assert_eq!(s.track_count(&views[0].id, None).unwrap(), 7);
        assert_eq!(tracks[0].composers(), ["C"]);
        assert_eq!(s.server_time_minus(10).unwrap(), "2026-12-27T03:55:00Z");
        let s = Session::resume(&base, info, s.saved_login().clone());
        assert_eq!(s.tracks_by_id(&["t1".into(), "t2".into()]).unwrap().len(), 1);
        assert_eq!(s.cover("t1", 160).unwrap().unwrap().bytes, b"picture");
        assert!(s.cover("t2", 160).unwrap().is_none());
        s.logout().unwrap();

        let log = log.lock().unwrap();
        let posts: Vec<_> = log.iter().filter(|l| !l.starts_with("GET ")).collect();
        assert_eq!(posts.len(), 2, "only login and logout may write: {posts:?}");
        assert!(posts[1].starts_with("POST /Sessions/Logout "));
    }
}
