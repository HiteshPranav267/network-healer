//! This laptop's own Wi-Fi link and the networks it can hear. A value the OS
//! does not give is left out, never guessed.

// Each OS calls only its own readers; all of them are tested everywhere.
#![allow(dead_code)]

use crate::platform;
use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Radio {
    pub ssid: Option<String>,
    pub band: Option<String>,
    pub channel: Option<u32>,
    /// Signal as the OS words it: "77%" or "-52 dBm".
    pub signal: Option<String>,
    pub rx_mbps: Option<f64>,
    pub tx_mbps: Option<f64>,
    pub standard: Option<String>,
    /// As the system words it, e.g. "WPA2-Personal" and "CCMP".
    pub security: Option<String>,
    pub cipher: Option<String>,
    /// Channel width, where the system says (macOS only).
    pub width_mhz: Option<u32>,
    /// How much of the time the access point hears the channel in use, as it
    /// reports itself (802.11 BSS Load, shown by Windows).
    pub busy_pct: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Wifi {
    pub link: Option<Radio>,
    pub nearby: Vec<Radio>,
    /// Why the link or the list is missing.
    pub note: Option<String>,
    pub nearby_note: Option<String>,
}

fn band_of(channel: u32) -> Option<String> {
    match channel {
        1..=14 => Some("2.4 GHz".into()),
        32..=177 => Some("5 GHz".into()),
        _ => None,
    }
}

// ---- Windows: netsh, English only ----

fn key_value(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once(':')?;
    Some((k.trim(), v.trim()))
}

fn netsh_field(r: &mut Radio, key: &str, value: &str) {
    let text = || (!value.is_empty()).then(|| value.to_string());
    match key {
        "SSID" => r.ssid = text(),
        "Band" => r.band = text(),
        "Channel" => r.channel = value.parse().ok(),
        "Signal" => r.signal = text(),
        // "43 (16 %)": the raw value out of 255, then the percentage.
        "Channel Utilization" => {
            r.busy_pct = value.split_once('(').and_then(|(_, p)| p.split('%').next()?.trim().parse().ok())
        }
        "Radio type" => r.standard = text(),
        "Authentication" => r.security = text(),
        "Cipher" => r.cipher = text(),
        "Receive rate (Mbps)" => r.rx_mbps = value.parse().ok(),
        "Transmit rate (Mbps)" => r.tx_mbps = value.parse().ok(),
        _ => {}
    }
}

/// `netsh wlan show interfaces`: the first connected adapter.
pub fn netsh_link(text: &str) -> Option<Radio> {
    let mut radio = Radio::default();
    let mut connected = false;
    for (key, value) in text.lines().filter_map(key_value) {
        if key == "Name" {
            if connected {
                break;
            }
            radio = Radio::default();
        }
        if key == "State" {
            connected = value == "connected";
        }
        netsh_field(&mut radio, key, value);
    }
    if radio.channel.is_some() && radio.band.is_none() {
        radio.band = band_of(radio.channel.unwrap_or(0));
    }
    connected.then_some(radio)
}

/// `netsh wlan show networks mode=bssid`: one entry per access point radio.
pub fn netsh_nearby(text: &str) -> Vec<Radio> {
    let mut found = Vec::new();
    let mut ssid = None;
    let mut current: Option<Radio> = None;
    for (key, value) in text.lines().filter_map(key_value) {
        if key.starts_with("SSID ") {
            found.extend(current.take());
            ssid = (!value.is_empty()).then(|| value.to_string());
        } else if key.starts_with("BSSID ") {
            found.extend(current.take());
            current = Some(Radio { ssid: ssid.clone(), ..Radio::default() });
        } else if let Some(r) = current.as_mut() {
            netsh_field(r, key, value);
        }
    }
    found.extend(current);
    found
}

/// Why netsh gave nothing, in words for the page.
pub fn netsh_problem(output: &str) -> String {
    let low = output.to_lowercase();
    if low.contains("location") {
        "Not available, because Windows needs location access for this. It is under Settings, Privacy & security, Location.".into()
    } else if low.contains("no wireless interface") || low.contains("there is no") {
        "Not available, because this computer has no Wi-Fi adapter.".into()
    } else if low.contains("wlansvc") || low.contains("autoconfig") {
        "Not available, because the Windows Wi-Fi service is not running.".into()
    } else {
        "Not available, because netsh's answer was not understood. Only English Windows is supported so far.".into()
    }
}

#[cfg(windows)]
pub fn read() -> Wifi {
    let netsh = |args: &[&str]| {
        platform::command("netsh", args)
            .output()
            .map(|o| (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()))
            .unwrap_or_default()
    };
    let (_, own) = netsh(&["wlan", "show", "interfaces"]);
    let (ok, list) = netsh(&["wlan", "show", "networks", "mode=bssid"]);
    let link = netsh_link(&own);
    let note = match &link {
        Some(_) => None,
        None if own.contains("disconnected") => Some("This computer is not connected over Wi-Fi.".into()),
        None => Some(netsh_problem(&own)),
    };
    let nearby = netsh_nearby(&list);
    let nearby_note = if !ok {
        Some(netsh_problem(&list))
    } else if nearby.is_empty() {
        Some("Windows lists no networks just now.".into())
    } else {
        Some("From Windows' last scan, which may be old or partial.".into())
    };
    Wifi { link, nearby, note, nearby_note }
}

// ---- Linux: iw and nmcli ----

/// `iw dev X link`.
pub fn iw_link(text: &str) -> Option<Radio> {
    if !text.starts_with("Connected to") {
        return None;
    }
    let mut r = Radio::default();
    for (key, value) in text.lines().filter_map(key_value) {
        let number = value.split_whitespace().next().and_then(|n| n.parse::<f64>().ok());
        match key {
            "SSID" => r.ssid = Some(value.to_string()),
            "signal" => r.signal = Some(value.to_string()),
            "rx bitrate" => r.rx_mbps = number,
            "tx bitrate" => r.tx_mbps = number,
            "freq" => {
                r.channel = number.and_then(|f| channel_of(f as u32));
                r.band = r.channel.and_then(band_of);
            }
            _ => {}
        }
    }
    Some(r)
}

fn channel_of(mhz: u32) -> Option<u32> {
    match mhz {
        2484 => Some(14),
        2412..=2472 => Some((mhz - 2407) / 5),
        5160..=5885 => Some((mhz - 5000) / 5),
        5955.. => Some((mhz - 5950) / 5),
        _ => None,
    }
}

/// `nmcli -t -f SIGNAL,CHAN,SSID dev wifi list --rescan no`.
pub fn nmcli_nearby(text: &str) -> Vec<Radio> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, ':');
            let signal: u32 = f.next()?.parse().ok()?;
            let channel: u32 = f.next()?.parse().ok()?;
            let ssid = f.next()?.replace("\\:", ":").replace("\\\\", "\\");
            Some(Radio {
                ssid: (!ssid.is_empty()).then_some(ssid),
                channel: Some(channel),
                band: band_of(channel),
                signal: Some(format!("{signal}%")),
                ..Radio::default()
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
pub fn read() -> Wifi {
    let iface = std::fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.path().join("wireless").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned());
    let Some(iface) = iface else {
        return Wifi {
            note: Some("Not available, because this computer has no Wi-Fi adapter that Linux can see.".into()),
            ..Wifi::default()
        };
    };
    let link = platform::run("iw", &["dev", &iface, "link"]).and_then(|t| iw_link(&t));
    let note = link.is_none().then(|| "Not available, because `iw` is missing or Wi-Fi is not connected.".to_string());
    let list = platform::run("nmcli", &["-t", "-f", "SIGNAL,CHAN,SSID", "dev", "wifi", "list", "--rescan", "no"]);
    let nearby_note =
        list.is_none().then(|| "Not available, because NetworkManager (`nmcli`) is not here.".to_string());
    Wifi { link, nearby: nmcli_nearby(&list.unwrap_or_default()), note, nearby_note }
}

// ---- macOS: system_profiler ----

/// `system_profiler SPAirPortDataType`. Network names are the lines ending in
/// ":" under "Current Network Information" and "Other Local Wi-Fi Networks".
pub fn airport(text: &str) -> (Option<Radio>, Vec<Radio>) {
    let (mut link, mut nearby) = (None, Vec::new());
    let mut section = None; // (is current, indent of the heading)
    let mut current: Option<(bool, Radio)> = None;
    let finish = |c: &mut Option<(bool, Radio)>, link: &mut Option<Radio>, nearby: &mut Vec<Radio>| match c.take() {
        Some((true, r)) => *link = Some(r),
        Some((false, r)) => nearby.push(r),
        None => {}
    };
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        let t = line.trim();
        if t == "Current Network Information:" || t == "Other Local Wi-Fi Networks:" {
            finish(&mut current, &mut link, &mut nearby);
            section = Some((t.starts_with("Current"), indent));
            continue;
        }
        let Some((is_current, depth)) = section else { continue };
        if t.is_empty() {
            continue;
        }
        if indent <= depth {
            finish(&mut current, &mut link, &mut nearby);
            section = None;
        } else if let Some(name) = t.strip_suffix(':') {
            finish(&mut current, &mut link, &mut nearby);
            // Recent macOS hides names from programs without location access.
            let ssid = (name != "<redacted>").then(|| name.to_string());
            current = Some((is_current, Radio { ssid, ..Radio::default() }));
        } else if let (Some((_, r)), Some((key, value))) = (current.as_mut(), key_value(t)) {
            match key {
                "Channel" => {
                    r.width_mhz = value.split_once(',').and_then(|(_, w)| w.trim().strip_suffix("MHz)")?.parse().ok());
                    r.channel = value.split_whitespace().next().and_then(|c| c.parse().ok());
                    r.band = value
                        .split_once('(')
                        .and_then(|(_, rest)| rest.split_once(','))
                        .map(|(b, _)| b.replace("GHz", " GHz"));
                }
                "Signal / Noise" => r.signal = value.split_once('/').map(|(s, _)| s.trim().to_string()),
                "Transmit Rate" => r.tx_mbps = value.parse().ok(),
                "PHY Mode" => r.standard = Some(value.to_string()),
                "Security" => r.security = Some(value.to_string()),
                _ => {}
            }
        }
    }
    finish(&mut current, &mut link, &mut nearby);
    (link, nearby)
}

