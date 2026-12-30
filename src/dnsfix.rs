//! Changing this laptop's DNS servers, with a way back.
//!
//! The order is always: read what is set now, write that to disk, change it
//! through the OS's admin prompt, check it, and put the old settings back if
//! the check fails. Everything that touches the system goes through `Runner`,
//! so the tests run the whole flow against a made-up machine.
//!
//! All three systems are written here as plain text in, plain text out, and
//! tested everywhere. Only Windows is switched on for real (`live_support`).

use crate::parse::Link;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Mutex;

/// Public resolvers offered, addresses from each operator's own page:
/// developers.cloudflare.com/1.1.1.1/ip-addresses,
/// developers.google.com/speed/public-dns/docs/using,
/// quad9.net/service/service-addresses-and-features.
/// The first is the default.
pub struct Choice {
    pub id: &'static str,
    pub name: &'static str,
    pub servers: [Ipv4Addr; 2],
    pub note: &'static str,
}

pub const CHOICES: [Choice; 3] = [
    Choice {
        id: "cloudflare",
        name: "Cloudflare",
        servers: [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(1, 0, 0, 1)],
        note: "Filters nothing, so it will not stop a malware site. Cloudflare sees the names you look up.",
    },
    Choice {
        id: "quad9",
        name: "Quad9",
        servers: [Ipv4Addr::new(9, 9, 9, 9), Ipv4Addr::new(149, 112, 112, 112)],
        note: "Blocks known malware sites, but a wrong entry on its list can block a good one.",
    },
    Choice {
        id: "google",
        name: "Google",
        servers: [Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(8, 8, 4, 4)],
        note: "Plain lookups, nothing filtered. Google sees the names you look up.",
    },
];

/// Looked up through the system's own resolver to check a change.
const CHECK_NAMES: [&str; 3] = ["example.com", "iana.org", "wikipedia.org"];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Os {
    Windows,
    Mac,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }
}

/// Whether the button may really change this kind of machine.
pub fn live_support() -> Result<(), &'static str> {
    if cfg!(windows) {
        Ok(())
    } else {
        Err("Changing DNS is switched on for Windows only: the macOS and Linux versions have never been run.")
    }
}

/// A program and its arguments, never a line for a shell to take apart.
#[derive(Debug, Clone, PartialEq)]
pub struct Cmd {
    pub program: String,
    pub args: Vec<String>,
}

impl Cmd {
    pub fn new(program: &str, args: &[&str]) -> Cmd {
        Cmd { program: program.into(), args: args.iter().map(|a| a.to_string()).collect() }
    }

    /// For showing to a person.
    pub fn shown(&self) -> String {
        std::iter::once(&self.program).chain(&self.args).map(String::as_str).collect::<Vec<_>>().join(" ")
    }
}

/// The only way this module reaches the machine. A C++ programmer would call
/// this an abstract base class with four pure virtual functions.
pub trait Runner: Send + Sync {
    /// Run a command that only reads, and return what it printed.
    fn read(&self, cmd: &Cmd) -> Result<String, String>;
    /// Run a command that changes settings, behind the OS's admin prompt.
    fn admin(&self, cmd: &Cmd) -> Result<(), String>;
    /// Does the system's own resolver find this name?
    fn resolves(&self, name: &str) -> bool;
    /// Does this server answer a question put to it directly?
    fn answers(&self, server: Ipv4Addr) -> bool;
}

/// What is set on one adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Adapter {
    pub os: Os,
    /// Windows: interface GUID. macOS: network service name. Linux:
    /// NetworkManager connection UUID.
    pub id: String,
    /// Linux only: the device to re-apply after a change.
    pub device: String,
    pub label: String,
    /// Servers typed in by hand or by a program. Empty: none.
    pub manual: Vec<IpAddr>,
    /// Linux only: whether servers from the router are ignored.
    pub ignore_auto: bool,
}

/// The undo record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub at: u64,
    pub before: Adapter,
    pub after: Vec<Ipv4Addr>,
}

// ---- checks on anything that ends up inside an admin command ----

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

fn is_guid(s: &str) -> bool {
    s.strip_prefix('{').and_then(|s| s.strip_suffix('}')).is_some_and(is_uuid)
}

