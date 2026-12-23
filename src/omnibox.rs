//! Turns whatever the user typed into something navigable.

pub const SEARCH_URL: &str = "https://www.google.com/search?q=";

static SEARCH: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Use a different search engine (from config.json).
pub fn set_search_url(url: &str) {
    if url.starts_with("http") {
        *SEARCH.write().unwrap() = Some(url.to_string());
    }
}

fn search_url() -> String {
    SEARCH.read().unwrap().clone().unwrap_or_else(|| SEARCH_URL.to_string())
}

/// "Google", "DuckDuckGo", ... for palette labels.
pub fn search_name() -> String {
    let url = search_url();
    let host = display_url(&url);
    let host = host.split('/').next().unwrap_or("");
    let name = host.rsplit('.').nth(1).unwrap_or(host);
    let mut c = name.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_else(|| "the web".into())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Url(String),
    Search(String),
}

impl Input {
    /// The URL to load for this input.
    pub fn to_url(&self) -> String {
        match self {
            Input::Url(u) => u.clone(),
            Input::Search(q) => format!("{}{}", search_url(), percent_encode(q)),
        }
    }
}

const SCHEMES: &[&str] = &[
    "http://",
    "https://",
    "file://",
    "about:",
    "chrome://",
    "devtools://",
    "data:",
    "view-source:",
    "blob:",
    "javascript:",
];

pub fn classify(raw: &str) -> Input {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    if SCHEMES.iter().any(|p| lower.starts_with(p)) {
        return Input::Url(s.to_string());
    }
    // Dev shortcut: ":3000" or ":8080/api" -> localhost.
    if let Some(rest) = s.strip_prefix(':') {
        let port = rest.split(['/', '?', '#']).next().unwrap_or("");
        if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
            return Input::Url(format!("http://localhost{s}"));
        }
    }
    if s.is_empty() || s.contains(char::is_whitespace) {
        return Input::Search(s.to_string());
    }
    // host[:port][/path...]
    let host_port = s.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port.rsplit_once(':').map_or(host_port, |(h, port)| {
        if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
            h
        } else {
            host_port
        }
    });
    let host_lower = host.to_ascii_lowercase();
    if host_lower == "localhost" || host_lower.ends_with(".localhost") || is_ipv4(host) {
        return Input::Url(format!("http://{s}"));
    }
    if let Some((_, tld)) = host.rsplit_once('.') {
        let labels_ok = host.split('.').all(|l| {
            !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
        if labels_ok && tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Input::Url(format!("https://{s}"));
        }
    }
    Input::Search(s.to_string())
}

/// Does this address lead over the network without encryption? This Mac
/// itself does not count.
pub fn unencrypted(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |p| p.1).to_ascii_lowercase();
    if host.starts_with('[') {
        return !host.starts_with("[::1]");
    }
    let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
    !(host.is_empty() || host == "localhost" || host.ends_with(".localhost") || is_ipv4(host) && host.starts_with("127."))
}

fn is_ipv4(s: &str) -> bool {
    let parts: Vec<_> = s.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok())
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Short, human-friendly form of a URL for tab/status display.
pub fn display_url(url: &str) -> String {
    short_url(url).to_string()
}

/// The same as a part of `url`.
pub fn short_url(url: &str) -> &str {
    if url.starts_with("data:") {
        return "";
    }
    let s = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let s = s.strip_prefix("www.").unwrap_or(s);
    s.trim_end_matches('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(classify("example.com"), Input::Url("https://example.com".into()));
        assert_eq!(
            classify("github.com/zed-industries/zed"),
            Input::Url("https://github.com/zed-industries/zed".into())
        );
        assert_eq!(classify("localhost:3000"), Input::Url("http://localhost:3000".into()));
        assert_eq!(classify("127.0.0.1:8080/x"), Input::Url("http://127.0.0.1:8080/x".into()));
        assert_eq!(classify("https://a.b/c d"), Input::Url("https://a.b/c d".into()));
        assert_eq!(classify("about:blank"), Input::Url("about:blank".into()));
        assert_eq!(classify(":3000"), Input::Url("http://localhost:3000".into()));
        assert_eq!(classify(":8080/api?x=1"), Input::Url("http://localhost:8080/api?x=1".into()));
    }

    #[test]
    fn searches() {
        assert_eq!(classify("rust lifetimes"), Input::Search("rust lifetimes".into()));
        assert_eq!(classify("hello"), Input::Search("hello".into()));
        assert_eq!(classify("v1.2"), Input::Search("v1.2".into()));
        assert_eq!(
            Input::Search("a&b c".into()).to_url(),
            format!("{SEARCH_URL}a%26b+c")
        );
    }

    #[test]
    fn what_is_not_secure() {
        for url in ["http://example.com/", "http://example.com:8080", "http://192.168.1.1/", "http://a@b.example", "http://localhost.example/", "http://127.0.0.1.example/", "http://localhost@evil.example/", "http://[fe80::1]/"] {
            assert!(unencrypted(url), "{url}");
        }
        for url in ["https://example.com/", "http://localhost:3000/", "http://app.localhost/", "http://127.0.0.1/x", "http://[::1]:80/", "file:///x", "dim://history", "about:blank", ""] {
            assert!(!unencrypted(url), "{url}");
        }
    }

    #[test]
    fn display() {
        assert_eq!(display_url("https://www.rust-lang.org/"), "rust-lang.org");
        assert_eq!(display_url("data:text/html,hi"), "");
    }
}
