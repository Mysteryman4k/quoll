//! Asks GitHub once a day whether there is a newer Quoll.
//!
//! It only tells the user. Nothing is downloaded or installed by itself.

use std::{
    error::Error,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime},
};

use crate::lists;

/// Where people get a new version. GitHub always shows the newest one here.
pub const DOWNLOAD_PAGE: &str = "https://github.com/Mysteryman4k/quoll/releases/latest";
const ASK: &str = "https://api.github.com/repos/Mysteryman4k/quoll/releases/latest";
const MAX_ANSWER_BYTES: u64 = 1024 * 1024;
/// Holds the newest version found. Its date says when we last asked.
const FILE: &str = "newest-version.txt";
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
/// The first pages matter more than this.
const WAIT_AT_START: Duration = Duration::from_secs(60);

type Version = [u32; 3];

/// Calls `found` with the number of a newer version. Does nothing while `wanted`
/// is off.
pub fn start(
    dir: impl AsRef<Path> + Send + 'static,
    wanted: Arc<AtomicBool>,
    found: impl Fn(String) + Send + 'static,
) {
    thread::spawn(move || {
        let file = dir.as_ref().join(FILE);
        let tell = || {
            let saved = fs::read_to_string(&file).unwrap_or_default();
            if let Some(version) = newer(&saved, env!("CARGO_PKG_VERSION"))
                && wanted.load(Ordering::Relaxed)
            {
                found(version);
            }
        };
        tell();
        thread::sleep(WAIT_AT_START);
        loop {
            let asked = fs::metadata(&file).and_then(|m| m.modified());
            let is_due =
                !asked.is_ok_and(|time| lists::is_within(time, SystemTime::now(), MAX_AGE));
            if is_due && wanted.load(Ordering::Relaxed) {
                match ask() {
                    Ok(newest) => {
                        let _ = fs::write(&file, newest);
                        tell();
                    }
                    // Offline, for example. Try again later.
                    Err(error) => eprintln!("could not look for a new version: {error}"),
                }
            }
            thread::sleep(CHECK_EVERY);
        }
    });
}

/// The name of the newest release, such as `v1.0.0`. Empty if there is none yet.
fn ask() -> Result<String, Box<dyn Error>> {
    let answer = lists::agent()
        .get(ASK)
        .header("User-Agent", "Quoll")
        .header("Accept", "application/vnd.github+json")
        .call();
    let mut answer = match answer {
        Err(ureq::Error::StatusCode(404)) => return Ok(String::new()),
        answer => answer?,
    };
    let body = answer.body_mut().with_config().limit(MAX_ANSWER_BYTES);
    let release: serde_json::Value = serde_json::from_str(&body.read_to_string()?)?;
    let name = release["tag_name"].as_str().unwrap_or_default();
    Ok(parse(name).map_or(String::new(), |_| name.to_string()))
}

/// The version to tell the user about, if `newest` is newer than `ours`.
fn newer(newest: &str, ours: &str) -> Option<String> {
    let newest = parse(newest)?;
    // Built from the numbers, so nothing else from the internet is ever shown.
    (newest > parse(ours)?).then(|| newest.map(|n| n.to_string()).join("."))
}

fn parse(text: &str) -> Option<Version> {
    let text = text.trim();
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    let mut next = || parts.next()?.parse().ok();
    let version = [next()?, next()?, next()?];
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_count() {
        assert_eq!(newer("v1.0.0", "0.17.0").as_deref(), Some("1.0.0"));
        assert_eq!(newer("0.17.10\n", "0.17.9").as_deref(), Some("0.17.10"));
        assert_eq!(newer("v0.17.0", "0.17.0"), None);
        assert_eq!(newer("v0.9.9", "0.17.0"), None);
    }

    #[test]
    fn anything_else_is_ignored() {
        for text in [
            "",
            "v1",
            "1.0",
            "1.0.0.0",
            "1.0.0-beta",
            "v1.0.x",
            "<b>9.9.9",
        ] {
            assert_eq!(newer(text, "0.17.0"), None, "{text}");
        }
    }

    /// Needs the internet: cargo test real_updates -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_updates() {
        println!("newest release: {:?}", ask().unwrap());
    }
}
