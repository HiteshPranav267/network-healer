//! "Privacy and exposure": what talks to the internet, what the network can
//! reach, and who sees your lookups.
//!
//! Like `diagnose.rs`, this is pure: parsers take the text a tool printed, and
//! `assess` turns what was gathered into findings. Anything that could not be
//! read is `None` and lands in "not checked", never in "fine". `audit.rs` does
//! the reading.

use crate::diagnose::{Confidence, Finding};
use crate::wifi::Radio;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr};

/// Router ports tried, and what usually sits on each.
pub const ROUTER_PORTS: [(u16, &str); 8] = [
    (21, "FTP"),
    (22, "SSH"),
    (23, "Telnet"),
    (53, "DNS"),
    (80, "web page"),
    (443, "encrypted web page"),
    (7547, "TR-069, the provider's remote management"),
    (8080, "second web page"),
];

/// Programs that serve whatever folder or code they are pointed at.
const DEV_TOOLS: [&str; 8] = ["python", "pythonw", "python3", "node", "ruby", "php", "java", "deno"];

/// Windows' own, which listen on every Windows PC.
const SYSTEM: [&str; 8] = ["system", "svchost", "lsass", "wininit", "services", "spoolsv", "smss", "csrss"];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proc {
    pub name: String,
    /// Empty if the system would not say.
    pub path: String,
    /// Windows services living in this process.
    pub services: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Socket {
    pub listening: bool,
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: IpAddr,
    pub remote_port: u16,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// "Any", or a list such as "Private, Public".
    pub profiles: String,
    /// A path, "Any" or "System".
    pub program: String,
    pub protocol: String,
    /// "Any", or ports such as "80,443" or "5000-5100".
    pub ports: String,
    pub name: String,
}

#[derive(Debug, Clone, Default)]
pub struct Firewall {
    /// "Public", "Private" or "Domain": how this network is treated.
    pub profile: Option<String>,
    pub on: Option<bool>,
    /// Enabled inbound Allow rules.
    pub rules: Option<Vec<Rule>>,
}

#[derive(Debug, Clone)]
pub struct Resolvers {
    pub adapter: String,
    pub servers: Vec<IpAddr>,
    /// Encrypted DNS set up in the system for this adapter.
    pub doh: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct Browser {
    pub name: String,
    /// `dns_over_https.mode`; None if the browser never wrote one.
    pub mode: Option<String>,
}

/// The reply to "CHAOS TXT id.server" sent straight to a public resolver.
#[derive(Debug, Clone)]
pub struct Identity {
    pub server: Ipv4Addr,
    /// (error code, text), or None for no reply.
    pub reply: Option<(u8, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mapping {
    pub external: String,
    pub protocol: String,
    pub client: String,
    pub internal: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct Router {
    pub address: Ipv4Addr,
    pub open: Vec<u16>,
    /// The status line and redirect of the page on port 80.
    pub page: Option<(u16, Option<String>)>,
    /// None: the router did not answer the UPnP question.
    pub mappings: Option<Vec<Mapping>>,
}

#[derive(Default)]
pub struct Gathered {
    pub sockets: Option<Vec<Socket>>,
    pub procs: BTreeMap<u32, Proc>,
    pub firewall: Firewall,
    pub dns: Option<Vec<Resolvers>>,
    pub browsers: Vec<Browser>,
    /// The resolver that fetched the answer for us: address and its name.
    pub resolver: Option<(Ipv4Addr, Option<String>)>,
    pub identities: Vec<Identity>,
    /// A name that cannot exist, asked of our own server: (error code, answers).
    pub made_up: Option<(u8, usize)>,
    pub router: Option<Router>,
    pub wifi: Option<Radio>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Table {
    pub title: String,
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub ok: Vec<String>,
    pub unchecked: Vec<String>,
    pub tables: Vec<Table>,
}

// ---- parsers ----

fn ip(s: &str) -> Option<IpAddr> {
    s.split('%').next()?.trim_matches(['[', ']']).parse().ok()
}

/// Lines of "State local port remote port pid" from `Get-NetTCPConnection`.
/// The state names are an enum, so they are English on every Windows.
pub fn windows_sockets(text: &str) -> Vec<Socket> {
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let [state, local, local_port, remote, remote_port, pid] = w[..] else { return None };
            Some(Socket {
                listening: match state {
                    "Listen" => true,
                    "Established" => false,
                    _ => return None,
                },
                local: ip(local)?,
                local_port: local_port.parse().ok()?,
                remote: ip(remote)?,
                remote_port: remote_port.parse().ok()?,
                pid: pid.parse().ok()?,
            })
        })
        .collect()
}

fn csv_fields(line: &str) -> Vec<&str> {
    line.trim().trim_matches('"').split("\",\"").collect()
}

/// `tasklist /svc /fo csv /nh`: "image","pid","services".
pub fn tasklist(text: &str) -> BTreeMap<u32, Proc> {
    text.lines()
        .filter_map(|l| {
            let [name, pid, services] = csv_fields(l)[..] else { return None };
            let services = services.split(',').map(str::trim).filter(|s| !s.is_empty() && *s != "N/A");
            let proc = Proc { name: name.into(), path: String::new(), services: services.map(String::from).collect() };
            Some((pid.parse().ok()?, proc))
        })
        .collect()
}

/// Lines of "pid<TAB>path".
pub fn add_paths(procs: &mut BTreeMap<u32, Proc>, text: &str) {
    for (pid, path) in text.lines().filter_map(|l| l.trim().split_once('\t')) {
        if let Some(p) = pid.parse().ok().and_then(|pid: u32| procs.get_mut(&pid)) {
            p.path = path.into();
        }
    }
}

/// `ss -H -tanp` on Linux. Without root, other users' programs are unnamed.
pub fn ss(text: &str) -> (Vec<Socket>, BTreeMap<u32, Proc>) {
    let mut procs = BTreeMap::new();
    let split = |s: &str| {
        let (a, p) = s.rsplit_once(':')?;
        let a = if a == "*" { "0.0.0.0" } else { a };
        Some((ip(a)?, p.parse().unwrap_or(0)))
    };
    let sockets = text
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let listening = match *w.first()? {
                "LISTEN" => true,
                "ESTAB" => false,
                _ => return None,
            };
            let (local, local_port) = split(w.get(3)?)?;
            let (remote, remote_port) = split(w.get(4)?)?;
            let user = l.split_once("((\"").and_then(|(_, rest)| {
                let (name, rest) = rest.split_once("\",pid=")?;
                Some((name, rest.split([',', ')']).next()?.parse::<u32>().ok()?))
            });
            let pid = user.map_or(0, |(name, pid)| {
                procs.insert(pid, Proc { name: name.into(), ..Proc::default() });
                pid
            });
            Some(Socket { listening, local, local_port, remote, remote_port, pid })
        })
        .collect();
    (sockets, procs)
}

/// `lsof -nP -iTCP` on macOS.
pub fn lsof(text: &str) -> (Vec<Socket>, BTreeMap<u32, Proc>) {
    let mut procs = BTreeMap::new();
    let split = |s: &str| {
        let (a, p) = s.rsplit_once(':')?;
        let a = if a == "*" { "0.0.0.0" } else { a };
        Some((ip(a)?, p.parse().ok()?))
    };
    let sockets = text
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let listening = match *w.last()? {
                "(LISTEN)" => true,
                "(ESTABLISHED)" => false,
                _ => return None,
            };
            let name = w.first()?;
            let pid: u32 = w.get(1)?.parse().ok()?;
            let at = w.get(w.len().checked_sub(2)?)?;
            let (near, far) = at.split_once("->").map_or((*at, None), |(a, b)| (a, Some(b)));
            let (local, local_port) = split(near)?;
            let (remote, remote_port) = far.and_then(split).unwrap_or((IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
            procs.insert(pid, Proc { name: name.to_string(), ..Proc::default() });
            Some(Socket { listening, local, local_port, remote, remote_port, pid })
        })
        .collect();
    (sockets, procs)
}

/// "category=Public" and "enabled=True".
pub fn windows_profile(text: &str) -> (Option<String>, Option<bool>) {
    let field = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)).map(str::trim);
    let profile = field("category=").and_then(|c| match c {
        "Public" | "Private" => Some(c.to_string()),
        "DomainAuthenticated" => Some("Domain".into()),
        _ => None,
    });
    let on = field("enabled=").and_then(|v| match v {
        "True" => Some(true),
        "False" => Some(false),
        _ => None,
    });
    (profile, on)
}

