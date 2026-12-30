//! Everything the page is told, in one struct. It is sent whole every time, so
//! the page can never mix an old part with a new one.

use crate::channels;
use crate::diagnose::{self, DnsFact, Facts, Report};
use crate::fixer;
use crate::health::{Health, State, Window};
use crate::history::{self, History};
use crate::oui::Makers;
use crate::pinger;
use crate::privacy;
use crate::track::{Device, Event, Tracker};
use crate::wifi::Wifi;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard};

/// How many lookups per server are remembered for the diagnosis.
const DNS_HISTORY: usize = 10;

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Network {
    pub address: String,
    pub prefix: u8,
    pub gateway: String,
    /// The prefix actually swept; larger than `prefix` on a big network.
    pub swept: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct Lookup {
    pub server: String,
    pub who: String,
    /// None: no usable answer. `note` says what happened.
    pub ms: Option<f64>,
    pub note: Option<String>,
    pub at: u64,
}

/// The privacy check's progress and result. The result lists programs, so it
/// is not in the snapshot: it is fetched with the key.
#[derive(Default)]
pub struct Privacy {
    pub at: Option<u64>,
    pub progress: Option<String>,
    pub report: Option<privacy::Report>,
}

#[derive(Default)]
pub struct App {
    pub history: History,
    /// The newest event already written to the history.
    recorded: u64,
    /// The newest ping sample already in the history.
    sampled: u64,
    /// The device the user is pinging, or last pinged.
    pub ping: Option<pinger::Session>,
    pub privacy: Privacy,
    pub demo: bool,
    pub network: Option<Network>,
    pub problem: Option<String>,
    pub tracker: Tracker,
    pub router: Window,
    pub internet: Window,
    /// Other evidence that the far end works although it ignores ping.
    pub router_works: bool,
    pub internet_works: bool,
    pub dns: Vec<Lookup>,
    /// Recent lookup times per server, oldest first; None is a failure.
    dns_log: BTreeMap<String, VecDeque<Option<f64>>>,
    /// A 169.254 address seen while there is no connection.
    pub self_assigned: Option<Ipv4Addr>,
    pub fix: fixer::View,
    pub wifi: Option<Wifi>,
    pub makers: Arc<Makers>,
    pub makers_note: Option<String>,
    pub swept_at: Option<u64>,
    seq: u64,
}

pub type Shared = Arc<Mutex<App>>;

/// A thread that panicked must not take the whole page down with it.
pub fn lock(app: &Shared) -> MutexGuard<'_, App> {
    app.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Serialize)]
struct Snapshot<'a> {
    seq: u64,
    now: u64,
    demo: bool,
    headline: String,
    mood: State,
    problem: &'a Option<String>,
    network: &'a Option<Network>,
    devices: Vec<&'a Device>,
    events: Vec<&'a Event>,
    router: Health,
    internet: Health,
    dns: &'a [Lookup],
    wifi: &'a Option<Wifi>,
    makers: usize,
    makers_note: &'a Option<String>,
    swept_at: Option<u64>,
    diagnosis: Report,
    fix: &'a fixer::View,
    ping: Option<pinger::View<'a>>,
    channels: Vec<channels::Band>,
    privacy_at: Option<u64>,
    privacy_progress: &'a Option<String>,
}

/// One sentence for the top of the page. "Well" needs measurements behind it.
pub fn headline(router: State, internet: State, dns: &[Lookup]) -> (String, State) {
    use State::*;
    let answered = |l: &Lookup| l.ms.is_some();
    let own_failed = dns.iter().any(|l| l.who == "your network's" && !answered(l));
    let others_work = dns.iter().any(|l| l.who != "your network's" && answered(l));
    let (words, mood) = match (router, internet) {
        (Down, Down | Unknown) => ("Your router is not answering.", Down),
        (Silent, Down) => ("The internet is not answering.", Down),
        (_, Down) => ("Your router answers, but the internet does not.", Down),
        _ if !dns.is_empty() && !dns.iter().any(answered) => {
            ("No DNS server is answering, so names cannot be looked up.", Down)
        }
        _ if own_failed && others_work => ("Your network's DNS server is not answering, although others are.", Slow),
        (Slow, _) => ("The link to your router is struggling.", Slow),
        (_, Slow) => ("The internet connection is slow or unsteady.", Slow),
        (Unknown, _) | (_, Unknown) => ("Still measuring.", Unknown),
        (_, Unsure) => ("Not sure yet: some pings to the internet are being lost, too few to judge.", Unsure),
        (Unsure, _) => ("Not sure yet: some pings to the router are being lost, too few to judge.", Unsure),
        (Silent, _) | (_, Silent) => ("Traffic gets through, though part of it cannot be measured.", Silent),
        (Down, _) => ("Your router is not answering, yet the internet does.", Slow),
        (Good, Good) if dns.is_empty() => ("Router and internet answer well. DNS not yet measured.", Unknown),
        (Good, Good) => ("Router, internet and name lookups are answering well.", Good),
    };
    (words.to_string(), mood)
}

