//! Pinging one device because the user asked: one a second, at most `LIMIT`,
//! and only one target at a time.

use crate::health;
use crate::net;
use crate::state::{Shared, lock};
use serde::Serialize;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const LIMIT: usize = 60;

/// One ping of an address; the number says which try this is. None: no reply.
pub type Probe = Box<dyn Fn(Ipv4Addr, usize) -> Option<f64> + Send + Sync>;

/// Only private addresses, and never a whole network at once. `link` is this
/// laptop's address and prefix, if it is connected.
pub fn allowed(target: &str, link: Option<(Ipv4Addr, u8)>) -> Result<Ipv4Addr, &'static str> {
    let ip: Ipv4Addr = target.parse().map_err(|_| "That is not an IPv4 address, such as 192.168.1.20.")?;
    if !net::is_private(ip) {
        return Err(
            "Refused: only private home-network addresses (10.x, 172.16-31.x, 192.168.x, 169.254.x) are pinged.",
        );
    }
    if let Some((own, prefix)) = link
        && prefix <= 30
        && net::same_subnet(ip, own, prefix)
    {
        let host = u32::from(ip) & !net::mask(prefix);
        if host == 0 || host == !net::mask(prefix) {
            return Err("Refused: that address means the whole network, not one device.");
        }
    }
    Ok(ip)
}

pub struct Session {
    pub address: Ipv4Addr,
    pub running: bool,
    /// Round trips in order; None is a lost ping.
    pub samples: Vec<Option<f64>>,
    run: u64,
}

/// The session as the page shows it.
#[derive(Debug, Serialize)]
pub struct View<'a> {
    pub address: String,
    pub running: bool,
    pub limit: usize,
    pub sent: usize,
    pub lost: usize,
    pub loss_pct: Option<f64>,
    pub min_ms: Option<f64>,
    pub median_ms: Option<f64>,
    pub max_ms: Option<f64>,
    /// RFC 4689 3.2.5, as in the health panel.
    pub jitter_ms: Option<f64>,
    pub samples: &'a [Option<f64>],
}

impl Session {
    pub fn view(&self) -> View<'_> {
        let replies: Vec<f64> = self.samples.iter().filter_map(|&s| s).collect();
        let sent = self.samples.len();
        let lost = sent - replies.len();
        View {
            address: self.address.to_string(),
            running: self.running,
            limit: LIMIT,
            sent,
            lost,
            loss_pct: (sent > 0).then(|| lost as f64 * 100.0 / sent as f64),
            min_ms: replies.iter().copied().min_by(f64::total_cmp),
            median_ms: health::median(replies.clone()),
            max_ms: replies.iter().copied().max_by(f64::total_cmp),
            jitter_ms: health::jitter(&replies),
            samples: &self.samples,
        }
    }
}

pub struct Pinger {
    probe: Probe,
    every: Duration,
    /// When the last ping went out, shared by all runs: restarting quickly
    /// cannot send faster than one per `every`.
    last: Mutex<Option<Instant>>,
    runs: AtomicU64,
}

impl Pinger {
    pub fn new(probe: Probe, every: Duration) -> Pinger {
        Pinger { probe, every, last: Mutex::new(None), runs: AtomicU64::new(0) }
    }

    /// Drop whatever was being pinged and start on `target`.
    pub fn start(self: &Arc<Self>, app: &Shared, target: Ipv4Addr) {
        let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        lock(app).ping = Some(Session { address: target, running: true, samples: Vec::new(), run });
        let (pinger, app) = (self.clone(), app.clone());
        thread::spawn(move || {
            let wanted = |app: &Shared| lock(app).ping.as_ref().is_some_and(|s| s.run == run && s.running);
            for n in 0..LIMIT {
                {
                    let mut last = pinger.last.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(at) = *last {
                        thread::sleep(pinger.every.saturating_sub(at.elapsed()));
                    }
                    if !wanted(&app) {
                        return;
                    }
                    *last = Some(Instant::now());
                }
                let reply = (pinger.probe)(target, n);
                let mut a = lock(&app);
                let Some(s) = a.ping.as_mut().filter(|s| s.run == run && s.running) else { return };
                s.samples.push(reply);
                s.running = s.samples.len() < LIMIT;
            }
        });
    }

