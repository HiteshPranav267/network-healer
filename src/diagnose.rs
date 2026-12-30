//! The rule engine: measurements in, findings out. `diagnose` is a pure
//! function (no probing, no clock, no files), so every rule is tested with
//! made-up numbers on every OS.
//!
//! Every check ends in exactly one of three places: a finding (something is
//! over a limit), `ok` (measured and within it), or `unchecked` (not measured,
//! or the measurement cannot settle it). Nothing lands in `ok` by default.

use crate::health::{self, Health, State};
use crate::wifi::{Radio, Wifi};
use serde::Serialize;
use std::net::Ipv4Addr;

/// TRAI's benchmarks for wireline broadband, from "The Standards of Quality of
/// Service of Access (Wirelines and Wireless) and Broadband (Wireline and
/// Wireless) Service Regulations, 2024 (06 of 2024)", 2 August 2024,
/// regulation 9(1), table serials (ii), (iii) and (vi):
/// latency <= 50 ms, packet drop rate <= 1 %, jitter <= 40 ms.
/// The amendment of 2026 does not change these three.
/// https://www.trai.gov.in/sites/default/files/2024-10/Regulation_02082024.pdf
///
/// They are not measured the way we measure. TRAI's latency is the median
/// ONE-WAY delay (Schedule-I, 6.2.2(iv)); ping gives the round trip. So:
/// a round trip of 50 ms or less means both directions are within 50 ms; one
/// over 100 ms means at least one direction is not; in between we cannot tell.
pub const TRAI_LATENCY_ONE_WAY_MS: f64 = 50.0;
pub const TRAI_LOSS_PCT: f64 = 1.0;
pub const TRAI_JITTER_MS: f64 = 40.0;

/// With fewer pings than this, loss over the limit is only "low" confidence:
/// 1 % of 300 is just 3 packets. Our own choice; TRAI asks for 1000.
pub const LOSS_SAMPLE: usize = 300;

/// Below these the Wi-Fi signal is called weak. Our own heuristic.
pub const WEAK_SIGNAL_PCT: f64 = 40.0;
pub const WEAK_SIGNAL_DBM: f64 = -70.0;
/// This many other access points on our channel is called crowded. Heuristic.
pub const CROWDED: usize = 4;
/// Our own DNS server is called slow above this and three times the best
/// other one. Heuristic.
pub const SLOW_DNS_MS: f64 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub id: &'static str,
    pub title: String,
    pub evidence: String,
    pub confidence: Confidence,
    pub why: String,
    pub advice: String,
    /// Changing this laptop's DNS servers would address it.
    pub dns_fix: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub ok: Vec<String>,
    pub unchecked: Vec<String>,
}

/// The recent lookups sent to one DNS server.
#[derive(Debug, Clone, Default)]
pub struct DnsFact {
    /// The server this laptop actually uses.
    pub own: bool,
    pub server: String,
    pub tries: usize,
    pub failed: usize,
    /// Failures in a row, ending with the newest try.
    pub failing_now: usize,
    pub median_ms: Option<f64>,
}

pub struct Facts<'a> {
    /// This laptop has a connection now. If not, every other number is old.
    pub connected: bool,
    /// A 169.254 address found while there is no connection.
    pub self_assigned: Option<Ipv4Addr>,
    pub router: &'a Health,
    pub internet: &'a Health,
    pub dns: &'a [DnsFact],
    pub wifi: Option<&'a Wifi>,
}

fn ms(v: f64) -> String {
    if v < 10.0 { format!("{v:.1} ms") } else { format!("{v:.0} ms") }
}

struct Builder(Report);

impl Builder {
    fn find(
        &mut self,
        id: &'static str,
        confidence: Confidence,
        title: &str,
        evidence: String,
        why: &str,
        advice: &str,
    ) {
        self.0.findings.push(Finding {
            id,
            title: title.into(),
            evidence,
            confidence,
            why: why.into(),
            advice: advice.into(),
            dns_fix: false,
        });
    }
    fn ok(&mut self, text: String) {
        self.0.ok.push(text);
    }
    fn unchecked(&mut self, text: impl Into<String>) {
        self.0.unchecked.push(text.into());
    }
}