impl App {
    /// A finished round of lookups.
    pub fn set_dns(&mut self, round: Vec<Lookup>) {
        for l in &round {
            let log = self.dns_log.entry(l.server.clone()).or_default();
            if log.len() == DNS_HISTORY {
                log.pop_front();
            }
            log.push_back(l.ms);
        }
        self.dns = round;
    }

    /// Write down the last minute: what was measured, and who came or went.
    pub fn record(&mut self, at: u64) {
        // A little over a minute, for a late timer, and never a sample twice.
        let since = self.sampled.max(at.saturating_sub(65_000));
        let minute = |w: &Window, works: bool| {
            let health = w.health("", &crate::health::ROUTER, works);
            let samples: Vec<Option<f64>> = health.samples.iter().filter(|s| s.0 > since).map(|s| s.1).collect();
            history::stat(&samples, works)
        };
        // Without a connection the windows are old, and nothing is measured.
        if self.problem.is_none() {
            let newest = |w: &Window| w.health("", &crate::health::ROUTER, true).samples.last().map_or(0, |s| s.0);
            let sampled = newest(&self.router).max(newest(&self.internet)).max(self.sampled);
            let router = minute(&self.router, self.router_works);
            let internet = minute(&self.internet, self.internet_works);
            let here = self.swept_at.map(|_| {
                self.tracker.devices.values().filter(|d| d.status == crate::track::Status::Here).count() as u32
            });
            if router.is_some() || internet.is_some() || here.is_some() {
                self.history.add(history::Line { t: at, r: router, i: internet, d: here, ..Default::default() });
            }
            self.sampled = sampled;
        }
        let new: Vec<history::Line> = self
            .tracker
            .events
            .iter()
            .rev()
            .filter(|e| e.at > self.recorded)
            .map(|e| {
                let device = e.id.as_ref().and_then(|id| self.tracker.devices.get(id));
                history::Line {
                    t: e.at,
                    what: Some(e.what.map_or_else(|| e.text.clone(), String::from)),
                    ip: device.map(|d| d.ip.to_string()),
                    name: device.and_then(|d| d.name.clone()),
                    ..Default::default()
                }
            })
            .collect();
        for line in new {
            self.recorded = self.recorded.max(line.t);
            self.history.add(line);
        }
    }

    pub fn forget_dns(&mut self) {
        self.dns.clear();
        self.dns_log.clear();
    }

    fn dns_facts(&self) -> Vec<DnsFact> {
        self.dns
            .iter()
            .filter_map(|l| {
                let log = self.dns_log.get(&l.server)?;
                Some(DnsFact {
                    own: l.who == "your network's",
                    server: l.server.clone(),
                    tries: log.len(),
                    failed: log.iter().filter(|t| t.is_none()).count(),
                    failing_now: log.iter().rev().take_while(|t| t.is_none()).count(),
                    median_ms: crate::health::median(log.iter().copied().flatten().collect()),
                })
            })
            .collect()
    }