/// Lines of profiles, program, protocol, ports and rule name, tab separated.
pub fn windows_rules(text: &str) -> Vec<Rule> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.trim_end().splitn(5, '\t');
            Some(Rule {
                profiles: f.next()?.into(),
                program: f.next()?.into(),
                protocol: f.next()?.into(),
                ports: f.next()?.into(),
                name: f.next()?.into(),
            })
        })
        .collect()
}

/// Lines of "adapter<TAB>doh yes or no<TAB>servers".
pub fn windows_resolvers(text: &str) -> Vec<Resolvers> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.trim_end().splitn(3, '\t');
            let (adapter, doh, servers) = (f.next()?, f.next()?, f.next()?);
            // Windows fills in fec0:0:0:ffff::1 to 3 where no server is set.
            let servers: Vec<IpAddr> = servers
                .split(',')
                .filter_map(ip)
                .filter(|a| !matches!(a, IpAddr::V6(v) if v.segments()[..4] == [0xfec0, 0, 0, 0xffff]))
                .collect();
            let doh = match doh {
                "yes" => Some(true),
                "no" => Some(false),
                _ => None,
            };
            (!servers.is_empty()).then(|| Resolvers { adapter: adapter.into(), servers, doh })
        })
        .collect()
}

/// Only the one setting is taken from a browser's "Local State" file. The
/// server address beside it can hold a personal token, so it is left alone.
pub fn browser_dns_mode(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let mode = v.get("dns_over_https")?.get("mode")?.as_str()?;
    ["off", "automatic", "secure"].contains(&mode).then(|| mode.to_string())
}

/// The status code and `Location` of an HTTP reply.
pub fn http_head(reply: &str) -> Option<(u16, Option<String>)> {
    let status = reply.strip_prefix("HTTP/")?.split_whitespace().nth(1)?.parse().ok()?;
    let location = reply.lines().take_while(|l| !l.is_empty()).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("location").then(|| v.trim().to_string())
    });
    Some((status, location))
}

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    Some(xml.split_once(&format!("<{name}>"))?.1.split_once(&format!("</{name}>"))?.0.trim())
}

