//! What Quoll remembers between runs: open tabs, bookmarks and settings.
//!
//! Everything is in one SQLite file. Addresses and titles come from websites,
//! so they only ever reach SQL as parameters (`?1`), never as part of the text.

use std::{collections::HashMap, path::Path};

use base64::prelude::*;
use rusqlite::{Connection, OptionalExtension, Result, functions::FunctionFlags, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{address::Search, keepassxc::Association, shields::site};

/// One line of the history page.
#[derive(Debug, Serialize)]
pub struct Visit {
    #[serde(flatten)]
    pub page: Link,
    /// Seconds since 1970.
    pub last: i64,
}

/// A site on the opening page.
#[derive(Debug, Serialize)]
pub struct TopSite {
    pub site: String,
    pub url: String,
    /// A PNG picture in Base64.
    pub icon: Option<String>,
}

/// An icon also tells that a site was visited, so it goes with the last visit.
const TIDY_ICONS: &str = "DELETE FROM icons WHERE site NOT IN (SELECT site(url) FROM history);";

/// Pages not opened for this long are forgotten.
const HISTORY_DAYS: u32 = 90;

/// A page's address and title, for a saved tab or a bookmark.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Link {
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedTab {
    pub link: Link,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SavedWindow {
    pub tabs: Vec<SavedTab>,
    /// The position of the tab that was showing.
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)] // a setting added later gets its default from an older file
pub struct Settings {
    pub restore_tabs: bool,
    /// Minutes before an unused tab goes to sleep. 0 means never.
    pub sleep_minutes: u32,
    /// Let go of pages that have been asleep for a long time.
    pub let_go: bool,
    pub search: Search,
    /// Remember visited pages, for suggestions in the address bar.
    pub history: bool,
    /// Let sites ask to send notifications. Otherwise they are refused quietly.
    pub notifications: bool,
    /// Show the sites opened most on the opening page.
    pub top_sites: bool,
    /// Ask GitHub once a day for a newer Quoll.
    pub updates: bool,
    pub look: Look,
    pub colour: Colour,
    pub scene: Scene,
}

/// Light or dark, for Quoll and for websites that offer both.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    #[default]
    Windows,
    Light,
    Dark,
}

/// The colours themselves are in `ui.html`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Colour {
    #[default]
    Copper,
    Ocean,
    Forest,
    Violet,
    Rose,
    Graphite,
}