pub fn diagnose(f: &Facts) -> Report {
    let mut b = Builder(Report::default());
    b.unchecked("Two devices using one address (IP conflict): this program does not test for it.");
    if !f.connected {
        connection(f, &mut b);
        b.unchecked("Router, internet, names and Wi-Fi: there is no connection, so older numbers are not judged.");
        return b.0;
    }
    router(f, &mut b);
    internet(f, &mut b);
    names(f, &mut b);
    wifi(f.wifi, &mut b);
    b.0.findings.sort_by_key(|f| f.confidence as u8);
    b.0
}

fn connection(f: &Facts, b: &mut Builder) {
    match f.self_assigned {
        Some(a) => b.find(
            "self-assigned",
            Confidence::Medium,
            "An adapter gave itself an address because nothing handed one out",
            format!("This laptop has no working connection and holds {a}, from the 169.254 block (RFC 3927)."),
            "A spare or virtual adapter can also hold such an address.",
            "Switch Wi-Fi off and on. If it happens again, restart the router: its address service (DHCP) is not answering.",
        ),
        None => b.find(
            "offline",
            Confidence::High,
            "This laptop is not connected to a home network",
            "The system lists no private address with a router.".into(),
            "Read straight from the system's own route list.",
            "Join your Wi-Fi or plug in the cable.",
        ),
    }
}

/// True if the link to the router is itself in trouble.
fn router_bad(h: &Health) -> bool {
    matches!(h.state, State::Slow | State::Down)
}

fn lost(h: &Health) -> usize {
    (h.loss_pct.unwrap_or(0.0) / 100.0 * h.sent as f64).round() as usize
}

fn router(f: &Facts, b: &mut Builder) {
    let h = f.router;
    let limits = health::ROUTER;
    match h.state {
        State::Unknown => return b.unchecked("Link to the router: still measuring."),
        State::Silent => {
            return b.unchecked("Link to the router: it does not answer ping, so delay and loss are not measured.");
        }
        State::Down => {
            let gets_out = matches!(f.internet.state, State::Good | State::Slow | State::Unsure);
            return b.find(
                "router-down",
                if gets_out { Confidence::Low } else { Confidence::High },
                "Your router is not answering",
                format!("The last pings to the router got no reply ({} sent in the window).", h.sent),
                if gets_out {
                    "Yet the internet answers, so the router may only be ignoring ping."
                } else {
                    "It answered before and nothing else gets through either."
                },
                "Check that the router has power and that you are on its network, then restart it.",
            );
        }
        State::Good | State::Slow | State::Unsure => {}
    }
    let sure = if h.sent >= 30 { Confidence::Medium } else { Confidence::Low };
    let why = format!("{} pings. The limit is our own heuristic, not a standard.", h.sent);
    let advice =
        "Move closer to the router, or use the 5 GHz band or a cable. If a cable is no better, restart the router.";
    match h.loss_pct {
        Some(v) if v > limits.loss_pct && lost(h) >= 2 => b.find(
            "router-loss",
            sure,
            "Packets are being lost between this laptop and the router",
            format!("{} of {} pings lost ({v:.1} %); limit {} % (heuristic).", lost(h), h.sent, limits.loss_pct),
            &why,
            advice,
        ),
        Some(v) if v <= limits.loss_pct => b.ok(format!("Router: {v:.1} % loss (limit {} %).", limits.loss_pct)),
        _ => b.unchecked("Router loss: one lost ping is not yet a pattern."),
    }
    match h.median_ms {
        Some(v) if v > limits.slow_ms => b.find(
            "router-slow",
            sure,
            "The router is slow to answer",
            format!("Median round trip {}; limit {} (heuristic).", ms(v), ms(limits.slow_ms)),
            &why,
            advice,
        ),
        Some(v) => b.ok(format!("Router: delay {} (limit {}).", ms(v), ms(limits.slow_ms))),
        None => b.unchecked("Router delay: not measured."),
    }
    match h.jitter_ms {
        Some(v) if v > limits.jitter_ms => b.find(
            "router-jitter",
            sure,
            "The delay to the router jumps about",
            format!("Jitter {}; limit {} (heuristic).", ms(v), ms(limits.jitter_ms)),
            &why,
            advice,
        ),
        Some(v) => b.ok(format!("Router: jitter {} (limit {}).", ms(v), ms(limits.jitter_ms))),
        None => b.unchecked("Router jitter: not measured."),
    }
}

