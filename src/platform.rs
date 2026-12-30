//! Runs the OS's own tools. Everything here only reads; the one place that
//! changes a setting is `fixer::System::admin`.

use crate::net;
use crate::parse::{self, Link, Neighbour};
use std::net::Ipv4Addr;
use std::process::Command;

/// The output of a command, or None if it is missing or failed.
pub fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = command(program, args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn command(program: &str, args: &[&str]) -> Command {
    let mut c = Command::new(program);
    c.args(args).env("LC_ALL", "C");
    c
}

/// The active network, or None if there is no private one with a router.
/// `want` picks an interface by its address.
#[cfg(windows)]
pub fn link(want: Option<Ipv4Addr>) -> Option<Link> {
    let (address, prefix, gateway) = parse::windows_routes(&run("route", &["print", "-4"])?, want)?;
    let (mac, dns) = parse::windows_ipconfig(&run("ipconfig", &["/all"])?, address);
    Some(Link { iface: String::new(), address, prefix, gateway, mac, dns })
}

#[cfg(target_os = "linux")]
pub fn link(want: Option<Ipv4Addr>) -> Option<Link> {
    let routes = parse::linux_default(&run("ip", &["-4", "route", "show", "default"])?);
    routes.into_iter().find_map(|(gateway, iface)| {
        let (address, prefix, mac) = parse::linux_addr(&run("ip", &["addr", "show", "dev", &iface])?)?;
        if !net::is_private(address) || want.is_some_and(|w| w != address) {
            return None;
        }
        // systemd-resolved lists the real servers in its own file.
        let dns = ["/run/systemd/resolve/resolv.conf", "/etc/resolv.conf"]
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .map(|t| parse::resolv_conf(&t))
            .find(|d| !d.is_empty())
            .unwrap_or_default();
        Some(Link { iface, address, prefix, gateway, mac, dns })
    })
}

#[cfg(target_os = "macos")]
pub fn link(want: Option<Ipv4Addr>) -> Option<Link> {
    let (gateway, iface) = parse::mac_route(&run("route", &["-n", "get", "default"])?)?;
    let (address, prefix, mac) = parse::mac_ifconfig(&run("ifconfig", &[&iface])?)?;
    if !net::is_private(address) || want.is_some_and(|w| w != address) {
        return None;
    }
    let dns = std::fs::read_to_string("/etc/resolv.conf").map(|t| parse::resolv_conf(&t)).unwrap_or_default();
    Some(Link { iface, address, prefix, gateway, mac, dns })
}

/// A 169.254 address on any adapter, for when there is no connection.
pub fn self_assigned() -> Option<Ipv4Addr> {
    let text = if cfg!(windows) {
        run("ipconfig", &[])
    } else if cfg!(target_os = "macos") {
        run("ifconfig", &[])
    } else {
        run("ip", &["-4", "addr"])
    };
    parse::self_assigned(&text?)
}

/// The neighbour table, limited to our subnet.
pub fn neighbours(link: &Link) -> Vec<Neighbour> {
    let mut all = table(link);
    all.retain(|n| n.ip != link.address && net::same_subnet(n.ip, link.address, link.prefix));
    all
}

#[cfg(windows)]
fn table(_link: &Link) -> Vec<Neighbour> {
    // PowerShell tells us how fresh each entry is; `arp -a` is the fallback.
    let script = "Get-NetNeighbor -AddressFamily IPv4 | ForEach-Object { \"$($_.IPAddress) $($_.LinkLayerAddress) $($_.State)\" }";
    match run("powershell", &["-NoProfile", "-NonInteractive", "-Command", script]) {
        Some(out) => parse::windows_netneighbor(&out),
        None => parse::arp(&run("arp", &["-a"]).unwrap_or_default()),
    }
}

#[cfg(target_os = "linux")]
fn table(link: &Link) -> Vec<Neighbour> {
    parse::linux_neigh(&run("ip", &["-4", "neigh", "show", "dev", &link.iface]).unwrap_or_default())
}

#[cfg(target_os = "macos")]
fn table(link: &Link) -> Vec<Neighbour> {
    parse::arp(&run("arp", &["-an", "-i", &link.iface]).unwrap_or_default())
}

pub fn host_name() -> Option<String> {
    let name = std::env::var("COMPUTERNAME").ok().or_else(|| run("hostname", &[]))?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

pub fn open_browser(url: &str) {
    let result = if cfg!(windows) {
        Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn()
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(url).spawn()
    } else {
        Command::new("xdg-open").arg(url).spawn()
    };
    if result.is_err() {
        println!("Open {url} in your browser.");
    }
}