/// The picture on the opening page.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scene {
    #[default]
    Quoll,
    Hills,
    Plain,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            restore_tabs: true,
            sleep_minutes: 5,
            let_go: true,
            search: Search::DuckDuckGo,
            history: true,
            notifications: false,
            top_sites: true,
            updates: true,
            look: Look::default(),
            colour: Colour::default(),
            scene: Scene::default(),
        }
    }
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(file: &Path) -> Result<Self> {
        Self::prepare(Connection::open(file)?)
    }

    /// Forgets everything on exit. Used if the file cannot be opened.
    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        // SQLite's own `lower` only knows the letters A to Z.
        let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
        db.create_scalar_function("fold", 1, flags, |text| {
            Ok(text.get::<String>(0)?.to_lowercase())
        })?;
        db.create_scalar_function("site", 1, flags, |url| {
            Ok(site(&url.get::<String>(0)?).unwrap_or_default())
        })?;
        // With a write-ahead log, a save does not wait for the disk.
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA secure_delete = ON; -- so cleared history cannot be read back
             CREATE TABLE IF NOT EXISTS tabs (
                 position INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, active INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS bookmarks (
                 id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS settings (
                 name TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS history (
                 url TEXT PRIMARY KEY, title TEXT NOT NULL, visits INTEGER NOT NULL, last INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS icons (site TEXT PRIMARY KEY, png BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS zoom (site TEXT PRIMARY KEY, factor REAL NOT NULL);",
        )?;
        // Added in 0.15. An older Quoll can still use the file.
        for column in ["pinned", "win"] {
            let count = "SELECT count(*) FROM pragma_table_info('tabs') WHERE name = ?1";
            if db.query_row(count, [column], |row| row.get::<_, i64>(0))? == 0 {
                db.execute_batch(&format!(
                    "ALTER TABLE tabs ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0;"
                ))?;
            }
        }
        db.execute(
            "DELETE FROM history WHERE last < unixepoch('now', ?1)",
            [format!("-{HISTORY_DAYS} days")],
        )?;
        db.execute_batch(TIDY_ICONS)?;
        Ok(Self { db })
    }

    /// The saved tabs of each window.
    pub fn tabs(&self) -> Result<Vec<SavedWindow>> {
        let mut query = self
            .db
            .prepare("SELECT url, title, active, pinned, win FROM tabs ORDER BY position")?;
        let mut rows = query.query([])?;
        let mut windows: Vec<SavedWindow> = Vec::new();
        let mut last = None;
        while let Some(row) = rows.next()? {
            let number: i64 = row.get(4)?;
            if last.replace(number) != Some(number) {
                windows.push(SavedWindow::default());
            }
            let Some(window) = windows.last_mut() else {
                continue;
            };
            if row.get(2)? {
                window.active = window.tabs.len();
            }
            window.tabs.push(SavedTab {
                link: link(row)?,
                pinned: row.get(3)?,
            });
        }
        Ok(windows)
    }

    /// Replaces the saved tabs. All or nothing, so a crash cannot lose half.
    pub fn save_tabs(&self, windows: &[SavedWindow]) -> Result<()> {
        let change = self.db.unchecked_transaction()?;
        change.execute("DELETE FROM tabs", [])?;
        let mut position = 0;
        for (number, window) in windows.iter().enumerate() {
            for (i, SavedTab { link, pinned }) in window.tabs.iter().enumerate() {
                change.execute(
                    "INSERT INTO tabs (position, url, title, active, pinned, win)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        position,
                        link.url,
                        link.title,
                        i == window.active,
                        pinned,
                        number as i64
                    ],
                )?;
                position += 1;
            }
        }
        change.commit()
    }

    /// Oldest first.
    pub fn bookmarks(&self) -> Result<Vec<Link>> {
        let mut query = self
            .db
            .prepare("SELECT url, title FROM bookmarks ORDER BY id")?;
        query.query_map([], link)?.collect()
    }

    pub fn add_bookmark(&self, page: &Link) -> Result<()> {
        self.db.execute(
            "INSERT OR IGNORE INTO bookmarks (url, title) VALUES (?1, ?2)",
            params![page.url, page.title],
        )?;
        Ok(())
    }

    pub fn remove_bookmark(&self, url: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM bookmarks WHERE url = ?1", [url])?;
        Ok(())
    }

    pub fn add_visit(&self, page: &Link) -> Result<()> {
        self.db.execute(
            "INSERT INTO history (url, title, visits, last) VALUES (?1, ?2, 1, unixepoch())
             ON CONFLICT (url) DO UPDATE SET title = ?2, visits = visits + 1, last = unixepoch()",
            params![page.url, page.title],
        )?;
        Ok(())
    }

    /// Some pages only set their title after they have loaded.
    pub fn retitle_visit(&self, page: &Link) -> Result<()> {
        let change = "UPDATE history SET title = ?2 WHERE url = ?1";
        self.db.execute(change, params![page.url, page.title])?;
        Ok(())
    }

    /// Visited pages with every one of `words` in the address or title. The ones
    /// opened most come first, and old visits count for less.
    pub fn find_visits(&self, words: &[String], limit: usize) -> Result<Vec<Link>> {
        let mut query = self.db.prepare_cached(
            "SELECT url, title FROM history
             WHERE NOT EXISTS (SELECT 1 FROM json_each(?1)
                               WHERE instr(fold(url || ' ' || title), value) = 0)
             ORDER BY visits * 1.0 / (1 + (unixepoch() - last) / 604800.0) DESC, last DESC
             LIMIT ?2",
        )?;
        let words = serde_json::to_string(words).expect("words are plain data");
        query
            .query_map(params![words, limit as i64], link)?
            .collect()
    }

    /// The pages opened last, newest first, with every one of `words`.
    pub fn list_visits(&self, words: &[String], limit: usize) -> Result<Vec<Visit>> {
        let mut query = self.db.prepare_cached(
            "SELECT url, title, last FROM history
             WHERE NOT EXISTS (SELECT 1 FROM json_each(?1)
                               WHERE instr(fold(url || ' ' || title), value) = 0)
             ORDER BY last DESC LIMIT ?2",
        )?;
        let words = serde_json::to_string(words).expect("words are plain data");
        let visit = |row: &rusqlite::Row| {
            Ok(Visit {
                page: link(row)?,
                last: row.get(2)?,
            })
        };
        query
            .query_map(params![words, limit as i64], visit)?
            .collect()
    }

    pub fn remove_visit(&self, url: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM history WHERE url = ?1", [url])?;
        self.db.execute_batch(TIDY_ICONS)?;
        self.empty_log()
    }

    /// The sites opened most, where old visits count for less.
    pub fn top_sites(&self, limit: usize) -> Result<Vec<TopSite>> {
        let mut query = self.db.prepare_cached(
            "SELECT url, site(url), visits * 1.0 / (1 + (unixepoch() - last) / 604800.0) AS score
             FROM history ORDER BY score DESC LIMIT 2000",
        )?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        let mut found: Vec<(TopSite, f64)> = Vec::new();
        let mut places = HashMap::new();
        for row in rows {
            let (url, site, score): (String, String, f64) = row?;
            let place = *places.entry(site.clone()).or_insert(found.len());
            let Some((known, total)) = found.get_mut(place) else {
                let icon = None;
                found.push((TopSite { site, url, icon }, score));
                continue;
            };
            *total += score;
            // Better the front page than some article that was read there.
            if url.ends_with('/') && url.matches('/').count() == 3 {
                known.url = url;
            }
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut best: Vec<_> = found.into_iter().map(|(site, _)| site).collect();
        best.retain(|top| !top.site.is_empty());
        best.truncate(limit);
        for top in &mut best {
            top.icon = self.icon(&top.site)?;
        }
        Ok(best)
    }

    /// A PNG picture in Base64.
    pub fn icon(&self, site: &str) -> Result<Option<String>> {
        let query = "SELECT png FROM icons WHERE site = ?1";
        let png = self.db.query_row(query, [site], |row| row.get(0));
        let png: Option<Vec<u8>> = png.optional()?;
        Ok(png.map(|png| BASE64_STANDARD.encode(png)))
    }

    pub fn save_icon(&self, site: &str, png: &[u8]) -> Result<()> {
        let change = "INSERT OR REPLACE INTO icons (site, png) VALUES (?1, ?2)";
        self.db.execute(change, params![site, png])?;
        Ok(())
    }

    /// Forgets every visit to a site, and its zoom, which also tells of a visit.
    pub fn remove_site(&self, site: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM history WHERE site(url) = ?1", [site])?;
        self.save_zoom(site, None)?;
        self.db.execute_batch(TIDY_ICONS)?;
        self.empty_log()
    }

    /// Zoom levels go too, because they tell which sites were visited.
    pub fn clear_history(&self) -> Result<()> {
        self.db
            .execute_batch("DELETE FROM history; DELETE FROM icons; DELETE FROM zoom;")?;
        self.empty_log()
    }

    /// The log still holds rows that have been deleted.
    fn empty_log(&self) -> Result<()> {
        self.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
    }

    pub fn zooms(&self) -> Result<Vec<(String, f64)>> {
        self.db
            .prepare("SELECT site, factor FROM zoom")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    /// `None` goes back to the normal size.
    pub fn save_zoom(&self, site: &str, factor: Option<f64>) -> Result<()> {
        match factor {
            Some(factor) => self.db.execute(
                "INSERT OR REPLACE INTO zoom (site, factor) VALUES (?1, ?2)",
                params![site, factor],
            )?,
            None => self
                .db
                .execute("DELETE FROM zoom WHERE site = ?1", [site])?,
        };
        Ok(())
    }

    /// The saved settings, or the defaults if there are none or they are damaged.
    pub fn settings(&self) -> Settings {
        self.value("settings").unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        self.save_value("settings", settings)
    }

    /// The user's approval of Quoll in KeePassXC. It holds no password.
    pub fn association(&self) -> Option<Association> {
        self.value("keepassxc")
    }

    pub fn save_association(&self, association: &Association) -> Result<()> {
        self.save_value("keepassxc", association)
    }

    fn value<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let query = "SELECT value FROM settings WHERE name = ?1";
        let saved = self.db.query_row(query, [name], |row| row.get(0));
        let text: Option<String> = saved.optional().ok().flatten();
        serde_json::from_str(&text?).ok()
    }

    fn save_value(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let text = serde_json::to_string(value).expect("this is plain data");
        let change = "INSERT OR REPLACE INTO settings (name, value) VALUES (?1, ?2)";
        self.db.execute(change, [name, &text])?;
        Ok(())
    }
}

fn link(row: &rusqlite::Row) -> Result<Link> {
    Ok(Link {
        url: row.get(0)?,
        title: row.get(1)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(name: &str) -> Link {
        Link {
            url: format!("https://{name}.example/"),
            title: format!("{name}'); DROP TABLE tabs; --"),
        }
    }

    #[test]
    fn tabs_come_back_in_order_after_reopening() {
        let file = std::env::temp_dir().join(format!("quoll-store-{}.db", std::process::id()));
        let window = |names: &[&str], pinned: usize, active| SavedWindow {
            tabs: (names.iter().enumerate())
                .map(|(i, name)| SavedTab {
                    link: page(name),
                    pinned: i < pinned,
                })
                .collect(),
            active,
        };
        // A file from before 0.15 has no windows or pinned tabs.
        let old = Connection::open(&file).unwrap();
        old.execute_batch(
            "CREATE TABLE tabs (position INTEGER PRIMARY KEY, url TEXT NOT NULL,
                 title TEXT NOT NULL, active INTEGER NOT NULL);",
        )
        .unwrap();
        for (i, name) in ["a", "b"].iter().enumerate() {
            let page = page(name);
            old.execute(
                "INSERT INTO tabs VALUES (?1, ?2, ?3, ?4)",
                params![i as i64, page.url, page.title, i == 1],
            )
            .unwrap();
        }
        drop(old);

        let store = Store::open(&file).unwrap();
        assert_eq!(store.tabs().unwrap(), [window(&["a", "b"], 0, 1)]);
        let windows = [window(&["a", "b", "c"], 1, 2), window(&["d"], 0, 0)];
        store.save_tabs(&windows).unwrap();
        drop(store);

        let store = Store::open(&file).unwrap();
        assert_eq!(store.tabs().unwrap(), windows);
        drop(store);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn bookmarks_are_kept_once_and_can_be_removed() {
        let store = Store::in_memory().unwrap();
        for name in ["a", "b", "a"] {
            store.add_bookmark(&page(name)).unwrap();
        }
        assert_eq!(store.bookmarks().unwrap(), [page("a"), page("b")]);
        store.remove_bookmark(&page("a").url).unwrap();
        assert_eq!(store.bookmarks().unwrap(), [page("b")]);
    }

    #[test]
    fn settings_survive_and_bad_ones_fall_back() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.settings(), Settings::default());
        let changed = Settings {
            restore_tabs: false,
            sleep_minutes: 0,
            let_go: false,
            search: Search::Google,
            history: false,
            notifications: true,
            top_sites: false,
            updates: false,
            look: Look::Dark,
            colour: Colour::Ocean,
            scene: Scene::Plain,
        };
        store.save_settings(&changed).unwrap();
        assert_eq!(store.settings(), changed);
        let set = |text: &str| {
            let sql = "UPDATE settings SET value = ?1";
            store.db.execute(sql, [text]).unwrap()
        };
        set("not json");
        assert_eq!(store.settings(), Settings::default());
        set(r#"{"sleep_minutes":30}"#);
        assert_eq!(store.settings().sleep_minutes, 30);
        assert!(store.settings().restore_tabs, "missing ones use defaults");
    }

    #[test]
    fn top_sites_prefer_the_front_page() {
        let store = Store::in_memory().unwrap();
        let visit = |url: &str| {
            let (url, title) = (url.to_owned(), String::new());
            store.add_visit(&Link { url, title }).unwrap();
        };
        for url in ["https://www.news.example/a", "https://www.news.example/b"] {
            visit(url);
            visit(url);
        }
        visit("https://www.news.example/");
        visit("https://maps.example/x");
        store.save_icon("maps.example", b"png").unwrap();
        store.save_zoom("maps.example", Some(1.5)).unwrap();
        let top = store.top_sites(8).unwrap();
        let urls: Vec<_> = top.iter().map(|top| top.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://www.news.example/", "https://maps.example/x"]
        );
        assert_eq!(top[1].icon.as_deref(), Some("cG5n"));
        store.remove_site("maps.example").unwrap();
        assert_eq!(store.zooms().unwrap(), []);
        assert_eq!(store.top_sites(8).unwrap().len(), 1);
        visit("https://maps.example/x");
        assert_eq!(store.top_sites(8).unwrap()[1].icon, None, "gone as well");
    }

    #[test]
    fn history_finds_the_pages_opened_most() {
        let store = Store::in_memory().unwrap();
        for name in ["news", "maps", "news", "newsletter"] {
            store.add_visit(&page(name)).unwrap();
        }
        let find = |text: &str| -> Vec<String> {
            let words: Vec<String> = text.split(' ').map(str::to_owned).collect();
            let found = store.find_visits(&words, 5).unwrap();
            found.into_iter().map(|page| page.url).collect()
        };
        assert_eq!(
            find("new"),
            ["https://news.example/", "https://newsletter.example/"]
        );
        assert_eq!(find("drop letter"), ["https://newsletter.example/"]);
        assert!(find("100%").is_empty(), "% is not a wildcard");
        let title = "ÜBER UNS".to_owned();
        let url = "https://de.example/".to_owned();
        store.add_visit(&Link { url, title }).unwrap();
        assert_eq!(find("über"), ["https://de.example/"]);
        let newest = store.list_visits(&["news".into()], 5).unwrap();
        assert_eq!(newest.len(), 2);
        store.remove_visit("https://maps.example/").unwrap();
        assert!(find("maps").is_empty());
        store.save_zoom("news.example", Some(1.5)).unwrap();
        store.save_zoom("maps.example", Some(1.5)).unwrap();
        store.save_zoom("maps.example", None).unwrap();
        assert_eq!(store.zooms().unwrap(), [("news.example".to_string(), 1.5)]);
        store.clear_history().unwrap();
        assert!(find("new").is_empty() && store.zooms().unwrap().is_empty());
    }
}
