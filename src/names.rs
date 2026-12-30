//! What devices are willing to call themselves: reverse DNS, mDNS, NetBIOS
//! (RFC 1002) and SSDP (UPnP). Names are whatever the device says, so they are
//! cleaned here and only ever shown as text.

use crate::{dns, net};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_millis(700);

pub fn clean(name: &str) -> Option<String> {
    let s: String = name
        .chars()
        // Control characters, and the ones that reorder text on screen.
        .filter(|&c| {
            !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(63)
        .collect();
    let s = s.trim().trim_end_matches('.').trim();
    (!s.is_empty()).then(|| s.to_string())
}

pub fn reverse_dns(ip: Ipv4Addr, server: Ipv4Addr) -> Option<String> {
    let (reply, _) = dns::ask((server, 53).into(), &dns::reverse_name(ip), dns::PTR, WAIT)?;
    clean(&reply.ptr?)
}

/// Ask the device itself, on the mDNS port, what its address is called.
pub fn mdns(ip: Ipv4Addr) -> Option<String> {
    let (reply, _) = dns::ask((ip, 5353).into(), &dns::reverse_name(ip), dns::PTR, WAIT)?;
    clean(reply.ptr?.trim_end_matches(".local"))
}

/// NetBIOS "node status" for the name "*".
pub fn netbios_query(id: u16) -> Vec<u8> {
    let mut p = Vec::new();
    for field in [id, 0, 1, 0, 0, 0] {
        p.extend_from_slice(&field.to_be_bytes());
    }
    // "*" plus 15 zero bytes, each half-byte written as a letter from 'A'.
    p.push(32);
    p.extend_from_slice(b"CKAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
    p.extend_from_slice(&[0, 0, 0x21, 0, 1]);
    p
}

/// The computer name: the first unique entry with suffix 0x00.
pub fn netbios_name(p: &[u8]) -> Option<String> {
    // header 12, name 34, type 2, class 2, ttl 4, length 2, then the count.
    let count = *p.get(56)? as usize;
    (0..count).find_map(|i| {
        let e = p.get(57 + i * 18..57 + (i + 1) * 18)?;
        let group = e[16] & 0x80 != 0;
        (e[15] == 0 && !group).then(|| clean(String::from_utf8_lossy(&e[..15]).trim_end()))?
    })
}

pub fn netbios(ip: Ipv4Addr) -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_read_timeout(Some(WAIT)).ok()?;
    socket.send_to(&netbios_query(dns::new_id()), (ip, 137)).ok()?;
    let mut buf = [0u8; 1024];
    let (n, from) = socket.recv_from(&mut buf).ok()?;
    (from.ip() == ip).then(|| netbios_name(&buf[..n]))?
}

/// The LOCATION header of an SSDP reply, only if it points back at the device
/// that sent it: (port, path). Anything else could send us anywhere.
pub fn ssdp_location(reply: &str, from: Ipv4Addr) -> Option<(u16, String)> {
    let url = reply.lines().find_map(|l| {
        let (key, value) = l.split_once(':')?;
        key.eq_ignore_ascii_case("location").then(|| value.trim())
    })?;
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = host.split_once(':').unwrap_or((host, "80"));
    let plain = path.bytes().all(|b| b.is_ascii_graphic());
    (host.parse() == Ok(from) && net::is_private(from) && plain)
        .then(|| Some((port.parse().ok()?, format!("/{path}"))))?
}

pub fn friendly_name(xml: &str) -> Option<String> {
    let inner = xml.split_once("<friendlyName>")?.1.split_once("</friendlyName>")?.0;
    let decoded = inner
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    clean(&decoded)
}

pub fn fetch(ip: Ipv4Addr, port: u16, path: &str) -> Option<String> {
    let address = SocketAddr::from((ip, port));
    let mut stream = TcpStream::connect_timeout(&address, WAIT).ok()?;
    stream.set_read_timeout(Some(WAIT)).ok()?;
    stream.set_write_timeout(Some(WAIT)).ok()?;
    write!(stream, "GET {path} HTTP/1.0\r\nHost: {address}\r\nConnection: close\r\n\r\n").ok()?;
    let start = Instant::now();
    let mut body = Vec::new();
    let mut buf = [0u8; 4096];
    while body.len() < 65_536 && start.elapsed() < Duration::from_secs(2) {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
        }
    }
    Some(String::from_utf8_lossy(&body).into_owned())
}

/// One multicast search; UPnP devices answer with where to read their name.
pub fn ssdp(own: Ipv4Addr) -> HashMap<Ipv4Addr, String> {
    let mut found = HashMap::new();
    let Ok(socket) = UdpSocket::bind((own, 0)) else {
        return found;
    };
    let search = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: upnp:rootdevice\r\n\r\n";
    if socket.send_to(search.as_bytes(), "239.255.255.250:1900").is_err() {
        return found;
    }
    let start = Instant::now();
    let mut places: HashMap<Ipv4Addr, (u16, String)> = HashMap::new();
    let mut buf = [0u8; 2048];
    while let Some(left) = Duration::from_millis(2500).checked_sub(start.elapsed()).filter(|d| !d.is_zero()) {
        if socket.set_read_timeout(Some(left)).is_err() {
            break;
        }
        let Ok((n, SocketAddr::V4(from))) = socket.recv_from(&mut buf) else {
            continue;
        };
        if let Some(place) = ssdp_location(&String::from_utf8_lossy(&buf[..n]), *from.ip()) {
            places.entry(*from.ip()).or_insert(place);
        }
    }
    for (ip, (port, path)) in places.into_iter().take(64) {
        if let Some(name) = fetch(ip, port, &path).as_deref().and_then(friendly_name) {
            found.insert(ip, name);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netbios_reply() {
        let mut p = vec![0u8; 56];
        p.push(2);
        p.extend_from_slice(b"HOMEGROUP      \x00\x84\x00"); // group name: skipped
        p.extend_from_slice(b"STUDY-PC       \x00\x04\x00");
        assert_eq!(netbios_name(&p).as_deref(), Some("STUDY-PC"));
        assert_eq!(netbios_name(&p[..60]), None);
        assert_eq!(netbios_query(1).len(), 50);
    }

    #[test]
    fn ssdp_reply() {
        let from = "192.168.1.30".parse().unwrap();
        let reply = "HTTP/1.1 200 OK\r\nLocation: http://192.168.1.30:49152/d.xml\r\n\r\n";
        assert_eq!(ssdp_location(reply, from), Some((49152, "/d.xml".into())));
        let elsewhere = "LOCATION: http://192.168.1.1:80/admin\r\n";
        assert_eq!(ssdp_location(elsewhere, from), None);
        assert_eq!(friendly_name("<a><friendlyName>Den &amp; TV</friendlyName></a>").as_deref(), Some("Den & TV"));
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean("tv.lan.").as_deref(), Some("tv.lan"));
        assert_eq!(clean("a\u{202e}b\r\n\u{7}").as_deref(), Some("ab"));
        assert_eq!(clean("  "), None);
        assert_eq!(clean(&"x".repeat(500)).unwrap().len(), 63);
    }
}
