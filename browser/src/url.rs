//! Address bar parsing: real URLs stay URLs, everything else becomes a search.
//!
//! Rigel Browser never sends anything from this module. It only turns what the
//! person typed into either a direct URL or a DuckDuckGo search URL.

/// Privacy-friendly default search engine (plain HTTPS GET, no API key).
pub const SEARCH_PREFIX: &str = "https://duckduckgo.com/?q=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// A URL the person typed (or that we completed with https://).
    Direct(String),
    /// Search words, with the final search URL.
    Search { query: String, url: String },
}

impl Resolved {
    pub fn url(&self) -> &str {
        match self {
            Resolved::Direct(url) => url,
            Resolved::Search { url, .. } => url,
        }
    }
}

/// True for http:// and https:// URLs (the only URLs that use the network).
pub fn is_web_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// True for URLs that never need the network.
pub fn is_local_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("file://") || lower.starts_with("about:") || lower.starts_with("rigel:")
}

/// Percent-encode a search query (RFC 3986 unreserved characters stay).
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn search_resolved(query: &str) -> Resolved {
    Resolved::Search {
        query: query.to_string(),
        url: format!("{SEARCH_PREFIX}{}", percent_encode(query)),
    }
}

/// Turn address bar text into a URL or a search. `None` means nothing to do.
pub fn resolve_input(raw: &str) -> Option<Resolved> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();

    if lower == "about:blank" {
        return Some(Resolved::Direct("about:blank".to_string()));
    }
    for scheme in ["https://", "http://", "file://"] {
        if lower.starts_with(scheme) {
            let rest = &trimmed[scheme.len()..];
            if scheme == "file://" {
                if rest.is_empty() {
                    return None;
                }
                return Some(Resolved::Direct(trimmed.to_string()));
            }
            if rest.trim_matches('/').is_empty() {
                return None;
            }
            return Some(Resolved::Direct(trimmed.to_string()));
        }
    }

    // Words with spaces are always a search.
    if trimmed.chars().any(|c| c.is_whitespace()) {
        return Some(search_resolved(trimmed));
    }

    // Any other scheme-looking prefix (mailto:, javascript:, data:, ftp: ...)
    // is never run from the address bar; it becomes search words.
    if let Some((prefix, _)) = trimmed.split_once(':') {
        let scheme_like = prefix.len() >= 2
            && prefix.chars().all(|c| c.is_ascii_alphabetic())
            && !prefix.eq_ignore_ascii_case("localhost");
        if scheme_like {
            return Some(search_resolved(trimmed));
        }
    }

    if looks_like_host(trimmed) {
        return Some(Resolved::Direct(format!("https://{trimmed}")));
    }

    // Unknown schemes such as javascript:, data: or mailto: never run as URLs
    // from the address bar; they become search words instead.
    Some(search_resolved(trimmed))
}

/// Heuristic: does this single token look like host[:port][/path]?
pub fn looks_like_host(input: &str) -> bool {
    if input.contains("://") {
        return false;
    }
    let authority = input.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }
    let hostport = authority.rsplit('@').next().unwrap_or(authority);

    // IPv6 literal, for example [::1]:8080.
    if hostport.starts_with('[') {
        let Some(end) = hostport.find(']') else {
            return false;
        };
        if end <= 1 {
            return false;
        }
        let rest = &hostport[end + 1..];
        return rest.is_empty() || valid_port_suffix(rest);
    }

    let (host, port) = match hostport.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (hostport, None),
    };
    if let Some(port) = port {
        if port.is_empty() || port.len() > 5 || !port.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }

    let host = host.trim_end_matches('.');
    if host.is_empty() || host.starts_with('.') || host.contains("..") {
        return false;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }

    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() == 4
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 3
                && label.chars().all(|c| c.is_ascii_digit())
                && label.parse::<u16>().map(|n| n <= 255).unwrap_or(false)
        })
    {
        return true;
    }

    if labels.len() < 2 {
        return false;
    }
    let tld = labels[labels.len() - 1];
    if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

