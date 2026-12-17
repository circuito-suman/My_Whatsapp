//! Navigation policy, host whitelisting, and leak-prevention guards.

use url::Url;

/// Decision for an intercepted webview navigation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationDecision {
    /// Allow the navigation inside the `WhatsApp` webview.
    Allow,
    /// Block internal navigation and open the URL in the system default browser.
    OpenExternal,
    /// Unconditionally block the navigation (e.g., `file://`, `qrc://`, `javascript:`, `data:`).
    Block,
}

/// Checks whether `host` belongs to a trusted `WhatsApp` production domain.
///
/// Mirrors `WebPage::isTrustedHost` while normalizing ASCII case and rejecting
/// empty hosts, trailing/leading anomalies, userinfo-style `@`, or lookalike suffixes.
#[must_use]
pub fn is_trusted_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }

    // Strip a single optional trailing DNS root dot; reject consecutive dots or ports/paths.
    let normalized = trimmed
        .strip_suffix('.')
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    if normalized.is_empty()
        || normalized.contains('@')
        || normalized.contains('/')
        || normalized.contains('\\')
        || normalized.contains(':')
        || normalized.contains("..")
        || normalized.starts_with('.')
    {
        return false;
    }

    matches!(
        normalized.as_str(),
        "web.whatsapp.com"
            | "whatsapp.com"
            | "whatsapp.net"
            | "static.whatsapp.net"
            | "mmg.whatsapp.net"
            | "pps.whatsapp.net"
    ) || normalized.ends_with(".whatsapp.com")
        || normalized.ends_with(".whatsapp.net")
}

/// Evaluates whether a navigation request to `raw_url` should be allowed,
/// opened externally, or blocked.
///
/// - `file://`, `qrc://`, `javascript:`, `data:`, `vbscript:` are always blocked.
/// - `wa-media://` and `about:blank` are allowed internally.
/// - `https://` to a trusted `WhatsApp` host is allowed (`http://` is upgraded/blocked for untrusted).
/// - Untrusted `http://` / `https://` links clicked or navigating the main frame
///   are routed to the external browser (`NavigationDecision::OpenExternal`).
#[must_use]
pub fn evaluate_navigation(
    raw_url: &str,
    is_link_clicked: bool,
    is_main_frame: bool,
) -> NavigationDecision {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return NavigationDecision::Block;
    }

    let Ok(parsed) = Url::parse(trimmed) else {
        return NavigationDecision::Block;
    };

    let scheme = parsed.scheme();
    if matches!(scheme, "file" | "qrc" | "javascript" | "data" | "vbscript") {
        return NavigationDecision::Block;
    }

    if scheme == "wa-media" || trimmed.eq_ignore_ascii_case("about:blank") {
        return NavigationDecision::Allow;
    }

    // Reject URLs embedding credentials (`https://user@web.whatsapp.com`)
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return NavigationDecision::Block;
    }

    let host = parsed.host_str().unwrap_or("");
    if !matches!(scheme, "https" | "http") {
        return NavigationDecision::Block;
    }

    if is_link_clicked || is_main_frame {
        if scheme == "https" && is_trusted_host(host) {
            return NavigationDecision::Allow;
        }
        return NavigationDecision::OpenExternal;
    }

    if scheme == "https" && is_trusted_host(host) {
        NavigationDecision::Allow
    } else {
        NavigationDecision::Block
    }
}

/// Checks whether a popout window URL is trusted `WhatsApp` content or should be
/// offloaded externally.
#[must_use]
pub fn is_trusted_popout_url(raw_url: &str) -> bool {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        return true;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.host_str().is_some_and(is_trusted_host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_hosts_match_original_and_reject_lookalikes() {
        assert!(is_trusted_host("web.whatsapp.com"));
        assert!(is_trusted_host("whatsapp.com"));
        assert!(is_trusted_host("static.whatsapp.net"));
        assert!(is_trusted_host("mmg.whatsapp.net"));
        assert!(is_trusted_host("pps.whatsapp.net"));
        assert!(is_trusted_host("WEB.WHATSAPP.COM"));

        assert!(!is_trusted_host("evil.com"));
        assert!(!is_trusted_host("google.com"));
        assert!(!is_trusted_host("web.whatsapp.com.attacker.com"));
        assert!(!is_trusted_host("fake-whatsapp.com"));
        assert!(!is_trusted_host("whatsapp.com.phishing.net"));
        assert!(!is_trusted_host(""));
        assert!(!is_trusted_host("attacker@web.whatsapp.com"));
    }

    #[test]
    fn navigation_blocks_dangerous_schemes_and_routes_external() {
        assert_eq!(
            evaluate_navigation("https://web.whatsapp.com/", false, true),
            NavigationDecision::Allow
        );
        assert_eq!(
            evaluate_navigation("wa-media://play", false, false),
            NavigationDecision::Allow
        );
        assert_eq!(
            evaluate_navigation("file:///etc/passwd", false, true),
            NavigationDecision::Block
        );
        assert_eq!(
            evaluate_navigation("qrc:///index.html", false, true),
            NavigationDecision::Block
        );
        assert_eq!(
            evaluate_navigation("javascript:alert(1)", true, true),
            NavigationDecision::Block
        );
        assert_eq!(
            evaluate_navigation("data:text/html,<script>alert(1)</script>", false, true),
            NavigationDecision::Block
        );
        assert_eq!(
            evaluate_navigation("https://google.com/search", true, true),
            NavigationDecision::OpenExternal
        );
        assert_eq!(
            evaluate_navigation("https://user@web.whatsapp.com/", false, true),
            NavigationDecision::Block
        );
    }
}
