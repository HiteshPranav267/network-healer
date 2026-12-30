//! Who is on the network, built up from one sweep after another.

use crate::health;
use crate::oui::{self, Makers};
use crate::parse::Reach;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;

/// A device is only called gone after this many sweeps without it.
const MISSES: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Here,
    /// In the address table, but nothing has confirmed it lately.
    Quiet,
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Router,
    Laptop,
    Device,
}

/// What one sweep learnt about one address.
pub struct Seen {
    pub ip: Ipv4Addr,
    pub mac: Option<String>,
    pub ping_ms: Option<f64>,
    pub reach: Option<Reach>,
}

/// Where a name came from; a higher one replaces a lower one.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize)]
pub enum Source {
    #[serde(rename = "NetBIOS")]
    NetBios,
    #[serde(rename = "DNS")]
    Dns,
    #[serde(rename = "mDNS")]
    Mdns,
    #[serde(rename = "UPnP")]
    Upnp,
    #[serde(rename = "this laptop")]
    Own,
}

#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub id: String,
    /// The number on the chart. Never reused.
    pub num: u32,
    pub ip: Ipv4Addr,
    pub mac: Option<String>,
    /// The MAC is made up for privacy, so the maker cannot be known.
    pub private_mac: bool,
    pub maker: Option<String>,
    pub name: Option<String>,
    pub name_from: Option<Source>,
    pub kind: Kind,
    pub status: Status,
    /// Median of its last few ping replies. None: it never answered one.
    pub rtt_ms: Option<f64>,
    pub answered_last: bool,
    pub first_seen: u64,
    /// None until something has confirmed it is really there.
    pub last_seen: Option<u64>,
    #[serde(skip)]
    pings: VecDeque<f64>,
    #[serde(skip)]
    misses: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub at: u64,
    pub id: Option<String>,
    /// What happened, without a name: the page adds the name it knows now,
    /// which is often learnt after the device arrives.
    pub what: Option<&'static str>,
    pub text: String,
}

#[derive(Default)]
pub struct Tracker {
    pub devices: BTreeMap<String, Device>,
    pub events: VecDeque<Event>,
    next: u32,
    sweeps: u32,
}

impl Device {
    pub fn label(&self) -> String {
        match (&self.name, self.kind) {
            (Some(n), _) => n.clone(),
            (None, Kind::Router) => "the router".into(),
            (None, _) => format!("device {} ({})", self.num, self.ip),
        }
    }
}

impl Tracker {
    pub fn note(&mut self, at: u64, id: Option<String>, text: String) {
        self.events.push_front(Event { at, id, what: None, text });
        self.events.truncate(50);
    }

    fn moved(&mut self, at: u64, id: &str, what: &'static str, label: &str) {
        self.note(at, Some(id.to_string()), format!("{what}: {label}"));
        self.events[0].what = Some(what);
    }

    /// Fold in one finished sweep. `gateway` and `own` decide each kind.
    pub fn sweep(&mut self, seen: &[Seen], gateway: Ipv4Addr, own: Ipv4Addr, makers: &Makers, now: u64) {
        let first = self.sweeps == 0;
        self.sweeps += 1;
        let mut found = Vec::new();
        for s in seen {
            if s.mac.is_none() && s.ping_ms.is_none() {
                continue;
            }
            // The same hardware keeps its identity when its address changes.
            let id = s.mac.clone().unwrap_or_else(|| {
                let known = self.devices.values().find(|d| d.ip == s.ip);
                known.map_or_else(|| s.ip.to_string(), |d| d.id.clone())
            });
            if s.mac.is_some() {
                self.devices.remove(&s.ip.to_string());
            }
            let present = s.ping_ms.is_some() || s.reach == Some(Reach::Confirmed) || s.ip == own;
            let new = !self.devices.contains_key(&id);
            if new {
                self.next += 1;
            }
            let num = self.next;
            let d = self.devices.entry(id.clone()).or_insert_with(|| Device {
                id: id.clone(),
                num,
                ip: s.ip,
                mac: s.mac.clone(),
                private_mac: s.mac.as_deref().is_some_and(oui::is_private_mac),
                maker: None,
                name: None,
                name_from: None,
                kind: Kind::Device,
                status: Status::Quiet,
                rtt_ms: None,
                answered_last: false,
                first_seen: now,
                last_seen: None,
                pings: VecDeque::new(),
                misses: 0,
            });
            d.ip = s.ip;
            d.kind = match s.ip {
                ip if ip == gateway => Kind::Router,
                ip if ip == own => Kind::Laptop,
                _ => Kind::Device,
            };
            d.maker = d.mac.as_deref().and_then(|m| makers.lookup(m)).map(String::from);
            d.answered_last = s.ping_ms.is_some();
            if let Some(ms) = s.ping_ms {
                d.pings.push_back(ms);
                if d.pings.len() > 5 {
                    d.pings.pop_front();
                }
                d.rtt_ms = health::median(d.pings.iter().copied().collect());
            }
            let was = d.status;
            if present {
                d.status = Status::Here;
                d.misses = 0;
                d.last_seen = Some(now);
            } else {
                d.misses = d.misses.saturating_add(1);
                if d.misses >= MISSES || new || was == Status::Left {
                    d.status = Status::Quiet;
                }
            }
            let label = d.label();
            if !first && new && d.status == Status::Here {
                self.moved(now, &id, "New on the network", &label);
            } else if was == Status::Left && self.devices[&id].status == Status::Here {
                self.moved(now, &id, "Back again", &label);
            }
            found.push(id);
        }
        let mut gone = Vec::new();
        for d in self.devices.values_mut() {
            if d.status == Status::Left || found.contains(&d.id) {
                continue;
            }
            d.misses = d.misses.saturating_add(1);
            d.answered_last = false;
            if d.misses >= MISSES {
                d.status = Status::Left;
                // Never confirmed means it was probably an old table entry.
                if d.last_seen.is_some() {
                    gone.push((d.id.clone(), d.label()));
                }
            }
        }
        for (id, label) in gone {
            self.moved(now, &id, "Gone", &label);
        }
        self.devices.retain(|_, d| d.status != Status::Left || d.last_seen.is_some());
    }

