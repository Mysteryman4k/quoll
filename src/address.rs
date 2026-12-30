//! Decides what the text in the address bar means: a web address or a search.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::downloads::is_hidden;

/// The search engines offered in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Search {
    DuckDuckGo,
    Google,
    Bing,
    Brave,
    Ecosia,
}

impl Search {
    /// The search page. Each of these takes the words in a `q` parameter.
    fn page(self) -> &'static str {
        match self {
            Search::DuckDuckGo => "https://duckduckgo.com/",
            Search::Google => "https://www.google.com/search",
            Search::Bing => "https://www.bing.com/search",
            Search::Brave => "https://search.brave.com/search",
            Search::Ecosia => "https://www.ecosia.org/search",
        }
    }
}

/// Turns typed text into a URL to open. Returns `None` for empty input.
pub fn resolve(input: &str, search: Search) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if (lower.starts_with("http://") || lower.starts_with("https://"))
        && let Ok(url) = Url::parse(text)
    {
        return Some(url.into());
    }
    // Anything else with a scheme (javascript:, file:, data:) falls through to
    // a search on purpose, so pasted text can never run as code.
    if let Some(scheme) = scheme_for_bare_host(text)
        && let Ok(url) = Url::parse(&format!("{scheme}://{text}"))
    {
        return Some(url.into());
    }
    let mut url = Url::parse(search.page()).expect("search pages are valid URLs");
    url.query_pairs_mut().append_pair("q", text);
    Some(url.into())
}

/// The site a login may be filled in on, such as `https://example.com`, or `None`
/// if passwords could be read on the way there.
pub fn login_site(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    let host = url.host_str()?;
    let here = host == "localhost" || host == "127.0.0.1" || host.ends_with(".localhost");
    let safe = url.scheme() == "https" || (url.scheme() == "http" && here);
    safe.then(|| url.origin().ascii_serialization())
}

/// The title bar of a pop-up window. The site comes first, because the page picks
/// the rest. A long name loses its start: the end says who owns the site.
pub fn window_title(url: &str, title: &str) -> String {
    let Some(host) = Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
    else {
        return "Quoll".into();
    };
    let length = host.chars().count();
    let mut text = String::new();
    if login_site(url).is_none() {
        text += "Not secure: ";
    }
    if length > 40 {
        text.push('…');
    }
    text.extend(host.chars().skip(length.saturating_sub(40)));
    let title = title.chars().filter(|c| !is_hidden(*c)).take(100);
    let title: String = title.collect();
    if !title.trim().is_empty() {
        text = text + " | " + title.trim();
    }
    text
}

/// Codes that adverts and newsletters add to links, to follow one person from
/// site to site. Pages work the same without them.
const TRACKING: [&str; 19] = [
    "fbclid",
    "gclid",
    "gclsrc",
    "gbraid",
    "wbraid",
    "dclid",
    "msclkid",
    "yclid",
    "ysclid",
    "twclid",
    "ttclid",
    "igshid",
    "igsh",
    "mc_eid",
    "_hsenc",
    "_hsmi",
    "oly_anon_id",
    "oly_enc_id",
    "vero_id",
];

/// The same address without tracking codes, or `None` if it has none. The rest
/// is copied exactly as it was, because some sites are fussy about it.
pub fn without_tracking(text: &str) -> Option<String> {
    let (rest, fragment) = match text.split_once('#') {
        Some((rest, fragment)) => (rest, Some(fragment)),
        None => (text, None),
    };
    let (path, query) = rest.split_once('?')?;
    let tracks = |part: &&str| {
        let name = part.split('=').next().unwrap_or("");
        TRACKING.iter().any(|code| name.eq_ignore_ascii_case(code))
    };
    if !query.split('&').any(|part| tracks(&part)) || !is_web_url(text) {
        return None;
    }
    let kept: Vec<&str> = query.split('&').filter(|part| !tracks(part)).collect();
    let mut clean = path.to_owned();
    if !kept.is_empty() {
        clean = clean + "?" + &kept.join("&");
    }
    if let Some(fragment) = fragment {
        clean = clean + "#" + fragment;
    }
    Some(clean)
}

