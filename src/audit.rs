//! Reads what `privacy.rs` judges. Every function here only reads or asks: the
//! system's own settings, the router, and a few public DNS servers. None needs
//! admin rights and none changes anything. A read that fails gives None.
//!
//! Run only when the user presses the button. Windows is the tested system;
//! the macOS and Linux branches have never been run.

use crate::parse::Link;
use crate::privacy::{self, Browser, Firewall, Gathered, Identity, Mapping, ROUTER_PORTS, Router};
use crate::{dns, fixer, names, net, platform, wifi};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_millis(800);
const PUBLIC: [Ipv4Addr; 2] = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(9, 9, 9, 9)];

fn powershell(script: &str) -> Option<String> {
    let script = format!("$ErrorActionPreference='Stop'; {script}");
    platform::run("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script])
}

fn programs(g: &mut Gathered) {
    if cfg!(windows) {
        let script = "Get-NetTCPConnection -State Listen,Established | ForEach-Object { '' + $_.State + ' ' + $_.LocalAddress + ' ' + $_.LocalPort + ' ' + $_.RemoteAddress + ' ' + $_.RemotePort + ' ' + $_.OwningProcess }";
        g.sockets = powershell(script).map(|t| privacy::windows_sockets(&t));
        g.procs = platform::run("tasklist", &["/svc", "/fo", "csv", "/nh"])
            .map(|t| privacy::tasklist(&t))
            .unwrap_or_default();
        // Paths are only needed to match firewall rules, and stay in memory.
        let script = "Get-Process | ForEach-Object { if ($_.Path) { '' + $_.Id + [char]9 + $_.Path } }";
        if let Some(t) = powershell(script) {
            privacy::add_paths(&mut g.procs, &t);
        }
    } else {
        let read = if cfg!(target_os = "macos") {
            platform::run("lsof", &["-nP", "-iTCP"]).map(|t| privacy::lsof(&t))
        } else {
            platform::run("ss", &["-H", "-tanp"]).map(|t| privacy::ss(&t))
        };
        if let Some((sockets, procs)) = read {
            (g.sockets, g.procs) = (Some(sockets), procs);
        }
    }
}

fn firewall(link: &Link) -> Firewall {
    let mut f = Firewall::default();
    if !cfg!(windows) {
        return f;
    }
    let script = format!(
        "$i = (Get-NetIPAddress -IPAddress '{}' -AddressFamily IPv4).InterfaceIndex; \
         $c = '' + (Get-NetConnectionProfile -InterfaceIndex $i).NetworkCategory; 'category=' + $c; \
         if ($c -eq 'DomainAuthenticated') {{ $c = 'Domain' }}; \
         'enabled=' + (Get-NetFirewallProfile -Name $c -PolicyStore ActiveStore).Enabled",
        link.address
    );
    if let Some(t) = powershell(&script) {
        (f.profile, f.on) = privacy::windows_profile(&t);
    }
    // Windows Defender Firewall's COM interface lists every rule without admin
    // rights; the port cmdlets do not. Only its properties are read.
    // Direction 1 is inbound, Action 1 is allow, Protocol 6 TCP, 17 UDP,
    // 256 any; Profiles is a bit mask: 1 domain, 2 private, 4 public.
    // learn.microsoft.com/windows/win32/api/netfw/nn-netfw-inetfwrule
    let script = "(New-Object -ComObject HNetCfg.FwPolicy2).Rules | Where-Object { $_.Enabled -and $_.Direction -eq 1 -and $_.Action -eq 1 } | ForEach-Object { \
        $m = [int]$_.Profiles; \
        $p = if (($m -band 7) -eq 7) { 'Any' } else { @(if ($m -band 1) {'Domain'}; if ($m -band 2) {'Private'}; if ($m -band 4) {'Public'}) -join ', ' }; \
        $a = if ($_.serviceName) { 'service:' + $_.serviceName } elseif ($_.ApplicationName) { $_.ApplicationName } else { 'Any' }; \
        $t = if ($_.Protocol -eq 6) { 'TCP' } elseif ($_.Protocol -eq 17) { 'UDP' } elseif ($_.Protocol -eq 256) { 'Any' } else { '' + $_.Protocol }; \
        $l = if (-not $_.LocalPorts -or $_.LocalPorts -eq '*') { 'Any' } else { $_.LocalPorts }; \
        '' + $p + [char]9 + $a + [char]9 + $t + [char]9 + $l + [char]9 + $_.Name }";
    f.rules = powershell(script).map(|t| privacy::windows_rules(&t));
    f
}

fn resolvers_per_adapter(link: &Link) -> Option<Vec<privacy::Resolvers>> {
    if cfg!(windows) {
        let script = "Get-NetAdapter | Where-Object { $_.Status -eq 'Up' } | ForEach-Object { \
            $k = 'HKLM:\\SYSTEM\\CurrentControlSet\\Services\\Dnscache\\InterfaceSpecificParameters\\' + $_.InterfaceGuid + '\\DohInterfaceSettings'; \
            $doh = if (Test-Path $k) { 'yes' } else { 'no' }; \
            $s = (Get-DnsClientServerAddress -InterfaceIndex $_.ifIndex).ServerAddresses -join ','; \
            '' + $_.Name + [char]9 + $doh + [char]9 + $s }";
        powershell(script).map(|t| privacy::windows_resolvers(&t))
    } else {
        (!link.dns.is_empty()).then(|| {
            let servers = link.dns.iter().map(|&a| a.into()).collect();
            vec![privacy::Resolvers { adapter: link.iface.clone(), servers, doh: None }]
        })
    }
}

fn browsers() -> Vec<Browser> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let (base, list): (Option<PathBuf>, [(&str, &str); 2]) = if cfg!(windows) {
        (env("LOCALAPPDATA"), [("Chrome", "Google/Chrome/User Data"), ("Edge", "Microsoft/Edge/User Data")])
    } else if cfg!(target_os = "macos") {
        (
            env("HOME").map(|h| h.join("Library/Application Support")),
            [("Chrome", "Google/Chrome"), ("Edge", "Microsoft Edge")],
        )
    } else {
        (env("HOME").map(|h| h.join(".config")), [("Chrome", "google-chrome"), ("Edge", "microsoft-edge")])
    };
    let Some(base) = base else { return Vec::new() };
    list.iter()
        .filter_map(|(name, folder)| {
            let text = std::fs::read_to_string(base.join(folder).join("Local State")).ok()?;
            Some(Browser { name: name.to_string(), mode: privacy::browser_dns_mode(&text) })
        })
        .collect()
}

