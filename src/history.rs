//! What was measured, kept on this computer only.
//!
//! The file is `history.jsonl` in the program's data folder: one JSON object a
//! line, oldest first. A measurement line, one a minute:
//!
//! ```text
//! {"t":1700000000000,"r":{"s":30,"l":0,"m":2.1,"j":0.4},"i":{..},"d":12}
//! ```
//!
//! `t` unix milliseconds; `r` router and `i` internet: pings sent `s`, lost
//! `l`, median `m` and jitter `j` in ms; `d` devices here. A missing field was
//! not measured. A coming or going: `{"t":..,"what":"Gone","ip":..,"name":..}`.
//! Nothing older than `KEEP_DAYS` is kept, nor more than `KEEP_LINES` lines.

use crate::diagnose::{LOSS_SAMPLE, TRAI_LOSS_PCT};
use crate::health::{self, ROUTER};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

/// The longest chart is a week, so nothing older is of use.
pub const KEEP_DAYS: u64 = 7;
/// A week of minutes is 10080; this leaves room for events. About 2 MB.
pub const KEEP_LINES: usize = 15_000;
const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stat {
    #[serde(rename = "s")]
    pub sent: u32,
    #[serde(rename = "l")]
    pub lost: u32,
    #[serde(rename = "m", default, skip_serializing_if = "Option::is_none")]
    pub median: Option<f64>,
    #[serde(rename = "j", default, skip_serializing_if = "Option::is_none")]
    pub jitter: Option<f64>,
}

