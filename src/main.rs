mod audit;
mod channels;
mod demo;
mod diagnose;
mod dns;
mod dnsfix;
mod fixer;
mod health;
mod history;
mod monitor;
mod names;
mod net;
mod oui;
mod parse;
mod ping;
mod pinger;
mod platform;
mod privacy;
mod server;
mod state;
mod track;
mod wifi;

use std::net::Ipv4Addr;
use std::process::ExitCode;
use std::sync::Arc;

const HELP: &str = "network-healer: see your home network as a live map.

Usage: network-healer [options]

  --demo            a made-up household; nothing is probed
  --demo-outage     the same, with the internet down
  --demo-dns        the same, with a dead DNS server to practise the fix on
  --port N          serve on this port (default: any free one)
  --address A.B.C.D use the network this local address is on
  --no-open         do not open the browser
  --no-history      do not record measurements on this computer
  --get-makers      download IEEE's list of device makers, then stop
  --help            this text";

#[derive(Default)]
struct Options {
    scene: Option<demo::Scene>,
    port: u16,
    address: Option<Ipv4Addr>,
    no_open: bool,
    no_history: bool,
    get_makers: bool,
    help: bool,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--demo" => o.scene = Some(demo::Scene::Home),
            "--demo-outage" => o.scene = Some(demo::Scene::Outage),
            "--demo-dns" => o.scene = Some(demo::Scene::DeadDns),
            "--port" => o.port = value()?.parse().map_err(|_| "--port needs a number")?,
            "--address" => o.address = Some(value()?.parse().map_err(|_| "--address needs an IPv4 address")?),
            "--no-open" => o.no_open = true,
            "--no-history" => o.no_history = true,
            "--get-makers" => o.get_makers = true,
            "--help" | "-h" => o.help = true,
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    Ok(o)
}

/// Beside the DNS undo record.
fn history_file() -> Option<std::path::PathBuf> {
    match dnsfix::Store::standard()? {
        dnsfix::Store::File(undo) => Some(undo.with_file_name("history.jsonl")),
        dnsfix::Store::Memory(_) => None,
    }
}

fn main() -> ExitCode {
    let o = match options(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(why) => {
            eprintln!("{why}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    if o.help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if o.get_makers {
        return match oui::download() {
            Ok(m) => {
                println!("Saved {} maker prefixes from {}", m.len(), oui::SOURCE);
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("{why}");
                ExitCode::FAILURE
            }
        };
    }
    let listener = match server::bind(o.port) {
        Ok(l) => l,
        Err(why) => {
            eprintln!("Could not open a port on 127.0.0.1: {why}");
            return ExitCode::FAILURE;
        }
    };
    let key = fixer::new_key();
    // The key rides after the "#", which a browser never sends on.
    let url = format!("http://{}/#key={key}", listener.local_addr().expect("a bound socket has an address"));
    let app = state::Shared::default();
    let fixer = Arc::new(match o.scene {
        Some(scene) => {
            // The demo gets a made-up machine: it cannot reach a real setting.
            let chosen = Arc::default();
            demo::start(app.clone(), scene, Arc::clone(&chosen));
            demo::fixer(chosen, key)
        }
        None => {
            state::lock(&app).makers = Arc::new(oui::Makers::load());
            state::lock(&app).history = match history_file() {
                Some(path) if !o.no_history => history::History::open(path, state::now()),
                path => history::History::off(path),
            };
            monitor::start(app.clone(), o.address);
            fixer::Fixer::real(o.address, key)
        }
    });
    fixer.publish(&app, None);
    println!("Network Healer is at {url}\nPress Ctrl+C to stop.");
    if !o.no_open {
        platform::open_browser(&url);
    }
    server::serve(listener, app, fixer);
    ExitCode::SUCCESS
}