/// From a UPnP router's description: the service type that holds the port
/// forwards, and where to ask it. Only a plain path on the router is accepted.
pub fn upnp_control(xml: &str) -> Option<(String, String)> {
    xml.split("<service>").skip(1).find_map(|s| {
        let kind = tag(s, "serviceType")?;
        let url = tag(s, "controlURL")?;
        let wan = kind.starts_with("urn:schemas-upnp-org:service:WANIPConnection:")
            || kind.starts_with("urn:schemas-upnp-org:service:WANPPPConnection:");
        let plain = |t: &str| t.bytes().all(|b| b.is_ascii_graphic());
        // An absolute address is cut down to its path.
        let path = url.strip_prefix("http://").map_or(url, |r| r.find('/').map_or("", |i| &r[i..]));
        (wan && plain(kind) && plain(path) && !path.is_empty())
            .then(|| (kind.to_string(), format!("/{}", path.trim_start_matches('/'))))
    })
}

/// One reply to `GetGenericPortMappingEntry`.
pub fn upnp_mapping(xml: &str) -> Option<Mapping> {
    let text = |name: &str| crate::names::clean(tag(xml, name).unwrap_or("")).unwrap_or_default();
    tag(xml, "NewExternalPort")?;
    Some(Mapping {
        external: text("NewExternalPort"),
        protocol: text("NewProtocol"),
        client: text("NewInternalClient"),
        internal: text("NewInternalPort"),
        description: text("NewPortMappingDescription"),
    })
}

// ---- rules ----

/// "C:\x\Python.EXE" or "python" to "python".
fn short(program: &str) -> String {
    let file = program.rsplit(['\\', '/']).next().unwrap_or(program).to_ascii_lowercase();
    file.strip_suffix(".exe").unwrap_or(&file).to_string()
}

fn is_dev_tool(program: &str) -> bool {
    let s = short(program);
    DEV_TOOLS.iter().any(|t| s == *t || (s.starts_with("python3") && *t == "python3"))
}

fn covers(profiles: &str, current: &str) -> bool {
    profiles.split(',').map(str::trim).any(|p| p == "Any" || p == current)
}

fn port_in(ports: &str, port: u16) -> bool {
    ports.split(',').map(str::trim).any(|p| match p.split_once('-') {
        Some((a, b)) => matches!((a.parse::<u16>(), b.parse::<u16>()), (Ok(a), Ok(b)) if (a..=b).contains(&port)),
        None => p == "Any" || p.parse() == Ok(port),
    })
}

/// Expands `%SystemRoot%` and the like, as rule paths are written.
fn expand(path: &str) -> String {
    let parts: Vec<&str> = path.split('%').collect();
    if parts.len() != 3 || !parts[0].is_empty() {
        return path.to_string();
    }
    std::env::var(parts[1]).map_or_else(|_| path.to_string(), |v| format!("{v}{}", parts[2]))
}

/// Does this rule let others reach `port` of this program over TCP?
fn lets_in(rule: &Rule, proc: &Proc, port: u16) -> bool {
    if !matches!(rule.protocol.as_str(), "TCP" | "Any") || !port_in(&rule.ports, port) {
        return false;
    }
    match rule.program.as_str() {
        // A rule for no program, or for "System", must at least name its
        // ports. Rules for store apps and for Wi-Fi Direct drivers read as
        // "any port" but are limited in ways not listed, so they prove nothing.
        "Any" => rule.ports != "Any",
        "System" => rule.ports != "Any" && short(&proc.name) == "system",
        path if path.starts_with("service:") => proc.services.iter().any(|s| path[8..].eq_ignore_ascii_case(s)),
        path if proc.path.is_empty() => short(path) == short(&proc.name),
        path => expand(path).eq_ignore_ascii_case(&proc.path),
    }
}

/// An address on the wider internet, not this computer or home network.
fn is_public(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(a) => !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified()),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => is_public(IpAddr::V4(v4)),
            // Global unicast is 2000::/3.
            None => (a.segments()[0] & 0xe000) == 0x2000,
        },
    }
}

fn port_note(port: u16, services: &[String]) -> &'static str {
    match port {
        443 => "encrypted web",
        80 if services.iter().any(|s| s == "CryptSvc") => "certificate revocation checks, which is normal",
        80 => "plain web: readable on the way",
        21 => "FTP: passwords readable on the way",
        23 => "Telnet: everything readable on the way",
        110 => "old mail (POP3), readable unless upgraded",
        143 => "old mail (IMAP), readable unless upgraded",
        22 => "SSH, encrypted",
        53 => "DNS over TCP",
        587 | 465 => "sending mail",
        853 => "encrypted DNS",
        993 | 995 => "encrypted mail",
        5222 | 5223 => "messaging",
        5228 => "Google push notifications",
        _ => "no common meaning: check you know this program",
    }
}

struct Out(Report);

impl Out {
    fn find(
        &mut self,
        id: &'static str,
        confidence: Confidence,
        title: String,
        evidence: String,
        why: &str,
        advice: &str,
    ) {
        self.0.findings.push(Finding {
            id,
            title,
            evidence,
            confidence,
            why: why.into(),
            advice: advice.into(),
            dns_fix: false,
        });
    }
    fn ok(&mut self, t: impl Into<String>) {
        self.0.ok.push(t.into());
    }
    fn unchecked(&mut self, t: impl Into<String>) {
        self.0.unchecked.push(t.into());
    }
    fn table(&mut self, title: &str, head: &[&str], rows: Vec<Vec<String>>) {
        if !rows.is_empty() {
            let head = head.iter().map(|h| h.to_string()).collect();
            self.0.tables.push(Table { title: title.into(), head, rows });
        }
    }
}

