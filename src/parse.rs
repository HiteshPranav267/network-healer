//! Readers for what each operating system prints. All are plain functions on
//! text, so every OS's format is tested wherever `cargo test` runs.

// Each OS calls only its own readers; all of them are tested everywhere.
#![allow(dead_code)]

use crate::net;
use std::net::Ipv4Addr;

/// The connection this laptop uses to reach the internet.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub iface: String,
    pub address: Ipv4Addr,
    pub prefix: u8,
    pub gateway: Ipv4Addr,
    pub mac: Option<String>,
    pub dns: Vec<Ipv4Addr>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub enum Reach {
    /// The system heard from it just now.
    Confirmed,
    /// Known, but not confirmed recently (or the OS does not say).
    Remembered,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Neighbour {
    pub ip: Ipv4Addr,
    pub mac: String,
    pub reach: Reach,
}

/// `AA-BB-..`, `aa:bb:..` or macOS's `a:b:..` to `aa:bb:cc:dd:ee:ff`.
/// Broadcast, multicast and all-zero addresses are not devices.
pub fn normal_mac(s: &str) -> Option<String> {
    let parts: Vec<&str> = s.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut b = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 2 {
            return None;
        }
        b[i] = u8::from_str_radix(p, 16).ok()?;
    }
    if b == [0; 6] || b[0] & 1 != 0 {
        return None;
    }
    Some(b.map(|x| format!("{x:02x}")).join(":"))
}

fn ip(s: &str) -> Option<Ipv4Addr> {
    s.parse().ok()
}

// ---- Windows ----

/// `route print -4`. Only the numeric columns are used, so the language of
/// Windows does not matter. Returns (address, prefix, gateway) of the private
/// default route with the lowest metric.
pub fn windows_routes(text: &str, want: Option<Ipv4Addr>) -> Option<(Ipv4Addr, u8, Ipv4Addr)> {
    let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split_whitespace().collect()).collect();
    let (_, gateway, own) = rows
        .iter()
        .filter(|r| r.len() == 5 && r[0] == "0.0.0.0" && r[1] == "0.0.0.0")
        .filter_map(|r| Some((r[4].parse::<u32>().ok()?, ip(r[2])?, ip(r[3])?)))
        .filter(|&(_, _, own)| net::is_private(own) && want.is_none_or(|w| w == own))
        .min_by_key(|&(metric, _, _)| metric)?;
    // The on-link row for our subnet: destination, mask, "On-link", our
    // address, metric. "On-link" is translated and may be two words.
    let prefix = rows
        .iter()
        .filter(|r| r.len() >= 5 && r[r.len() - 2].parse() == Ok(own))
        .filter_map(|r| Some((ip(r[0])?, net::prefix_of(ip(r[1])?)?)))
        .filter(|&(dest, p)| (8..=30).contains(&p) && dest != Ipv4Addr::UNSPECIFIED && net::same_subnet(dest, own, p))
        .map(|(_, p)| p)
        .max()?;
    Some((own, prefix, gateway))
}

/// `ipconfig /all`: the MAC and IPv4 DNS servers of the adapter holding `own`.
pub fn windows_ipconfig(text: &str, own: Ipv4Addr) -> (Option<String>, Vec<Ipv4Addr>) {
    let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
    for line in text.lines() {
        if !line.trim().is_empty() && !line.starts_with(' ') {
            blocks.push(Vec::new());
        }
        blocks.last_mut().unwrap().push(line);
    }
    let has_own = |b: &&Vec<&str>| b.iter().any(|l| l.split([' ', ':', '(']).any(|w| ip(w) == Some(own)));
    let Some(block) = blocks.iter().find(has_own) else {
        return (None, Vec::new());
    };
    let mac = block
        .iter()
        .filter_map(|l| l.split_whitespace().last())
        .filter(|w| w.len() == 17 && w.contains('-'))
        .find_map(normal_mac);
    let mut dns = Vec::new();
    let mut in_dns = false;
    for line in block {
        // "   DNS Servers . . . : 192.168.1.1" then bare indented addresses.
        let (label, value) = match line.split_once(" : ") {
            Some((l, v)) => (l, v.trim()),
            None => ("", line.trim()),
        };
        if !label.is_empty() {
            in_dns = label.contains("DNS") && (ip(value).is_some() || value.contains(':'));
        }
        if in_dns {
            dns.extend(ip(value));
        }
    }
    (mac, dns)
}

