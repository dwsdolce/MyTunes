use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8(out.stdout).ok()?.trim().to_string())
}

fn main() {
    // The build number, as in packaging/version. Empty without git.
    println!("cargo:rustc-env=MYTUNES_BUILD={}", git(&["rev-list", "--count", "HEAD"]).unwrap_or_default());
    // This file changes with every commit; .git/HEAD only names the branch.
    if let Some(log) = git(&["rev-parse", "--git-path", "logs/HEAD"]) {
        println!("cargo:rerun-if-changed={log}");
    }
    tauri_build::build()
}