pub fn assess(g: &Gathered) -> Report {
    let mut o = Out(Report::default());
    connections(g, &mut o);
    listeners(g, &mut o);
    firewall(g, &mut o);
    lookups(g, &mut o);
    router(g, &mut o);
    wifi(g, &mut o);
    o.unchecked("What is inside the connections: reading packets needs admin rights and a capture driver.");
    o.unchecked("Traffic over UDP (which includes many web connections, QUIC) is not listed.");
    o.unchecked("Whether your router can be reached from the internet: that can only be tested from outside.");
    o.0.findings.sort_by_key(|f| f.confidence as u8);
    o.0
}

fn name_of(g: &Gathered, pid: u32) -> Proc {
    g.procs.get(&pid).cloned().unwrap_or_else(|| Proc { name: "not named by the system".into(), ..Proc::default() })
}

#[derive(Default)]
struct Talker {
    count: usize,
    ports: BTreeSet<u16>,
    remotes: BTreeSet<String>,
    services: BTreeSet<String>,
}

fn connections(g: &Gathered, o: &mut Out) {
    let Some(sockets) = &g.sockets else {
        return o.unchecked("Which programs are talking to the internet: the connection list could not be read.");
    };
    let mut programs: BTreeMap<String, Talker> = BTreeMap::new();
    let mut plain: BTreeSet<String> = BTreeSet::new();
    for s in sockets.iter().filter(|s| !s.listening && is_public(s.remote)) {
        let p = name_of(g, s.pid);
        let t = programs.entry(p.name.clone()).or_default();
        t.count += 1;
        t.ports.insert(s.remote_port);
        t.remotes.insert(format!("{}:{}", s.remote, s.remote_port));
        t.services.extend(p.services.iter().cloned());
        let expected = s.remote_port == 80 && p.services.iter().any(|s| s == "CryptSvc");
        if matches!(s.remote_port, 21 | 23 | 80 | 110 | 143) && !expected {
            plain.insert(format!("{} (port {})", p.name, s.remote_port));
        }
    }
    let total: usize = programs.values().map(|t| t.count).sum();
    if !plain.is_empty() {
        o.find(
            "plain-connections",
            Confidence::Low,
            "Some connections use ports that are usually unencrypted".into(),
            plain.into_iter().collect::<Vec<_>>().join(", "),
            "A port number suggests the protocol; it does not prove what is sent.",
            "Check you know the program. On a network you do not trust, update or close it.",
        );
    } else if total > 0 {
        o.ok(format!("None of the {total} internet connections uses a usually unencrypted port."));
    } else {
        o.unchecked("No connection to the internet was open at the moment of the check.");
    }
    let rows = programs
        .into_iter()
        .map(|(name, t)| {
            let services: Vec<String> = t.services.into_iter().collect();
            let notes: BTreeSet<&str> = t.ports.iter().map(|&p| port_note(p, &services)).collect();
            let more = t.remotes.len().saturating_sub(6);
            let mut to = t.remotes.into_iter().take(6).collect::<Vec<_>>().join(", ");
            if more > 0 {
                to += &format!(" and {more} more");
            }
            let ports = t.ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
            vec![name, t.count.to_string(), ports, notes.into_iter().collect::<Vec<_>>().join("; "), to]
        })
        .collect();
    o.table("Talking to the internet now", &["Program", "Connections", "Ports", "Meaning", "To"], rows);
}

/// What the firewall says about others reaching this listener.
fn reach(f: &Firewall, proc: &Proc, port: u16) -> (Option<bool>, String) {
    if f.on == Some(false) {
        return (Some(true), "the firewall is off".into());
    }
    let (Some(profile), Some(rules), Some(true)) = (&f.profile, &f.rules, f.on) else {
        return (None, "not measured: the firewall could not be read".into());
    };
    match rules.iter().find(|r| covers(&r.profiles, profile) && lets_in(r, proc, port)) {
        Some(r) => (Some(true), format!("allowed by the rule \"{}\"", r.name)),
        None => (Some(false), "no allow rule found for it".into()),
    }
}

