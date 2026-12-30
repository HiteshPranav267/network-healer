//! A made-up household, for screenshots and tests. Nothing is probed. The
//! addresses are private ones and the MACs come from the documentation block
//! of RFC 7042, apart from the "private address" ones.

use crate::oui::Makers;
use crate::parse::Reach;
use crate::state::{Lookup, Network, Shared, lock, now};
use crate::track::{Seen, Source};
use crate::wifi::{Radio, Wifi};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scene {
    Home,
    /// The internet is down, the house is fine.
    Outage,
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
        Scene::Home => (tick % 47 != 13).then(|| 21.0 + wobble(tick, 2) * 9.0),
    };
    a.internet.push(at, internet);
}

fn sweep(app: &Shared, scene: Scene, n: u64) {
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
    let lookup = |server: &str, who: &str, ms: Option<f64>| Lookup {
        server: server.into(),
        who: who.into(),
        ms: ms.filter(|_| scene == Scene::Home || who == "your network's"),
        note: (scene == Scene::Outage && who != "your network's").then(|| "no answer within 2 s".into()),
        at: now(),
    };
    a.dns = vec![
        lookup("192.168.1.1", "your network's", ms(4.0, 11)),
        lookup("1.1.1.1", "Cloudflare", ms(22.0, 12)),
        lookup("8.8.8.8", "Google", ms(31.0, 13)),
        lookup("9.9.9.9", "Quad9", ms(44.0, 14)),
    ];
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
            ..radio("Demo Home", 149, "74%")
        }),
        nearby: vec![
            radio("Demo Home", 149, "74%"),
            radio("Demo Home", 6, "81%"),
            radio("Flat 4B", 6, "43%"),
            radio("Corner Cafe", 1, "22%"),
            radio("Upstairs", 149, "31%"),
        ],
        note: None,
        nearby_note: Some("Made-up networks.".into()),
    }
}

pub fn start(app: Shared, scene: Scene) {
    {
        let mut a = lock(&app);
        a.demo = true;
        a.makers = Arc::new(Makers::parse(MAKERS));
        a.network =
            Some(Network { address: "192.168.1.23".into(), prefix: 24, gateway: "192.168.1.1".into(), swept: 24 });
        a.wifi = Some(wifi());
    }
    // Two minutes of history, so the charts are not empty at the start.
    let start = now();
    (0..60).for_each(|i| health_tick(&app, scene, i, start - (60 - i) * 2000));
    sweep(&app, scene, 0);
    thread::spawn(move || {
        let mut tick = 60;
        loop {
            thread::sleep(Duration::from_secs(2));
            health_tick(&app, scene, tick, now());
            tick += 1;
            if tick % 3 == 0 {
                sweep(&app, scene, (tick - 60) / 3);
            }
        }
    });
}