    pub fn name(&mut self, id: &str, name: String, from: Source) {
        if let Some(d) = self.devices.get_mut(id)
            && d.name_from.is_none_or(|old| from >= old)
        {
            d.name = Some(name);
            d.name_from = Some(from);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u8) -> Ipv4Addr {
        Ipv4Addr::new(192, 168, 1, n)
    }

    fn seen(n: u8, ping: Option<f64>, reach: Reach) -> Seen {
        Seen { ip: ip(n), mac: Some(format!("00:00:5e:00:53:{n:02x}")), ping_ms: ping, reach: Some(reach) }
    }

    fn sweep(t: &mut Tracker, at: u64, s: &[Seen]) {
        t.sweep(s, ip(1), ip(2), &Makers::default(), at);
    }

    #[test]
    fn arrive_leave_return() {
        let mut t = Tracker::default();
        let router = || seen(1, Some(2.0), Reach::Confirmed);
        sweep(&mut t, 1, &[router()]);
        assert!(t.events.is_empty(), "the first sweep is an inventory, not news");
        sweep(&mut t, 2, &[router(), seen(9, None, Reach::Confirmed)]);
        assert!(t.events[0].text.starts_with("New on"));
        let id = "00:00:5e:00:53:09";
        assert_eq!((t.devices[id].status, t.devices[id].rtt_ms, t.devices[id].num), (Status::Here, None, 2));
        sweep(&mut t, 3, &[router()]);
        assert_eq!(t.devices[id].status, Status::Here, "one miss is not enough");
        sweep(&mut t, 4, &[router()]);
        assert_eq!((t.devices[id].status, t.devices[id].last_seen), (Status::Left, Some(2)));
        assert!(t.events[0].text.starts_with("Gone"));
        sweep(&mut t, 5, &[router(), seen(9, Some(7.0), Reach::Confirmed)]);
        assert!(t.events[0].text.starts_with("Back"));
        assert_eq!(t.devices[id].num, 2);
    }

    #[test]
    fn a_stale_entry_is_not_called_present() {
        let mut t = Tracker::default();
        sweep(&mut t, 1, &[seen(7, None, Reach::Remembered)]);
        let d = &t.devices["00:00:5e:00:53:07"];
        assert_eq!((d.status, d.last_seen), (Status::Quiet, None));
        sweep(&mut t, 2, &[]);
        sweep(&mut t, 3, &[]);
        assert!(t.devices.is_empty() && t.events.is_empty());
    }

    #[test]
    fn kinds_names_and_private_addresses() {
        let mut t = Tracker::default();
        let mut phone = seen(5, Some(3.0), Reach::Confirmed);
        phone.mac = Some("da:00:00:00:00:05".into());
        sweep(&mut t, 1, &[seen(1, Some(1.0), Reach::Confirmed), phone]);
        assert_eq!(t.devices["00:00:5e:00:53:01"].kind, Kind::Router);
        assert!(t.devices["da:00:00:00:00:05"].private_mac);
        t.name("da:00:00:00:00:05", "Phone".into(), Source::Mdns);
        t.name("da:00:00:00:00:05", "PHONE".into(), Source::NetBios);
        assert_eq!(t.devices["da:00:00:00:00:05"].name.as_deref(), Some("Phone"));
    }
}