fn listeners(g: &Gathered, o: &mut Out) {
    let Some(sockets) = &g.sockets else {
        return o.unchecked("Servers on this laptop: the connection list could not be read.");
    };
    let mut seen: BTreeMap<(String, u16), (Proc, BTreeSet<String>)> = BTreeMap::new();
    for s in sockets.iter().filter(|s| s.listening && !s.local.is_loopback()) {
        let p = name_of(g, s.pid);
        let entry = seen.entry((p.name.clone(), s.local_port)).or_insert((p, BTreeSet::new()));
        entry.1.insert(s.local.to_string());
    }
    if seen.is_empty() {
        return o.ok("No program is listening for TCP connections from the network.");
    }
    let mut rows = Vec::new();
    let mut others = BTreeSet::new();
    for ((name, port), (proc, addresses)) in &seen {
        let (open, why) = reach(&g.firewall, proc, *port);
        rows.push(vec![
            name.clone(),
            port.to_string(),
            addresses.iter().cloned().collect::<Vec<_>>().join(", "),
            why.clone(),
        ]);
        if is_dev_tool(name) {
            o.find(
                "dev-server",
                if open == Some(true) { Confidence::High } else { Confidence::Medium },
                format!("{name} is serving on port {port} to more than this computer"),
                format!("Listening on {}; firewall: {why}.", rows.last().map_or("", |r| &r[2])),
                if open == Some(true) {
                    "It listens on the network and the firewall lets others in."
                } else {
                    "It listens on the network; whether others get through depends on the firewall."
                },
                "Stop it when done, or start it on 127.0.0.1 only (python -m http.server --bind 127.0.0.1).",
            );
        } else if open == Some(true) && !SYSTEM.contains(&short(name).as_str()) {
            others.insert(format!("{name} (port {port})"));
        }
    }
    if !others.is_empty() {
        o.find(
            "reachable",
            Confidence::Medium,
            "Other devices on this network can probably reach some programs".into(),
            others.into_iter().collect::<Vec<_>>().join(", "),
            "Each listens beyond this computer and has a matching allow rule. Not tried from another device.",
            "If you do not need it, close the program or turn off its sharing option.",
        );
    }
    o.table("Listening for connections from outside this computer", &["Program", "Port", "On", "Firewall"], rows);
}

fn firewall(g: &Gathered, o: &mut Out) {
    let f = &g.firewall;
    let profile = f.profile.as_deref();
    match f.on {
        Some(false) => o.find(
            "firewall-off",
            Confidence::High,
            "The firewall is off for this network".into(),
            format!("Profile {}: not enabled.", profile.unwrap_or("unknown")),
            "Read from Windows' own setting. Another product's firewall would not show here.",
            "Turn it on in Windows Security, Firewall and network protection.",
        ),
        Some(true) => o.ok(format!("The firewall is on for the {} profile.", profile.unwrap_or("current"))),
        None => o.unchecked("Whether the firewall is on: not measured."),
    }
    match profile {
        Some(p) => o.ok(format!("This network is treated as {p}.")),
        None => o.unchecked("Which firewall profile this network has: not measured."),
    }
    let Some(rules) = &f.rules else {
        return o.unchecked("Firewall allow rules: not measured.");
    };
    // Rules that let a program accept on every port.
    let wide: Vec<&Rule> = rules
        .iter()
        .filter(|r| {
            r.ports == "Any" && !matches!(r.program.as_str(), "Any" | "System") && !r.program.starts_with("service:")
        })
        .collect();
    let dev: BTreeSet<String> = wide
        .iter()
        .filter(|r| is_dev_tool(&r.program) && covers(&r.profiles, "Public"))
        .map(|r| format!("{} (rule \"{}\")", short(&r.program), r.name))
        .collect();
    if !dev.is_empty() {
        let now = profile == Some("Public");
        o.find(
            "wide-rules",
            if now { Confidence::High } else { Confidence::Medium },
            "Development tools may accept connections on any port on public Wi-Fi".into(),
            dev.into_iter().collect::<Vec<_>>().join(", "),
            if now {
                "The rule applies to this network now."
            } else {
                "It takes effect whenever you join a network marked Public, such as a cafe or college."
            },
            "In Windows Defender Firewall, set these rules to Private only, or start servers on 127.0.0.1. This program changes no rule.",
        );
    } else {
        o.ok("No development tool has an any-port allow rule for public networks.");
    }
    let rows: BTreeSet<(String, String, String)> = wide
        .iter()
        .filter(|r| profile.is_none_or(|p| covers(&r.profiles, p)))
        .map(|r| (short(&r.program), r.profiles.clone(), r.name.clone()))
        .collect();
    o.table(
        "Programs allowed in on any port, on this profile",
        &["Program", "Profiles", "Rule"],
        rows.into_iter().map(|(a, b, c)| vec![a, b, c]).collect(),
    );
    o.unchecked("Block rules and limits on who may connect are not read, so \"allowed\" means probably.");
}

