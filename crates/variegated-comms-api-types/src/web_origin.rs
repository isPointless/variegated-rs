//! Keeping other websites away from the machine.
//!
//! The machine has no password: whoever is on the home network may operate it, and that is
//! intended. But a browser on that network also runs the pages of every website its owner visits,
//! and without a check any of those could open a connection here and switch the machine on.
//! Browsers do tell where a page came from, in `Origin`. Programs that aren't a browser don't send
//! one, and don't need to: they aren't carrying out the wishes of a stranger's page.
//!
//! `Host` is checked too. A website can point its *own* name at the machine's address, after which
//! page and machine look like one and the same. The machine is only ever reached by its address or
//! by a name from the home network, so a name from the internet is refused.

/// Endings that only exist on home networks.
const HOME_ENDINGS: [&str; 6] = [".local", ".lan", ".home", ".internal", ".home.arpa", ".fritz.box"];

/// The value of a header in a raw request. `name` without the colon, in any case.
pub fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
    request
        .split("\r\n")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// Whether a request with these headers may be answered.
pub fn allowed(host: Option<&str>, origin: Option<&str>) -> bool {
    let host = host.map(without_port);
    if !host.is_none_or(is_home_name) {
        return false;
    }
    let Some(origin) = origin else { return true };
    // `null` is what a page without a place of its own sends, a file for example. No scheme in it,
    // so it ends here as well.
    let Some((_, origin)) = origin.split_once("://") else { return false };
    let origin = without_port(origin);
    // The page being worked on, on somebody's own computer.
    origin.eq_ignore_ascii_case("localhost")
        || host.is_some_and(|host| host.eq_ignore_ascii_case(origin))
}

fn without_port(host: &str) -> &str {
    // An IPv6 address has colons of its own, and stands between brackets.
    if host.starts_with('[') {
        return host.split_once(']').map_or(host, |(address, _)| address);
    }
    host.split_once(':').map_or(host, |(name, _)| name)
}

fn is_home_name(host: &str) -> bool {
    let ends_with = |ending: &str| {
        host.len()
            .checked_sub(ending.len())
            .and_then(|at| host.get(at..))
            .is_some_and(|end| end.eq_ignore_ascii_case(ending))
    };
    host.starts_with('[')
        || host.parse::<core::net::Ipv4Addr>().is_ok()
        || !host.contains('.')
        || HOME_ENDINGS.iter().any(|ending| ends_with(ending))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machines_own_page_is_let_in() {
        for (host, origin) in [
            ("192.168.1.40:8080", "http://192.168.1.40"),
            ("gs3.local:8080", "http://GS3.local"),
            ("gs3", "http://gs3"),
            ("192.168.1.40:8080", "http://localhost:5173"),
            ("[fe80::1]:8080", "http://[fe80::1]"),
        ] {
            assert!(allowed(Some(host), Some(origin)), "{host} {origin}");
        }
        // A program, not a browser.
        assert!(allowed(Some("192.168.1.40:8080"), None));
        assert!(allowed(None, None));
    }

    #[test]
    fn another_website_is_not() {
        for (host, origin) in [
            ("192.168.1.40:8080", "https://example.com"),
            ("192.168.1.40:8080", "http://192.168.1.40.example.com"),
            ("192.168.1.40:8080", "http://192.168.1.41"),
            ("192.168.1.40:8080", "null"),
            // Its own name pointed at the machine.
            ("rebind.example.com:8080", "http://rebind.example.com"),
            ("192.168.1.40.example.com", "http://192.168.1.40.example.com"),
        ] {
            assert!(!allowed(Some(host), Some(origin)), "{host} {origin}");
        }
        assert!(!allowed(Some("rebind.example.com"), None));
        assert!(!allowed(None, Some("http://192.168.1.40")));
    }

    #[test]
    fn headers_are_found_whatever_they_look_like() {
        let request = "GET / HTTP/1.1\r\nHOST: gs3:8080\r\nSec-WebSoc\u{212a}et-Key: no\r\nsec-websocket-key:  abc= \r\n\r\nOrigin: x";
        assert_eq!(header(request, "Host"), Some("gs3:8080"));
        assert_eq!(header(request, "Sec-WebSocket-Key"), Some("abc="));
        assert_eq!(header(request, "Origin"), None);
    }
}