fn plain(s: &str, extra: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// The undo record is a file the user's programs can edit, and names come from
/// the system. Nothing is put into an admin command unless it passes this.
fn safe(a: &Adapter) -> Result<(), String> {
    let ok = match a.os {
        Os::Windows => is_guid(&a.id),
        Os::Mac => plain(&a.id, " -_./()"),
        Os::Linux => is_uuid(&a.id) && plain(&a.device, "-_."),
    };
    if ok { Ok(()) } else { Err("The adapter's identifier has unexpected characters, so nothing was run.".into()) }
}

// ---- reading ----

enum Pick<'a> {
    /// The adapter in use now.
    Current(&'a Link),
    /// The same adapter as before, whatever its address is today.
    Same(&'a Adapter),
}

fn addresses(list: &str) -> Vec<IpAddr> {
    list.split([',', ' ', '\n', '\r']).filter_map(|w| w.trim().parse().ok()).collect()
}

fn powershell(script: String) -> Cmd {
    Cmd::new("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script])
}

/// Reads one adapter. The registry's `NameServer` value holds only servers set
/// by hand, which tells them apart from ones the router handed out.
fn windows_read(find: String) -> Cmd {
    powershell(format!(
        "$ErrorActionPreference='Stop'; {find}; $g=$a.InterfaceGuid; \
         $k='HKLM:\\SYSTEM\\CurrentControlSet\\Services\\'; \
         'id=' + $g; 'label=' + $a.Name; \
         'manual4=' + (Get-ItemProperty ($k + 'Tcpip\\Parameters\\Interfaces\\' + $g)).NameServer; \
         'manual6=' + (Get-ItemProperty ($k + 'Tcpip6\\Parameters\\Interfaces\\' + $g) -ErrorAction SilentlyContinue).NameServer"
    ))
}

fn windows_parse(text: &str) -> Result<Adapter, String> {
    let field = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key));
    let missing = "Windows' answer about the adapter was not understood.";
    let mut manual = addresses(field("manual4=").ok_or(missing)?);
    manual.extend(addresses(field("manual6=").unwrap_or("")));
    Ok(Adapter {
        os: Os::Windows,
        id: field("id=").ok_or(missing)?.trim().into(),
        device: String::new(),
        label: field("label=").unwrap_or("").trim().into(),
        manual,
        ignore_auto: false,
    })
}

/// `networksetup -listnetworkserviceorder`: the service that owns `device`.
fn mac_service(text: &str, device: &str) -> Option<String> {
    let mut name = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix('(') {
            if rest.starts_with("Hardware Port:") {
                let d = rest.split_once("Device: ").map(|(_, d)| d.trim_end_matches(')'));
                if d == Some(device) {
                    return name;
                }
            } else {
                name = rest.split_once(") ").map(|(_, n)| n.to_string());
            }
        }
    }
    None
}

/// `nmcli -g connection.id,ipv4.dns,ipv4.ignore-auto-dns`: one value a line.
fn linux_parse(uuid: &str, device: &str, text: &str) -> Result<Adapter, String> {
    let lines: Vec<&str> = text.lines().collect();
    let [label, dns, ignore] = lines[..] else {
        return Err("NetworkManager's answer was not understood.".into());
    };
    Ok(Adapter {
        os: Os::Linux,
        id: uuid.into(),
        device: device.into(),
        label: label.replace("\\:", ":"),
        manual: addresses(dns),
        ignore_auto: ignore.trim() == "yes",
    })
}