fn lookups(g: &Gathered, o: &mut Out) {
    match &g.dns {
        None => o.unchecked("DNS servers per adapter: not measured."),
        Some(list) => {
            let plain: Vec<&str> = list.iter().filter(|r| r.doh == Some(false)).map(|r| r.adapter.as_str()).collect();
            if !plain.is_empty() {
                let mut evidence = format!("No encrypted DNS is set up for: {}.", plain.join(", "));
                for b in g.browsers.iter().filter(|b| b.mode.as_deref() == Some("secure")) {
                    evidence += &format!(" {} encrypts its own lookups all the same.", b.name);
                }
                o.find(
                    "dns-plain",
                    Confidence::Medium,
                    "The system's DNS lookups are not encrypted".into(),
                    evidence,
                    "No setting found for the adapter. A company policy or another program could still encrypt.",
                    "Anyone on the path can read the names. Windows: Settings, Network, your adapter, DNS server assignment, DNS over HTTPS. Site names still show in the first packet of most encrypted connections (SNI).",
                );
            }
            let rows = list
                .iter()
                .map(|r| {
                    let servers = r.servers.iter().map(IpAddr::to_string).collect::<Vec<_>>().join(", ");
                    let doh = match r.doh {
                        Some(true) => "set up",
                        Some(false) => "not set up",
                        None => "not measured",
                    };
                    vec![r.adapter.clone(), servers, doh.into()]
                })
                .collect();
            o.table("DNS servers by adapter", &["Adapter", "Servers", "Encrypted DNS"], rows);
        }
    }
    for b in &g.browsers {
        match b.mode.as_deref() {
            Some("secure") => o.ok(format!("{} uses encrypted DNS only.", b.name)),
            Some("off") => o.find(
                "browser-dns",
                Confidence::Low,
                format!("{} has secure DNS turned off", b.name),
                "Its setting dns_over_https.mode is \"off\".".into(),
                "Read from the browser's settings file, which may lag behind the running browser.",
                "Turn on \"Use secure DNS\" in the browser's privacy settings.",
            ),
            Some(_) => o.unchecked(format!("{}: secure DNS is automatic, so it may or may not be used.", b.name)),
            None => o.unchecked(format!("{}: no secure DNS choice is stored; its default applies.", b.name)),
        }
    }
    if g.browsers.is_empty() {
        o.unchecked("Browser secure DNS: no Chrome or Edge settings could be read.");
    }
    match &g.resolver {
        Some((a, name)) => {
            let who = name.as_deref().unwrap_or("no name");
            o.table(
                "Who fetched an answer for this laptop",
                &["Resolver", "Its name"],
                vec![vec![a.to_string(), who.into()]],
            );
        }
        None => o.unchecked("Which resolver really serves you: not measured."),
    }
    for i in &g.identities {
        match &i.reply {
            Some((0, Some(text))) => o.ok(format!("{} identified itself as \"{text}\".", i.server)),
            Some((code, _)) => o.find(
                "intercept",
                Confidence::Low,
                format!("Something may be answering in place of {}", i.server),
                format!("Asked to identify itself, it gave error code {code} and no name."),
                "The real server normally says which site you reached. A firewall in between can also do this.",
                "Compare on another network, such as a phone hotspot. Encrypted DNS prevents this.",
            ),
            None => o.unchecked(format!("Whether {} is really answering: no reply.", i.server)),
        }
    }
    match g.made_up {
        Some((_, answers)) if answers > 0 => o.find(
            "rewrite",
            Confidence::Medium,
            "Names that do not exist still get an answer".into(),
            format!("A random made-up name was answered with {answers} address(es)."),
            "Providers do this to show their own pages; some filters do too.",
            "Choose another DNS server, or turn on encrypted DNS.",
        ),
        Some((3, _)) => o.ok("A made-up name was correctly answered with \"no such name\"."),
        _ => o.unchecked("Whether made-up names are rewritten: not measured."),
    }
}

fn router(g: &Gathered, o: &mut Out) {
    let Some(r) = &g.router else {
        return o.unchecked("Router ports and settings: not measured.");
    };
    let open = |p: u16| r.open.contains(&p);
    if open(23) {
        o.find(
            "router-telnet",
            Confidence::High,
            "The router accepts Telnet".into(),
            format!("Port 23 on {} accepted a connection.", r.address),
            "A connection was accepted; no login was attempted.",
            "Turn Telnet off in the router's settings, and change its password.",
        );
    }
    if open(21) {
        o.find(
            "router-ftp",
            Confidence::Medium,
            "The router accepts FTP".into(),
            format!("Port 21 on {} accepted a connection.", r.address),
            "A connection was accepted; nothing was sent.",
            "Turn off the router's file sharing if you do not use it.",
        );
    }
    if open(7547) {
        o.find(
            "router-tr069",
            Confidence::Low,
            "The router's remote management port answers".into(),
            format!("Port 7547 (TR-069) on {} accepted a connection from inside your network.", r.address),
            "Providers use it for support. Whether the internet can reach it was not tested.",
            "Ask your provider whether it is needed; keep the router's firmware current.",
        );
    }
    if let Some((status, location)) = &r.page {
        if location.as_deref().is_some_and(|l| l.starts_with("https://")) {
            o.ok("The router's page on port 80 sends you on to the encrypted one.");
        } else {
            let https = open(443);
            o.find(
                "router-http",
                if https { Confidence::Low } else { Confidence::Medium },
                "The router's page is served without encryption".into(),
                format!("http://{} answered with status {status} and no move to HTTPS.", r.address),
                "Only the first reply was read; the login page itself might still move to HTTPS.",
                if https {
                    "The router also accepts HTTPS, so type https:// in front of its address when you log in."
                } else {
                    "Log in to the router only from your own network, with a password used nowhere else."
                },
            );
        }
    }
    let rows = ROUTER_PORTS
        .iter()
        .map(|&(p, what)| {
            let state = if open(p) { "accepts connections" } else { "no connection from this laptop" };
            vec![p.to_string(), what.into(), state.into()]
        })
        .collect();
    o.table("Ports tried on the router", &["Port", "Usually", "Result"], rows);
    match &r.mappings {
        None => o.unchecked(
            "Ports opened to the internet by UPnP: the router did not answer (a Public profile can block the reply).",
        ),
        Some(m) if m.is_empty() => o.ok("The router reports no ports opened by UPnP."),
        Some(m) => {
            o.find(
                "upnp",
                Confidence::Medium,
                "Ports are open from the internet into your network".into(),
                format!("The router lists {} UPnP port mapping(s).", m.len()),
                "The router's own list. Programs open these without asking you.",
                "Check each below. Turn UPnP off in the router if you do not need it.",
            );
            let rows = m
                .iter()
                .map(|m| {
                    let to = format!("{}:{}", m.client, m.internal);
                    vec![m.external.clone(), m.protocol.clone(), to, m.description.clone()]
                })
                .collect();
            o.table("Opened by UPnP", &["Outside port", "Kind", "To", "Said to be"], rows);
        }
    }
}