#[cfg(target_os = "macos")]
pub fn read() -> Wifi {
    let Some(text) = platform::run("system_profiler", &["SPAirPortDataType"]) else {
        return Wifi { note: Some("Not available, because system_profiler failed.".into()), ..Wifi::default() };
    };
    let (link, nearby) = airport(&text);
    let note = link.is_none().then(|| "Not available, because macOS reports no current Wi-Fi network.".to_string());
    Wifi { link, nearby, note, nearby_note: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up networks in each tool's layout.
    const INTERFACES: &str = "\
There is 1 interface on the system:

    Name                   : Wi-Fi
    Physical address       : 00:00:5e:00:53:17
    State                  : connected
    SSID                   : Demo Home
    AP BSSID               : 00:00:5e:00:53:01
    Band                   : 5 GHz
    Channel                : 149
    Radio type             : 802.11ac
    Receive rate (Mbps)    : 866.7
    Transmit rate (Mbps)   : 650
    Signal                 : 77%
";

    #[test]
    fn the_access_points_own_load_report() {
        let text = "SSID 1 : Demo\n    BSSID 1 : x\n         Channel : 6\n         Bss Load:\n             Channel Utilization:        43 (16 %)\n    BSSID 2 : y\n         Channel : 1\n";
        let busy: Vec<Option<u32>> = netsh_nearby(text).iter().map(|r| r.busy_pct).collect();
        assert_eq!(busy, [Some(16), None]);
    }

    #[test]
    fn netsh() {
        let r = netsh_link(INTERFACES).unwrap();
        assert_eq!(r.ssid.as_deref(), Some("Demo Home"));
        assert_eq!((r.channel, r.rx_mbps, r.tx_mbps), (Some(149), Some(866.7), Some(650.0)));
        assert_eq!(r.signal.as_deref(), Some("77%"));
        assert_eq!(netsh_link(&INTERFACES.replace(": connected", ": disconnected")), None);
        let list = "SSID 1 : Demo Home\n    Network type : Infrastructure\n    BSSID 1 : 00:00:5e:00:53:01\n         Signal : 79%\n         Band : 5 GHz\n         Channel : 149\n    BSSID 2 : 00:00:5e:00:53:02\n         Signal : 40%\n         Channel : 6\nSSID 2 : \n    BSSID 1 : 00:00:5e:00:53:03\n         Channel : 11\n";
        let n = netsh_nearby(list);
        assert_eq!(n.len(), 3);
        assert_eq!((n[1].ssid.as_deref(), n[1].channel), (Some("Demo Home"), Some(6)));
        assert_eq!((n[2].ssid.clone(), n[2].signal.clone()), (None, None));
    }

    #[test]
    fn netsh_refusals() {
        assert!(
            netsh_problem("Network shell commands need location permission to access WLAN information.")
                .contains("location access")
        );
        assert!(netsh_problem("There is no wireless interface on the system.").contains("no Wi-Fi adapter"));
        assert!(netsh_problem("Es gibt 1 Schnittstelle").contains("not understood"));
    }

    #[test]
    fn linux_tools() {
        let r = iw_link("Connected to 00:00:5e:00:53:01 (on wlan0)\n\tSSID: Demo Home\n\tfreq: 5745.0\n\tsignal: -52 dBm\n\trx bitrate: 866.7 MBit/s VHT-MCS 9\n\ttx bitrate: 650.0 MBit/s\n").unwrap();
        assert_eq!((r.channel, r.signal.as_deref(), r.rx_mbps), (Some(149), Some("-52 dBm"), Some(866.7)));
        assert_eq!(iw_link("Not connected.\n"), None);
        let n = nmcli_nearby("79:149:Demo Home\n30:6:Odd\\:Name\n");
        assert_eq!(n[1].ssid.as_deref(), Some("Odd:Name"));
        assert_eq!(n[1].band.as_deref(), Some("2.4 GHz"));
    }

    #[test]
    fn macos_profiler() {
        let text = "\
        en0:
          Status: Connected
          Current Network Information:
            Demo Home:
              PHY Mode: 802.11ac
              Channel: 149 (5GHz, 80MHz)
              Signal / Noise: -52 dBm / -90 dBm
              Transmit Rate: 650
          Other Local Wi-Fi Networks:
            <redacted>:
              Channel: 6 (2GHz, 20MHz)
";
        let (link, nearby) = airport(text);
        let link = link.unwrap();
        assert_eq!((link.channel, link.signal.as_deref()), (Some(149), Some("-52 dBm")));
        assert_eq!(link.width_mhz, Some(80));
        assert_eq!((nearby.len(), nearby[0].ssid.clone(), nearby[0].channel), (1, None, Some(6)));
    }
}
