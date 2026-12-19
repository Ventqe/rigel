//! Simple, tested third-party tracker blocking.
//!
//! A request is blocked only when BOTH are true:
//!   1. its host is on the small built-in tracker list below, and
//!   2. it is third-party (a different site than the page the person opened).
//!
//! This is intentionally small and readable. It is not a full ad blocker and
//! makes no claim to stop every tracker. It never blocks the first-party site
//! or its own resources.

/// Known tracker, ad and analytics host suffixes (lowercase).
pub const TRACKER_DOMAINS: &[&str] = &[
    "google-analytics.com",
    "googletagmanager.com",
    "googlesyndication.com",
    "googleadservices.com",
    "doubleclick.net",
    "adservice.google.com",
    "connect.facebook.net",
    "facebook.net",
    "scorecardresearch.com",
    "quantserve.com",
    "moatads.com",
    "hotjar.com",
    "mixpanel.com",
    "segment.io",
    "segment.com",
    "amplitude.com",
    "criteo.com",
    "taboola.com",
    "outbrain.com",
    "adnxs.com",
    "adsrvr.org",
    "pubmatic.com",
    "rubiconproject.com",
    "bat.bing.com",
    "clarity.ms",
    "newrelic.com",
    "bugsnag.com",
    "sentry.io",
];

/// Two-label public suffixes treated as one site (keeps co.uk sites together).
const TWO_LABEL_SUFFIXES: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "com.au", "net.au", "org.au", "co.jp", "ne.jp",
    "com.br", "com.cn", "co.nz", "co.za", "com.mx", "co.in", "com.tr", "com.sg", "co.kr",
    "co.il", "com.ar", "com.tw", "com.hk",
];

/// Lowercase host of an http(s) URL, without port, userinfo or trailing dot.
pub fn host_of(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let host = if hostport.starts_with('[') {
        // IPv6 literal.
        let end = hostport.find(']')?;
        hostport[..=end].to_string()
    } else {
        hostport.split(':').next().unwrap_or("").to_string()
    };
    let host = host.trim_end_matches('.').to_string();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

fn is_ip_literal(host: &str) -> bool {
    if host.starts_with('[') {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() == 4
        && labels
            .iter()
            .all(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_digit()))
}

/// Registrable site key: last two labels, or last three for two-label suffixes.
pub fn site_key(host: &str) -> String {
    if is_ip_literal(host) {
        return host.to_string();
    }
    let labels: Vec<&str> = host.split('.').filter(|label| !label.is_empty()).collect();
    if labels.len() <= 2 {
        return labels.join(".");
    }
    let last_two = format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]);
    if TWO_LABEL_SUFFIXES.contains(&last_two.as_str()) {
        format!(
            "{}.{}",
            labels[labels.len() - 3],
            last_two
        )
    } else {
        last_two
    }
}

/// True when both hosts belong to the same site.
pub fn same_site(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_end_matches('.'), b.trim_end_matches('.'));
    a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"))
}

/// True when the host is on the built-in tracker list.
pub fn is_tracker_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    TRACKER_DOMAINS
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

/// Decide whether a subresource request should be blocked.
///
/// `top_url` is the page the person opened. Requests that are not http(s),
/// requests for the same site as the page, and hosts not on the tracker list
/// are never blocked.
pub fn should_block(request_url: &str, top_url: &str) -> bool {
    let Some(host) = host_of(request_url) else {
        return false;
    };
    if !is_tracker_host(&host) {
        return false;
    }
    match host_of(top_url) {
        Some(top_host) => {
            if same_site(&host, &top_host) {
                return false;
            }
            // Keep the site key helper covered by real use: same key is same site.
            site_key(&host) != site_key(&top_host)
        }
        // No web page (local home/offline page): the listed tracker is blocked.
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hosts() {
        assert_eq!(host_of("https://Example.COM:8443/a?b").as_deref(), Some("example.com"));
        assert_eq!(host_of("http://user:pw@sub.example.com/x").as_deref(), Some("sub.example.com"));
        assert_eq!(host_of("https://example.com./").as_deref(), Some("example.com"));
        assert_eq!(host_of("file:///etc/hosts"), None);
        assert_eq!(host_of("about:blank"), None);
        assert_eq!(host_of("not a url"), None);
    }

    #[test]
    fn blocks_listed_third_party_trackers() {
        let top = "https://example.com/article";
        assert!(should_block("https://www.google-analytics.com/g/collect?v=1", top));
        assert!(should_block("https://stats.g.doubleclick.net/dc.js", top));
        assert!(should_block("https://connect.facebook.net/en_US/sdk.js", top));
        assert!(should_block("https://static.hotjar.com/c/hotjar.js", top));
        assert!(should_block("http://bat.bing.com/action/0", top));
        assert!(should_block("https://cdn.segment.com/analytics.js", top));
    }

    #[test]
    fn allows_normal_first_party_and_cdn_requests() {
        let top = "https://example.com/page";
        assert!(!should_block("https://example.com/app.js", top));
        assert!(!should_block("https://static.example.com/style.css", top));
        assert!(!should_block("https://cdn.jsdelivr.net/npm/x.js", top));
        assert!(!should_block("https://fonts.gstatic.com/font.woff2", top));
        assert!(!should_block("https://upload.wikimedia.org/a.png", top));
        assert!(!should_block("https://api.github.com/user", top));
    }

    #[test]
    fn does_not_block_same_site_tracker_named_hosts() {
        // A site that embeds analytics under its own domain is first-party.
        assert!(!should_block("https://analytics.example.com/app.js", "https://example.com/"));
        assert!(!should_block("https://news.bbc.co.uk/a.js", "https://www.bbc.co.uk/news"));
        assert!(!should_block("https://example.com/tracker.js", "https://example.com/"));
    }

    #[test]
    fn same_site_handles_subdomains_and_two_label_suffixes() {
        assert!(same_site("example.com", "www.example.com"));
        assert!(same_site("www.example.com", "example.com"));
        assert!(!same_site("example.com", "notexample.com"));
        assert_eq!(site_key("www.example.co.uk"), "example.co.uk");
        assert_eq!(site_key("a.b.example.com"), "example.com");
        assert_eq!(site_key("127.0.0.1"), "127.0.0.1");
        assert_ne!(site_key("example.co.uk"), site_key("other.co.uk"));
    }

    #[test]
    fn suffix_match_is_not_partial_label_match() {
        assert!(is_tracker_host("doubleclick.net"));
        assert!(is_tracker_host("stats.g.doubleclick.net"));
        assert!(!is_tracker_host("notdoubleclick.net"));
        assert!(!is_tracker_host("doubleclick.net.evil.test"));
        assert!(!should_block("https://notdoubleclick.net/x.js", "https://example.com/"));
    }

    #[test]
    fn local_and_non_http_requests_are_never_blocked() {
        assert!(!should_block("file:///home/rigel/x.js", "https://example.com/"));
        assert!(!should_block("about:blank", "https://example.com/"));
        // A local page has no site of its own: listed trackers stay blocked.
        assert!(should_block("https://www.google-analytics.com/x.js", "rigel://home"));
        assert!(should_block("https://www.google-analytics.com/x.js", ""));
    }

    #[test]
    fn case_and_port_do_not_bypass_the_list() {
        let top = "https://Example.com";
        assert!(should_block("https://WWW.GOOGLE-ANALYTICS.COM:443/g/collect", top));
        assert!(should_block("https://doubleclick.net:80/ad", top));
    }
}