fn internet(f: &Facts, b: &mut Builder) {
    let h = f.internet;
    match h.state {
        State::Unknown => return b.unchecked("Internet: still measuring."),
        State::Silent => {
            return b
                .unchecked("Internet: 1.1.1.1 does not answer ping here, so delay, loss and jitter are not measured.");
        }
        State::Down => {
            // A dead router is one problem, not two.
            if f.router.state == State::Down {
                return b.unchecked("Internet: cannot be judged while the router is not answering.");
            }
            let seen = matches!(f.router.state, State::Good | State::Slow);
            return b.find(
                "internet-down",
                if seen { Confidence::High } else { Confidence::Medium },
                "The internet is not reachable",
                "No reply to the last pings to 1.1.1.1, and a connection to it on port 443 failed.".into(),
                if seen {
                    "Your router answers, so the break is beyond it."
                } else {
                    "Your router cannot be checked by ping, so the break may be at home."
                },
                "Restart the router or modem. If it stays down, call your provider.",
            );
        }
        State::Good | State::Slow | State::Unsure => {}
    }
    let home = router_bad(f.router);
    let judged = |best: Confidence| if home || h.sent < 30 { Confidence::Low } else { best };
    let why = if home {
        "The link to your own router is also in trouble, so the cause may be at home."
    } else if h.sent < 30 {
        "Few pings so far."
    } else {
        "Measured by ping to one server over two minutes. TRAI measures differently, so this is a yardstick, not proof that your provider broke the rule."
    };
    let advice = "Fix any problem with your router first. Then test with a cable, note the times, and complain to your provider. TRAI's figures are for wired home broadband, not mobile data.";

    internet_loss(h, home, why, advice, b);
    match h.median_ms {
        Some(v) if v > 2.0 * TRAI_LATENCY_ONE_WAY_MS => b.find(
            "internet-slow",
            judged(Confidence::Medium),
            "The internet connection is slow to answer",
            format!(
                "Median round trip {}. At least one direction is over half of that, above TRAI's {} one way.",
                ms(v),
                ms(TRAI_LATENCY_ONE_WAY_MS)
            ),
            why,
            advice,
        ),
        Some(v) if v <= TRAI_LATENCY_ONE_WAY_MS => {
            b.ok(format!("Internet: round trip {}, within TRAI's {} one way.", ms(v), ms(TRAI_LATENCY_ONE_WAY_MS)))
        }
        Some(v) => b.unchecked(format!(
            "Internet delay: {} there and back. TRAI's {} is one way, so ping cannot settle this.",
            ms(v),
            ms(TRAI_LATENCY_ONE_WAY_MS)
        )),
        None => b.unchecked("Internet delay: not measured."),
    }
    match h.jitter_ms {
        Some(v) if v > TRAI_JITTER_MS => b.find(
            "internet-jitter",
            judged(Confidence::Medium),
            "The internet delay jumps about",
            format!("Jitter {}; TRAI's limit is {}.", ms(v), ms(TRAI_JITTER_MS)),
            why,
            advice,
        ),
        Some(v) => b.ok(format!("Internet: jitter {} (TRAI limit {}).", ms(v), ms(TRAI_JITTER_MS))),
        None => b.unchecked("Internet jitter: not measured."),
    }
}

/// Loss is judged on the longer count, not on the two minutes of the chart.
fn internet_loss(h: &Health, home: bool, why: &str, advice: &str, b: &mut Builder) {
    let (sent, gone) = (h.tally_sent, h.tally_lost);
    if sent == 0 {
        return b.unchecked("Internet loss: not measured.");
    }
    let v = gone as f64 * 100.0 / sent as f64;
    if v <= TRAI_LOSS_PCT {
        return b.ok(format!("Internet: {v:.1} % loss in {sent} pings (TRAI limit {TRAI_LOSS_PCT} %)."));
    }
    if gone < 2 {
        return b.unchecked("Internet loss: one lost ping is not yet a pattern.");
    }
    let small = sent < LOSS_SAMPLE;
    let mut evidence = format!("{gone} of the last {sent} pings lost ({v:.1} %); TRAI's limit is {TRAI_LOSS_PCT} %.");
    if small {
        evidence += &format!(
            " The sample is too small to be sure: under {LOSS_SAMPLE} pings, a few chance losses are enough to pass 1 %."
        );
    }
    let confidence = if home || small || gone < 4 { Confidence::Low } else { Confidence::Medium };
    b.find("internet-loss", confidence, "Packets are being lost on the way to the internet", evidence, why, advice);
}

