//! A very small HTTP server for one person on one machine: the page, and a
//! stream of snapshots (server-sent events).

use crate::fixer::Fixer;
use crate::history;
use crate::oui;
use crate::state::{Shared, lock, now};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("../web/index.html");
const SCRIPT: &str = include_str!("../web/app.js");
const STYLE: &str = include_str!("../web/style.css");

const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

struct Request {
    method: String,
    path: String,
    host: String,
    origin: Option<String>,
    healer: bool,
    key: String,
}

fn parse(head: &str) -> Option<Request> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let mut r = Request {
        method: first.next()?.to_string(),
        path: first.next()?.split('?').next()?.to_string(),
        host: String::new(),
        origin: None,
        healer: false,
        key: String::new(),
    };
    for line in lines {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim().to_string();
        match key.to_ascii_lowercase().as_str() {
            "host" => r.host = value,
            "origin" => r.origin = Some(value),
            "x-healer" => r.healer = true,
            "x-healer-key" => r.key = value,
            _ => {}
        }
    }
    Some(r)
}

/// A web site elsewhere can point its own name at 127.0.0.1 ("DNS rebinding")
/// and then read this page's data. Its requests carry that name in `Host`.
fn host_is_ours(host: &str, port: u16) -> bool {
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {POLICY}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn read_head(stream: &mut TcpStream) -> Option<String> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let start = Instant::now();
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 || head.len() + n > 8192 || start.elapsed() > Duration::from_secs(5) {
            return None;
        }
        head.extend_from_slice(&buf[..n]);
    }
    String::from_utf8(head).ok()
}

fn stream_events(stream: &mut TcpStream, app: &Shared) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nretry: 2000\n\n"
    )?;
    loop {
        let snapshot = lock(app).snapshot();
        write!(stream, "data: {snapshot}\n\n")?;
        stream.flush()?;
        thread::sleep(Duration::from_secs(1));
    }
}

fn fetch_makers(app: Shared, busy: Arc<AtomicBool>) {
    if busy.swap(true, Ordering::SeqCst) {
        return;
    }
    lock(&app).makers_note = Some("Downloading from IEEE...".into());
    thread::spawn(move || {
        let result = oui::download();
        let mut a = lock(&app);
        match result {
            Ok(makers) => {
                for d in a.tracker.devices.values_mut() {
                    d.maker = d.mac.as_deref().and_then(|m| makers.lookup(m)).map(String::from);
                }
                a.makers = Arc::new(makers);
                a.makers_note = None;
            }
            Err(why) => a.makers_note = Some(format!("Could not get the list: {why}")),
        }
        busy.store(false, Ordering::SeqCst);
    });
}

/// The buttons that reach system settings. `/fix/plan/x` only reads.
fn fix(stream: &mut TcpStream, app: &Shared, fixer: &Arc<Fixer>, what: &str) -> std::io::Result<()> {
    let outcome = if let Some(id) = what.strip_prefix("plan/") {
        match fixer.plan(id) {
            Ok(plan) => {
                let body = serde_json::to_string(&plan).unwrap_or_default();
                return respond(stream, "200 OK", "application/json", &body);
            }
            Err(why) => Err(why),
        }
    } else if let Some(id) = what.strip_prefix("apply/") {
        fixer.apply(app, id)
    } else if what == "undo" {
        fixer.undo(app)
    } else {
        return respond(stream, "404 Not Found", "text/plain", "Not here.");
    };
    match outcome {
        Ok(()) => respond(stream, "202 Accepted", "text/plain", "started"),
        Err(why) => respond(stream, "409 Conflict", "text/plain", &why),
    }
}

