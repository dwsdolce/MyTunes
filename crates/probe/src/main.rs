//! Read-only probe: fetches all tracks from Jellyfin and compares their tags
//! with an iTunes library XML export.

mod itunes;
mod report;

use std::fmt::Write as _;
use std::io::{Write, stdin, stdout};
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Parser;
use mytunes_jellyfin::{ClientInfo, Session, TRACK_FIELDS, Track};

#[derive(Parser)]
#[command(about = "Compare a Jellyfin music library with an iTunes XML export (read-only)")]
struct Args {
    /// iTunes library XML export
    #[arg(long)]
    xml: PathBuf,
    /// Jellyfin address, e.g. http://server:8096
    #[arg(long, required_unless_present = "xml_only")]
    server: Option<String>,
    /// Jellyfin user name (asked for if left out)
    #[arg(long)]
    user: Option<String>,
    /// Only check that the XML can be read; don't contact Jellyfin
    #[arg(long)]
    xml_only: bool,
    /// Folder for report.txt and tracks.json
    #[arg(long, default_value = "probe-output")]
    out: PathBuf,
    #[arg(long, default_value_t = 1000)]
    page_size: usize,
    /// Parallel requests
    #[arg(long, default_value_t = 4)]
    workers: usize,
}

fn fetch(s: &Session, args: &Args, notes: &mut String) -> Result<Vec<Track>> {
    let views = s.music_views()?;
    if views.is_empty() {
        bail!("this user can see no music library");
    }
    let mut all = Vec::new();
    for v in &views {
        let start = Instant::now();
        let (tracks, total) = s.all_tracks(&v.id, args.page_size, args.workers, |n, total| {
            eprint!("\r{n} of {total} tracks");
        })?;
        eprintln!();
        writeln!(notes, "library {:?}: server reports {total}, fetched {} in {:.1} s",
            v.name.as_deref().unwrap_or("?"), tracks.len(), start.elapsed().as_secs_f32())?;
        // Does the server honour a "changed since" date? The middle of the
        // creation dates should give a count between none and all.
        let mut dates: Vec<&str> = tracks.iter().filter_map(|t| t.date_created.as_deref()).collect();
        dates.sort_unstable();
        let middle = dates.get(dates.len() / 2).copied().unwrap_or("2020-01-01T00:00:00Z");
        for since in ["2000-01-01T00:00:00Z", middle, "2100-01-01T00:00:00Z"] {
            let p = s.tracks_page(&v.id, 0, 1, "", Some(since))?;
            writeln!(notes, "changed since {since}: {} tracks", p.total_record_count)?;
        }
        for (label, fields) in [("no extra fields", ""), ("Etag only", "Etag"), ("all but People", "Genres,DateCreated,Path,Etag"), ("all fields", TRACK_FIELDS)] {
            let start = Instant::now();
            let n = s.tracks_page(&v.id, 0, 1000, fields, None)?.items.len();
            writeln!(notes, "one page of {n} with {label}: {:.2} s", start.elapsed().as_secs_f32())?;
        }
        all.extend(tracks);
    }
    Ok(all)
}

fn main() -> Result<()> {
    let args = Args::parse();
    let start = Instant::now();
    let itunes = itunes::read(&args.xml)?;
    eprintln!("iTunes export: {} audio tracks, read in {:.1} s", itunes.len(), start.elapsed().as_secs_f32());
    if args.xml_only {
        return Ok(());
    }
    let server = args.server.as_deref().context("--server is required")?;
    let user = match &args.user {
        Some(u) => u.clone(),
        None => {
            print!("Jellyfin user: ");
            stdout().flush()?;
            let mut s = String::new();
            stdin().read_line(&mut s)?;
            s.trim().to_string()
        }
    };
    let password = rpassword::prompt_password("Jellyfin password (not shown or saved): ")?;
    let info = ClientInfo {
        client: "MyTunes Probe",
        device: "MyTunes Probe",
        device_id: "mytunes-probe",
        version: env!("CARGO_PKG_VERSION"),
    };
    let session = Session::login(server, info, &user, &password)?;
    drop(password);
    let mut text = String::from("# MyTunes probe\n");
    let fetched = fetch(&session, &args, &mut text);
    if let Err(e) = session.logout() {
        eprintln!("warning: {e:#}");
    }
    let tracks = fetched?;
    text.push('\n');
    text.push_str(&report::build(&tracks, &itunes));

    std::fs::create_dir_all(&args.out)?;
    std::fs::write(args.out.join("report.txt"), &text)?;
    std::fs::write(args.out.join("tracks.json"), serde_json::to_vec(&tracks)?)?;
    println!("{text}\nSaved to {}", args.out.display());
    Ok(())
}