fn lookups(g: &mut Gathered, own: Option<Ipv4Addr>) {
    // Akamai answers this name with the address of whoever asked it.
    let asker = ("whoami.akamai.net", 0).to_socket_addrs().ok().and_then(|mut a| {
        a.find_map(|a| match a {
            SocketAddr::V4(v) => Some(*v.ip()),
            SocketAddr::V6(_) => None,
        })
    });
    g.resolver = asker.map(|a| (a, own.and_then(|s| names::reverse_dns(a, s))));
    g.identities = PUBLIC
        .iter()
        .map(|&server| {
            let reply = dns::ask_class((server, 53).into(), "id.server", dns::TXT, dns::CH, Duration::from_secs(2));
            let reply = reply.map(|(r, _)| (r.rcode, r.txt.as_deref().and_then(names::clean)));
            Identity { server, reply }
        })
        .collect();
    g.made_up = own.and_then(|server| {
        let name = format!("nh-{}.com", &fixer::new_key()[..20]);
        let (r, _) = dns::ask((server, 53).into(), &name, dns::A, Duration::from_secs(3))?;
        Some((r.rcode, r.addresses))
    });
}

fn open_ports(router: Ipv4Addr) -> Vec<u16> {
    thread::scope(|scope| {
        let tries: Vec<_> = ROUTER_PORTS
            .iter()
            .map(|&(port, _)| {
                let address = SocketAddr::from((router, port));
                scope.spawn(move || TcpStream::connect_timeout(&address, WAIT).ok().map(|_| port))
            })
            .collect();
        tries.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
    })
}