    pub fn snapshot(&mut self) -> String {
        self.seq += 1;
        let router = self.router.health("The router", &crate::health::ROUTER, self.router_works);
        let internet = self.internet.health("The internet", &crate::health::INTERNET, self.internet_works);
        let (headline, mood) = match &self.problem {
            Some(p) => (p.clone(), State::Unknown),
            None => headline(router.state, internet.state, &self.dns),
        };
        let mut devices: Vec<&Device> = self.tracker.devices.values().collect();
        devices.sort_by_key(|d| d.num);
        let diagnosis = diagnose::diagnose(&Facts {
            connected: self.problem.is_none(),
            self_assigned: self.self_assigned,
            router: &router,
            internet: &internet,
            dns: &self.dns_facts(),
            wifi: self.wifi.as_ref(),
        });
        let snapshot = Snapshot {
            seq: self.seq,
            now: now(),
            demo: self.demo,
            headline,
            mood,
            problem: &self.problem,
            network: &self.network,
            devices,
            events: self.tracker.events.iter().collect(),
            router,
            internet,
            dns: &self.dns,
            wifi: &self.wifi,
            makers: self.makers.len(),
            makers_note: &self.makers_note,
            swept_at: self.swept_at,
            diagnosis,
            fix: &self.fix,
            ping: self.ping.as_ref().map(pinger::Session::view),
            channels: self.wifi.as_ref().map(channels::view).unwrap_or_default(),
            privacy_at: self.privacy.at,
            privacy_progress: &self.privacy.progress,
        };
        serde_json::to_string(&snapshot).unwrap_or_else(|_| "{}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(who: &str, ms: Option<f64>) -> Lookup {
        Lookup { server: "192.0.2.1".into(), who: who.into(), ms, note: None, at: 0 }
    }

    #[test]
    fn headline_only_says_well_when_measured() {
        use State::*;
        let ok = [lookup("your network's", Some(5.0))];
        assert_eq!(headline(Good, Good, &ok).1, Good);
        assert_eq!(headline(Unknown, Unknown, &[]).1, Unknown);
        assert_eq!(headline(Good, Unknown, &ok).1, Unknown);
        assert_eq!(headline(Good, Good, &[]).1, Unknown);
        assert_eq!(headline(Good, Down, &ok).1, Down);
        assert_eq!(headline(Down, Unknown, &[]).1, Down);
        let (words, mood) = headline(Good, Unsure, &ok);
        assert!(mood == Unsure && words.starts_with("Not sure yet") && !words.contains("slow"));
        let own_dead = [lookup("your network's", None), lookup("Cloudflare", Some(9.0))];
        assert!(headline(Good, Good, &own_dead).0.contains("DNS server"));
        assert_eq!(headline(Good, Good, &[lookup("your network's", None)]).1, Down);
    }

    #[test]
    fn lookups_are_remembered_for_the_diagnosis() {
        let mut a = App::default();
        for ms in [Some(5.0), None, None] {
            a.set_dns(vec![lookup("your network's", ms)]);
        }
        let f = &a.dns_facts()[0];
        assert_eq!((f.own, f.tries, f.failed, f.failing_now, f.median_ms), (true, 3, 2, 2, Some(5.0)));
        (0..20).for_each(|_| a.set_dns(vec![lookup("your network's", Some(1.0))]));
        assert_eq!(a.dns_facts()[0].tries, DNS_HISTORY);
        a.forget_dns();
        assert!(a.dns_facts().is_empty());
    }

    #[test]
    fn a_minute_is_recorded_only_from_what_was_measured() {
        let mut a = App::default();
        a.record(100_000);
        assert!(a.history.view(100_000, history::Span::Hour).internet_all.is_none());
        a.router.push(95_000, Some(2.0));
        a.router.push(10_000, Some(9.0)); // older than a minute
        a.internet.push(95_000, None);
        a.internet_works = true; // it ignores ping: not measured
        a.tracker.note(99_000, None, "The network changed.".into());
        a.record(100_000);
        a.record(100_001);
        let v = a.history.view(100_000, history::Span::Hour);
        assert_eq!(v.router_all.unwrap().sent, 1);
        assert!(v.internet_all.is_none());
        assert_eq!(v.events.len(), 1, "an event is written once");
        a.problem = Some("lost".into());
        a.router.push(200_000, Some(2.0));
        a.record(200_000);
        assert_eq!(a.history.view(200_000, history::Span::Hour).router.iter().flatten().count(), 1);
    }

    #[test]
    fn empty_app_claims_nothing() {
        let v: serde_json::Value = serde_json::from_str(&App::default().snapshot()).unwrap();
        assert_eq!(v["mood"], "unknown");
        assert_eq!(v["router"]["state"], "unknown");
        assert!(v["router"]["median_ms"].is_null() && v["wifi"].is_null());
    }
}