fn names(f: &Facts, b: &mut Builder) {
    let Some(own) = f.dns.iter().find(|d| d.own && d.tries > 0) else {
        return b.unchecked("Your DNS server: no lookup has been timed yet.");
    };
    let others: Vec<&DnsFact> = f.dns.iter().filter(|d| !d.own && d.tries > 0).collect();
    let others_answer = others.iter().any(|d| d.failing_now == 0);
    let before = b.0.findings.len();
    let advice = "You can change this laptop's DNS servers below, and undo it. On a company or college network, ask first: its own names may stop working.";

    if own.failing_now > 0 && !others_answer {
        if others.is_empty() || matches!(f.internet.state, State::Down) {
            return b.unchecked("DNS: nothing answers, which cannot be told apart from the internet being down.");
        }
        let confidence = if own.failing_now >= 3 { Confidence::Medium } else { Confidence::Low };
        return b.find(
            "dns-none",
            confidence,
            "No DNS server is answering",
            format!(
                "{} lookups in a row failed at {}, and the public servers failed too.",
                own.failing_now, own.server
            ),
            "Something may be blocking DNS altogether.",
            "Changing DNS servers is unlikely to help. Check any VPN or firewall, then restart the router.",
        );
    }
    let evidence = format!(
        "Lookups that failed at {}: {} of the last {}, while other servers answer.",
        own.server, own.failed, own.tries
    );
    if own.failing_now > 0 {
        let (confidence, why) = match own.failing_now {
            1 => (Confidence::Low, "Only the newest lookup failed."),
            2 => (Confidence::Medium, "The last two lookups failed."),
            _ => (Confidence::High, "Three or more lookups in a row failed."),
        };
        let advice = if own.failing_now >= 2 { advice } else { "Wait for the next lookups before changing anything." };
        b.find("dns-down", confidence, "Your DNS server is not answering", evidence, why, advice);
        // One failure is not reason enough to change a setting.
        b.0.findings[before].dns_fix = own.failing_now >= 2;
    } else if own.tries >= 5 && own.failed >= 3 {
        b.find(
            "dns-flaky",
            Confidence::Medium,
            "Your DNS server fails now and then",
            evidence,
            "Several failures among the recent lookups.",
            advice,
        );
        b.0.findings[before].dns_fix = true;
    } else {
        let Some(mine) = own.median_ms else {
            return b.unchecked("Your DNS server: no timed answer yet.");
        };
        let best = others.iter().filter_map(|d| d.median_ms).min_by(f64::total_cmp);
        match best {
            Some(best) if own.tries >= 3 && mine > SLOW_DNS_MS && mine > 3.0 * best => {
                b.find(
                    "dns-slow",
                    Confidence::Medium,
                    "Your DNS server is slow",
                    format!(
                        "{} takes {} (median); the best public one takes {}. Limit: {} and three times the best (heuristic).",
                        own.server,
                        ms(mine),
                        ms(best),
                        ms(SLOW_DNS_MS)
                    ),
                    "The router may remember popular names, which this test does not show.",
                    advice,
                );
                b.0.findings[before].dns_fix = true;
            }
            _ if mine <= SLOW_DNS_MS => b.ok(format!("Your DNS server answers in {}.", ms(mine))),
            _ => b.unchecked(format!("Your DNS server takes {}; too little to compare it with.", ms(mine))),
        }
    }
}

/// The signal as a number and whether it is weak. None if not understood.
fn weak(signal: &str) -> Option<bool> {
    let number = |s: &str| s.trim().parse::<f64>().ok();
    if let Some(p) = signal.strip_suffix('%') {
        number(p).map(|p| p < WEAK_SIGNAL_PCT)
    } else {
        signal.strip_suffix("dBm").and_then(number).map(|d| d < WEAK_SIGNAL_DBM)
    }
}