/// Pages may only ask us to open ordinary web links in a new tab.
pub fn is_web_url(text: &str) -> bool {
    Url::parse(text).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

/// If `text` looks like `example.com/path`, says which scheme to put in front.
fn scheme_for_bare_host(text: &str) -> Option<&'static str> {
    if text.contains(char::is_whitespace) {
        return None;
    }
    let authority = text.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None; // an email address, not a site
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) => {
            port.parse::<u16>().ok()?;
            host
        }
        None => authority,
    };
    // Local servers rarely have certificates, so these use plain http.
    if host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::Ipv4Addr>().is_ok() {
        return Some("http");
    }
    let labels: Vec<&str> = host.split('.').collect();
    let labels_ok = labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_alphanumeric() || c == '-')
        });
    let last = labels.last()?;
    let last_ok = last.chars().count() >= 2 && last.chars().any(char::is_alphabetic);
    (labels_ok && last_ok).then_some("https")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(input: &str) -> Option<String> {
        super::resolve(input, Search::DuckDuckGo)
    }

    fn is_search(input: &str) -> bool {
        resolve(input)
            .unwrap()
            .starts_with("https://duckduckgo.com/?q=")
    }

    #[test]
    fn the_chosen_search_engine_is_used() {
        assert_eq!(
            super::resolve("a quoll", Search::Google).unwrap(),
            "https://www.google.com/search?q=a+quoll"
        );
        assert_eq!(
            super::resolve("example.com", Search::Google).unwrap(),
            "https://example.com/"
        );
    }

    #[test]
    fn empty_input_does_nothing() {
        assert_eq!(resolve("   "), None);
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(resolve("example.com").unwrap(), "https://example.com/");
        assert_eq!(
            resolve(" en.wikipedia.org/wiki/Quoll?x=1#top ").unwrap(),
            "https://en.wikipedia.org/wiki/Quoll?x=1#top"
        );
        assert_eq!(
            resolve("example.com:8443").unwrap(),
            "https://example.com:8443/"
        );
    }

    #[test]
    fn full_urls_are_kept() {
        assert_eq!(
            resolve("http://example.com/a").unwrap(),
            "http://example.com/a"
        );
        assert_eq!(
            resolve("HTTPS://Example.com").unwrap(),
            "https://example.com/"
        );
    }

    #[test]
    fn local_servers_use_http() {
        assert_eq!(
            resolve("localhost:3000/app").unwrap(),
            "http://localhost:3000/app"
        );
        assert_eq!(resolve("192.168.0.1").unwrap(), "http://192.168.0.1/");
    }

    #[test]
    fn everything_else_is_a_search() {
        for text in [
            "quoll",
            "what is rust",
            "3.14",
            "me@example.com",
            "a..b",
            "what is example.com",
        ] {
            assert!(is_search(text), "{text} should be a search");
        }
        assert_eq!(
            resolve("c++ & rust").unwrap(),
            "https://duckduckgo.com/?q=c%2B%2B+%26+rust"
        );
    }

    #[test]
    fn unsafe_schemes_never_run() {
        for text in ["javascript:alert(1)", "file:///C:/x", "data:text/html,x"] {
            assert!(is_search(text), "{text} should be a search");
            assert!(!is_web_url(text));
        }
    }

    #[test]
    fn logins_only_go_to_safe_sites() {
        let site = |text| login_site(text).unwrap_or_default();
        assert_eq!(site("https://a.example/login?x=1"), "https://a.example");
        assert_eq!(site("https://a.example:8443/"), "https://a.example:8443");
        assert_eq!(
            site("https://a.example@evil.example/"),
            "https://evil.example"
        );
        assert_eq!(site("http://localhost:3000/"), "http://localhost:3000");
        for text in [
            "http://a.example/",
            "http://localhost.evil.example/",
            "about:blank",
            "",
        ] {
            assert_eq!(site(text), "", "{text}");
        }
    }

    #[test]
    fn popup_titles_name_the_site_first() {
        assert_eq!(
            window_title("https://login.example/a", "Sign \u{202e}in"),
            "login.example | Sign in"
        );
        assert_eq!(
            window_title("http://a.example/", ""),
            "Not secure: a.example"
        );
        assert_eq!(window_title("about:blank", "Your bank"), "Quoll");
        let long = format!("https://bank.example.{}.evil.example/", "a".repeat(40));
        let title = window_title(&long, "");
        assert!(title.starts_with('…') && title.ends_with(".evil.example"));
    }

    #[test]
    fn tracking_codes_are_removed() {
        let clean = |text| without_tracking(text).unwrap_or_default();
        assert_eq!(clean("https://a.example/p?fbclid=1"), "https://a.example/p");
        assert_eq!(
            clean("https://a.example/?q=a%20b+c&GCLID=1&x=&y#part?gclid=2"),
            "https://a.example/?q=a%20b+c&x=&y#part?gclid=2"
        );
        for text in [
            "https://a.example/?q=gclid",
            "https://a.example/#?gclid=1",
            "about:blank?gclid=1",
        ] {
            assert_eq!(without_tracking(text), None, "{text}");
        }
    }
}
