//! Address arithmetic and the rule about what may be scanned.

use std::net::Ipv4Addr;

/// The smallest prefix we sweep: a /22 is 1022 hosts.
pub const WIDEST_SCAN: u8 = 22;

/// RFC 1918 private ranges and RFC 3927 link-local. Everything else is refused.
pub fn is_private(a: Ipv4Addr) -> bool {
    a.is_private() || a.is_link_local()
}

pub fn mask(prefix: u8) -> u32 {
    if prefix == 0 { 0 } else { u32::MAX << (32 - prefix.min(32)) }
}

/// Prefix length of a netmask, or None if the ones are not contiguous.
pub fn prefix_of(netmask: Ipv4Addr) -> Option<u8> {
    let m = u32::from(netmask);
    let p = m.leading_ones() as u8;
    (mask(p) == m).then_some(p)
}

pub fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, prefix: u8) -> bool {
    u32::from(a) & mask(prefix) == u32::from(b) & mask(prefix)
}

/// The addresses to sweep around `own`, and the prefix actually used.
/// Returns None for a public address or a link with no room for neighbours.
pub fn scan_targets(own: Ipv4Addr, prefix: u8) -> Option<(Vec<Ipv4Addr>, u8)> {
    if !is_private(own) || prefix > 30 {
        return None;
    }
    let used = prefix.max(WIDEST_SCAN);
    let base = u32::from(own) & mask(used);
    let last = base | !mask(used);
    let hosts: Vec<Ipv4Addr> = (base + 1..last)
        .map(Ipv4Addr::from)
        .filter(|&a| a != own && is_private(a))
        .collect();
    Some((hosts, used))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn private_ranges() {
        for a in ["10.0.0.1", "10.255.255.254", "172.16.0.1", "172.31.255.1", "192.168.0.1", "169.254.3.3"] {
            assert!(is_private(ip(a)), "{a}");
        }
        // Includes the carrier-grade NAT range that VPNs such as Tailscale use.
        for a in ["8.8.8.8", "1.1.1.1", "172.15.0.1", "172.32.0.1", "192.169.0.1", "100.64.0.1", "224.0.0.251", "127.0.0.1"] {
            assert!(!is_private(ip(a)), "{a}");
        }
    }

    #[test]
    fn masks() {
        assert_eq!(prefix_of(ip("255.255.255.0")), Some(24));
        assert_eq!(prefix_of(ip("255.255.240.0")), Some(20));
        assert_eq!(prefix_of(ip("255.0.255.0")), None);
        assert!(same_subnet(ip("192.168.1.9"), ip("192.168.1.200"), 24));
        assert!(!same_subnet(ip("192.168.1.9"), ip("192.168.2.9"), 24));
    }

    #[test]
    fn scan_is_bounded_and_private() {
        let (h, p) = scan_targets(ip("192.168.1.23"), 24).unwrap();
        assert_eq!((h.len(), p), (253, 24)); // 254 hosts less this laptop
        assert!(!h.contains(&ip("192.168.1.23")));
        let (h, p) = scan_targets(ip("10.4.5.6"), 8).unwrap();
        assert_eq!((h.len(), p), (1021, 22));
        assert!(h.iter().all(|&a| same_subnet(a, ip("10.4.5.6"), 22)));
        assert!(scan_targets(ip("8.8.8.8"), 24).is_none());
        assert!(scan_targets(ip("192.168.1.2"), 32).is_none());
    }
}