fn handle(mut stream: TcpStream, app: Shared, port: u16, busy: Arc<AtomicBool>, fixer: Arc<Fixer>) -> Option<()> {
    let request = parse(&read_head(&mut stream)?)?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).ok()?;
    let s = &mut stream;
    if !host_is_ours(&request.host, port) {
        return respond(s, "403 Forbidden", "text/plain", "This page is only for this computer.").ok();
    }
    // Only our own page may ask for anything: a form elsewhere cannot set the
    // header, and its origin is not ours.
    let ours = request.healer && request.origin == Some(format!("http://{}", request.host));
    if request.method == "POST"
        && let Some(what) = request.path.strip_prefix("/fix/")
    {
        // Changing settings also needs the key from the address we opened.
        if !ours || fixer.key.is_empty() || request.key != fixer.key {
            return respond(s, "403 Forbidden", "text/plain", "Open the address printed in the terminal.").ok();
        }
        return fix(s, &app, &fixer, what).ok();
    }
    // Pinging on demand sends packets, so it needs the key too.
    if request.method == "POST"
        && let Some(what) = request.path.strip_prefix("/ping/")
    {
        if !ours || fixer.key.is_empty() || request.key != fixer.key {
            return respond(s, "403 Forbidden", "text/plain", "Open the address printed in the terminal.").ok();
        }
        return if what == "stop" {
            crate::pinger::Pinger::stop(&app);
            respond(s, "202 Accepted", "text/plain", "stopped")
        } else if let Some(target) = what.strip_prefix("start/") {
            match fixer.ping(&app, target) {
                Ok(()) => respond(s, "202 Accepted", "text/plain", "started"),
                Err(why) => respond(s, "409 Conflict", "text/plain", why),
            }
        } else {
            respond(s, "404 Not Found", "text/plain", "Not here.")
        }
        .ok();
    }
    // The history names devices and when they were here: key needed.
    if request.method == "POST"
        && let Some(what) = request.path.strip_prefix("/history/")
    {
        if !ours || fixer.key.is_empty() || request.key != fixer.key {
            return respond(s, "403 Forbidden", "text/plain", "Open the address printed in the terminal.").ok();
        }
        return if let Some(span) = what.strip_prefix("show/").and_then(history::Span::named) {
            let view = lock(&app).history.view(now(), span);
            respond(s, "200 OK", "application/json", &serde_json::to_string(&view).unwrap_or_default())
        } else if what == "delete" {
            let done = lock(&app).history.delete();
            match done {
                Ok(()) => respond(s, "200 OK", "text/plain", "deleted"),
                Err(why) => respond(s, "500 Internal Server Error", "text/plain", &why),
            }
        } else {
            respond(s, "404 Not Found", "text/plain", "Not here.")
        }
        .ok();
    }
    // The privacy view lists this computer's programs: same key to run or read.
    if request.method == "POST"
        && let Some(what) = request.path.strip_prefix("/privacy/")
    {
        if !ours || fixer.key.is_empty() || request.key != fixer.key {
            return respond(s, "403 Forbidden", "text/plain", "Open the address printed in the terminal.").ok();
        }
        return match what {
            "run" => match fixer.check_privacy(&app) {
                Ok(()) => respond(s, "202 Accepted", "text/plain", "started"),
                Err(why) => respond(s, "409 Conflict", "text/plain", &why),
            },
            "show" => {
                let body = serde_json::to_string(&lock(&app).privacy.report).unwrap_or_default();
                respond(s, "200 OK", "application/json", &body)
            }
            _ => respond(s, "404 Not Found", "text/plain", "Not here."),
        }
        .ok();
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") => respond(s, "200 OK", "text/html", PAGE),
        ("GET", "/app.js") => respond(s, "200 OK", "text/javascript", SCRIPT),
        ("GET", "/style.css") => respond(s, "200 OK", "text/css", STYLE),
        ("GET", "/events") => stream_events(s, &app),
        ("GET", "/snapshot") => {
            let body = lock(&app).snapshot();
            respond(s, "200 OK", "application/json", &body)
        }
        ("POST", "/makers") if ours && !lock(&app).demo => {
            fetch_makers(app, busy);
            respond(s, "202 Accepted", "text/plain", "started")
        }
        _ => respond(s, "404 Not Found", "text/plain", "Not here."),
    }
    .ok()
}

pub fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(("127.0.0.1", port))
}

