//! Downloads the public filter lists and keeps them fresh.
//!
//! The lists are saved in Quoll's data folder, not in the repository. They
//! belong to the EasyList authors (GPL-3.0-or-later or CC BY-SA 3.0-or-later)
//! and the uBlock Origin authors (GPL-3.0).

use std::{
    error::Error,
    fs, io,
    path::Path,
    thread,
    time::{Duration, SystemTime},
};

use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

use crate::blocker::Blocker;

/// The uBlock lists matter for speed as well as looks. Some sites run scripts
/// that look for ad blockers and keep retrying, and these lists stop them.
const LISTS: [(&str, &str); 7] = [
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
    (
        "ublock-filters.txt",
        "https://ublockorigin.github.io/uAssets/filters/filters.min.txt",
    ),
    (
        "ublock-privacy.txt",
        "https://ublockorigin.github.io/uAssets/filters/privacy.min.txt",
    ),
    (
        "ublock-unbreak.txt",
        "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt",
    ),
    // Cookie notices. Some sites hold back their advert scripts until the notice
    // is answered, so without it the adverts never start loading.
    (
        "easylist-cookies.txt",
        "https://secure.fanboy.co.nz/fanboy-cookiemonster_ubo.txt",
    ),
    (
        "ublock-cookies.txt",
        "https://ublockorigin.github.io/uAssets/filters/annoyances-cookies.txt",
    ),
];
/// Our own rules. A copy is saved next to the compiled rules, so we can tell
/// when a new version of Quoll has changed them.
const EXTRA_RULES: &str = include_str!("extra_rules.txt");
const EXTRA_FILE: &str = "extra_rules.txt";
/// The rules in the engine's own format, which loads much faster than text.
const COMPILED: &str = "rules.dat";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const MAX_LIST_BYTES: u64 = 30 * 1024 * 1024;

/// Loads the rules on a background thread, so the window opens straight away.
/// `ready` is called with the saved rules, then again after each download.
pub fn start(dir: impl AsRef<Path> + Send + 'static, ready: impl Fn(Blocker) + Send + 'static) {
    thread::spawn(move || {
        let dir = dir.as_ref();
        if let Some(blocker) = load(dir) {
            ready(blocker);
        }
        loop {
            if is_due(dir) {
                match download(dir) {
                    Ok(blocker) => ready(blocker),
                    // Offline, for example. Keep the old rules and try again later.
                    Err(error) => eprintln!("could not update the filter lists: {error}"),
                }
            }
            thread::sleep(CHECK_EVERY);
        }
    });
}

fn load(dir: &Path) -> Option<Blocker> {
    if fs::read_to_string(dir.join(EXTRA_FILE)).is_ok_and(|saved| saved == EXTRA_RULES)
        && let Ok(bytes) = fs::read(dir.join(COMPILED))
        && let Some(blocker) = Blocker::from_bytes(&bytes)
    {
        return Some(blocker);
    }
    // Missing, damaged, or written by another version of Quoll.
    let mut texts = Vec::new();
    for (name, _) in LISTS {
        texts.push(fs::read_to_string(dir.join(name)).ok()?);
    }
    let blocker = build(&texts);
    let _ = save_compiled(dir, &blocker);
    Some(blocker)
}

fn build(texts: &[String]) -> Blocker {
    let mut rules = String::new();
    for text in texts {
        add_usable_rules(text, &mut rules);
    }
    Blocker::new(&(rules + EXTRA_RULES))
}

/// Copies the rules that make sense here. uBlock's lists have parts for other
/// browsers, marked with `!#if`, which our engine would not skip by itself.
fn add_usable_rules(text: &str, rules: &mut String) {
    let mut parts = Vec::new(); // whether each `!#if` we are inside applies
    for line in text.lines() {
        if let Some(condition) = line.strip_prefix("!#if ") {
            parts.push(applies(condition));
        } else if line.starts_with("!#else") {
            if let Some(part) = parts.last_mut() {
                *part = !*part;
            }
        } else if line.starts_with("!#endif") {
            parts.pop();
        } else if parts.iter().all(|part| *part) && !needs_replacement(line) {
            rules.push_str(line);
            rules.push('\n');
        }
    }
}

/// Works out a condition such as `env_chromium && !env_mobile`.
fn applies(condition: &str) -> bool {
    let is_true = |name: &str| match name.trim().strip_prefix('!') {
        Some(name) => name.trim() != "env_chromium",
        None => name.trim() == "env_chromium",
    };
    condition
        .split("||")
        .any(|part| part.split("&&").all(is_true))
}

/// These rules swap a file for a harmless copy. We have no copies, and refusing
/// the file instead can break the page, so it is left alone as it was before.
fn needs_replacement(rule: &str) -> bool {
    !rule.starts_with('!') && rule.contains("redirect=")
}

fn save_compiled(dir: &Path, blocker: &Blocker) -> io::Result<()> {
    replace(&dir.join(COMPILED), &blocker.to_bytes())?;
    replace(&dir.join(EXTRA_FILE), EXTRA_RULES.as_bytes())
}

fn is_due(dir: &Path) -> bool {
    LISTS.iter().any(|(name, _)| {
        let saved = fs::metadata(dir.join(name)).and_then(|m| m.modified());
        !saved.is_ok_and(|time| is_fresh(time, SystemTime::now()))
    })
}

