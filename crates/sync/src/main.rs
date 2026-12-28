//! Syncs the local cache with Jellyfin and shows what changed. Apart from
//! logging in and out it only reads from the server.

use std::io::{Write, stdin, stdout};
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Parser;
use mytunes_jellyfin::{ClientInfo, Login, Session, is_unauthorized};
use mytunes_library::{Cache, LiveServer, SyncStats, check, full, sync};

const INFO: ClientInfo = ClientInfo {
    client: "MyTunes Sync",
    device: "MyTunes Sync",
    device_id: "mytunes-sync",
    version: env!("CARGO_PKG_VERSION"),
};

#[derive(Parser)]
#[command(about = "Sync the local MyTunes library cache with Jellyfin (read-only for the server)")]
struct Args {
    /// Jellyfin address, e.g. http://server:8096
    #[arg(long)]
    server: String,
    /// Cache file
    #[arg(long, default_value = "library-cache/library.db")]
    db: PathBuf,
    /// Skip the check of all tracks after the quick sync
    #[arg(long, conflicts_with = "full")]
    quick: bool,
    /// Also download everything at the end, to prove that nothing was missed
    #[arg(long)]
    full: bool,
    /// Log out and remove the saved login
    #[arg(long)]
    forget: bool,
}

fn log_in(server: &str) -> Result<Session> {
    print!("Jellyfin user: ");
    stdout().flush()?;
    let mut user = String::new();
    stdin().read_line(&mut user)?;
    let password = rpassword::prompt_password("Jellyfin password (not shown or saved): ")?;
    Session::login(server, INFO, user.trim(), &password)
}

fn progress(n: usize, total: usize) {
    eprint!("\r  {n} of {total} ");
}

fn show(what: &str, start: Instant, s: &SyncStats) {
    eprint!("\r                              \r");
    println!(
        "{what}: {:.1} s; {} added, {} updated, {} removed, {} play data only, {} unchanged",
        start.elapsed().as_secs_f32(), s.added, s.updated, s.removed, s.play_data, s.unchanged
    );
}

fn main() -> Result<()> {
    let args = Args::parse();
    let server = args.server.trim_end_matches('/');
    let entry = keyring::Entry::new("MyTunes Sync", server).context("cannot use the system keychain")?;
    let saved: Option<Login> = match entry.get_password() {
        Ok(s) => serde_json::from_str(&s).ok(),
        Err(keyring::Error::NoEntry) => None,
        Err(e) => return Err(e).context("cannot read the system keychain"),
    };
    if args.forget {
        if let Some(login) = saved {
            if let Err(e) = Session::resume(server, INFO, login).logout() {
                eprintln!("warning: {e:#}");
            }
            entry.delete_credential()?;
            println!("Logged out.");
        } else {
            println!("No saved login.");
        }
        return Ok(());
    }

    let resumed = saved.map(|l| Session::resume(server, INFO, l));
    let (session, views) = match resumed.map(|s| s.music_views().map(|v| (s, v))) {
        Some(Ok(ok)) => ok,
        Some(Err(e)) if !is_unauthorized(&e) => return Err(e),
        _ => {
            let s = log_in(server)?;
            entry.set_password(&serde_json::to_string(s.saved_login())?).context("cannot save the login")?;
            let v = s.music_views()?;
            (s, v)
        }
    };
    if views.is_empty() {
        bail!("this user can see no music library");
    }
    let live = LiveServer { session: session.into(), views: views.into_iter().map(|v| v.id).collect() };

    if let Some(dir) = args.db.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut cache = Cache::open(&args.db)?;
    let start = Instant::now();
    let (kind, stats) = sync(&live, &mut cache, &progress)?;
    show(&format!("sync ({kind:?})"), start, &stats);
    if !args.quick {
        let start = Instant::now();
        let stats = check(&live, &mut cache, &progress)?;
        show("check of all tracks", start, &stats);
    }
    if args.full {
        let start = Instant::now();
        let stats = full(&live, &mut cache, &progress)?;
        show("full download", start, &stats);
        if stats.added + stats.updated + stats.removed > 0 {
            println!("The full download found changes that the sync had missed, or the library changed meanwhile.");
        }
    }
    println!("{} tracks in the cache", cache.track_count()?);
    Ok(())
}
