//! A made-up household, for screenshots and tests. Nothing is probed. The
//! addresses are private ones and the MACs come from the documentation block
//! of RFC 7042, apart from the "private address" ones.

use crate::dnsfix::{Cmd, Os, Runner, Store};
use crate::fixer::Fixer;
use crate::history::{History, Line, Stat};
use crate::oui::Makers;
use crate::parse::{Link, Reach};
use crate::privacy::{Browser, Firewall, Gathered, Identity, Mapping, Proc, Resolvers, Router, Rule, Socket};
use crate::state::{Lookup, Network, Shared, lock, now};
use crate::track::{Seen, Source};
use crate::wifi::{Radio, Wifi};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scene {
    Home,
    /// The internet is down, the house is fine.
    Outage,
    /// The router's DNS server has stopped answering.
    DeadDns,
}

/// The made-up machine's hand-set DNS servers. Empty: automatic.
pub type Chosen = Arc<Mutex<Vec<IpAddr>>>;

/// Answers like Windows would and changes only a list in memory.
struct Pretend(Chosen);

impl Runner for Pretend {
    fn read(&self, _: &Cmd) -> Result<String, String> {
        let manual: Vec<String> = self.0.lock().unwrap().iter().map(IpAddr::to_string).collect();
        Ok(format!(
            "id={{00000000-0000-0000-0000-000000000000}}\nlabel=Wi-Fi (made up)\nmanual4={}\n",
            manual.join(",")
        ))
    }
    fn admin(&self, cmd: &Cmd) -> Result<(), String> {
        thread::sleep(Duration::from_millis(1500)); // the time a prompt takes
        let script = cmd.args.last().map_or("", String::as_str);
        let list = script.split_once("-ServerAddresses (").and_then(|(_, rest)| rest.split_once(')'));
        *self.0.lock().unwrap() =
            list.map_or("", |l| l.0).split(',').filter_map(|w| w.trim_matches('\'').parse().ok()).collect();
        Ok(())
    }
    fn resolves(&self, _: &str) -> bool {
        true
    }
    fn answers(&self, _: Ipv4Addr) -> bool {
        true
    }
}

pub fn fixer(chosen: Chosen, key: String) -> Fixer {
    let link = || {
        Some(Link {
            iface: String::new(),
            address: Ipv4Addr::new(192, 168, 1, 23),
            prefix: 24,
            gateway: Ipv4Addr::new(192, 168, 1, 1),
            mac: None,
            dns: vec![Ipv4Addr::new(192, 168, 1, 1)],
        })
    };
    Fixer::new(Os::Windows, Box::new(Pretend(chosen)), Store::Memory(Mutex::new(None)), Box::new(link), Ok(()), key)
        .with_audit(Box::new(|progress| {
            progress("Reading a made-up laptop...");
            thread::sleep(Duration::from_millis(800));
            exposure()
        }))
        .with_probe(Box::new(demo_ping))
}

/// Made-up replies: a device's usual delay with a wobble. The phone at .12
/// loses every third ping; .13 and anything unknown never answer.
fn demo_ping(target: Ipv4Addr, n: usize) -> Option<f64> {
    let [a, b, c, last] = target.octets();
    let member = HOUSE.iter().find(|m| m.0 == last && (a, b, c) == (192, 168, 1))?;
    if last == 12 && n % 3 == 2 {
        return None;
    }
    member.3.map(|d| d * (0.8 + wobble(n as u64, last.into()) * 0.5))
}

