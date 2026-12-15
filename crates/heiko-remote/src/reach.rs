//! How a phone reaches an address, in words: over Tailscale, or on the
//! local network.

/// How a phone reaches `ip`, in words, for the paired screen and the
/// address list: Tailscale's ranges, or a private IPv4 range on the
/// local network. Anything that is not an IP address (a host name, even
/// one whose labels are numbers) says nothing.
pub fn reach(ip: &str) -> Option<&'static str> {
    let ip = ip.trim_start_matches('[').trim_end_matches(']');
    match ip.parse::<std::net::IpAddr>().ok()? {
        std::net::IpAddr::V4(v4) => match v4.octets() {
            // Tailscale's CGNAT range, 100.64.0.0/10.
            [100, 64..=127, ..] => Some("over Tailscale"),
            [10, ..] | [172, 16..=31, ..] | [192, 168, ..] => {
                Some("on your network")
            }
            _ => None,
        },
        // Tailscale's IPv6 range, fd7a:115c:a1e0::/48.
        std::net::IpAddr::V6(v6) => (v6.segments()[..3]
            == [0xfd7a, 0x115c, 0xa1e0])
        .then_some("over Tailscale"),
    }
}