/// One minute of samples. None if nothing was measured: no pings were sent, or
/// the far end ignores ping although it works.
pub fn stat(samples: &[Option<f64>], ignores_ping: bool) -> Option<Stat> {
    let replies: Vec<f64> = samples.iter().filter_map(|&s| s).collect();
    if samples.is_empty() || (replies.is_empty() && ignores_ping) {
        return None;
    }
    let round = |v: f64| (v * 100.0).round() / 100.0;
    Some(Stat {
        sent: samples.len() as u32,
        lost: (samples.len() - replies.len()) as u32,
        jitter: health::jitter(&replies).map(round),
        median: health::median(replies).map(round),
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub t: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r: Option<Stat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i: Option<Stat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Default)]
pub struct History {
    lines: Vec<Line>,
    /// None: kept in memory only (demo, tests, `--no-history`).
    path: Option<PathBuf>,
    /// Nothing is recorded at all.
    pub off: bool,
    /// The last thing that went wrong with the file, for the page.
    pub problem: Option<String>,
}

fn prune(lines: &mut Vec<Line>, now: u64) -> bool {
    let before = lines.len();
    lines.retain(|l| l.t + KEEP_DAYS * DAY >= now);
    let extra = lines.len().saturating_sub(KEEP_LINES);
    lines.drain(..extra);
    lines.len() != before
}

impl History {
    /// Record and read nothing, but still be able to delete what is there.
    pub fn off(path: Option<PathBuf>) -> History {
        History { path, off: true, ..History::default() }
    }

    /// Read what is there. A damaged line (a crash mid-write) is skipped.
    pub fn open(path: PathBuf, now: u64) -> History {
        let text = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let mut lines: Vec<Line> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        lines.sort_by_key(|l| l.t);
        let damaged = lines.len() != text.lines().count();
        let pruned = prune(&mut lines, now);
        let mut h = History { lines, path: Some(path), off: false, problem: None };
        if damaged || pruned {
            h.rewrite();
        }
        h
    }

    fn rewrite(&mut self) {
        let Some(path) = &self.path else { return };
        let text: String = self.lines.iter().filter_map(|l| serde_json::to_string(l).ok()).map(|l| l + "\n").collect();
        let part = path.with_extension("part");
        let done = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, path));
        self.problem = done.err().map(|e| format!("Could not write the history: {e}"));
    }

    pub fn add(&mut self, line: Line) {
        if self.off {
            return;
        }
        let now = line.t;
        let text = serde_json::to_string(&line).unwrap_or_default();
        self.lines.push(line);
        // Rewrite only now and then, not every minute once the week is full.
        let overdue = self.lines.first().is_some_and(|l| l.t + KEEP_DAYS * DAY + 60 * MINUTE < now);
        if overdue || self.lines.len() > KEEP_LINES + 1000 {
            prune(&mut self.lines, now);
            self.rewrite();
        } else if let Some(path) = &self.path {
            let append = || -> std::io::Result<()> {
                std::fs::create_dir_all(path.parent().unwrap_or(path))?;
                let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
                writeln!(file, "{text}")
            };
            self.problem = append().err().map(|e| format!("Could not write the history: {e}"));
        }
    }

    pub fn delete(&mut self) -> Result<(), String> {
        self.lines.clear();
        match self.path.as_ref().map(std::fs::remove_file) {
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not delete the file: {e}")),
            _ => Ok(()),
        }
    }

    pub fn view(&self, now: u64, span: Span) -> View {
        let (hours, step) = span.shape();
        let count = (hours * 60 / step) as usize;
        let width = step * MINUTE;
        // Buckets end on whole steps, so they do not shift between looks.
        let to = (now / width + 1) * width;
        let from = to.saturating_sub(count as u64 * width);
        let mut slots: Vec<Vec<&Line>> = vec![Vec::new(); count];
        let mut events = Vec::new();
        for l in self.lines.iter().filter(|l| l.t >= from && l.t < to) {
            if let Some(what) = &l.what {
                events.push(Event { t: l.t, what: what.clone(), ip: l.ip.clone(), name: l.name.clone() });
            } else {
                slots[((l.t - from) / width) as usize].push(l);
            }
        }
        events.reverse();
        events.truncate(200);
        let pick = |of: fn(&Line) -> Option<Stat>, limit: f64, sample: usize| {
            let buckets = slots.iter().map(|s| Bucket::of(s.iter().filter_map(|l| of(l)), limit, sample)).collect();
            let all = slots.iter().flatten().filter_map(|l| of(l));
            (buckets, Bucket::of(all, limit, sample))
        };
        // The internet has TRAI's limit and the 300-ping rule; the router has
        // our own heuristic.
        let (internet, internet_all) = pick(|l| l.i, TRAI_LOSS_PCT, LOSS_SAMPLE);
        let (router, router_all) = pick(|l| l.r, ROUTER.loss_pct, 0);
        View {
            from,
            step_ms: width,
            router,
            internet,
            router_all,
            internet_all,
            devices: slots.iter().map(|s| s.iter().filter_map(|l| l.d).max()).collect(),
            events,
            off: self.off,
            file: self.path.as_ref().map(|p| p.display().to_string()),
            problem: self.problem.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Span {
    Hour,
    Day,
    Week,
}

impl Span {
    pub fn named(s: &str) -> Option<Span> {
        match s {
            "hour" => Some(Span::Hour),
            "day" => Some(Span::Day),
            "week" => Some(Span::Week),
            _ => None,
        }
    }

    /// Hours shown, and minutes to a point.
    fn shape(self) -> (u64, u64) {
        match self {
            Span::Hour => (1, 1),
            Span::Day => (24, 10),
            Span::Week => (24 * 7, 60),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Bucket {
    pub sent: u32,
    pub lost: u32,
    pub loss_pct: f64,
    /// The median of the minutes' medians.
    pub median_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    /// "ok", "over" the loss limit, or "unsure": over it on too few pings.
    pub loss: &'static str,
}

impl Bucket {
    fn of(stats: impl Iterator<Item = Stat>, limit: f64, sample: usize) -> Option<Bucket> {
        let all: Vec<Stat> = stats.collect();
        let sent: u32 = all.iter().map(|s| s.sent).sum();
        if sent == 0 {
            return None;
        }
        let lost: u32 = all.iter().map(|s| s.lost).sum();
        let loss_pct = f64::from(lost) * 100.0 / f64::from(sent);
        let loss = if lost < 2 || loss_pct <= limit {
            "ok"
        } else if (sent as usize) < sample {
            "unsure"
        } else {
            "over"
        };
        let jitters: Vec<f64> = all.iter().filter_map(|s| s.jitter).collect();
        Some(Bucket {
            sent,
            lost,
            loss_pct,
            median_ms: health::median(all.iter().filter_map(|s| s.median).collect()),
            jitter_ms: (!jitters.is_empty()).then(|| jitters.iter().sum::<f64>() / jitters.len() as f64),
            loss,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Event {
    pub t: u64,
    pub what: String,
    pub ip: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct View {
    pub from: u64,
    pub step_ms: u64,
    /// One entry a step; null where nothing was measured.
    pub router: Vec<Option<Bucket>>,
    pub internet: Vec<Option<Bucket>>,
    /// The whole window taken together.
    pub router_all: Option<Bucket>,
    pub internet_all: Option<Bucket>,
    pub devices: Vec<Option<u32>>,
    /// Newest first.
    pub events: Vec<Event>,
    pub off: bool,
    pub file: Option<String>,
    pub problem: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1000 * DAY + 30 * MINUTE;

    fn minute(t: u64, sent: u32, lost: u32) -> Line {
        let i = Stat { sent, lost, median: (lost < sent).then_some(20.0), jitter: None };
        Line { t, i: Some(i), d: Some(5), ..Line::default() }
    }

    #[test]
    fn a_minute_of_samples() {
        let s = stat(&[Some(4.0), Some(6.0), None, Some(5.0)], false).unwrap();
        assert_eq!((s.sent, s.lost, s.median, s.jitter), (4, 1, Some(5.0), Some(1.5)));
        let dead = stat(&[None, None], false).unwrap();
        assert_eq!((dead.lost, dead.median, dead.jitter), (2, None, None));
        assert_eq!(stat(&[None, None], true), None, "ignoring ping is not measured, not lost");
        assert_eq!(stat(&[], false), None);
    }

    #[test]
    fn gaps_stay_gaps() {
        let mut h = History::default();
        h.add(minute(NOW - 40 * MINUTE, 30, 0));
        h.add(Line { t: NOW - 20 * MINUTE, d: Some(3), ..Line::default() });
        let v = h.view(NOW, Span::Hour);
        assert_eq!((v.internet.len(), v.router.len()), (60, 60));
        assert_eq!(v.internet.iter().flatten().count(), 1);
        assert!(v.router.iter().all(Option::is_none) && v.router_all.is_none());
        assert_eq!(v.devices.iter().flatten().count(), 2);
        assert!(serde_json::to_string(&v).unwrap().contains("\"internet\":[null,"));
    }

    #[test]
    fn loss_follows_the_300_ping_rule_in_every_window() {
        // Ten minutes of 30 pings, 4 lost: exactly 300.
        let of = |minutes: u64, lost_first: u32| {
            let mut h = History::default();
            (0..minutes)
                .for_each(|m| h.add(minute(NOW - (minutes - m) * MINUTE, 30, if m == 0 { lost_first } else { 0 })));
            h.view(NOW, Span::Day).internet_all.unwrap().loss
        };
        assert_eq!(of(9, 4), "unsure");
        assert_eq!(of(10, 4), "over");
        assert_eq!(of(10, 3), "ok");
        assert_eq!(of(2, 1), "ok", "one lost ping is not a pattern");
        let mut h = History::default();
        h.add(minute(NOW - MINUTE, 30, 3));
        assert_eq!(h.view(NOW, Span::Hour).internet.iter().flatten().next().unwrap().loss, "unsure");
    }

    #[test]
    fn events_and_spans() {
        let mut h = History::default();
        let event =
            |t, what: &str| Line { t, what: Some(what.into()), ip: Some("192.168.1.9".into()), ..Line::default() };
        h.add(event(NOW - 3 * DAY, "New on the network"));
        h.add(event(NOW - MINUTE, "Gone"));
        assert_eq!(h.view(NOW, Span::Hour).events.len(), 1);
        let week = h.view(NOW, Span::Week);
        assert_eq!((week.events.len(), week.events[0].what.as_str(), week.internet.len()), (2, "Gone", 168));
        assert_eq!(h.view(NOW, Span::Day).internet.len(), 144);
        assert!(Span::named("year").is_none());
    }

    #[test]
    fn the_file_is_limited_survives_damage_and_can_be_deleted() {
        let dir = std::env::temp_dir().join(format!("healer-history-{}", std::process::id()));
        let path = dir.join("history.jsonl");
        {
            let mut h = History::open(path.clone(), NOW);
            h.add(minute(NOW - 8 * DAY, 30, 0));
            h.add(minute(NOW - MINUTE, 30, 1));
        }
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"t\":5,\"i\":{\"s\"").unwrap();
        let mut h = History::open(path.clone(), NOW);
        assert_eq!(h.lines.len(), 1, "the old one and the half line are gone");
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        let mut many: Vec<Line> = (0..KEEP_LINES as u64 + 5).map(|i| minute(NOW - 1000 + i / 100, 1, 0)).collect();
        assert!(prune(&mut many, NOW) && many.len() == KEEP_LINES);
        h.delete().unwrap();
        assert!(!path.exists() && h.view(NOW, Span::Week).internet_all.is_none());
        h.delete().unwrap();
        h.off = true;
        h.add(minute(NOW, 30, 0));
        assert!(h.lines.is_empty() && !path.exists());
        // Switched off, it can still delete an earlier run's file.
        std::fs::write(&path, "x").unwrap();
        History::off(Some(path.clone())).delete().unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