pub fn serve(listener: TcpListener, app: Shared, fixer: Arc<Fixer>) {
    let port = listener.local_addr().map_or(0, |a| a.port());
    let open = Arc::new(AtomicUsize::new(0));
    let busy = Arc::new(AtomicBool::new(false));
    for stream in listener.incoming().flatten() {
        if open.load(Ordering::SeqCst) >= 32 {
            continue;
        }
        open.fetch_add(1, Ordering::SeqCst);
        let (app, open, busy, fixer) = (app.clone(), open.clone(), busy.clone(), fixer.clone());
        thread::spawn(move || {
            handle(stream, app, port, busy, fixer);
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, request: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(request.replace("PORT", &port.to_string()).as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn only_this_computer() {
        let listener = bind(0).unwrap();
        assert!(listener.local_addr().unwrap().ip().is_loopback());
        let port = listener.local_addr().unwrap().port();
        let app = Shared::default();
        lock(&app).demo = true;
        let fixer = Arc::new(crate::demo::fixer(Arc::default(), "k".into()));
        thread::spawn(move || serve(listener, app, fixer));
        assert!(get(port, "GET / HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n").starts_with("HTTP/1.1 200"));
        assert!(get(port, "GET /snapshot HTTP/1.1\r\nHost: localhost:PORT\r\n\r\n").contains("\"seq\":"));
        assert!(get(port, "GET /snapshot HTTP/1.1\r\nHost: evil.example:PORT\r\n\r\n").starts_with("HTTP/1.1 403"));
        assert!(get(port, "GET /../Cargo.toml HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n").starts_with("HTTP/1.1 404"));
        // Another site cannot start the download.
        let post =
            "POST /makers HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\nOrigin: http://evil.example\r\nX-Healer: 1\r\n\r\n";
        assert!(get(port, post).starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn changes_need_our_origin_and_the_key() {
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Shared::default();
        let fixer = Arc::new(crate::demo::fixer(Arc::default(), "s3cret".into()));
        thread::spawn({
            let app = app.clone();
            move || serve(listener, app, fixer)
        });
        let send = |method: &str, path: &str, origin: &str, key: &str| {
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\nOrigin: {origin}\r\nX-Healer: 1\r\nX-Healer-Key: {key}\r\n\r\n"
            );
            get(port, &request)
        };
        let ours = "http://127.0.0.1:PORT";
        for path in [
            "/fix/plan/quad9",
            "/fix/apply/quad9",
            "/fix/undo",
            "/privacy/run",
            "/privacy/show",
            "/ping/start/192.168.1.11",
            "/ping/stop",
            "/history/show/day",
            "/history/delete",
        ] {
            assert!(send("POST", path, ours, "wrong").starts_with("HTTP/1.1 403"));
            assert!(send("POST", path, ours, "").starts_with("HTTP/1.1 403"));
            assert!(send("POST", path, "http://evil.example", "s3cret").starts_with("HTTP/1.1 403"));
            assert!(send("GET", path, ours, "s3cret").starts_with("HTTP/1.1 404"));
        }
        assert!(send("POST", "/fix/apply/quad9", ours, "s3cret").starts_with("HTTP/1.1 409"), "no plan yet");
        assert!(send("POST", "/fix/plan/quad9", ours, "s3cret").contains("9.9.9.9"));
        assert!(send("POST", "/fix/apply/quad9", ours, "s3cret").starts_with("HTTP/1.1 202"));

        assert!(send("POST", "/ping/start/8.8.8.8", ours, "s3cret").contains("only private"));
        assert!(lock(&app).ping.is_none());
        assert!(send("POST", "/ping/start/192.168.1.11", ours, "s3cret").starts_with("HTTP/1.1 202"));
        assert!(send("POST", "/ping/stop", ours, "s3cret").starts_with("HTTP/1.1 202"));
        assert!(!lock(&app).ping.as_ref().unwrap().running);

        assert!(send("POST", "/history/show/day", ours, "s3cret").contains("\"step_ms\":600000"));
        assert!(send("POST", "/history/show/year", ours, "s3cret").starts_with("HTTP/1.1 404"));
        assert!(send("POST", "/history/delete", ours, "s3cret").starts_with("HTTP/1.1 200"));

        // The privacy result is not in what anyone can read without the key.
        assert!(send("POST", "/privacy/run", ours, "s3cret").starts_with("HTTP/1.1 202"));
        while lock(&app).privacy.report.is_none() {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(send("POST", "/privacy/show", ours, "s3cret").contains("oldsync"));
        assert!(!lock(&app).snapshot().contains("oldsync"));
    }
}