fn read(run: &dyn Runner, os: Os, pick: Pick) -> Result<Adapter, String> {
    let adapter = match os {
        Os::Windows => {
            let find = match pick {
                Pick::Current(l) => format!(
                    "$a = Get-NetAdapter -InterfaceIndex (Get-NetIPAddress -IPAddress '{}' -AddressFamily IPv4).InterfaceIndex",
                    l.address
                ),
                Pick::Same(a) => {
                    safe(a)?;
                    format!(
                        "$a = Get-NetAdapter | Where-Object {{ $_.InterfaceGuid -eq '{}' }}; if (-not $a) {{ exit 2 }}",
                        a.id
                    )
                }
            };
            windows_parse(&run.read(&windows_read(find))?)?
        }
        Os::Mac => {
            let service = match pick {
                Pick::Current(l) => {
                    let list = run.read(&Cmd::new("networksetup", &["-listnetworkserviceorder"]))?;
                    mac_service(&list, &l.iface).ok_or("No network service found for this adapter.")?
                }
                Pick::Same(a) => a.id.clone(),
            };
            let servers = run.read(&Cmd::new("networksetup", &["-getdnsservers", &service]))?;
            Adapter {
                os,
                id: service.clone(),
                device: String::new(),
                label: service,
                manual: addresses(&servers),
                ignore_auto: false,
            }
        }
        Os::Linux => {
            let (uuid, device) = match pick {
                Pick::Current(l) => {
                    let out = run.read(&Cmd::new("nmcli", &["-g", "GENERAL.CON-UUID", "device", "show", &l.iface]))?;
                    (out.trim().to_string(), l.iface.clone())
                }
                Pick::Same(a) => (a.id.clone(), a.device.clone()),
            };
            if !is_uuid(&uuid) {
                return Err("NetworkManager does not manage this adapter.".into());
            }
            let fields = "connection.id,ipv4.dns,ipv4.ignore-auto-dns";
            let out = run.read(&Cmd::new("nmcli", &["-g", fields, "connection", "show", "uuid", &uuid]))?;
            linux_parse(&uuid, &device, &out)?
        }
    };
    safe(&adapter)?;
    Ok(adapter)
}

// ---- the commands that change something ----

/// What the adapter should hold afterwards.
struct Want<'a> {
    manual: &'a [IpAddr],
    ignore_auto: bool,
}

fn joined(list: &[IpAddr], quote: &str, between: &str) -> String {
    list.iter().map(|a| format!("{quote}{a}{quote}")).collect::<Vec<_>>().join(between)
}

/// The command that needs the admin prompt. The script inside holds single
/// quotes only: `windows_launcher` relies on that.
fn change_command(a: &Adapter, want: &Want) -> Result<Cmd, String> {
    safe(a)?;
    Ok(match a.os {
        Os::Windows => {
            let target = "-InterfaceIndex $a.ifIndex";
            let v4_only = !want.manual.is_empty() && want.manual.iter().all(IpAddr::is_ipv4);
            let mut steps = Vec::new();
            // Setting IPv4 servers leaves IPv6 ones alone. Anything else
            // starts from a reset, which clears both families.
            if !v4_only {
                steps.push(format!("Set-DnsClientServerAddress {target} -ResetServerAddresses"));
            }
            if !want.manual.is_empty() {
                let list = joined(want.manual, "'", ",");
                steps.push(format!("Set-DnsClientServerAddress {target} -ServerAddresses ({list})"));
            }
            powershell(format!(
                "$ErrorActionPreference='Stop'; $a = Get-NetAdapter | Where-Object {{ $_.InterfaceGuid -eq '{}' }}; \
                 if (-not $a) {{ exit 2 }}; {}; Clear-DnsClientCache",
                a.id,
                steps.join("; ")
            ))
        }
        Os::Mac => {
            let list = if want.manual.is_empty() { "Empty".into() } else { joined(want.manual, "", " ") };
            Cmd::new("/bin/sh", &["-c", &format!("/usr/sbin/networksetup -setdnsservers '{}' {list}", a.id)])
        }
        Os::Linux => {
            let script = format!(
                "nmcli connection modify uuid {} ipv4.dns '{}' ipv4.ignore-auto-dns {} && nmcli device reapply {}",
                a.id,
                joined(want.manual, "", " "),
                if want.ignore_auto { "yes" } else { "no" },
                a.device
            );
            Cmd::new("/bin/sh", &["-c", &script])
        }
    })
}

fn target(servers: &[Ipv4Addr]) -> Vec<IpAddr> {
    servers.iter().map(|&s| IpAddr::V4(s)).collect()
}

fn apply_command(a: &Adapter, servers: &[Ipv4Addr]) -> Result<Cmd, String> {
    change_command(a, &Want { manual: &target(servers), ignore_auto: true })
}

fn undo_command(before: &Adapter) -> Result<Cmd, String> {
    change_command(before, &Want { manual: &before.manual, ignore_auto: before.ignore_auto })
}

/// Turn a change into the program that raises the OS's admin prompt for it.
/// `elevate` is false only in the test that checks the quoting.
pub fn windows_launcher(script: &str, elevate: bool) -> Result<Cmd, String> {
    if script.contains('"') {
        return Err("unexpected quote in an admin script".into());
    }
    let inner = script.replace('\'', "''");
    let verb = if elevate { "-Verb RunAs " } else { "" };
    Ok(powershell(format!(
        "try {{ $p = Start-Process powershell {verb}-Wait -PassThru -WindowStyle Hidden \
         -ArgumentList '-NoProfile','-NonInteractive','-Command','\"{inner}\"'; exit $p.ExitCode }} catch {{ exit 1 }}"
    )))
}

