//! A very small HTTP server for one person on one machine: the page, and a
//! stream of snapshots (server-sent events).

use crate::oui;
use crate::state::{Shared, lock};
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
    };
    for line in lines {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim().to_string();
        match key.to_ascii_lowercase().as_str() {
            "host" => r.host = value,
            "origin" => r.origin = Some(value),
            "x-healer" => r.healer = true,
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

fn handle(mut stream: TcpStream, app: Shared, port: u16, busy: Arc<AtomicBool>) -> Option<()> {
    let request = parse(&read_head(&mut stream)?)?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).ok()?;
    let s = &mut stream;
    if !host_is_ours(&request.host, port) {
        return respond(s, "403 Forbidden", "text/plain", "This page is only for this computer.").ok();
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
        // Only our own page may ask: a form elsewhere cannot set the header.
        ("POST", "/makers")
            if request.healer && request.origin == Some(format!("http://{}", request.host)) && !lock(&app).demo =>
        {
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

pub fn serve(listener: TcpListener, app: Shared) {
    let port = listener.local_addr().map_or(0, |a| a.port());
    let open = Arc::new(AtomicUsize::new(0));
    let busy = Arc::new(AtomicBool::new(false));
    for stream in listener.incoming().flatten() {
        if open.load(Ordering::SeqCst) >= 32 {
            continue;
        }
        open.fetch_add(1, Ordering::SeqCst);
        let (app, open, busy) = (app.clone(), open.clone(), busy.clone());
        thread::spawn(move || {
            handle(stream, app, port, busy);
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
        thread::spawn(move || serve(listener, app));
        assert!(get(port, "GET / HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n").starts_with("HTTP/1.1 200"));
        assert!(get(port, "GET /snapshot HTTP/1.1\r\nHost: localhost:PORT\r\n\r\n").contains("\"seq\":"));
        assert!(get(port, "GET /snapshot HTTP/1.1\r\nHost: evil.example:PORT\r\n\r\n").starts_with("HTTP/1.1 403"));
        assert!(get(port, "GET /../Cargo.toml HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n").starts_with("HTTP/1.1 404"));
        // Another site cannot start the download.
        let post =
            "POST /makers HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\nOrigin: http://evil.example\r\nX-Healer: 1\r\n\r\n";
        assert!(get(port, post).starts_with("HTTP/1.1 404"));
    }
}