fn is_fresh(saved: SystemTime, now: SystemTime) -> bool {
    is_within(saved, now, MAX_AGE)
}

/// A date in the future means the clock changed, so that counts as old.
pub fn is_within(saved: SystemTime, now: SystemTime, longest: Duration) -> bool {
    now.duration_since(saved).is_ok_and(|age| age < longest)
}

/// Downloads over `https` only, checked against the certificates Windows trusts.
pub fn agent() -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(60)))
        .tls_config(tls)
        .build()
        .into()
}

fn download(dir: &Path) -> Result<Blocker, Box<dyn Error>> {
    let agent = agent();

    // Fetch everything before saving anything, so the lists always match.
    let mut texts = Vec::new();
    for (_, url) in LISTS {
        let mut response = agent.get(url).call()?;
        let text = response
            .body_mut()
            .with_config()
            .limit(MAX_LIST_BYTES)
            .read_to_string()?;
        if !looks_like_a_list(&text) {
            return Err(format!("{url} did not return a filter list").into());
        }
        texts.push(text);
    }

    let blocker = build(&texts);
    fs::create_dir_all(dir)?;
    save_compiled(dir, &blocker)?;
    for ((name, _), text) in LISTS.iter().zip(&texts) {
        replace(&dir.join(name), text.as_bytes())?;
    }
    Ok(blocker)
}

/// Wi-Fi login pages answer every address with their own HTML.
fn looks_like_a_list(text: &str) -> bool {
    let text = text.trim_start_matches('\u{feff}');
    (text.starts_with("[Adblock") || text.starts_with('!')) && text.lines().count() > 1000
}

/// Writes to a second file first, so a crash cannot leave half a file behind.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_refreshed_weekly() {
        let day = Duration::from_secs(24 * 60 * 60);
        let now = SystemTime::now();
        assert!(is_fresh(now - 6 * day, now));
        assert!(!is_fresh(now - 8 * day, now));
        assert!(!is_fresh(now + day, now));
    }

    #[test]
    fn login_pages_are_not_lists() {
        assert!(!looks_like_a_list("<html>Welcome to Hotel Wi-Fi</html>"));
        assert!(!looks_like_a_list("[Adblock Plus 2.0]\n||ads.example^"));
        let long = format!("[Adblock Plus 2.0]\n{}", "||ads.example^\n".repeat(1000));
        assert!(looks_like_a_list(&long));
    }

    #[test]
    fn rules_for_other_browsers_are_skipped() {
        let mut rules = String::new();
        let text = "||all.example^
!#if env_firefox
||firefox.example^
!#if env_chromium
||both.example^
!#endif
!#else
||not-firefox.example^
!#endif
!#if env_chromium && !env_mobile
||desktop.example^
!#endif
||video.example^$script,redirect=noop.js
||last.example^$script,redirect-rule=noop.js";
        add_usable_rules(text, &mut rules);
        assert_eq!(
            rules,
            "||all.example^\n||not-firefox.example^\n||desktop.example^\n||last.example^$script,redirect-rule=noop.js\n"
        );
    }

    #[test]
    fn our_own_rules_reach_an_older_saved_copy() {
        let dir = std::env::temp_dir().join(format!("quoll-extra-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (name, _) in LISTS {
            fs::write(dir.join(name), "||ads.example^\n").unwrap();
        }
        // Compiled before we had any rules of our own.
        fs::write(
            dir.join(COMPILED),
            Blocker::new("||ads.example^").to_bytes(),
        )
        .unwrap();
        for _ in 0..2 {
            let css = load(&dir).unwrap().site_css("https://weather.com/");
            assert!(css.contains("section.adContainer"));
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Needs the internet: cargo test real_lists -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_lists() {
        let dir = std::env::temp_dir().join(format!("quoll-lists-{}", std::process::id()));
        let clock = std::time::Instant::now();
        let fresh = download(&dir).unwrap();
        println!("download and build: {:?}", clock.elapsed());

        let clock = std::time::Instant::now();
        let saved = load(&dir).unwrap();
        println!("load compiled rules: {:?}", clock.elapsed());
        fs::remove_file(dir.join(COMPILED)).unwrap();
        let clock = std::time::Instant::now();
        load(&dir).unwrap();
        println!("build from saved text: {:?}", clock.elapsed());
        assert!(!is_due(&dir));

        let page = "https://news.example/";
        for blocker in [&fresh, &saved] {
            let ad = "https://securepubads.g.doubleclick.net/tag/js/gpt.js";
            assert!(blocker.should_block(ad, page, "script"));
            assert!(!blocker.should_block("https://news.example/app.js", page, "script"));
        }
        let clock = std::time::Instant::now();
        for i in 0..1_000 {
            let url = format!("https://cdn{}.example/assets/{i}/app.js?v={i}", i % 50);
            std::hint::black_box(saved.should_block(&url, page, "script"));
        }
        println!("one check: {:?}", clock.elapsed() / 1_000);
        let clock = std::time::Instant::now();
        let css = saved.site_css(page);
        println!("hiding rules for a page: {:?}", clock.elapsed());
        println!("  ({} rules, {} bytes)", css.lines().count(), css.len());
        fs::remove_dir_all(&dir).unwrap();
    }
}