/// One SOAP call that reads entry `index` of the router's forwarding list.
fn get_entry(router: Ipv4Addr, port: u16, path: &str, service: &str, index: u16) -> Option<String> {
    let body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:GetGenericPortMappingEntry xmlns:u=\"{service}\"><NewPortMappingIndex>{index}</NewPortMappingIndex></u:GetGenericPortMappingEntry></s:Body></s:Envelope>"
    );
    let address = SocketAddr::from((router, port));
    let mut stream = TcpStream::connect_timeout(&address, WAIT).ok()?;
    stream.set_read_timeout(Some(WAIT)).ok()?;
    stream.set_write_timeout(Some(WAIT)).ok()?;
    write!(
        stream,
        "POST {path} HTTP/1.0\r\nHost: {address}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPAction: \"{service}#GetGenericPortMappingEntry\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .ok()?;
    let start = Instant::now();
    let (mut reply, mut buf) = (Vec::new(), [0u8; 4096]);
    while reply.len() < 16_384 && start.elapsed() < Duration::from_secs(2) {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => reply.extend_from_slice(&buf[..n]),
        }
    }
    Some(String::from_utf8_lossy(&reply).into_owned())
}

/// The router's UPnP forwarding list. Only "Get" calls are ever sent.
fn mappings(router: Ipv4Addr, own: Ipv4Addr) -> Option<Vec<Mapping>> {
    let socket = UdpSocket::bind((own, 0)).ok()?;
    let search = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n";
    socket.send_to(search.as_bytes(), "239.255.255.250:1900").ok()?;
    let start = Instant::now();
    let mut buf = [0u8; 2048];
    let (port, path) = loop {
        let left = Duration::from_secs(3).checked_sub(start.elapsed()).filter(|d| !d.is_zero())?;
        socket.set_read_timeout(Some(left)).ok()?;
        let (n, from) = socket.recv_from(&mut buf).ok()?;
        if from.ip() == router
            && let Some(place) = names::ssdp_location(&String::from_utf8_lossy(&buf[..n]), router)
        {
            break place;
        }
    };
    let (service, control) = privacy::upnp_control(&names::fetch(router, port, &path)?)?;
    let mut list = Vec::new();
    for index in 0..50 {
        let reply = get_entry(router, port, &control, &service, index)?;
        match privacy::upnp_mapping(&reply) {
            Some(m) => list.push(m),
            // 713: past the end of the list.
            None if reply.contains("<errorCode>713</errorCode>") => break,
            None => return None,
        }
    }
    Some(list)
}

fn router(link: &Link) -> Option<Router> {
    if !net::is_private(link.gateway) {
        return None;
    }
    let open = open_ports(link.gateway);
    let page =
        open.contains(&80).then(|| names::fetch(link.gateway, 80, "/")).flatten().and_then(|t| privacy::http_head(&t));
    Some(Router { address: link.gateway, open, page, mappings: mappings(link.gateway, link.address) })
}

pub fn gather(link: Option<Link>, progress: &dyn Fn(&str)) -> Gathered {
    let mut g = Gathered::default();
    progress("Listing programs and their connections...");
    programs(&mut g);
    g.browsers = browsers();
    g.wifi = wifi::read().link;
    let Some(link) = link else { return g };
    progress("Reading the firewall rules...");
    g.firewall = firewall(&link);
    progress("Checking who answers your lookups...");
    g.dns = resolvers_per_adapter(&link);
    lookups(&mut g, link.dns.first().copied());
    progress("Asking the router...");
    g.router = router(&link);
    g
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Reads this computer and prints only how much was read, never what.
    /// `cargo test -- --ignored --nocapture`
    #[test]
    #[ignore = "reads this computer and probes its router"]
    fn gathers_on_this_machine() {
        let start = Instant::now();
        let g = gather(platform::link(None), &|_| {});
        println!("took {:?}", start.elapsed());
        println!("sockets {:?}, procs {}", g.sockets.as_ref().map(Vec::len), g.procs.len());
        println!(
            "profile read {}, on {:?}, rules {:?}",
            g.firewall.profile.is_some(),
            g.firewall.on,
            g.firewall.rules.as_ref().map(Vec::len)
        );
        println!("adapters {:?}, browsers {}", g.dns.as_ref().map(Vec::len), g.browsers.len());
        println!(
            "resolver {}, identities {}, made up {}",
            g.resolver.is_some(),
            g.identities.iter().filter(|i| i.reply.is_some()).count(),
            g.made_up.is_some()
        );
        println!(
            "router {}, upnp {}, wifi security {}",
            g.router.is_some(),
            g.router.as_ref().is_some_and(|r| r.mappings.is_some()),
            g.wifi.as_ref().is_some_and(|w| w.security.is_some())
        );
        assert!(g.sockets.is_some_and(|s| !s.is_empty()) && !g.procs.is_empty());
    }
}