fn wifi(wifi: Option<&Wifi>, b: &mut Builder) {
    let Some((w, link)) = wifi.and_then(|w| w.link.as_ref().map(|l| (w, l))) else {
        return b.unchecked("Wi-Fi: no Wi-Fi link was read (a cable, or the system did not say).");
    };
    match link.signal.as_deref().and_then(|s| Some((s, weak(s)?))) {
        Some((s, true)) => b.find(
            "wifi-weak",
            Confidence::Medium,
            "The Wi-Fi signal is weak",
            format!("Signal {s}; weak means below {WEAK_SIGNAL_PCT} % or {WEAK_SIGNAL_DBM} dBm (heuristic)."),
            "One reading, and each system reports signal its own way.",
            "Move closer, clear what stands between you and the router, or move the router higher.",
        ),
        Some((s, false)) => b.ok(format!("Wi-Fi signal {s}.")),
        None => b.unchecked("Wi-Fi signal: not given by the system."),
    }
    if w.nearby.is_empty() {
        return b.unchecked("Wi-Fi band and channel crowding: no list of nearby networks.");
    }
    let same_name = |r: &&Radio| link.ssid.is_some() && r.ssid == link.ssid;
    let has_5 = w.nearby.iter().filter(same_name).any(|r| r.band.as_deref() == Some("5 GHz"));
    if link.band.as_deref() == Some("2.4 GHz") && has_5 {
        b.find(
            "wifi-band",
            Confidence::Low,
            "You are on 2.4 GHz although your network also offers 5 GHz",
            "This link is 2.4 GHz and an access point with the same name was heard on 5 GHz.".into(),
            "5 GHz is usually faster but reaches less far.",
            "Near the router, forget the 2.4 GHz link or choose 5 GHz in the adapter's settings.",
        );
    }
    let Some(channel) = link.channel else {
        return b.unchecked("Wi-Fi channel: not given by the system.");
    };
    let others = w.nearby.iter().filter(|r| r.channel == Some(channel) && !same_name(r)).count();
    if others >= CROWDED {
        b.find(
            "wifi-crowded",
            Confidence::Low,
            "Your Wi-Fi channel is crowded",
            format!("{others} other access points on channel {channel}; crowded means {CROWDED} or more (heuristic)."),
            "Counts access points, not how busy they are, from the system's last scan.",
            "Set a quieter channel in the router's settings.",
        );
    } else {
        b.ok(format!("Channel {channel}: other access points heard on it: {others}."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(state: State, sent: usize, lost: usize, median: f64, jitter: f64) -> Health {
        Health {
            state,
            sent,
            tally_sent: sent,
            tally_lost: lost,
            median_ms: (lost < sent).then_some(median),
            jitter_ms: (lost + 1 < sent).then_some(jitter),
            loss_pct: (sent > 0).then(|| lost as f64 * 100.0 / sent as f64),
            ..Health::default()
        }
    }

    fn fine() -> Health {
        link(State::Good, 60, 0, 3.0, 1.0)
    }

    fn dns(own: bool, tries: usize, failed: usize, failing_now: usize, median: Option<f64>) -> DnsFact {
        let server = if own { "192.168.1.1" } else { "1.1.1.1" };
        DnsFact { own, server: server.into(), tries, failed, failing_now, median_ms: median }
    }

    fn run(router: Health, internet: Health, dns: &[DnsFact], wifi: Option<&Wifi>) -> Report {
        diagnose(&Facts { connected: true, self_assigned: None, router: &router, internet: &internet, dns, wifi })
    }

    fn found(r: &Report) -> Vec<(&str, Confidence)> {
        r.findings.iter().map(|f| (f.id, f.confidence)).collect()
    }

    #[test]
    fn nothing_measured_means_nothing_is_fine() {
        let r = run(Health::default(), Health::default(), &[], None);
        assert!(r.findings.is_empty() && r.ok.is_empty());
        assert!(r.unchecked.len() >= 5);
    }

    #[test]
    fn a_healthy_home_has_no_findings() {
        let d = [dns(true, 5, 0, 0, Some(8.0)), dns(false, 5, 0, 0, Some(20.0))];
        let r = run(fine(), link(State::Good, 60, 0, 30.0, 4.0), &d, None);
        assert!(r.findings.is_empty(), "{:?}", r.findings);
        assert!(r.ok.iter().any(|s| s.contains("within TRAI")));
    }

    #[test]
    fn no_connection_uses_no_old_numbers() {
        let old = fine();
        let mut f = Facts { connected: false, self_assigned: None, router: &old, internet: &old, dns: &[], wifi: None };
        let r = diagnose(&f);
        assert_eq!(found(&r), [("offline", Confidence::High)]);
        assert!(r.ok.is_empty());
        f.self_assigned = Some(Ipv4Addr::new(169, 254, 7, 9));
        let r = diagnose(&f);
        assert_eq!(found(&r), [("self-assigned", Confidence::Medium)]);
        assert!(r.findings[0].evidence.contains("169.254.7.9"));
    }

    #[test]
    fn router_rules() {
        let dead = link(State::Down, 60, 60, 0.0, 0.0);
        let r = run(dead.clone(), dead.clone(), &[], None);
        assert_eq!(found(&r), [("router-down", Confidence::High)], "one problem, not two");
        let r = run(dead, fine(), &[], None);
        assert_eq!(found(&r), [("router-down", Confidence::Low)]);
        let r = run(link(State::Slow, 60, 6, 45.0, 35.0), Health::default(), &[], None);
        let ids: Vec<_> = r.findings.iter().map(|f| f.id).collect();
        assert_eq!(ids, ["router-loss", "router-slow", "router-jitter"]);
        assert!(r.findings.iter().all(|f| f.confidence == Confidence::Medium && f.evidence.contains("heuristic")));
        let r = run(link(State::Slow, 10, 0, 45.0, 1.0), Health::default(), &[], None);
        assert_eq!(found(&r), [("router-slow", Confidence::Low)], "few pings");
        let r = run(link(State::Silent, 60, 60, 0.0, 0.0), Health::default(), &[], None);
        assert!(r.findings.is_empty() && !r.ok.iter().any(|s| s.starts_with("Router")));
    }

    #[test]
    fn internet_down_is_placed_beyond_the_router() {
        let dead = link(State::Down, 60, 60, 0.0, 0.0);
        let r = run(fine(), dead.clone(), &[], None);
        assert_eq!(found(&r), [("internet-down", Confidence::High)]);
        let r = run(link(State::Silent, 60, 60, 0.0, 0.0), dead, &[], None);
        assert_eq!(found(&r), [("internet-down", Confidence::Medium)]);
    }

    #[test]
    fn trai_latency_is_one_way() {
        let at = |rtt| run(fine(), link(State::Good, 60, 0, rtt, 1.0), &[], None);
        assert!(at(50.0).ok.iter().any(|s| s.contains("within TRAI")));
        let between = at(80.0);
        assert!(between.findings.is_empty() && between.unchecked.iter().any(|s| s.contains("cannot settle")));
        assert!(!between.ok.iter().any(|s| s.contains("round trip")));
        assert_eq!(found(&at(100.5)), [("internet-slow", Confidence::Medium)]);
    }

    #[test]
    fn trai_loss_and_jitter() {
        // 2 of 60 is 3.3 %, over 1 %, but thin evidence.
        let r = run(fine(), link(State::Slow, 60, 2, 20.0, 40.0), &[], None);
        assert_eq!(found(&r), [("internet-loss", Confidence::Low)]);
        assert!(r.ok.iter().any(|s| s.contains("jitter")), "40 ms is at the limit, not over it");
        let r = run(fine(), link(State::Slow, 300, 30, 20.0, 41.0), &[], None);
        assert_eq!(found(&r), [("internet-loss", Confidence::Medium), ("internet-jitter", Confidence::Medium)]);
        let one = run(fine(), link(State::Good, 60, 1, 20.0, 1.0), &[], None);
        assert!(one.findings.is_empty() && !one.ok.iter().any(|s| s.contains("% loss in")));
        // Trouble at home lowers what we claim about the provider.
        let r = run(link(State::Slow, 60, 0, 45.0, 1.0), link(State::Slow, 300, 30, 20.0, 1.0), &[], None);
        assert!(r.findings.iter().any(|f| f.id == "internet-loss" && f.confidence == Confidence::Low));
    }

    #[test]
    fn a_small_sample_never_makes_loss_more_than_low() {
        let of = |sent, lost| run(fine(), link(State::Good, sent, lost, 20.0, 1.0), &[], None);
        let small = |r: &Report| r.findings[0].evidence.contains("too small");
        for (sent, lost) in [(60, 2), (60, 30), (299, 3), (299, 4)] {
            let r = of(sent, lost);
            assert_eq!(found(&r), [("internet-loss", Confidence::Low)], "{lost} of {sent}");
            assert!(small(&r));
        }
        let r = of(300, 4);
        assert_eq!(found(&r), [("internet-loss", Confidence::Medium)]);
        assert!(!small(&r));
        // At or under 1 % is within the limit, whatever the sample.
        for (sent, lost) in [(299, 1), (300, 3), (600, 6)] {
            let r = of(sent, lost);
            assert!(r.findings.is_empty() && r.ok.iter().any(|s| s.contains("% loss in")), "{lost} of {sent}");
        }
    }

    #[test]
    fn the_dns_change_is_offered_only_for_a_dns_fault() {
        let good = dns(false, 5, 0, 0, Some(20.0));
        let offered = |r: &Report| r.findings.iter().any(|f| f.dns_fix);
        let healthy = dns(true, 5, 0, 0, Some(8.0));
        let down = link(State::Down, 60, 60, 0.0, 0.0);
        let poor = link(State::Slow, 300, 30, 300.0, 90.0);
        let weak = Wifi { link: Some(Radio { signal: Some("10%".into()), ..Radio::default() }), ..Wifi::default() };
        // Plenty wrong, none of it DNS.
        for r in [
            run(fine(), fine(), &[healthy.clone(), good.clone()], None),
            run(fine(), down, &[healthy.clone(), good.clone()], Some(&weak)),
            run(poor.clone(), poor, &[healthy, good.clone()], Some(&weak)),
            run(fine(), fine(), &[dns(true, 5, 1, 1, Some(9.0)), good.clone()], None),
            run(fine(), fine(), &[dns(true, 3, 3, 3, None), dns(false, 3, 3, 3, None)], None),
        ] {
            assert!(!offered(&r), "{:?}", r.findings);
        }
        for own in [dns(true, 5, 2, 2, None), dns(true, 8, 3, 0, Some(9.0)), dns(true, 5, 0, 0, Some(250.0))] {
            assert!(offered(&run(fine(), fine(), &[own, good.clone()], None)));
        }
    }

    #[test]
    fn dns_rules() {
        let good = dns(false, 5, 0, 0, Some(20.0));
        let of = |own: DnsFact| run(fine(), fine(), &[own, good.clone()], None);
        let r = of(dns(true, 5, 1, 1, Some(9.0)));
        assert_eq!((found(&r), r.findings[0].dns_fix), (vec![("dns-down", Confidence::Low)], false));
        let r = of(dns(true, 5, 2, 2, None));
        assert_eq!((found(&r), r.findings[0].dns_fix), (vec![("dns-down", Confidence::Medium)], true));
        let r = of(dns(true, 5, 5, 5, None));
        assert_eq!(found(&r), [("dns-down", Confidence::High)]);
        let r = of(dns(true, 8, 3, 0, Some(9.0)));
        assert_eq!((found(&r), r.findings[0].dns_fix), (vec![("dns-flaky", Confidence::Medium)], true));
        let r = of(dns(true, 5, 0, 0, Some(250.0)));
        assert_eq!((found(&r), r.findings[0].dns_fix), (vec![("dns-slow", Confidence::Medium)], true));
        assert!(of(dns(true, 5, 0, 0, Some(90.0))).findings.is_empty());
        // Everything failing is not a reason to change servers.
        let r = run(fine(), fine(), &[dns(true, 3, 3, 3, None), dns(false, 3, 3, 3, None)], None);
        assert_eq!((found(&r), r.findings[0].dns_fix), (vec![("dns-none", Confidence::Medium)], false));
    }

    #[test]
    fn wifi_rules() {
        let radio = |ssid: &str, band: &str, channel, signal: &str| Radio {
            ssid: Some(ssid.into()),
            band: Some(band.into()),
            channel: Some(channel),
            signal: Some(signal.into()),
            ..Radio::default()
        };
        let mut nearby = vec![radio("Demo Home", "5 GHz", 149, "20%")];
        nearby.extend((0..4).map(|i| radio(&format!("Other {i}"), "2.4 GHz", 6, "50%")));
        let w = Wifi { link: Some(radio("Demo Home", "2.4 GHz", 6, "31%")), nearby, ..Wifi::default() };
        let r = run(fine(), fine(), &[], Some(&w));
        let ids: Vec<_> = r.findings.iter().map(|f| f.id).collect();
        assert_eq!(ids, ["wifi-weak", "wifi-band", "wifi-crowded"]);
        assert_eq!(
            (weak("-75 dBm"), weak("-52 dBm"), weak("77%"), weak("strong")),
            (Some(true), Some(false), Some(false), None)
        );
        let bare = Wifi { link: Some(Radio::default()), ..Wifi::default() };
        let r = run(fine(), fine(), &[], Some(&bare));
        assert!(r.findings.is_empty() && !r.ok.iter().any(|s| s.contains("Wi-Fi") || s.contains("Channel")));
    }
}