/// A made-up laptop for the privacy view. Every program, rule and address here
/// is invented (the public addresses are from the documentation blocks).
pub fn exposure() -> Gathered {
    let ip = |s: &str| s.parse::<IpAddr>().unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let proc = |pid: u32, name: &str, path: &str, service: &str| {
        let services = (!service.is_empty()).then(|| service.to_string()).into_iter().collect();
        (pid, Proc { name: name.into(), path: path.into(), services })
    };
    let out = |pid, to: &str, port| Socket {
        listening: false,
        local: ip("192.168.1.23"),
        local_port: 50000,
        remote: ip(to),
        remote_port: port,
        pid,
    };
    let listen = |pid, on: &str, port| Socket {
        listening: true,
        local: ip(on),
        local_port: port,
        remote: ip("0.0.0.0"),
        remote_port: 0,
        pid,
    };
    let rule = |program: &str, name: &str, ports: &str, profiles: &str| Rule {
        profiles: profiles.into(),
        program: program.into(),
        protocol: "TCP".into(),
        ports: ports.into(),
        name: name.into(),
    };
    let python = "C:\\Demo\\python.exe";
    let share = "C:\\Demo\\photoshare.exe";
    Gathered {
        procs: [
            proc(101, "browser.exe", "", ""),
            proc(102, "svchost.exe", "", "CryptSvc"),
            proc(103, "oldsync.exe", "", ""),
            proc(104, "python.exe", python, ""),
            proc(105, "photoshare.exe", share, ""),
            proc(4, "System", "", ""),
        ]
        .into(),
        sockets: Some(vec![
            out(101, "203.0.113.10", 443),
            out(101, "203.0.113.11", 443),
            out(101, "198.51.100.7", 5228),
            out(102, "203.0.113.80", 80),
            out(103, "198.51.100.21", 80),
            listen(104, "0.0.0.0", 8000),
            listen(105, "0.0.0.0", 7777),
            listen(4, "0.0.0.0", 445),
            listen(101, "127.0.0.1", 9222),
        ]),
        firewall: Firewall {
            profile: Some("Public".into()),
            on: Some(true),
            rules: Some(vec![
                rule(python, "python (made up)", "Any", "Public"),
                rule(share, "Photo Share", "7777", "Private, Public"),
            ]),
        },
        dns: Some(vec![Resolvers {
            adapter: "Wi-Fi (made up)".into(),
            servers: vec![ip("192.168.1.1")],
            doh: Some(false),
        }]),
        browsers: vec![
            Browser { name: "Chrome".into(), mode: Some("automatic".into()) },
            Browser { name: "Edge".into(), mode: Some("secure".into()) },
        ],
        resolver: Some((Ipv4Addr::new(203, 0, 113, 53), Some("resolver.provider.example".into()))),
        identities: vec![
            Identity { server: Ipv4Addr::new(1, 1, 1, 1), reply: Some((0, Some("XYZ (made up)".into()))) },
            Identity { server: Ipv4Addr::new(9, 9, 9, 9), reply: None },
        ],
        made_up: Some((3, 0)),
        router: Some(Router {
            address: Ipv4Addr::new(192, 168, 1, 1),
            open: vec![53, 80],
            page: Some((200, None)),
            mappings: Some(vec![Mapping {
                external: "51413".into(),
                protocol: "TCP".into(),
                client: "192.168.1.15".into(),
                internal: "51413".into(),
                description: "game server (made up)".into(),
            }]),
        }),
        wifi: wifi().link,
    }
}

/// (last byte, mac tail or private first byte, name, source, usual delay)
type Member = (u8, &'static str, Option<(&'static str, Source)>, Option<f64>);

const HOUSE: [Member; 12] = [
    (1, "00:00:5e:00:53:01", Some(("hall-router", Source::Dns)), Some(2.1)),
    (23, "00:00:5e:00:53:23", Some(("study-laptop", Source::Own)), Some(0.3)),
    (11, "00:00:5e:00:53:11", Some(("Living Room TV", Source::Upnp)), Some(6.0)),
    (12, "da:00:00:00:53:12", Some(("Asha's phone", Source::Mdns)), Some(38.0)),
    (13, "6a:00:00:00:53:13", None, None),
    (14, "00:00:5e:00:53:14", Some(("Printer in the study", Source::Mdns)), Some(9.0)),
    (15, "00:00:5e:00:53:15", Some(("GAMES-PC", Source::NetBios)), Some(1.4)),
    (16, "00:00:5e:00:53:16", Some(("kitchen-speaker", Source::Mdns)), Some(14.0)),
    (17, "00:00:5e:00:53:17", None, Some(72.0)),
    (18, "00:00:5e:00:53:18", Some(("backup-box", Source::Dns)), Some(1.1)),
    (31, "fa:00:00:00:53:31", Some(("Ravi's tablet", Source::Mdns)), Some(24.0)),
    (42, "c2:00:00:00:53:42", Some(("A visitor's phone", Source::Mdns)), Some(17.0)),
];

