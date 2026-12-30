//! Just enough of the DNS wire format (RFC 1035) to ask one question and read
//! the answer. Used to time DNS servers and to look up device names, which
//! both plain reverse DNS and mDNS (RFC 6762) answer in this format.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

pub const A: u16 = 1;
pub const PTR: u16 = 12;
pub const TXT: u16 = 16;
/// The internet class, and the "CHAOS" class used to ask a server its name
/// (RFC 4892).
pub const IN: u16 = 1;
pub const CH: u16 = 3;

#[cfg(test)]
pub fn query(id: u16, name: &str, kind: u16) -> Vec<u8> {
    query_class(id, name, kind, IN)
}

fn query_class(id: u16, name: &str, kind: u16, class: u16) -> Vec<u8> {
    let mut p = Vec::new();
    // Header: id, "recursion desired", one question, no other records.
    for field in [id, 0x0100, 1, 0, 0, 0] {
        p.extend_from_slice(&field.to_be_bytes());
    }
    for label in name.split('.').filter(|l| !l.is_empty()) {
        p.push(label.len().min(63) as u8);
        p.extend_from_slice(&label.as_bytes()[..label.len().min(63)]);
    }
    p.push(0);
    p.extend_from_slice(&kind.to_be_bytes());
    p.extend_from_slice(&class.to_be_bytes());
    p
}

pub fn reverse_name(ip: Ipv4Addr) -> String {
    let [a, b, c, d] = ip.octets();
    format!("{d}.{c}.{b}.{a}.in-addr.arpa")
}

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

/// Reads a name at `at`, following compression pointers. Returns the name and
/// where the next field starts. Jumps are counted so a loop cannot hang us.
fn read_name(p: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *p.get(at)? as usize;
        if len == 0 {
            return Some((name, end.unwrap_or(at + 1)));
        }
        if len & 0xc0 == 0xc0 {
            end.get_or_insert(at + 2);
            jumps += 1;
            if jumps > 10 {
                return None;
            }
            at = (u16_at(p, at)? & 0x3fff) as usize;
            continue;
        }
        let label = p.get(at + 1..at + 1 + len)?;
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&String::from_utf8_lossy(label));
        if name.len() > 255 {
            return None;
        }
        at += 1 + len;
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Reply {
    pub rcode: u8,
    /// The first PTR target, if any.
    pub ptr: Option<String>,
    /// The first TXT string, if any.
    pub txt: Option<String>,
    /// How many address records (type A) came back.
    pub addresses: usize,
}

/// None if this is not the answer to question `id`.
pub fn parse(p: &[u8], id: u16) -> Option<Reply> {
    let flags = u16_at(p, 2)?;
    if u16_at(p, 0)? != id || flags & 0x8000 == 0 {
        return None;
    }
    let mut at = 12;
    for _ in 0..u16_at(p, 4)? {
        at = read_name(p, at)?.1 + 4;
    }
    let mut reply = Reply { rcode: (flags & 0x0f) as u8, ..Reply::default() };
    for _ in 0..u16_at(p, 6)? {
        let next = read_name(p, at)?.1;
        let kind = u16_at(p, next)?;
        let len = u16_at(p, next + 8)? as usize;
        let data = next + 10;
        if kind == PTR && reply.ptr.is_none() {
            reply.ptr = Some(read_name(p, data)?.0);
        }
        if kind == TXT && reply.txt.is_none() {
            // A TXT record is a length byte and then that much text.
            let size = *p.get(data)? as usize;
            reply.txt = Some(String::from_utf8_lossy(p.get(data + 1..data + 1 + size)?).into_owned());
        }
        reply.addresses += usize::from(kind == A);
        at = data + len;
    }
    Some(reply)
}

/// An id that differs from call to call; enough to match a reply to a question.
pub fn new_id() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish() as u16
}

/// Send one question over UDP and wait for its answer. Also returns the time.
pub fn ask(server: SocketAddr, name: &str, kind: u16, timeout: Duration) -> Option<(Reply, f64)> {
    ask_class(server, name, kind, IN, timeout)
}

pub fn ask_class(server: SocketAddr, name: &str, kind: u16, class: u16, timeout: Duration) -> Option<(Reply, f64)> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    let id = new_id();
    let start = Instant::now();
    socket.connect(server).ok()?;
    socket.send(&query_class(id, name, kind, class)).ok()?;
    let mut buf = [0u8; 1500];
    while let Some(left) = timeout.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) {
        socket.set_read_timeout(Some(left)).ok()?;
        let n = socket.recv(&mut buf).ok()?;
        if let Some(reply) = parse(&buf[..n], id) {
            return Some((reply, start.elapsed().as_secs_f64() * 1000.0));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_bytes() {
        let q = query(0x1234, "ab.c", PTR);
        assert_eq!(q[..12], [0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(q[12..], [2, b'a', b'b', 1, b'c', 0, 0, 12, 0, 1]);
        assert_eq!(reverse_name("192.168.1.7".parse().unwrap()), "7.1.168.192.in-addr.arpa");
    }

    #[test]
    fn a_server_naming_itself() {
        let mut p = query_class(9, "id.server", TXT, CH);
        assert_eq!(p[p.len() - 4..], [0, 16, 0, 3]);
        (p[2], p[7]) = (0x81, 1);
        p.extend_from_slice(&[0xc0, 12, 0, 16, 0, 3, 0, 0, 0, 0, 0, 4, 3, b'B', b'L', b'R']);
        let r = parse(&p, 9).unwrap();
        assert_eq!((r.txt.as_deref(), r.addresses), (Some("BLR"), 0));
    }

    #[test]
    fn answer_with_compression() {
        let mut p = query(7, "1.0.0.10.in-addr.arpa", PTR);
        p[2] = 0x81;
        p[7] = 1; // one answer
        // name = pointer to the question, PTR, IN, ttl, length, "tv.lan"
        p.extend_from_slice(&[0xc0, 12, 0, 12, 0, 1, 0, 0, 0, 60, 0, 8]);
        p.extend_from_slice(&[2, b't', b'v', 3, b'l', b'a', b'n', 0]);
        assert_eq!(parse(&p, 7), Some(Reply { rcode: 0, ptr: Some("tv.lan".into()), ..Reply::default() }));
        assert_eq!(parse(&p, 8), None);
        // Truncated or looping packets are rejected, not followed for ever.
        assert_eq!(parse(&p[..p.len() - 3], 7), None);
        let mut looped = vec![0, 7, 0x81, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        looped.extend_from_slice(&[0xc0, 12]);
        assert_eq!(parse(&looped, 7), None);
    }
}