fn wifi(g: &Gathered, o: &mut Out) {
    let Some((security, cipher)) = g.wifi.as_ref().and_then(|w| Some((w.security.as_deref()?, w.cipher.as_deref())))
    else {
        return o.unchecked("Wi-Fi encryption: not read (a cable, or the system did not say).");
    };
    let what = format!("{security}{}", cipher.map(|c| format!(", cipher {c}")).unwrap_or_default());
    let low = what.to_ascii_lowercase();
    let why = "Read from this laptop's own link.";
    if low.starts_with("open") || low.contains("wep") || low.contains("none") {
        o.find(
            "wifi-open",
            Confidence::High,
            "This Wi-Fi gives little or no protection".into(),
            what,
            why,
            "Use only HTTPS sites here, or a VPN. At home, set the router to WPA2 or WPA3 with a long password.",
        );
    } else if low.contains("tkip") || low.starts_with("wpa-") {
        o.find(
            "wifi-old",
            Confidence::High,
            "This Wi-Fi uses outdated encryption".into(),
            what,
            why,
            "Set the router to WPA2 (AES/CCMP) or WPA3.",
        );
    } else if low.contains("wpa3") {
        o.ok(format!("Wi-Fi security: {what}."));
    } else if low.contains("wpa2") {
        o.ok(format!("Wi-Fi security: {what}. Sound with a long password; WPA3 is better if your router has it."));
    } else {
        o.unchecked(format!("Wi-Fi security \"{what}\": not a kind this program knows."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::exposure;

    fn ids(r: &Report) -> Vec<&str> {
        r.findings.iter().map(|f| f.id).collect()
    }

    #[test]
    fn nothing_read_means_nothing_is_fine() {
        let r = assess(&Gathered::default());
        assert!(r.findings.is_empty() && r.ok.is_empty() && r.tables.is_empty(), "{:?}", r.ok);
        assert!(r.unchecked.len() > 8);
    }

    #[test]
    fn the_made_up_laptop() {
        let r = assess(&exposure());
        for id in ["dev-server", "wide-rules", "reachable", "plain-connections", "dns-plain", "router-http", "upnp"] {
            assert!(ids(&r).contains(&id), "{id} in {:?}", ids(&r));
        }
        assert!(!ids(&r).contains(&"router-telnet") && !ids(&r).contains(&"intercept"));
        let plain = r.findings.iter().find(|f| f.id == "plain-connections").unwrap();
        assert!(plain.evidence.contains("oldsync") && !plain.evidence.contains("svchost"), "CryptSvc is expected");
        assert!(r.findings.iter().all(|f| !f.dns_fix));
    }

    #[test]
    fn a_listener_is_only_called_reachable_on_evidence() {
        let mut g = exposure();
        g.firewall.rules = None;
        let r = assess(&g);
        let dev = r.findings.iter().find(|f| f.id == "dev-server").unwrap();
        assert_eq!(dev.confidence, Confidence::Medium);
        assert!(!ids(&r).contains(&"reachable") && !ids(&r).contains(&"wide-rules"));
        g.firewall.on = Some(false);
        assert!(ids(&assess(&g)).contains(&"firewall-off"));
    }

    /// The reader must not be able to change anything: no command that sets,
    /// and no UPnP call but "Get".
    #[test]
    fn the_reader_has_no_changing_command() {
        let source = include_str!("audit.rs");
        let code = source.split("#[cfg(all(test").next().unwrap_or(source);
        for word in [
            "Set-",
            "Remove-",
            "Disable-",
            "Enable-",
            "New-Net",
            "Add-Net",
            "netsh",
            "AddPortMapping",
            "DeletePortMapping",
            ".Add(",
            ".Remove(",
            "reg add",
        ] {
            assert!(!code.contains(word), "{word}");
        }
    }

    #[test]
    fn rule_matching() {
        let rule = |program: &str, ports: &str, profiles: &str| Rule {
            profiles: profiles.into(),
            program: program.into(),
            protocol: "TCP".into(),
            ports: ports.into(),
            name: "r".into(),
        };
        let proc = |path: &str| Proc { name: "python.exe".into(), path: path.into(), ..Proc::default() };
        let r = rule("C:\\Tools\\Python.exe", "Any", "Public");
        assert!(lets_in(&r, &proc("c:\\tools\\python.exe"), 8000));
        assert!(!lets_in(&r, &proc("c:\\other\\python.exe"), 8000), "another copy");
        assert!(lets_in(&r, &proc(""), 8000), "path unknown: the name is all we have");
        assert!(!lets_in(&rule("Any", "Any", "Public"), &proc(""), 8000));
        assert!(lets_in(&rule("Any", "7000-9000", "Any"), &proc(""), 8000));
        assert!(!lets_in(&rule("Any", "80,443", "Any"), &proc(""), 8000));
        let svc = rule("service:Dnscache", "5353", "Any");
        let host = Proc { name: "svchost.exe".into(), services: vec!["Dnscache".into()], ..Proc::default() };
        assert!(lets_in(&svc, &host, 5353) && !lets_in(&svc, &proc(""), 5353));
        let system = Proc { name: "System".into(), ..Proc::default() };
        assert!(!lets_in(&rule("System", "Any", "Any"), &system, 445));
        assert!(lets_in(&rule("System", "445", "Any"), &system, 445));
        assert!(covers("Private, Public", "Public") && covers("Any", "Domain") && !covers("Private", "Public"));
    }

    #[test]
    fn which_addresses_are_the_internet() {
        for a in ["93.184.216.34", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(is_public(a.parse().unwrap()), "{a}");
        }
        for a in ["127.0.0.1", "192.168.1.5", "10.0.0.1", "169.254.1.1", "0.0.0.0", "::1", "fe80::1", "fd00::1"] {
            assert!(!is_public(a.parse().unwrap()), "{a}");
        }
    }

    // All names, paths and addresses below are invented.
    #[test]
    fn parsing_the_windows_tools() {
        let s = windows_sockets(
            "Listen 0.0.0.0 8000 0.0.0.0 0 42\r\nEstablished fe80::1%7 50000 2001:db8::2 443 43\nBound 0.0.0.0 1 0.0.0.0 0 1\n",
        );
        assert_eq!((s.len(), s[0].listening, s[0].local_port, s[1].remote_port, s[1].pid), (2, true, 8000, 443, 43));
        let mut p = tasklist("\"svchost.exe\",\"900\",\"CryptSvc,Dnscache\"\r\n\"python.exe\",\"42\",\"N/A\"\r\n");
        assert_eq!(p[&900].services, ["CryptSvc", "Dnscache"]);
        assert!(p[&42].services.is_empty());
        add_paths(&mut p, "42\tC:\\Demo Tools\\python.exe\r\n7\tx\n");
        assert_eq!(p[&42].path, "C:\\Demo Tools\\python.exe");
        assert_eq!(windows_profile("category=Public\r\nenabled=True\r\n"), (Some("Public".into()), Some(true)));
        assert_eq!(windows_profile("category=\nenabled=NotConfigured"), (None, None));
        let r = windows_rules("Private, Public\tC:\\x\\node.exe\tTCP\tAny\tNode, the runtime\r\n");
        assert_eq!((r[0].profiles.as_str(), r[0].name.as_str()), ("Private, Public", "Node, the runtime"));
        let d = windows_resolvers("Wi-Fi\tno\t192.168.1.1,fe80::1%7\r\nLoop\tno\t\n");
        assert_eq!((d.len(), d[0].servers.len(), d[0].doh), (1, 2, Some(false)));
        assert!(windows_resolvers("WSL\tno\tfec0:0:0:ffff::1,fec0:0:0:ffff::2").is_empty());
    }

    #[test]
    fn parsing_linux_and_macos() {
        let (s, p) = ss(
            "LISTEN 0 5 0.0.0.0:8000 0.0.0.0:* users:((\"python3\",pid=42,fd=3))\nESTAB 0 0 192.168.1.5:5000 [2001:db8::2]:443\nTIME-WAIT 0 0 1.2.3.4:1 1.2.3.4:2\n",
        );
        assert_eq!((s.len(), s[0].pid, s[1].pid, p[&42].name.as_str()), (2, 42, 0, "python3"));
        let (s, p) = lsof(
            "node 7 me 3u IPv4 0x1 0t0 TCP *:3000 (LISTEN)\ncurl 8 me 4u IPv4 0x2 0t0 TCP 192.168.1.5:5000->93.184.216.34:80 (ESTABLISHED)\n",
        );
        assert_eq!((s[0].local_port, s[0].listening, s[1].remote_port, p[&8].name.as_str()), (3000, true, 80, "curl"));
    }

    #[test]
    fn parsing_browser_and_router_replies() {
        let state = r#"{"dns_over_https":{"mode":"secure","templates":"https://x/secret"}}"#;
        assert_eq!(browser_dns_mode(state).as_deref(), Some("secure"));
        assert_eq!(browser_dns_mode("{}"), None);
        assert_eq!(browser_dns_mode("not json"), None);
        assert_eq!(
            http_head("HTTP/1.1 301 Moved\r\nLocation: https://r/\r\n\r\n"),
            Some((301, Some("https://r/".into())))
        );
        assert_eq!(http_head("SSH-2.0-x"), None);
        let xml = "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>http://10.9.9.9:80/ctl</controlURL></service>";
        assert_eq!(upnp_control(xml).unwrap().1, "/ctl", "only the path is kept, never another host");
        assert_eq!(upnp_control("<service><serviceType>x</serviceType><controlURL>/c</controlURL></service>"), None);
        let m = upnp_mapping("<NewExternalPort>5000</NewExternalPort><NewProtocol>TCP</NewProtocol><NewInternalClient>192.168.1.9</NewInternalClient><NewInternalPort>5000</NewInternalPort><NewPortMappingDescription>game</NewPortMappingDescription>").unwrap();
        assert_eq!((m.external.as_str(), m.description.as_str()), ("5000", "game"));
        assert_eq!(upnp_mapping("<errorCode>713</errorCode>"), None);
    }
}
