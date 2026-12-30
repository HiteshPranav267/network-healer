//! Which Wi-Fi channels the neighbours are on, and whether another one would
//! be quieter. Pure: it works on the list the system already gave.
//!
//! In 2.4 GHz, channel centres are 5 MHz apart and a signal is 20 MHz wide, so
//! channels fewer than four apart overlap; 1, 6 and 11 do not overlap each
//! other (IEEE 802.11-2020, clause 15.4.4.3 numbering). In 5 GHz the 20 MHz
//! channels do not overlap, but a router may join four into one 80 MHz block.

use crate::wifi::{Radio, Wifi};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Network {
    pub name: Option<String>,
    pub channel: u32,
    /// 0 to 1, from the system's percentage or dBm. None if it gave neither.
    pub strength: Option<f64>,
    pub signal: Option<String>,
    pub width_mhz: Option<u32>,
    pub busy_pct: Option<u32>,
    /// Same name as the network this laptop is on.
    pub yours: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Band {
    pub name: &'static str,
    pub networks: Vec<Network>,
    /// The channel this laptop is on, if in this band.
    pub yours: Option<u32>,
    pub suggestion: Option<u32>,
    pub reason: String,
}

fn strength(signal: &str) -> Option<f64> {
    let number = |s: &str| s.trim().parse::<f64>().ok();
    if let Some(p) = signal.strip_suffix('%') {
        number(p).map(|p| (p / 100.0).clamp(0.0, 1.0))
    } else {
        // -100 dBm is nothing, -40 dBm or better is full.
        signal.strip_suffix("dBm").and_then(number).map(|d| ((d + 100.0) / 60.0).clamp(0.0, 1.0))
    }
}

fn block(channel: u32) -> u32 {
    match channel {
        36..=48 => 36,
        52..=64 => 52,
        100..=112 => 100,
        116..=128 => 116,
        132..=144 => 132,
        149..=161 => 149,
        other => other,
    }
}

/// How much a neighbour on `other` gets in the way of `channel`, 0 to 1.
fn overlap(five: bool, channel: u32, other: u32) -> f64 {
    if five {
        // Widths are usually unknown, so the whole 80 MHz block counts.
        f64::from(u8::from(block(channel) == block(other)))
    } else {
        let apart = channel.abs_diff(other);
        if apart < 4 { f64::from(4 - apart) / 4.0 } else { 0.0 }
    }
}

/// The weight of everyone else around `channel`.
fn crowd(five: bool, channel: u32, others: &[&Network]) -> f64 {
    others.iter().map(|n| overlap(five, channel, n.channel) * n.strength.unwrap_or(0.5)).sum()
}

fn advise(five: bool, networks: &[Network], yours: Option<u32>) -> (Option<u32>, String) {
    let Some(current) = yours else {
        return (None, "This laptop is not connected on this band.".into());
    };
    let others: Vec<&Network> = networks.iter().filter(|n| !n.yours).collect();
    if others.is_empty() {
        return (None, format!("No other network was heard here. Channel {current} is fine."));
    }
    let candidates: &[u32] = if five { &[36, 149] } else { &[1, 6, 11] };
    let now = crowd(five, current, &others);
    let Some((best, score)) =
        candidates.iter().map(|&c| (c, crowd(five, c, &others))).min_by(|a, b| a.1.total_cmp(&b.1))
    else {
        return (None, String::new());
    };
    let count = |c: u32| others.iter().filter(|n| overlap(five, c, n.channel) > 0.0).count();
    // A move is only worth it if it is clearly quieter.
    if now > 0.3 && score < 0.7 * now {
        let why = format!(
            "Channel {best} overlaps {} other access points against {} on channel {current}, and their combined strength there is lower ({score:.1} against {now:.1}).",
            count(best),
            count(current),
        );
        (Some(best), why)
    } else {
        (
            None,
            format!(
                "Channel {current} overlaps {} other access points. None of the usual channels is clearly quieter, so stay.",
                count(current)
            ),
        )
    }
}

/// Empty if the system gave no list.
pub fn view(wifi: &Wifi) -> Vec<Band> {
    let link = wifi.link.as_ref();
    let ours = link.and_then(|l| l.ssid.as_deref());
    let network = |r: &Radio| {
        Some(Network {
            name: r.ssid.clone(),
            channel: r.channel?,
            strength: r.signal.as_deref().and_then(strength),
            signal: r.signal.clone(),
            width_mhz: r.width_mhz,
            busy_pct: r.busy_pct,
            yours: ours.is_some() && r.ssid.as_deref() == ours,
        })
    };
    [("2.4 GHz", false), ("5 GHz", true)]
        .into_iter()
        .filter_map(|(name, five)| {
            let mut networks: Vec<Network> =
                wifi.nearby.iter().filter(|r| r.band.as_deref() == Some(name)).filter_map(network).collect();
            networks.sort_by_key(|n| n.channel);
            let yours = link.filter(|l| l.band.as_deref() == Some(name)).and_then(|l| l.channel);
            if networks.is_empty() && yours.is_none() {
                return None;
            }
            let (suggestion, reason) = if networks.is_empty() {
                (None, "The system listed no networks here, so nothing is suggested.".into())
            } else {
                advise(five, &networks, yours)
            };
            Some(Band { name, networks, yours, suggestion, reason })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn radio(name: &str, band: &str, channel: u32, signal: &str) -> Radio {
        Radio {
            ssid: Some(name.into()),
            band: Some(band.into()),
            channel: Some(channel),
            signal: Some(signal.into()),
            ..Radio::default()
        }
    }

    fn wifi(link: Radio, nearby: Vec<Radio>) -> Wifi {
        Wifi { link: Some(link), nearby, ..Wifi::default() }
    }

    #[test]
    fn overlap_of_channels() {
        assert_eq!(
            (overlap(false, 6, 6), overlap(false, 6, 8), overlap(false, 6, 11), overlap(false, 1, 5)),
            (1.0, 0.5, 0.0, 0.0)
        );
        assert_eq!((overlap(true, 36, 48), overlap(true, 36, 52), overlap(true, 165, 165)), (1.0, 0.0, 1.0));
        assert_eq!((strength("80%"), strength("-70 dBm"), strength("loud")), (Some(0.8), Some(0.5), None));
    }

    #[test]
    fn a_quieter_channel_is_suggested_with_its_reason() {
        let mine = radio("Demo Home", "2.4 GHz", 6, "80%");
        let near = vec![
            mine.clone(),
            radio("A", "2.4 GHz", 6, "70%"),
            radio("B", "2.4 GHz", 4, "60%"),
            radio("C", "2.4 GHz", 1, "20%"),
        ];
        let b = &view(&wifi(mine, near))[0];
        assert_eq!((b.suggestion, b.yours, b.networks.len()), (Some(11), Some(6), 4));
        assert!(b.reason.contains("overlaps 0 other"), "{}", b.reason);
    }

    #[test]
    fn no_move_without_a_clear_gain_or_without_data() {
        let mine = radio("Demo Home", "5 GHz", 149, "80%");
        let only_us = view(&wifi(mine.clone(), vec![mine.clone()]));
        assert_eq!(only_us[0].suggestion, None);
        let both = vec![radio("A", "5 GHz", 149, "60%"), radio("B", "5 GHz", 36, "60%")];
        assert_eq!(view(&wifi(mine.clone(), both))[0].suggestion, None);
        let nothing = view(&wifi(mine.clone(), vec![]));
        assert!(nothing[0].suggestion.is_none() && nothing[0].reason.contains("no networks"));
        assert!(view(&Wifi::default()).is_empty());
        // Another band than ours gets no suggestion.
        let other = view(&wifi(mine, vec![radio("A", "2.4 GHz", 6, "50%")]));
        assert_eq!((other[0].name, other[0].suggestion), ("2.4 GHz", None));
    }
}