pub fn launcher(os: Os, cmd: &Cmd) -> Result<Cmd, String> {
    let script = cmd.args.last().ok_or("empty command")?;
    match os {
        Os::Windows => windows_launcher(script, true),
        Os::Mac => {
            let text = script.replace('\\', "\\\\").replace('"', "\\\"");
            Ok(Cmd::new("osascript", &["-e", &format!("do shell script \"{text}\" with administrator privileges")]))
        }
        Os::Linux => Ok(Cmd::new("pkexec", &["/bin/sh", "-c", script])),
    }
}

// ---- the undo record on disk ----

pub enum Store {
    File(PathBuf),
    /// For the demo and the tests.
    Memory(Mutex<Option<Record>>),
}

impl Store {
    /// The per-user folder for state that must survive a restart.
    pub fn standard() -> Option<Store> {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let dir = match Os::current() {
            Os::Windows => env("LOCALAPPDATA"),
            Os::Mac => env("HOME").map(|h| h.join("Library/Application Support")),
            Os::Linux => env("XDG_STATE_HOME").or_else(|| env("HOME").map(|h| h.join(".local/state"))),
        };
        dir.map(|d| Store::File(d.join("network-healer").join("dns-undo.json")))
    }

    pub fn load(&self) -> Result<Option<Record>, String> {
        match self {
            Store::Memory(m) => Ok(m.lock().unwrap_or_else(|p| p.into_inner()).clone()),
            Store::File(path) => {
                let bad = |e: String| format!("Cannot read the undo record {}: {e}", path.display());
                match std::fs::read(path) {
                    Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| bad(e.to_string())),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(bad(e.to_string())),
                }
            }
        }
    }

    /// Written to a second file, flushed, then renamed, so a crash leaves
    /// either the whole record or none.
    fn save(&self, record: &Record) -> Result<(), String> {
        match self {
            Store::Memory(m) => *m.lock().unwrap_or_else(|p| p.into_inner()) = Some(record.clone()),
            Store::File(path) => {
                use std::io::Write;
                let write = || -> std::io::Result<()> {
                    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
                    let part = path.with_extension("part");
                    let mut file = std::fs::File::create(&part)?;
                    file.write_all(&serde_json::to_vec_pretty(record)?)?;
                    file.sync_all()?;
                    std::fs::rename(&part, path)
                };
                write().map_err(|e| format!("Could not save the undo record, so nothing was changed: {e}"))?;
            }
        }
        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        match self {
            Store::Memory(m) => *m.lock().unwrap_or_else(|p| p.into_inner()) = None,
            Store::File(path) => {
                std::fs::remove_file(path).map_err(|e| format!("Could not remove the undo record: {e}"))?
            }
        }
        Ok(())
    }
}

// ---- the flow ----

/// What a change would do, to be shown before anyone agrees to it.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub adapter: String,
    pub now: String,
    pub new: String,
    pub command: String,
    pub undo_command: String,
}

pub fn describe(manual: &[IpAddr]) -> String {
    if manual.is_empty() { "automatic (from the router)".into() } else { joined(manual, "", ", ") }
}

pub fn plan(run: &dyn Runner, os: Os, link: &Link, servers: &[Ipv4Addr]) -> Result<(Adapter, Plan), String> {
    let a = read(run, os, Pick::Current(link))?;
    if a.manual == target(servers) {
        return Err("Those servers are already set.".into());
    }
    let plan = Plan {
        adapter: a.label.clone(),
        now: describe(&a.manual),
        new: describe(&target(servers)),
        command: apply_command(&a, servers)?.shown(),
        undo_command: undo_command(&a)?.shown(),
    };
    Ok((a, plan))
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Applied,
    /// Nothing was changed.
    NotApplied(String),
    /// Changed, failed the check, and put back.
    RolledBack(String),
    /// Changed, and could not be put back. The record is kept.
    Stuck(String),
}