fn valid_port_suffix(rest: &str) -> bool {
    let Some(port) = rest.strip_prefix(':') else {
        return false;
    };
    !port.is_empty() && port.len() <= 5 && port.chars().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_control_input_is_ignored() {
        assert_eq!(resolve_input(""), None);
        assert_eq!(resolve_input("   \t "), None);
        assert_eq!(resolve_input("hello\nworld"), None);
    }

    #[test]
    fn plain_domain_gets_https() {
        assert_eq!(
            resolve_input("example.com"),
            Some(Resolved::Direct("https://example.com".to_string()))
        );
        assert_eq!(
            resolve_input("  example.com/path?x=1#top  "),
            Some(Resolved::Direct("https://example.com/path?x=1#top".to_string()))
        );
    }

    #[test]
    fn explicit_schemes_stay_untouched() {
        assert_eq!(
            resolve_input("https://example.com"),
            Some(Resolved::Direct("https://example.com".to_string()))
        );
        assert_eq!(
            resolve_input("http://example.com/a"),
            Some(Resolved::Direct("http://example.com/a".to_string()))
        );
        assert_eq!(
            resolve_input("file:///home/rigel/notes.txt"),
            Some(Resolved::Direct("file:///home/rigel/notes.txt".to_string()))
        );
        assert_eq!(resolve_input("https://"), None);
        assert_eq!(resolve_input("http:///"), None);
    }

    #[test]
    fn localhost_and_ip_addresses_are_hosts() {
        assert_eq!(
            resolve_input("localhost:8080"),
            Some(Resolved::Direct("https://localhost:8080".to_string()))
        );
        assert_eq!(
            resolve_input("127.0.0.1:3000/status"),
            Some(Resolved::Direct("https://127.0.0.1:3000/status".to_string()))
        );
        assert_eq!(
            resolve_input("[::1]:8080"),
            Some(Resolved::Direct("https://[::1]:8080".to_string()))
        );
    }

    #[test]
    fn words_become_a_duckduckgo_search() {
        let resolved = resolve_input("rust browser privacy").unwrap();
        assert_eq!(
            resolved,
            Resolved::Search {
                query: "rust browser privacy".to_string(),
                url: "https://duckduckgo.com/?q=rust%20browser%20privacy".to_string(),
            }
        );
        assert_eq!(resolved.url(), "https://duckduckgo.com/?q=rust%20browser%20privacy");
        assert!(matches!(resolve_input("rust"), Some(Resolved::Search { query, .. }) if query == "rust"));
    }

    #[test]
    fn single_words_and_unknown_schemes_search_instead_of_running() {
        for input in [
            "rust",
            "javascript:alert(1)",
            "data:text/html,<h1>x</h1>",
            "mailto:someone@example.com",
            "ftp://example.com/file",
            "not a url",
        ] {
            match resolve_input(input) {
                Some(Resolved::Search { query, url }) => {
                    assert_eq!(query, input);
                    assert!(url.starts_with(SEARCH_PREFIX));
                }
                other => panic!("{input:?} should search, got {other:?}"),
            }
        }
    }

    #[test]
    fn search_encoding_is_safe() {
        assert_eq!(percent_encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        let url = resolve_input("cats & dogs").unwrap().url().to_string();
        assert_eq!(url, "https://duckduckgo.com/?q=cats%20%26%20dogs");
    }

    #[test]
    fn host_heuristic_rejects_bad_inputs() {
        assert!(!looks_like_host("example"));
        assert!(!looks_like_host("example."));
        assert!(!looks_like_host("exa mple.com"));
        assert!(!looks_like_host("example.com:notaport"));
        assert!(!looks_like_host("999.1.1.1"));
        assert!(!looks_like_host("-bad.com"));
        assert!(looks_like_host("sub.example.co.uk"));
        assert!(looks_like_host("user@example.com"));
    }

    #[test]
    fn url_kind_helpers() {
        assert!(is_web_url("https://example.com"));
        assert!(is_web_url("HTTP://example.com"));
        assert!(!is_web_url("file:///etc/hosts"));
        assert!(!is_web_url("about:blank"));
        assert!(is_local_url("file:///tmp/x"));
        assert!(is_local_url("about:blank"));
        assert!(!is_local_url("https://example.com"));
    }
}