const MAKERS: &str = "MA-L,00005E,Example Devices (made up),x\n";

/// A repeatable wobble in 0..1, so the demo looks alive but never random.
fn wobble(tick: u64, salt: u64) -> f64 {
    let x = (tick.wrapping_mul(2_654_435_761) ^ salt.wrapping_mul(40_503)).wrapping_mul(2_246_822_519);
    ((x >> 16) % 1000) as f64 / 1000.0
}

/// The tablet leaves and returns; the visitor arrives after a moment.
fn at_home(last: u8, sweep: u64) -> bool {
    match last {
        31 => !(4..12).contains(&(sweep % 16)),
        42 => sweep >= 2,
        _ => true,
    }
}

fn health_tick(app: &Shared, scene: Scene, tick: u64, at: u64) {
    let mut a = lock(app);
    a.router.push(at, Some(1.8 + wobble(tick, 1) * 1.5));
    let internet = match scene {
        Scene::Outage => None,
        Scene::Home | Scene::DeadDns => (tick % 211 != 13).then(|| 21.0 + wobble(tick, 2) * 9.0),
    };
    a.internet.push(at, internet);
}

fn sweep(app: &Shared, scene: Scene, chosen: &Chosen, n: u64) {
    let seen: Vec<Seen> = HOUSE
        .iter()
        .filter(|m| at_home(m.0, n))
        .map(|&(last, mac, _, delay)| Seen {
            ip: Ipv4Addr::new(192, 168, 1, last),
            mac: Some(mac.into()),
            ping_ms: delay.map(|d| d * (0.9 + wobble(n, last.into()) * 0.2)),
            reach: Some(if last == 17 && delay.is_none() { Reach::Remembered } else { Reach::Confirmed }),
        })
        .collect();
    let mut a = lock(app);
    let makers = a.makers.clone();
    a.tracker.sweep(&seen, Ipv4Addr::new(192, 168, 1, 1), Ipv4Addr::new(192, 168, 1, 23), &makers, now());
    for &(_, mac, name, _) in &HOUSE {
        if let Some((name, from)) = name {
            a.tracker.name(mac, name.into(), from);
        }
    }
    a.swept_at = Some(now());
    let ms = |base: f64, salt| Some(base + wobble(n, salt) * 6.0);
    // After the pretend fix, "your network's" server is the chosen one.
    let own = chosen.lock().unwrap().first().map(IpAddr::to_string);
    let dead = scene == Scene::DeadDns && own.is_none();
    let lookup = |server: &str, who: &str, ms: Option<f64>| {
        let failed = match who {
            "your network's" => dead,
            _ => scene == Scene::Outage,
        };
        Lookup {
            server: server.into(),
            who: who.into(),
            ms: ms.filter(|_| !failed),
            note: failed.then(|| "no answer within 2 s".into()),
            at: now(),
        }
    };
    let own = own.unwrap_or_else(|| "192.168.1.1".into());
    let mut round = vec![lookup(&own, "your network's", ms(4.0, 11))];
    let public = [("1.1.1.1", "Cloudflare", 22.0, 12), ("8.8.8.8", "Google", 31.0, 13), ("9.9.9.9", "Quad9", 44.0, 14)];
    round.extend(public.into_iter().filter(|p| p.0 != own).map(|(s, who, base, salt)| lookup(s, who, ms(base, salt))));
    a.set_dns(round);
}