fn check(run: &dyn Runner, os: Os, before: &Adapter, servers: &[Ipv4Addr]) -> Result<(), String> {
    let now = read(run, os, Pick::Same(before))?;
    if now.manual != target(servers) {
        return Err("The system does not show the new servers.".into());
    }
    if !servers.iter().any(|&s| run.answers(s)) {
        return Err("The new servers do not answer from this network.".into());
    }
    let found = CHECK_NAMES.iter().filter(|n| run.resolves(n)).count();
    if found < 2 {
        return Err(format!("Only {found} of {} test names could be looked up.", CHECK_NAMES.len()));
    }
    Ok(())
}

/// `shown` is the adapter as the user saw it when agreeing.
pub fn apply(
    run: &dyn Runner,
    store: &Store,
    shown: &Adapter,
    servers: &[Ipv4Addr],
    at: u64,
    progress: &dyn Fn(&str),
) -> Outcome {
    let not = Outcome::NotApplied;
    match store.load() {
        Ok(None) => {}
        Ok(Some(_)) => return not("An earlier change is still on record. Undo it first.".into()),
        Err(why) => return not(why),
    }
    let os = shown.os;
    match read(run, os, Pick::Same(shown)) {
        Ok(now) if now == *shown => {}
        Ok(_) => return not("The settings changed since you were shown them. Look again.".into()),
        Err(why) => return not(why),
    }
    let command = match apply_command(shown, servers) {
        Ok(c) => c,
        Err(why) => return not(why),
    };
    // On disk before anything changes.
    if let Err(why) = store.save(&Record { at, before: shown.clone(), after: servers.to_vec() }) {
        return not(why);
    }
    progress("Waiting for you to answer the system's admin prompt.");
    if let Err(why) = run.admin(&command) {
        // Refused, or failed part way? Look before saying which.
        return match read(run, os, Pick::Same(shown)) {
            Ok(now) if now == *shown => {
                let _ = store.clear();
                not(format!("Nothing was changed: {why}"))
            }
            _ => roll_back(run, store, why, progress),
        };
    }
    progress("Changed. Checking that names can be looked up.");
    match check(run, os, shown, servers) {
        Ok(()) => Outcome::Applied,
        Err(why) => roll_back(run, store, why, progress),
    }
}

fn roll_back(run: &dyn Runner, store: &Store, why: String, progress: &dyn Fn(&str)) -> Outcome {
    progress("The check failed. Putting the old settings back: the system will ask you again.");
    match undo(run, store) {
        Ok(()) => Outcome::RolledBack(why),
        Err(also) => Outcome::Stuck(format!("{why} Putting it back also failed: {also}")),
    }
}