/// Lines of "address mac State" from PowerShell's `Get-NetNeighbor`. The state
/// names are an enum, so they are English on every Windows.
pub fn windows_netneighbor(text: &str) -> Vec<Neighbour> {
    text.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (addr, mac, state) = (ip(w.next()?)?, normal_mac(w.next()?)?, w.next()?);
            let reach = match state {
                "Reachable" | "Delay" | "Probe" | "Permanent" => Reach::Confirmed,
                "Stale" => Reach::Remembered,
                _ => return None, // Unreachable, Incomplete
            };
            Some(Neighbour { ip: addr, mac, reach })
        })
        .collect()
}

// ---- Any OS with `arp` ----

/// `arp -a` (Windows) and `arp -an` (macOS, BSD). Neither says how fresh an
/// entry is, so all are only "remembered".
pub fn arp(text: &str) -> Vec<Neighbour> {
    text.lines()
        .filter_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let addr = words.iter().find_map(|w| ip(w.trim_matches(['(', ')'])))?;
            let mac = words.iter().find_map(|w| normal_mac(w))?;
            Some(Neighbour { ip: addr, mac, reach: Reach::Remembered })
        })
        .collect()
}

// ---- Linux ----

fn after<'a>(words: &[&'a str], key: &str) -> Option<&'a str> {
    words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1)).copied()
}

/// `ip -4 route show default`: (gateway, interface), lowest metric first.
pub fn linux_default(text: &str) -> Vec<(Ipv4Addr, String)> {
    let mut found: Vec<(u32, Ipv4Addr, String)> = text
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w.first() == Some(&"default")).then_some(())?;
            let metric = after(&w, "metric").and_then(|m| m.parse().ok()).unwrap_or(0);
            Some((metric, ip(after(&w, "via")?)?, after(&w, "dev")?.to_string()))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|(_, g, d)| (g, d)).collect()
}

/// `ip addr show dev X`: (address, prefix, mac).
pub fn linux_addr(text: &str) -> Option<(Ipv4Addr, u8, Option<String>)> {
    let mut mac = None;
    let mut found = None;
    for l in text.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        if let Some(m) = after(&w, "link/ether") {
            mac = normal_mac(m);
        }
        if found.is_none()
            && let Some((a, p)) = after(&w, "inet").and_then(|c| c.split_once('/'))
        {
            found = ip(a).zip(p.parse().ok());
        }
    }
    found.map(|(a, p)| (a, p, mac))
}

/// `ip -4 neigh show dev X`.
pub fn linux_neigh(text: &str) -> Vec<Neighbour> {
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let addr = ip(w.first()?)?;
            let mac = normal_mac(after(&w, "lladdr")?)?;
            let reach = match *w.last()? {
                "REACHABLE" | "DELAY" | "PROBE" | "PERMANENT" => Reach::Confirmed,
                "STALE" => Reach::Remembered,
                _ => return None, // FAILED, INCOMPLETE
            };
            Some(Neighbour { ip: addr, mac, reach })
        })
        .collect()
}

/// `/etc/resolv.conf`.
pub fn resolv_conf(text: &str) -> Vec<Ipv4Addr> {
    text.lines().filter_map(|l| l.trim().strip_prefix("nameserver")).filter_map(|v| ip(v.trim())).collect()
}

// ---- macOS ----

/// `route -n get default`: (gateway, interface).
pub fn mac_route(text: &str) -> Option<(Ipv4Addr, String)> {
    let field = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)).map(str::trim);
    Some((ip(field("gateway:")?)?, field("interface:")?.to_string()))
}