fn wifi() -> Wifi {
    let radio = |ssid: &str, channel, signal: &str| Radio {
        ssid: Some(ssid.into()),
        band: Some(if channel > 14 { "5 GHz" } else { "2.4 GHz" }.into()),
        channel: Some(channel),
        signal: Some(signal.into()),
        ..Radio::default()
    };
    Wifi {
        link: Some(Radio {
            rx_mbps: Some(866.7),
            tx_mbps: Some(650.0),
            standard: Some("802.11ac".into()),
            security: Some("WPA2-Personal".into()),
            cipher: Some("CCMP".into()),
            ..radio("Demo Home", 149, "74%")
        }),
        nearby: vec![
            Radio { busy_pct: Some(16), ..radio("Demo Home", 149, "74%") },
            radio("Demo Home", 6, "81%"),
            radio("Flat 4B", 6, "43%"),
            radio("Corner Cafe", 1, "22%"),
            radio("Upstairs", 149, "31%"),
        ],
        note: None,
        nearby_note: Some("Made-up networks.".into()),
    }
}

/// A made-up week: the laptop sleeps each night, the internet drops out for
/// ten minutes yesterday, and a visitor comes and goes.
pub fn past(now: u64) -> History {
    const MINUTE: u64 = 60_000;
    let mut h = History::default();
    for ago in (1..7 * 24 * 60).rev() {
        let t = now - ago * MINUTE;
        let asleep = (t / MINUTE + 330) % 1440 < 420; // about 1 to 8 at night, India
        if asleep && ago > 180 {
            continue;
        }
        let outage = (1500..1510).contains(&ago);
        let busy = (t / MINUTE / 60).is_multiple_of(7);
        let stat = |base: f64, salt: u64, lost: u32| Stat {
            sent: 30,
            lost,
            median: (lost < 30).then(|| (base + wobble(ago, salt) * base * 0.3 * if busy { 3.0 } else { 1.0 }).round()),
            jitter: (lost < 29).then(|| (1.0 + wobble(ago, salt + 1) * 4.0).round()),
        };
        let lost = if outage { 30 } else { u32::from(wobble(ago, 9) > 0.93) };
        h.add(Line {
            t,
            r: Some(stat(2.0, 1, 0)),
            i: Some(stat(22.0, 3, lost)),
            d: Some(10 + (wobble(ago / 90, 5) * 3.0) as u32),
            ..Line::default()
        });
        let event = |what: &str, ip: &str, name: &str| Line {
            t,
            what: Some(what.into()),
            ip: Some(ip.into()),
            name: Some(name.into()),
            ..Line::default()
        };
        match ago {
            2880 => h.add(event("New on the network", "192.168.1.42", "A visitor's phone")),
            2700 => h.add(event("Gone", "192.168.1.42", "A visitor's phone")),
            95 => h.add(event("Gone", "192.168.1.31", "Ravi's tablet")),
            40 => h.add(event("Back again", "192.168.1.31", "Ravi's tablet")),
            _ => {}
        }
    }
    h
}

pub fn start(app: Shared, scene: Scene, chosen: Chosen) {
    {
        let mut a = lock(&app);
        a.demo = true;
        a.history = past(now());
        a.makers = Arc::new(Makers::parse(MAKERS));
        a.network =
            Some(Network { address: "192.168.1.23".into(), prefix: 24, gateway: "192.168.1.1".into(), swept: 24 });
        a.wifi = Some(wifi());
    }
    // Two minutes of history, so the charts are not empty at the start.
    let start = now();
    (0..60).for_each(|i| health_tick(&app, scene, i, start - (60 - i) * 2000));
    // Three rounds, so the diagnosis has a short history from the start.
    (0..3).for_each(|_| sweep(&app, scene, &chosen, 0));
    thread::spawn(move || {
        let mut tick = 60;
        loop {
            thread::sleep(Duration::from_secs(2));
            health_tick(&app, scene, tick, now());
            tick += 1;
            if tick % 3 == 0 {
                sweep(&app, scene, &chosen, (tick - 60) / 3);
            }
        }
    });
}