/// Put back what the record says. The record goes only when the system shows
/// the old settings again.
pub fn undo(run: &dyn Runner, store: &Store) -> Result<(), String> {
    let Some(record) = store.load()? else {
        return Err("There is no change on record.".into());
    };
    let before = &record.before;
    let command = undo_command(before)?;
    let as_before = |a: &Adapter| a.manual == before.manual && a.ignore_auto == before.ignore_auto;
    // Already back (for example changed by hand): no prompt needed.
    if !as_before(&read(run, before.os, Pick::Same(before))?) {
        run.admin(&command)?;
        if !as_before(&read(run, before.os, Pick::Same(before))?) {
            return Err("The system still does not show the old settings.".into());
        }
    }
    store.clear()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const GUID: &str = "{00000000-1111-2222-3333-444444444444}";
    const UUID: &str = "00000000-1111-2222-3333-444444444444";

    fn ips(list: &str) -> Vec<IpAddr> {
        addresses(list)
    }

    fn link() -> Link {
        Link {
            iface: "en0".into(),
            address: Ipv4Addr::new(192, 168, 1, 23),
            prefix: 24,
            gateway: Ipv4Addr::new(192, 168, 1, 1),
            mac: None,
            dns: vec![],
        }
    }

    /// A made-up machine that answers in each OS's layout and obeys the admin
    /// commands it is given.
    struct Fake {
        os: Os,
        state: Mutex<(Vec<IpAddr>, bool)>,
        /// Admin commands seen.
        ran: Mutex<Vec<String>>,
        /// Which admin calls (by number, from 1) the user refuses.
        refuse: Vec<usize>,
        /// The new servers never work.
        broken: bool,
        /// The admin command reports success and changes nothing.
        ignores: bool,
    }

    impl Fake {
        fn new(os: Os, manual: &str) -> Fake {
            let state = Mutex::new((ips(manual), false));
            Fake { os, state, ran: Mutex::default(), refuse: vec![], broken: false, ignores: false }
        }
        fn manual(&self) -> Vec<IpAddr> {
            self.state.lock().unwrap().0.clone()
        }
        fn admins(&self) -> usize {
            self.ran.lock().unwrap().len()
        }
    }

    impl Runner for Fake {
        fn read(&self, cmd: &Cmd) -> Result<String, String> {
            let line = cmd.shown();
            let (manual, ignore) = self.state.lock().unwrap().clone();
            Ok(match self.os {
                Os::Windows => {
                    let (v4, v6): (Vec<IpAddr>, Vec<IpAddr>) = manual.iter().partition(|a| a.is_ipv4());
                    format!(
                        "id={GUID}\r\nlabel=Wi-Fi\r\nmanual4={}\r\nmanual6={}\r\n",
                        joined(&v4, "", ","),
                        joined(&v6, "", ",")
                    )
                }
                Os::Mac if line.contains("-listnetworkserviceorder") => {
                    "An asterisk (*) denotes that a network service is disabled.\n(1) USB LAN\n(Hardware Port: USB LAN, Device: en5)\n\n(2) Wi-Fi\n(Hardware Port: Wi-Fi, Device: en0)\n".into()
                }
                Os::Mac if manual.is_empty() => "There aren't any DNS Servers set on Wi-Fi.\n".into(),
                Os::Mac => joined(&manual, "", "\n"),
                Os::Linux if line.contains("GENERAL.CON-UUID") => format!("{UUID}\n"),
                Os::Linux => {
                    format!("Demo\\: Home\n{}\n{}\n", joined(&manual, "", ","), if ignore { "yes" } else { "no" })
                }
            })
        }

        fn admin(&self, cmd: &Cmd) -> Result<(), String> {
            let script = cmd.args.last().unwrap().clone();
            self.ran.lock().unwrap().push(script.clone());
            if self.refuse.contains(&self.admins()) {
                return Err("the prompt was refused".into());
            }
            if !self.ignores {
                let mut state = self.state.lock().unwrap();
                state.1 = script.contains("ignore-auto-dns yes");
                // The server list is whatever parses as an address in the part
                // of each command that sets it.
                let set = match self.os {
                    Os::Windows => script.split_once("-ServerAddresses (").map(|(_, r)| r.split(')').next().unwrap()),
                    Os::Mac => script.split_once("' ").map(|(_, r)| r),
                    Os::Linux => script.split_once("ipv4.dns '").map(|(_, r)| r.split('\'').next().unwrap()),
                };
                state.0 = ips(&set.unwrap_or("").replace('\'', ""));
            }
            Ok(())
        }

        fn resolves(&self, _: &str) -> bool {
            !self.broken
        }
        fn answers(&self, _: Ipv4Addr) -> bool {
            !self.broken
        }
    }

    fn memory() -> Store {
        Store::Memory(Mutex::new(None))
    }

    fn change(fake: &Fake, store: &Store) -> Outcome {
        let servers = CHOICES[0].servers;
        let (shown, _) = plan(fake, fake.os, &link(), &servers).unwrap();
        apply(fake, store, &shown, &servers, 1, &|_| {})
    }

    const ALL: [(Os, &str); 4] =
        [(Os::Windows, ""), (Os::Windows, "192.168.1.1,2001:db8::1"), (Os::Mac, "192.168.1.1"), (Os::Linux, "")];

    #[test]
    fn apply_then_undo_on_each_system() {
        for (os, start) in ALL {
            let fake = Fake::new(os, start);
            let store = memory();
            assert_eq!(change(&fake, &store), Outcome::Applied, "{os:?}");
            assert_eq!(fake.manual(), target(&CHOICES[0].servers));
            assert_eq!(store.load().unwrap().unwrap().before.manual, ips(start));
            undo(&fake, &store).unwrap();
            assert_eq!(fake.manual(), ips(start), "{os:?}");
            assert_eq!(store.load().unwrap(), None);
            assert_eq!(fake.admins(), 2);
        }
    }

    #[test]
    fn a_failed_check_rolls_back() {
        for (os, start) in ALL {
            let mut fake = Fake::new(os, start);
            fake.broken = true;
            let store = memory();
            assert!(matches!(change(&fake, &store), Outcome::RolledBack(_)), "{os:?}");
            assert_eq!(fake.manual(), ips(start));
            assert_eq!(store.load().unwrap(), None);
        }
    }

    #[test]
    fn a_refused_prompt_changes_nothing() {
        let mut fake = Fake::new(Os::Windows, "");
        fake.refuse = vec![1];
        let store = memory();
        assert!(matches!(change(&fake, &store), Outcome::NotApplied(w) if w.contains("refused")));
        assert_eq!(store.load().unwrap(), None);
        assert!(fake.manual().is_empty());
    }

    #[test]
    fn a_refused_rollback_keeps_the_record() {
        let mut fake = Fake::new(Os::Windows, "192.168.1.1");
        (fake.broken, fake.refuse) = (true, vec![2]);
        let store = memory();
        assert!(matches!(change(&fake, &store), Outcome::Stuck(_)));
        assert_eq!(fake.manual(), target(&CHOICES[0].servers));
        // The Undo button still works later.
        fake.refuse.clear();
        undo(&fake, &store).unwrap();
        assert_eq!(fake.manual(), ips("192.168.1.1"));
    }

    #[test]
    fn a_command_that_does_nothing_is_not_called_done() {
        let mut fake = Fake::new(Os::Windows, "");
        fake.ignores = true;
        let store = memory();
        assert!(matches!(change(&fake, &store), Outcome::RolledBack(_)));
        assert_eq!(fake.admins(), 1, "already as before, so no second prompt");
    }

    #[test]
    fn crash_then_undo() {
        let path = std::env::temp_dir().join(format!("healer-test-{}", std::process::id())).join("undo.json");
        let fake = Fake::new(Os::Windows, "192.168.1.1");
        {
            let store = Store::File(path.clone());
            assert_eq!(change(&fake, &store), Outcome::Applied);
        } // the program dies here
        let store = Store::File(path.clone());
        assert_eq!(store.load().unwrap().unwrap().before.manual, ips("192.168.1.1"));
        // A second change must not overwrite the original settings.
        let (shown, _) = plan(&fake, Os::Windows, &link(), &CHOICES[1].servers).unwrap();
        let again = apply(&fake, &store, &shown, &CHOICES[1].servers, 2, &|_| {});
        assert!(matches!(again, Outcome::NotApplied(w) if w.contains("Undo it first")));
        undo(&fake, &store).unwrap();
        assert_eq!(fake.manual(), ips("192.168.1.1"));
        assert!(!path.exists());
        // A damaged record blocks changes and is not thrown away.
        std::fs::write(&path, b"{half").unwrap();
        assert!(store.load().is_err() && undo(&fake, &store).is_err());
        assert!(matches!(apply(&fake, &store, &shown, &CHOICES[1].servers, 3, &|_| {}), Outcome::NotApplied(_)));
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn settings_changed_meanwhile() {
        let fake = Fake::new(Os::Windows, "");
        let (shown, _) = plan(&fake, Os::Windows, &link(), &CHOICES[0].servers).unwrap();
        fake.state.lock().unwrap().0 = ips("9.9.9.9");
        let out = apply(&fake, &memory(), &shown, &CHOICES[0].servers, 1, &|_| {});
        assert!(matches!(out, Outcome::NotApplied(_)));
        assert_eq!(fake.admins(), 0);
    }

    #[test]
    fn the_plan_says_what_will_happen() {
        let fake = Fake::new(Os::Windows, "");
        let (_, p) = plan(&fake, Os::Windows, &link(), &CHOICES[0].servers).unwrap();
        assert_eq!((p.now.as_str(), p.new.as_str()), ("automatic (from the router)", "1.1.1.1, 1.0.0.1"));
        assert!(p.command.contains("-ServerAddresses ('1.1.1.1','1.0.0.1')") && !p.command.contains("Reset"));
        assert!(p.undo_command.contains("-ResetServerAddresses") && !p.undo_command.contains("-ServerAddresses ("));
        assert_eq!(fake.admins(), 0, "looking changes nothing");
    }

    #[test]
    fn parsing_the_tools() {
        let a =
            windows_parse(&format!("id={GUID}\r\nlabel=Wi-Fi 2\r\nmanual4=9.9.9.9 8.8.8.8\r\nmanual6=\r\n")).unwrap();
        assert_eq!((a.label.as_str(), a.manual), ("Wi-Fi 2", ips("9.9.9.9,8.8.8.8")));
        assert!(windows_parse("Get-NetAdapter : not recognised").is_err());
        let list = "(1) USB LAN\n(Hardware Port: USB LAN, Device: en5)\n\n(*) Home (old)\n(Hardware Port: Wi-Fi, Device: en0)\n";
        assert_eq!(mac_service("(1) Wi-Fi\n(Hardware Port: Wi-Fi, Device: en0)\n", "en0").as_deref(), Some("Wi-Fi"));
        assert_eq!(mac_service(list, "en9"), None);
        let a = linux_parse(UUID, "wlan0", "Demo\\: Home\n1.1.1.1,9.9.9.9\nyes\n").unwrap();
        assert_eq!((a.label.as_str(), a.manual.len(), a.ignore_auto), ("Demo: Home", 2, true));
        assert!(linux_parse(UUID, "wlan0", "x\n").is_err());
    }

    #[test]
    fn nothing_odd_reaches_an_admin_command() {
        let adapter = |os, id: &str, device: &str| Adapter {
            os,
            id: id.into(),
            device: device.into(),
            label: "x".into(),
            manual: vec![],
            ignore_auto: false,
        };
        for bad in [
            adapter(Os::Windows, "{0}'; Remove-Item C:\\ '", ""),
            adapter(Os::Windows, UUID, ""),
            adapter(Os::Mac, "Wi-Fi'; rm -rf / '", ""),
            adapter(Os::Mac, "-Fi", ""),
            adapter(Os::Linux, UUID, "wlan0; reboot"),
            adapter(Os::Linux, "x", "wlan0"),
        ] {
            assert!(undo_command(&bad).is_err(), "{bad:?}");
            // Even if it came from an edited record file.
            let store = memory();
            store.save(&Record { at: 0, before: bad, after: vec![] }).unwrap();
            let fake = Fake::new(Os::Windows, "1.1.1.1");
            assert!(undo(&fake, &store).is_err());
            assert_eq!(fake.admins(), 0);
        }
    }

    #[test]
    fn the_admin_prompt_is_the_systems_own() {
        let a = Fake::new(Os::Windows, "");
        let (_, p) = plan(&a, Os::Windows, &link(), &CHOICES[0].servers).unwrap();
        let script = p.command.split_once("-Command ").unwrap().1;
        let shown = launcher(Os::Windows, &powershell(script.into())).unwrap().shown();
        assert!(shown.contains("-Verb RunAs") && shown.contains("''1.1.1.1''"));
        assert!(windows_launcher("say \"x\"", true).is_err());
        let c = Cmd::new("/bin/sh", &["-c", "echo 'a'"]);
        assert_eq!(launcher(Os::Linux, &c).unwrap().program, "pkexec");
        assert!(launcher(Os::Mac, &c).unwrap().shown().contains("with administrator privileges"));
    }

    /// Has PowerShell's parser read every script this module can build. The
    /// parser does not run what it reads.
    #[cfg(windows)]
    #[test]
    fn windows_scripts_parse() {
        let mut scripts = vec![windows_read("$a = 1".into()).args[3].clone()];
        for start in ["", "192.168.1.1,2001:db8::1"] {
            let fake = Fake::new(Os::Windows, start);
            let (a, _) = plan(&fake, Os::Windows, &link(), &CHOICES[0].servers).unwrap();
            for c in [apply_command(&a, &CHOICES[0].servers).unwrap(), undo_command(&a).unwrap()] {
                scripts.push(launcher(Os::Windows, &c).unwrap().args[3].clone());
                scripts.push(c.args[3].clone());
            }
        }
        let reader = "$e = $null; [void][System.Management.Automation.Language.Parser]::ParseInput($env:HEALER_SCRIPT, [ref]$null, [ref]$e); exit $e.Count";
        for script in scripts {
            let status = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", reader])
                .env("HEALER_SCRIPT", &script)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(0), "{script}");
        }
    }

    /// Runs PowerShell for real, WITHOUT elevation and with a script that only
    /// returns a number, to prove the quoting survives two processes.
    #[cfg(windows)]
    #[test]
    fn windows_quoting_round_trip() {
        let cmd = windows_launcher("if ('a b' -eq ('a' + ' b')) { exit 7 }; exit 3", false).unwrap();
        assert!(!cmd.shown().contains("RunAs"));
        let status = std::process::Command::new(&cmd.program).args(&cmd.args).status().unwrap();
        assert_eq!(status.code(), Some(7));
    }
}
