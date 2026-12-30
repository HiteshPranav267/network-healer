//! Delay, loss and jitter over a window of recent pings, and what they mean.

use serde::Serialize;
use std::collections::VecDeque;

pub const WINDOW: usize = 60;
/// Loss alone is also counted over this many pings (20 minutes), because a
/// share as small as 1 % cannot be seen in 60.
pub const LOSS_WINDOW: usize = 600;

/// Each sample is a round trip in ms, or None for a ping with no reply.
#[derive(Default, Clone)]
pub struct Window {
    samples: VecDeque<(u64, Option<f64>)>,
    /// Whether each of the last `LOSS_WINDOW` pings was lost.
    tally: VecDeque<bool>,
    /// A reply was seen at some time, even if it has left the window.
    pub ever_answered: bool,
}

pub fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some((v[n / 2 - 1] + v[n / 2]) / 2.0),
    }
}

/// RFC 4689 3.2.5: |D(i) - D(i-1)| for consecutive received packets, here
/// averaged, with D the round trip. None with fewer than two replies.
pub fn jitter(replies: &[f64]) -> Option<f64> {
    let steps = replies.len().checked_sub(1).filter(|&n| n > 0)?;
    Some(replies.windows(2).map(|p| (p[1] - p[0]).abs()).sum::<f64>() / steps as f64)
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Unknown,
    Good,
    Slow,
    Down,
    /// Over the loss limit, on too few pings to call it.
    Unsure,
    /// Does not answer ping, but works by other evidence.
    Silent,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Health {
    pub state: State,
    pub words: String,
    pub median_ms: Option<f64>,
    pub loss_pct: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub sent: usize,
    /// Pings in the longer count used for loss, and how many got no reply.
    pub tally_sent: usize,
    pub tally_lost: usize,
    /// (unix ms, round trip or null), oldest first.
    pub samples: Vec<(u64, Option<f64>)>,
}

/// Above these a link is called slow.
pub struct Limits {
    pub slow_ms: f64,
    pub loss_pct: f64,
    pub jitter_ms: f64,
    /// Zero: loss is judged on the chart's window. Otherwise it is judged on
    /// the longer count, and only "slow" once that holds this many pings.
    pub loss_sample: usize,
}

/// A heuristic of our own: no standard sets a limit for a home Wi-Fi hop.
pub const ROUTER: Limits = Limits { slow_ms: 20.0, loss_pct: 5.0, jitter_ms: 30.0, loss_sample: 0 };
/// TRAI's wireline broadband benchmarks (see `diagnose.rs` for the citation).
/// Its latency is one way, so the round-trip limit is twice that.
pub const INTERNET: Limits = Limits {
    slow_ms: 2.0 * crate::diagnose::TRAI_LATENCY_ONE_WAY_MS,
    loss_pct: crate::diagnose::TRAI_LOSS_PCT,
    jitter_ms: crate::diagnose::TRAI_JITTER_MS,
    loss_sample: crate::diagnose::LOSS_SAMPLE,
};

impl Window {
    pub fn push(&mut self, at: u64, ms: Option<f64>) {
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.ever_answered |= ms.is_some();
        self.samples.push_back((at, ms));
        if self.tally.len() == LOSS_WINDOW {
            self.tally.pop_front();
        }
        self.tally.push_back(ms.is_none());
    }

    pub fn clear(&mut self) {
        *self = Window::default();
    }

    /// The last few pings all went unanswered.
    pub fn silent_lately(&self) -> bool {
        self.samples.len() >= 3 && self.samples.iter().rev().take(5).all(|s| s.1.is_none())
    }

    /// `works` is other evidence that the far end is fine although it does not
    /// answer ping.
    pub fn health(&self, what: &str, limits: &Limits, works: bool) -> Health {
        let replies: Vec<f64> = self.samples.iter().filter_map(|s| s.1).collect();
        let sent = self.samples.len();
        let median_ms = median(replies.clone());
        let jitter_ms = jitter(&replies);
        let loss_pct = (sent > 0).then(|| (sent - replies.len()) as f64 * 100.0 / sent as f64);
        let tally_sent = self.tally.len();
        let tally_lost = self.tally.iter().filter(|&&lost| lost).count();

        let (state, words) = if sent < 3 {
            (State::Unknown, format!("Still measuring {what}."))
        } else if self.silent_lately() {
            if works {
                (
                    State::Silent,
                    format!("{what} does not answer pings, but other traffic gets through. Its delay is not measured."),
                )
            } else {
                (State::Down, format!("{what} has not answered the last pings."))
            }
        } else if let (Some(loss), Some(mid)) = (loss_pct, median_ms) {
            // One lost ping among very few is not yet a pattern.
            // Which count the limit is applied to.
            let (gone, of) =
                if limits.loss_sample == 0 { (sent - replies.len(), sent) } else { (tally_lost, tally_sent) };
            // One lost ping among very few is not yet a pattern.
            let over = gone >= 2 && gone as f64 * 100.0 / of as f64 > limits.loss_pct;
            let loss = if limits.loss_sample == 0 { loss } else { gone as f64 * 100.0 / of as f64 };
            if over && of >= limits.loss_sample {
                (
                    State::Slow,
                    format!("{what} answers, but {loss:.0}% of pings get no reply. Calls and games will stutter."),
                )
            } else if mid > limits.slow_ms {
                (
                    State::Slow,
                    format!(
                        "{what} answers slowly: {mid:.0} ms there and back is above the limit of {:.0} ms.",
                        limits.slow_ms
                    ),
                )
            } else if jitter_ms.is_some_and(|j| j > limits.jitter_ms) {
                (State::Slow, format!("{what} answers unevenly: the delay keeps jumping, which hurts calls."))
            } else if over {
                (
                    State::Unsure,
                    format!(
                        "Not sure yet: {what} lost {gone} of {of} pings, too few to judge (needs {}).",
                        limits.loss_sample
                    ),
                )
            } else {
                (State::Good, format!("{what} answers quickly and steadily."))
            }
        } else {
            (State::Unknown, format!("Still measuring {what}."))
        };
        Health {
            state,
            words,
            median_ms,
            loss_pct,
            jitter_ms,
            sent,
            tally_sent,
            tally_lost,
            samples: self.samples.iter().copied().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(v: &[Option<f64>]) -> Window {
        let mut w = Window::default();
        v.iter().enumerate().for_each(|(i, &s)| w.push(i as u64, s));
        w
    }

    /// Worked by hand in docs/notes.md: steps 2, 1, 7, 8 give 18 / 4 = 4.5.
    #[test]
    fn hand_worked_example() {
        let w = window(&[Some(4.0), Some(6.0), Some(5.0), Some(12.0), None, Some(4.0)]);
        let h = w.health("The router", &ROUTER, false);
        assert_eq!(h.jitter_ms, Some(4.5));
        assert!((h.loss_pct.unwrap() - 100.0 / 6.0).abs() < 1e-9);
        assert_eq!(h.median_ms, Some(5.0));
    }

    #[test]
    fn not_measured_is_not_zero() {
        let none = Window::default().health("x", &ROUTER, false);
        assert_eq!((none.state, none.median_ms, none.loss_pct, none.jitter_ms), (State::Unknown, None, None, None));
        let lost = window(&[None, None, None]).health("x", &ROUTER, false);
        assert_eq!((lost.state, lost.median_ms, lost.loss_pct), (State::Down, None, Some(100.0)));
        assert_eq!(jitter(&[3.0]), None);
        assert!(serde_json::to_string(&lost).unwrap().contains("\"median_ms\":null"));
    }

    /// The old dashboard said all was well while everything failed.
    #[test]
    fn failure_never_reads_as_good() {
        let mut v = vec![Some(2.0); 30];
        v.extend([None; 5]);
        assert_eq!(window(&v).health("x", &ROUTER, false).state, State::Down);
        assert_eq!(window(&v).health("x", &ROUTER, true).state, State::Silent);
        assert_eq!(window(&[None; 2]).health("x", &ROUTER, false).state, State::Unknown);
    }

    #[test]
    fn loss_is_counted_longer_than_the_chart() {
        let mut w = window(&[None; 3]);
        (0..WINDOW).for_each(|i| w.push(i as u64, Some(1.0)));
        let h = w.health("x", &ROUTER, false);
        assert_eq!((h.sent, h.loss_pct, h.tally_sent, h.tally_lost), (WINDOW, Some(0.0), WINDOW + 3, 3));
        (0..LOSS_WINDOW).for_each(|i| w.push(i as u64, Some(1.0)));
        let h = w.health("x", &ROUTER, false);
        assert_eq!((h.tally_sent, h.tally_lost), (LOSS_WINDOW, 0));
        w.clear();
        assert_eq!(w.health("x", &ROUTER, false).tally_sent, 0);
    }

    #[test]
    fn internet_loss_is_not_called_slow_on_a_small_sample() {
        // `lost` of `sent`, spread out so that nothing looks like an outage.
        let of = |sent: usize, lost: usize, ms: f64| {
            let gap = sent / lost.max(1);
            let mut left = lost;
            let v: Vec<Option<f64>> = (0..sent)
                .map(|i| {
                    let drop = left > 0 && i % gap == gap - 1;
                    left -= usize::from(drop);
                    (!drop).then_some(ms)
                })
                .collect();
            let h = window(&v).health("x", &INTERNET, false);
            assert_eq!((h.tally_sent, h.tally_lost), (sent, lost));
            h
        };
        assert_eq!(of(60, 1, 20.0).state, State::Good);
        for (sent, lost) in [(60, 2), (60, 6), (299, 4)] {
            let h = of(sent, lost, 20.0);
            assert_eq!(h.state, State::Unsure, "{lost} of {sent}");
            assert!(h.words.starts_with("Not sure yet"));
        }
        assert_eq!(of(300, 3, 20.0).state, State::Good);
        assert_eq!(of(300, 4, 20.0).state, State::Slow);
        // A slow link is still slow, whatever the loss count says.
        assert_eq!(of(60, 2, 300.0).state, State::Slow);
    }

    #[test]
    fn verdicts() {
        let state = |v: &[Option<f64>]| window(v).health("x", &ROUTER, false).state;
        assert_eq!(state(&[Some(2.0); 10]), State::Good);
        assert_eq!(state(&[Some(80.0); 10]), State::Slow);
        let mut v = vec![Some(2.0); 18];
        v.extend([None, Some(2.0), None, Some(2.0)]);
        assert_eq!(state(&v), State::Slow);
        let mut w = window(&[Some(1.0); WINDOW + 10]);
        w.push(999, Some(1.0));
        assert_eq!(w.health("x", &ROUTER, false).sent, WINDOW);
    }
}
