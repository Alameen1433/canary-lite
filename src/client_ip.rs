//! Works out which address a request really came from.

use std::net::IpAddr;

use axum::http::HeaderMap;
use ipnet::IpNet;

/// Returns the client address, believing `X-Forwarded-For` only as far as
/// trusted proxies vouch for it.
///
/// Each proxy appends the address it received the request from, so entries are
/// read right to left, stopping at the first address that is not a trusted
/// proxy. Anything further left could have been made up by the client.
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: &[IpNet]) -> IpAddr {
    // A dual-stack socket reports IPv4 peers as `::ffff:1.2.3.4`, which would
    // never match an IPv4 range. `to_canonical` turns them back into IPv4.
    let mut ip = peer.to_canonical();
    let forwarded = headers
        .get_all("x-forwarded-for")
        .iter()
        .rev()
        .flat_map(|value| value.to_str().unwrap_or_default().rsplit(','));

    for entry in forwarded {
        if !trusted.iter().any(|net| net.contains(&ip)) {
            break;
        }
        let Ok(previous) = entry.trim().parse::<IpAddr>() else {
            break;
        };
        ip = previous.to_canonical();
    }
    ip
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resolves a request with one header per item in `forwarded`, trusting 10.0.0.0/8.
    fn resolve(peer: &str, forwarded: &[&str]) -> String {
        let mut headers = HeaderMap::new();
        for value in forwarded {
            headers.append("x-forwarded-for", value.parse().unwrap());
        }
        let trusted = ["10.0.0.0/8".parse().unwrap()];
        client_ip(peer.parse().unwrap(), &headers, &trusted).to_string()
    }

    #[test]
    fn header_from_an_untrusted_peer_is_ignored() {
        assert_eq!(resolve("203.0.113.7", &["198.51.100.1"]), "203.0.113.7");
    }

    #[test]
    fn trusted_proxy_reveals_the_client() {
        assert_eq!(resolve("10.0.0.1", &["198.51.100.1"]), "198.51.100.1");
    }

    #[test]
    fn entries_forged_by_the_client_are_ignored() {
        let forwarded = ["1.1.1.1, 198.51.100.1, 10.0.0.2"];
        assert_eq!(resolve("10.0.0.1", &forwarded), "198.51.100.1");
    }

    #[test]
    fn repeated_headers_are_read_as_one_list() {
        let forwarded = ["1.1.1.1", "198.51.100.1", "10.0.0.2"];
        assert_eq!(resolve("10.0.0.1", &forwarded), "198.51.100.1");
    }

    #[test]
    fn ipv4_mapped_addresses_match_ipv4_ranges() {
        let forwarded = ["::ffff:198.51.100.1, ::ffff:10.0.0.2"];
        assert_eq!(resolve("::ffff:10.0.0.1", &forwarded), "198.51.100.1");
    }

    #[test]
    fn malformed_or_missing_header_falls_back_to_the_last_known_address() {
        assert_eq!(resolve("10.0.0.1", &[]), "10.0.0.1");
        assert_eq!(resolve("10.0.0.1", &["198.51.100.1, junk"]), "10.0.0.1");
    }
}