    pub fn stop(app: &Shared) {
        if let Some(s) = lock(app).ping.as_mut() {
            s.running = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    fn finished(app: &Shared) {
        let start = Instant::now();
        while lock(app).ping.as_ref().is_some_and(|s| s.running) {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn stats_with_losses() {
        let s = Session {
            address: ip("192.168.1.9"),
            running: false,
            samples: vec![Some(4.0), Some(6.0), None, Some(5.0), Some(12.0)],
            run: 1,
        };
        let v = s.view();
        assert_eq!((v.sent, v.lost, v.loss_pct), (5, 1, Some(20.0)));
        assert_eq!((v.min_ms, v.median_ms, v.max_ms), (Some(4.0), Some(5.5), Some(12.0)));
        // Received 4, 6, 5, 12: steps 2, 1, 7.
        assert_eq!(v.jitter_ms, Some(10.0 / 3.0));
        let none = Session { samples: vec![None, None], ..s };
        let v = none.view();
        assert_eq!((v.loss_pct, v.min_ms, v.median_ms, v.max_ms, v.jitter_ms), (Some(100.0), None, None, None, None));
        assert!(serde_json::to_string(&v).unwrap().contains("\"samples\":[null,null]"), "lost, never 0");
    }

    #[test]
    fn only_single_private_addresses() {
        let link = Some((ip("192.168.1.23"), 24));
        for ok in ["192.168.1.1", "192.168.1.254", "10.0.0.5", "172.20.1.1", "169.254.3.4"] {
            assert!(allowed(ok, link).is_ok(), "{ok}");
        }
        for bad in ["8.8.8.8", "100.64.0.1", "127.0.0.1", "224.0.0.1", "255.255.255.255", "0.0.0.0"] {
            assert!(allowed(bad, link).unwrap_err().contains("private"), "{bad}");
        }
        for whole in ["192.168.1.0", "192.168.1.255"] {
            assert!(allowed(whole, link).unwrap_err().contains("whole network"), "{whole}");
        }
        for junk in ["", "router", "192.168.1.1; reboot", "fe80::1"] {
            assert!(allowed(junk, link).is_err(), "{junk}");
        }
    }

    #[test]
    fn stops_after_the_limit() {
        let sent = Arc::new(AtomicU64::new(0));
        let count = sent.clone();
        let probe: Probe = Box::new(move |_, n| {
            count.fetch_add(1, Ordering::SeqCst);
            (n % 3 != 0).then_some(1.0)
        });
        let pinger = Arc::new(Pinger::new(probe, Duration::ZERO));
        let app = Shared::default();
        pinger.start(&app, ip("192.168.1.9"));
        finished(&app);
        thread::sleep(Duration::from_millis(30));
        assert_eq!(sent.load(Ordering::SeqCst), LIMIT as u64);
        assert_eq!(lock(&app).ping.as_ref().unwrap().view().lost, 20);
    }

    #[test]
    fn one_target_at_a_time_and_never_faster() {
        let log: Arc<Mutex<Vec<(Ipv4Addr, Instant)>>> = Arc::default();
        let seen = log.clone();
        let probe: Probe = Box::new(move |a, _| {
            seen.lock().unwrap().push((a, Instant::now()));
            Some(1.0)
        });
        let every = Duration::from_millis(40);
        let pinger = Arc::new(Pinger::new(probe, every));
        let app = Shared::default();
        let (a, b) = (ip("192.168.1.9"), ip("192.168.1.10"));
        pinger.start(&app, a);
        thread::sleep(Duration::from_millis(100));
        pinger.start(&app, b);
        thread::sleep(Duration::from_millis(150));
        Pinger::stop(&app);
        thread::sleep(Duration::from_millis(100));
        let log = log.lock().unwrap().clone();
        let switched = log.iter().position(|l| l.0 == b).unwrap();
        assert!(switched > 0 && log[switched..].iter().all(|l| l.0 == b), "the first target is dropped");
        // A little slack for the clock's grain.
        assert!(log.windows(2).all(|w| w[1].1 - w[0].1 >= every - Duration::from_millis(5)), "{log:?}");
        let held = lock(&app).ping.as_ref().unwrap().samples.len();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(lock(&app).ping.as_ref().unwrap().samples.len(), held, "stop means stop");
    }
}
