//! The on/off state of ad blocking, shared by every tab.
//!
//! WebView2 needs its answer inside the callback, so this is the one thing the
//! callbacks read directly instead of posting an event. Everything runs on the
//! window's thread, so `RefCell` is enough and no lock is needed.

use std::{cell::RefCell, collections::BTreeSet, fs, path::PathBuf};

use url::Url;

use crate::blocker::Blocker;

pub struct Shields {
    /// `None` until the rules have loaded.
    blocker: RefCell<Option<Blocker>>,
    /// Sites where the user turned blocking off.
    off: RefCell<BTreeSet<String>>,
    /// Where `off` is saved, one site per line.
    file: PathBuf,
}

impl Shields {
    pub fn new(file: PathBuf) -> Self {
        let off = fs::read_to_string(&file).unwrap_or_default();
        Self {
            blocker: RefCell::new(None),
            off: RefCell::new(off.lines().map(str::to_owned).collect()),
            file,
        }
    }

    pub fn set_blocker(&self, blocker: Blocker) {
        self.blocker.replace(Some(blocker));
    }

    pub fn is_ready(&self) -> bool {
        self.blocker.borrow().is_some()
    }

    pub fn is_on(&self, page: &str) -> bool {
        site(page).is_some_and(|site| !self.off.borrow().contains(&site))
    }

    pub fn should_block(&self, url: &str, page: &str, kind: &str) -> bool {
        self.is_on(page)
            && self
                .blocker
                .borrow()
                .as_ref()
                .is_some_and(|b| b.should_block(url, page, kind))
    }

    /// See `Blocker::site_css`. Empty when blocking is off for this page.
    pub fn site_css(&self, page: &str) -> String {
        match self.blocker.borrow().as_ref() {
            Some(blocker) if self.is_on(page) => blocker.site_css(page),
            _ => String::new(),
        }
    }

    /// The script to run on this page, limited to pages from the same site. It is
    /// offered to every document the tab opens, including adverts' iframes.
    pub fn site_script(&self, page: &str) -> String {
        let script = match self.blocker.borrow().as_ref() {
            Some(blocker) if self.is_on(page) => blocker.site_script(page),
            _ => return String::new(),
        };
        let host = Url::parse(page).ok();
        let Some(host) = host.as_ref().and_then(Url::host_str) else {
            return String::new();
        };
        if script.is_empty() {
            return script;
        }
        // A host name cannot contain quotes or backslashes.
        format!("if (location.hostname === '{host}') {{ (() => {{\n{script}\n}})(); }}")
    }

    /// See `Blocker::names_css`. Empty when blocking is off for this page.
    pub fn names_css(&self, page: &str, classes: &[String], ids: &[String]) -> String {
        match self.blocker.borrow().as_ref() {
            Some(blocker) if self.is_on(page) => blocker.names_css(page, classes, ids),
            _ => String::new(),
        }
    }

    /// Turns blocking on or off for the site that `page` belongs to.
    pub fn toggle(&self, page: &str) {
        let Some(site) = site(page) else { return };
        let mut off = self.off.borrow_mut();
        if !off.remove(&site) {
            off.insert(site);
        }
        let text: String = off.iter().map(|site| format!("{site}\n")).collect();
        if let Err(error) = fs::write(&self.file, text) {
            eprintln!("could not save the ad blocking switch: {error}");
        }
    }
}

/// The part of an address that the switch applies to, such as `example.com`.
pub fn site(page: &str) -> Option<String> {
    let url = Url::parse(page).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    Some(host.strip_prefix("www.").unwrap_or(host).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const AD: &str = "https://ads.example/banner.js";
    const PAGE: &str = "https://www.news.example/story";

    #[test]
    fn the_switch_is_per_site_and_is_saved() {
        let file = std::env::temp_dir().join(format!("quoll-off-{}", std::process::id()));
        let shields = Shields::new(file.clone());
        assert!(!shields.should_block(AD, PAGE, "script"), "no rules yet");

        shields.set_blocker(Blocker::new("||ads.example^"));
        assert!(shields.should_block(AD, PAGE, "script"));

        shields.toggle(PAGE);
        assert!(!shields.should_block(AD, "https://news.example/", "script"));
        assert!(shields.should_block(AD, "https://other.example/", "script"));
        assert!(!Shields::new(file.clone()).is_on(PAGE), "saved to disk");

        shields.toggle(PAGE);
        assert!(shields.should_block(AD, PAGE, "script"));
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn only_websites_have_a_switch() {
        assert_eq!(site("about:blank"), None);
        assert_eq!(site(""), None);
    }
}
