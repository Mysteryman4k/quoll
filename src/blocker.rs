//! Decides which requests to block, using Adblock Plus style filter rules.

use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions},
    request::Request,
    resources::{MimeType, Resource, ResourceType},
};
use base64::{Engine as _, prelude::BASE64_STANDARD};

const SCRIPTLETS_JS: &str = include_str!("scriptlets.js");

pub struct Blocker {
    engine: Engine,
}

/// Events must be printable, but nobody wants to read 100,000 rules.
impl std::fmt::Debug for Blocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Blocker")
    }
}

impl Blocker {
    /// `rules` is filter list text, one rule per line.
    pub fn new(rules: &str) -> Self {
        let mut filters = FilterSet::new(false);
        filters.add_filter_list(rules.to_string(), ParseOptions::default());
        Self::with_scriptlets(Engine::new_with_filter_set(filters))
    }

    /// The rules in a form that `from_bytes` loads quickly.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.engine.serialize()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut engine = Engine::default();
        engine.deserialize(bytes).ok()?;
        Some(Self::with_scriptlets(engine))
    }

    fn with_scriptlets(mut engine: Engine) -> Self {
        engine.use_resources(scriptlets());
        Self { engine }
    }

    /// `url` is what the page wants to load, `page` is the page asking for it,
    /// and `kind` is the type of thing: "script", "image", "stylesheet"...
    pub fn should_block(&self, url: &str, page: &str, kind: &str) -> bool {
        // A URL we cannot read is let through: a missed ad is better than a
        // broken page.
        let Ok(request) = Request::new(url, page, kind, "GET") else {
            return false;
        };
        self.engine.check_network_request(&request).should_block()
    }

    /// CSS that hides leftover ad boxes using the rules for this site, plus the
    /// general rules that do not depend on a class or id name.
    pub fn site_css(&self, page: &str) -> String {
        to_css(self.engine.url_cosmetic_resources(page).hide_selectors)
    }

    /// JavaScript to run before this page's own scripts, or an empty string. Some
    /// adverts and trackers can only be stopped from inside the page.
    pub fn site_script(&self, page: &str) -> String {
        self.engine.url_cosmetic_resources(page).injected_script
    }

    /// CSS for the general rules about these class and id names. There are
    /// thousands of such rules, so we only send the ones a page can use.
    pub fn names_css(&self, page: &str, classes: &[String], ids: &[String]) -> String {
        let site = self.engine.url_cosmetic_resources(page);
        if site.generichide {
            return String::new();
        }
        to_css(
            self.engine
                .hidden_class_id_selectors(classes, ids, &site.exceptions),
        )
    }
}

/// Splits `scriptlets.js` into the functions that rules can ask for. The ones
/// whose names end in `.fn` are helpers that rules cannot reach.
fn scriptlets() -> Vec<Resource> {
    let blocks = SCRIPTLETS_JS.split("\n/// ").skip(1);
    let blocks = blocks.filter_map(|block| block.split_once('\n'));
    let helpers: Vec<&str> = blocks
        .clone()
        .map(|(name, _)| name.trim())
        .filter(|name| name.ends_with(".fn"))
        .collect();
    let resource = |(names, code): (&str, &str)| {
        let mut names = names.split_whitespace();
        let name = names.next().unwrap_or_default();
        let helper = name.ends_with(".fn");
        // The library finds the function's name at the very start of the code.
        let code = &code[code.find("\nfunction ").map_or(0, |at| at + 1)..];
        let (kind, name, dependencies) = if helper {
            (MimeType::FnJavascript, name.to_string(), Vec::new())
        } else {
            let needs = helpers.iter().map(|h| h.to_string()).collect();
            (MimeType::ApplicationJavascript, format!("{name}.js"), needs)
        };
        Resource {
            name,
            aliases: names.map(|alias| format!("{alias}.js")).collect(),
            kind: ResourceType::Mime(kind),
            content: BASE64_STANDARD.encode(code),
            dependencies,
            permission: Default::default(),
        }
    };
    blocks.map(resource).collect()
}

/// One rule per selector, because a browser drops a whole rule if any part of
/// it is not valid.
fn to_css(selectors: impl IntoIterator<Item = String>) -> String {
    selectors
        .into_iter()
        .filter(|selector| !selector.contains(['{', '}']))
        .map(|selector| format!("{selector}{{display:none!important}}\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = "||ads.example^";
    const PAGE: &str = "https://news.example/";

    #[test]
    fn known_ad_server_is_blocked() {
        let blocker = Blocker::new(RULES);
        assert!(blocker.should_block("https://ads.example/banner.js", PAGE, "script"));
    }

    #[test]
    fn normal_file_is_not_blocked() {
        let blocker = Blocker::new(RULES);
        assert!(!blocker.should_block("https://news.example/app.js", PAGE, "script"));
    }

    #[test]
    fn unreadable_urls_are_let_through() {
        assert!(!Blocker::new(RULES).should_block("not a url", PAGE, "script"));
    }

    #[test]
    fn empty_ad_boxes_are_hidden() {
        let blocker =
            Blocker::new("##.ad-box\n###banner\nnews.example##.promo\nshop.example#@#.ad-box\n");
        let hide = "{display:none!important}\n";
        assert_eq!(blocker.site_css(PAGE), format!(".promo{hide}"));
        assert_eq!(blocker.site_css("https://other.example/"), "");

        let classes = ["ad-box".to_string(), "story".to_string()];
        let css = blocker.names_css(PAGE, &classes, &["banner".to_string()]);
        assert_eq!(css, format!(".ad-box{hide}#banner{hide}"));
        let shop = blocker.names_css("https://shop.example/", &classes, &[]);
        assert_eq!(shop, "", "the exception keeps it visible there");
    }

    #[test]
    fn pages_get_the_scripts_their_rules_ask_for() {
        let blocker = Blocker::new(
            "news.example##+js(aopr, adsStart)\nnews.example##+js(set, a.b, x\");alert(1);(\")\nnews.example##+js(unknown, x)",
        );
        let script = blocker.site_script(PAGE);
        assert!(!script.contains("function that"), "a comment is not code");
        assert!(
            script.contains(r#"abortOnPropertyRead("adsStart")"#),
            "{script}"
        );
        assert!(
            script.contains(r#"("a.b", "x\");alert(1);(\"")"#),
            "{script}"
        );
        assert!(!script.contains("unknown"), "unknown ones are skipped");
        assert_eq!(blocker.site_script("https://other.example/"), "");
        let saved = Blocker::from_bytes(&blocker.to_bytes()).unwrap();
        // The order of the rules can differ, so compare the lines sorted.
        let sorted = |script: &str| {
            let mut lines: Vec<String> = script.lines().map(str::to_string).collect();
            lines.sort();
            lines
        };
        assert_eq!(sorted(&saved.site_script(PAGE)), sorted(&script));
    }

    #[test]
    fn saved_rules_still_work() {
        let saved = Blocker::new(RULES).to_bytes();
        let blocker = Blocker::from_bytes(&saved).unwrap();
        assert!(blocker.should_block("https://ads.example/banner.js", PAGE, "script"));
        assert!(Blocker::from_bytes(b"damaged").is_none());
    }

    /// A rule starting with `@@` lets something through that another rule blocks.
    #[test]
    fn exception_rule_wins() {
        let blocker = Blocker::new("||ads.example^\n@@||ads.example/ok.js");
        assert!(!blocker.should_block("https://ads.example/ok.js", PAGE, "script"));
        assert!(blocker.should_block("https://ads.example/banner.js", PAGE, "script"));
    }
}
