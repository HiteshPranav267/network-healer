//! The threads that do the probing.

use crate::parse::{Link, Reach};
use crate::state::{Lookup, Network, Shared, lock, now};
use crate::track::{Kind, Seen, Source, Status, Tracker};
use crate::{dns, names, net, ping, platform, wifi};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Cloudflare's resolver: a nearby, well-known host that answers ping.
pub const INTERNET: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
const SWEEP_EVERY: Duration = Duration::from_secs(30);
/// Pause between probes of a sweep: at most about 100 a second.
const PACE: Duration = Duration::from_millis(10);

type Current = Arc<Mutex<Option<Link>>>;
type Job = Box<dyn FnMut(&Shared, &Current) + Send>;

fn current(link: &Current) -> Option<Link> {
    link.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

pub fn start(app: Shared, want: Option<Ipv4Addr>) {
    let link: Current = Arc::default();
    watch_once(&app, &link, want);
    let spawn = |every: Duration, mut job: Job| {
        let (app, link) = (app.clone(), link.clone());
        thread::spawn(move || {
            loop {
                let start = Instant::now();
                job(&app, &link);
                thread::sleep(every.saturating_sub(start.elapsed()).max(Duration::from_millis(200)));
            }
        });
    };
    spawn(Duration::from_secs(10), Box::new(move |a, l| watch_once(a, l, want)));
    spawn(Duration::from_secs(2), Box::new(health_once));
    spawn(Duration::from_secs(20), Box::new(dns_once));
    spawn(SWEEP_EVERY, Box::new(sweeper()));
    let mut first = true;
    spawn(
        Duration::from_secs(60),
        Box::new(move |a, _| {
            // The first call is before anything has been measured.
            if !std::mem::take(&mut first) {
                lock(a).record(now());
            }
        }),
    );
    spawn(
        Duration::from_secs(20),
        Box::new(|a, _| {
            let reading = wifi::read();
            lock(a).wifi = Some(reading);
        }),
    );
}

/// Notice when the laptop moves to another network, and start again.
fn watch_once(app: &Shared, link: &Current, want: Option<Ipv4Addr>) {
    let found = platform::link(want);
    let mut held = link.lock().unwrap_or_else(|p| p.into_inner());
    let had = held.is_some();
    let Some(found) = found else {
        drop(held);
        let lone = platform::self_assigned();
        lock(app).self_assigned = lone;
        // Keep the last chart: a dropped connection is when it is wanted.
        lock(app).problem = Some(if had {
            "This laptop has lost its connection. The chart shows what was there before.".into()
        } else {
            "No home network found: this laptop has no private address with a router.".into()
        });
        return;
    };
    let key = |l: &Link| (l.address, l.prefix, l.gateway);
    let changed = held.as_ref().map(key) != Some(key(&found));
    *held = Some(found.clone());
    drop(held);
    let mut a = lock(app);
    a.problem = None;
    a.self_assigned = None;
    if changed {
        a.tracker = Tracker::default();
        a.ping = None;
        a.router.clear();
        a.internet.clear();
        a.forget_dns();
        a.swept_at = None;
        if had {
            a.tracker.note(now(), None, "The network changed, so the chart starts again.".into());
        }
    }
    a.network = Some(Network {
        address: found.address.to_string(),
        prefix: found.prefix,
        gateway: found.gateway.to_string(),
        swept: found.prefix.max(net::WIDEST_SCAN),
    });
}

/// Is there other evidence that a router which ignores a ping still works?
/// A router that used to answer and stopped is not excused by the address
/// table, which remembers it for a while after it has died.
fn router_works(internet_reached: bool, ever_answered: bool, in_table: bool) -> bool {
    internet_reached || (!ever_answered && in_table)
}

fn health_once(app: &Shared, link: &Current) {
    let Some(l) = current(link) else { return };
    let timeout = Duration::from_millis(1000);
    let router = ping::ping(l.gateway, timeout);
    let internet = ping::ping(INTERNET, timeout);
    // Only when ping is silent: does an ordinary connection still work?
    let tcp = internet.is_none()
        && TcpStream::connect_timeout(&SocketAddr::from((INTERNET, 443)), Duration::from_secs(2)).is_ok();
    let mut a = lock(app);
    if current(link).map(|c| c.gateway) != Some(l.gateway) {
        return;
    }
    let at = now();
    a.router.push(at, router);
    a.internet.push(at, internet);
    a.internet_works = tcp;
    let in_table = a.tracker.devices.values().any(|d| d.kind == Kind::Router && d.status == Status::Here);
    a.router_works = router_works(internet.is_some() || tcp, a.router.ever_answered, in_table);
}

fn lookup(server: Ipv4Addr, who: &str) -> Lookup {
    let reply = dns::ask((server, 53).into(), "example.com", dns::A, Duration::from_secs(2));
    let (ms, note) = match reply {
        Some((r, ms)) if r.rcode == 0 => (Some(ms), None),
        Some((r, _)) => (None, Some(format!("answered with error code {}", r.rcode))),
        None => (None, Some("no answer within 2 s".into())),
    };
    Lookup { server: server.to_string(), who: who.into(), ms, note, at: now() }
}

fn dns_once(app: &Shared, link: &Current) {
    let Some(l) = current(link) else { return };
    let mut servers: Vec<(Ipv4Addr, &str)> = l.dns.iter().take(1).map(|&s| (s, "your network's")).collect();
    for (ip, who) in
        [(INTERNET, "Cloudflare"), (Ipv4Addr::new(8, 8, 8, 8), "Google"), (Ipv4Addr::new(9, 9, 9, 9), "Quad9")]
    {
        if !servers.iter().any(|s| s.0 == ip) {
            servers.push((ip, who));
        }
    }
    let results: Vec<Lookup> = servers.into_iter().map(|(ip, who)| lookup(ip, who)).collect();
    lock(app).set_dns(results);
}

/// Ping every target from a few threads, starting one probe per `PACE`.
fn ping_all(targets: &[Ipv4Addr]) -> HashMap<Ipv4Addr, f64> {
    let next = Mutex::new((0usize, Instant::now()));
    let replies = Mutex::new(HashMap::new());
    thread::scope(|scope| {
        for _ in 0..32.min(targets.len()) {
            scope.spawn(|| {
                loop {
                    let ip = {
                        let mut n = next.lock().unwrap();
                        let Some(&ip) = targets.get(n.0) else { break };
                        n.0 += 1;
                        thread::sleep(PACE.saturating_sub(n.1.elapsed()));
                        n.1 = Instant::now();
                        ip
                    };
                    if let Some(ms) = ping::ping(ip, Duration::from_millis(900)) {
                        replies.lock().unwrap().insert(ip, ms);
                    }
                }
            });
        }
    });
    replies.into_inner().unwrap()
}

fn observe(l: &Link, replies: &HashMap<Ipv4Addr, f64>) -> Vec<Seen> {
    let mut seen: HashMap<Ipv4Addr, Seen> = platform::neighbours(l)
        .into_iter()
        .map(|n| (n.ip, Seen { ip: n.ip, mac: Some(n.mac), ping_ms: None, reach: Some(n.reach) }))
        .collect();
    for (&ip, &ms) in replies {
        seen.entry(ip).or_insert(Seen { ip, mac: None, ping_ms: None, reach: None }).ping_ms = Some(ms);
    }
    seen.insert(
        l.address,
        Seen {
            ip: l.address,
            mac: l.mac.clone(),
            ping_ms: ping::ping(l.address, Duration::from_millis(200)),
            reach: Some(Reach::Confirmed),
        },
    );
    let mut seen: Vec<Seen> = seen.into_values().collect();
    seen.sort_by_key(|s| s.ip);
    seen
}

fn sweeper() -> impl FnMut(&Shared, &Current) + Send {
    let mut round = 0u32;
    let mut asked: HashMap<String, u32> = HashMap::new();
    move |app, link| {
        let Some(l) = current(link) else { return };
        let Some((targets, _)) = net::scan_targets(l.address, l.prefix) else { return };
        // The gateway may sit outside a trimmed range.
        let mut targets = targets;
        if net::is_private(l.gateway) && !targets.contains(&l.gateway) {
            targets.push(l.gateway);
        }
        let replies = ping_all(&targets);
        // Give the system time to confirm or give up on old table entries.
        if round > 0 {
            thread::sleep(Duration::from_secs(6));
        }
        let seen = observe(&l, &replies);
        if current(link).map(|c| c.gateway) != Some(l.gateway) {
            return;
        }
        {
            let mut a = lock(app);
            let makers = a.makers.clone();
            a.tracker.sweep(&seen, l.gateway, l.address, &makers, now());
            a.swept_at = Some(now());
        }
        ask_names(app, &l, round, &mut asked);
        round += 1;
    }
}

/// Ask new devices what they are called; ask the silent ones again now and then.
fn ask_names(app: &Shared, l: &Link, round: u32, asked: &mut HashMap<String, u32>) {
    let wanted: Vec<(String, Ipv4Addr)> = {
        let mut a = lock(app);
        let own: Vec<String> =
            a.tracker.devices.values().filter(|d| d.kind == Kind::Laptop).map(|d| d.id.clone()).collect();
        if let Some(name) = platform::host_name().as_deref().and_then(names::clean) {
            own.iter().for_each(|id| a.tracker.name(id, name.clone(), Source::Own));
        }
        a.tracker
            .devices
            .values()
            .filter(|d| d.kind != Kind::Laptop && d.status != Status::Left && d.name.is_none())
            .filter(|d| asked.get(&d.id).is_none_or(|&r| round >= r + 20))
            .map(|d| (d.id.clone(), d.ip))
            .collect()
    };
    let upnp = if round.is_multiple_of(10) { names::ssdp(l.address) } else { HashMap::new() };
    for batch in wanted.chunks(16) {
        thread::scope(|scope| {
            for (id, ip) in batch {
                let server = l.dns.first().copied();
                scope.spawn(move || {
                    let found = names::mdns(*ip)
                        .map(|n| (n, Source::Mdns))
                        .or_else(|| server.and_then(|s| names::reverse_dns(*ip, s)).map(|n| (n, Source::Dns)))
                        .or_else(|| names::netbios(*ip).map(|n| (n, Source::NetBios)));
                    if let Some((name, from)) = found {
                        lock(app).tracker.name(id, name, from);
                    }
                });
            }
        });
    }
    asked.extend(wanted.into_iter().map(|(id, _)| (id, round)));
    if !upnp.is_empty() {
        let mut a = lock(app);
        let ids: Vec<(String, Ipv4Addr)> = a.tracker.devices.values().map(|d| (d.id.clone(), d.ip)).collect();
        for (id, ip) in ids {
            if let Some(name) = upnp.get(&ip) {
                a.tracker.name(&id, name.clone(), Source::Upnp);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dead_router_is_not_excused_by_the_table() {
        assert!(!router_works(false, true, true), "it answered before, now nothing gets through");
        assert!(router_works(false, false, true), "it never answers ping, but it is there");
        assert!(router_works(true, true, false), "traffic reaches the internet through it");
        assert!(!router_works(false, false, false));
    }
}