/// `ifconfig X`: (address, prefix, mac). The netmask is printed in hex.
pub fn mac_ifconfig(text: &str) -> Option<(Ipv4Addr, u8, Option<String>)> {
    let mut mac = None;
    let mut found = None;
    for l in text.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        if let Some(m) = after(&w, "ether") {
            mac = normal_mac(m);
        }
        if found.is_none()
            && let (Some(a), Some(m)) = (after(&w, "inet"), after(&w, "netmask"))
            && let Some(bits) = m.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok())
        {
            found = ip(a).zip(net::prefix_of(Ipv4Addr::from(bits)));
        }
    }
    found.map(|(a, p)| (a, p, mac))
}

// ---- no address handed out ----

/// The first address a machine gave itself (169.254/16, RFC 3927) in the
/// output of `ipconfig`, `ifconfig` or `ip addr`.
pub fn self_assigned(text: &str) -> Option<Ipv4Addr> {
    text.split([' ', '\t', '\r', '\n', '/', '(', ':'])
        .filter_map(ip)
        .find(|a| a.is_link_local() && a.octets()[3] != 255)
}

// ---- ping ----

/// The round trip from one `ping -c 1` on Linux or macOS: "time=1.23 ms".
pub fn unix_ping_ms(text: &str) -> Option<f64> {
    let rest = text.split_once("time=")?.1;
    rest.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // All addresses and names below are invented (MACs from RFC 7042's
    // documentation block 00:00:5e:00:53:xx).
    fn a(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn macs() {
        assert_eq!(normal_mac("00-00-5E-00-53-0A").unwrap(), "00:00:5e:00:53:0a");
        assert_eq!(normal_mac("0:0:5e:0:53:1").unwrap(), "00:00:5e:00:53:01");
        for bad in ["ff-ff-ff-ff-ff-ff", "01-00-5e-00-00-fb", "00:00:00:00:00:00", "(incomplete)", "fe80::1"] {
            assert_eq!(normal_mac(bad), None, "{bad}");
        }
    }

    const ROUTES: &str = "\
===========================================================================
IPv4 Route Table
===========================================================================
Active Routes:
Network Destination        Netmask          Gateway       Interface  Metric
          0.0.0.0          0.0.0.0      192.168.1.1     192.168.1.23     35
          0.0.0.0          0.0.0.0         10.9.0.1         10.9.0.2    500
        127.0.0.0        255.0.0.0         On-link         127.0.0.1    331
      192.168.1.0    255.255.255.0         On-link      192.168.1.23    291
     192.168.1.23  255.255.255.255         On-link      192.168.1.23    291
    192.168.1.255  255.255.255.255         On-link      192.168.1.23    291
        224.0.0.0        240.0.0.0         On-link      192.168.1.23    291
===========================================================================
";

    #[test]
    fn route_print() {
        assert_eq!(windows_routes(ROUTES, None), Some((a("192.168.1.23"), 24, a("192.168.1.1"))));
        // French Windows writes "On-link" as two words.
        let fr = ROUTES.replace("On-link", "En liaison");
        assert_eq!(windows_routes(&fr, None), windows_routes(ROUTES, None));
        // A default route from a public address is never chosen.
        let public = "  0.0.0.0  0.0.0.0  203.0.113.1  203.0.113.9  10\n";
        assert_eq!(windows_routes(public, None), None);
    }

    #[test]
    fn ipconfig() {
        let text = "\
Windows IP Configuration

   Host Name . . . . . . . . . . . . : demo

Ethernet adapter Ethernet:

   Physical Address. . . . . . . . . : 00-00-5E-00-53-99

Wireless LAN adapter Wi-Fi:

   Connection-specific DNS Suffix  . : lan
   Physical Address. . . . . . . . . : 00-00-5E-00-53-17
   IPv4 Address. . . . . . . . . . . : 192.168.1.23(Preferred)
   Default Gateway . . . . . . . . . : 192.168.1.1
   DNS Servers . . . . . . . . . . . : fe80::1%7
                                       192.168.1.1
                                       9.9.9.9
   NetBIOS over Tcpip. . . . . . . . : Enabled
";
        let (mac, dns) = windows_ipconfig(text, a("192.168.1.23"));
        assert_eq!(mac.as_deref(), Some("00:00:5e:00:53:17"));
        assert_eq!(dns, [a("192.168.1.1"), a("9.9.9.9")]);
        assert_eq!(windows_ipconfig(text, a("192.168.1.24")), (None, vec![]));
    }

    #[test]
    fn neighbours_windows() {
        let text = "192.168.1.1 00-00-5E-00-53-01 Reachable\r\n\
                    192.168.1.40 00-00-5E-00-53-40 Stale\r\n\
                    192.168.1.41 00-00-00-00-00-00 Unreachable\r\n\
                    192.168.1.255 FF-FF-FF-FF-FF-FF Permanent\r\n";
        let n = windows_netneighbor(text);
        assert_eq!(n.len(), 2);
        assert_eq!((n[0].reach, n[1].reach), (Reach::Confirmed, Reach::Remembered));

        let arp_a = "
Interface: 192.168.1.23 --- 0x7
  Internet Address      Physical Address      Type
  192.168.1.1           00-00-5e-00-53-01     dynamic
  192.168.1.255         ff-ff-ff-ff-ff-ff     static
  224.0.0.251           01-00-5e-00-00-fb     static
";
        let n = arp(arp_a);
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].ip, n[0].mac.as_str()), (a("192.168.1.1"), "00:00:5e:00:53:01"));
    }

    #[test]
    fn neighbours_macos() {
        let text = "? (192.168.1.1) at 0:0:5e:0:53:1 on en0 ifscope [ethernet]\n\
                    ? (192.168.1.9) at (incomplete) on en0 ifscope [ethernet]\n";
        let n = arp(text);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].mac, "00:00:5e:00:53:01");
    }

    #[test]
    fn macos_link() {
        let r = "   route to: default\n    gateway: 192.168.1.1\n  interface: en0\n";
        assert_eq!(mac_route(r), Some((a("192.168.1.1"), "en0".into())));
        let i = "en0: flags=8863<UP> mtu 1500\n\tether 00:00:5e:00:53:17\n\tinet6 fe80::1%en0 prefixlen 64\n\tinet 192.168.1.23 netmask 0xffffff00 broadcast 192.168.1.255\n";
        assert_eq!(mac_ifconfig(i), Some((a("192.168.1.23"), 24, Some("00:00:5e:00:53:17".into()))));
    }

    #[test]
    fn linux() {
        let r = "default via 10.0.0.1 dev eth1 metric 700\ndefault via 192.168.1.1 dev wlan0 proto dhcp metric 600\n";
        assert_eq!(linux_default(r)[0], (a("192.168.1.1"), "wlan0".to_string()));
        let ad = "3: wlan0: <UP> mtu 1500\n    link/ether 00:00:5e:00:53:17 brd ff:ff:ff:ff:ff:ff\n    inet 192.168.1.23/24 brd 192.168.1.255 scope global wlan0\n";
        assert_eq!(linux_addr(ad), Some((a("192.168.1.23"), 24, Some("00:00:5e:00:53:17".into()))));
        let n = "192.168.1.1 lladdr 00:00:5e:00:53:01 REACHABLE\n192.168.1.7 lladdr 00:00:5e:00:53:07 STALE\n192.168.1.8 FAILED\n";
        let n = linux_neigh(n);
        assert_eq!(n.len(), 2);
        assert_eq!(n[1].reach, Reach::Remembered);
        assert_eq!(resolv_conf("# x\nnameserver 192.168.1.1\nnameserver ::1\nsearch lan\n"), [a("192.168.1.1")]);
    }

    #[test]
    fn a_self_given_address() {
        let windows = "   Autoconfiguration IPv4 Address. . : 169.254.7.9(Preferred)\r\n";
        assert_eq!(self_assigned(windows), Some(a("169.254.7.9")));
        assert_eq!(self_assigned("inet 169.254.3.4/16 brd 169.254.255.255"), Some(a("169.254.3.4")));
        assert_eq!(self_assigned("brd 169.254.255.255 inet 192.168.1.23/24"), None);
    }

    #[test]
    fn ping_time() {
        assert_eq!(unix_ping_ms("64 bytes from 192.168.1.1: icmp_seq=1 ttl=64 time=2.31 ms"), Some(2.31));
        assert_eq!(unix_ping_ms("1 packets transmitted, 0 received, 100% packet loss, time 0ms"), None);
    }
}
