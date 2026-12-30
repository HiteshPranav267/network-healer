//! Maker names from the first three bytes of a MAC address.
//!
//! The list is IEEE's public MA-L registry. IEEE's terms do not clearly allow
//! redistributing it, so it is not part of this program: it is downloaded on
//! request from IEEE, or read from a copy the system already has.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

pub const SOURCE: &str = "https://standards-oui.ieee.org/oui/oui.csv";

/// Bit 0x02 of the first byte: made up by the device, not assigned to a maker.
pub fn is_private_mac(mac: &str) -> bool {
    mac.get(..2)
        .and_then(|h| u8::from_str_radix(h, 16).ok())
        .is_some_and(|b| b & 0x02 != 0)
}

/// One CSV record: fields may be quoted and may contain commas and "".
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                out.last_mut().unwrap().push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

#[derive(Default)]
pub struct Makers(HashMap<String, String>);

impl Makers {
    /// Columns: Registry, Assignment, Organization Name, Address.
    pub fn parse(csv: &str) -> Makers {
        let map = csv
            .lines()
            .filter(|l| l.starts_with("MA-L,"))
            .filter_map(|l| {
                let f = fields(l);
                let (hex, name) = (f.get(1)?, f.get(2)?.trim());
                // These two are not makers: the block is split up or secret.
                let hidden = name == "IEEE Registration Authority" || name == "Private";
                (hex.len() == 6 && !hidden && !name.is_empty())
                    .then(|| (hex.to_ascii_lowercase(), name.to_string()))
            })
            .collect();
        Makers(map)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn lookup(&self, mac: &str) -> Option<&str> {
        if is_private_mac(mac) {
            return None;
        }
        let key: String = mac.split(':').take(3).collect();
        self.0.get(&key).map(String::as_str)
    }

    pub fn load() -> Makers {
        let mine = cache_file();
        let system = PathBuf::from("/usr/share/ieee-data/oui.csv");
        [mine, Some(system)]
            .into_iter()
            .flatten()
            .filter_map(|p| std::fs::read(p).ok())
            .map(|b| Makers::parse(&String::from_utf8_lossy(&b)))
            .find(|m| !m.is_empty())
            .unwrap_or_default()
    }
}

/// Where the downloaded copy lives, per the habits of each OS.
pub fn cache_file() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let dir = if cfg!(windows) {
        env("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Caches"))
    } else {
        env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache")))
    };
    dir.map(|d| d.join("network-healer").join("oui.csv"))
}

/// Fetch the list with the system's `curl`, which saves us a TLS library.
pub fn download() -> Result<Makers, String> {
    let path = cache_file().ok_or("no folder to save it in")?;
    let dir = path.parent().ok_or("no folder to save it in")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = path.with_extension("part");
    let status = Command::new("curl")
        .args(["--fail", "--silent", "--location", "--proto", "=https", "--max-time", "120"])
        .args(["--max-filesize", "20000000", "--user-agent", "Mozilla/5.0 network-healer"])
        .arg("--output")
        .arg(&part)
        .arg(SOURCE)
        .status()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !status.success() {
        return Err(format!("download failed (curl {status})"));
    }
    let text = std::fs::read(&part).map_err(|e| e.to_string())?;
    let makers = Makers::parse(&String::from_utf8_lossy(&text));
    if makers.len() < 1000 {
        return Err("the downloaded file is not the IEEE list".into());
    }
    std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    Ok(makers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup() {
        // Invented rows in the registry's layout.
        let m = Makers::parse(
            "Registry,Assignment,Organization Name,Organization Address\n\
             MA-L,00005E,\"Example Widgets, Inc.\",\"1 Road, Town\"\n\
             MA-L,AABBCC,\"The \"\"Best\"\" Co\",x\n\
             MA-L,D8D8D8,IEEE Registration Authority,x\n",
        );
        assert_eq!(m.len(), 2);
        assert_eq!(m.lookup("00:00:5e:00:53:01"), Some("Example Widgets, Inc."));
        assert_eq!(m.0["aabbcc"], "The \"Best\" Co");
        assert_eq!(m.lookup("a8:bb:cc:00:00:01"), None);
        assert_eq!(m.lookup("d8:d8:d8:00:00:01"), None);
    }

    #[test]
    fn private_addresses_have_no_maker() {
        assert!(is_private_mac("da:00:00:00:00:01"));
        assert!(is_private_mac("02:00:00:00:00:01"));
        assert!(!is_private_mac("d8:00:00:00:00:01"));
        // AA has the bit set, so even a listed prefix is not believed.
        let m = Makers::parse("MA-L,AABBCC,Somebody,x\n");
        assert_eq!(m.lookup("aa:bb:cc:00:00:01"), None);
    }
}
