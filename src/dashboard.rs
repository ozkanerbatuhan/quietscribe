//! Local dashboard at http://127.0.0.1:<port>/ (plain std TCP, no web framework).
//! The HTTP thread only reads state and queues commands; all UI Automation
//! runs on the meeting thread.

use crate::app::{Command, Shared};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

const HTML: &str = include_str!("dashboard.html");

pub fn start(port: u16, shared: Shared) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let _ = handle(stream, &shared);
            });
        }
    });
    Ok(())
}

fn respond(s: &mut TcpStream, code: u16, ctype: &str, body: &str) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Not Found",
    };
    write!(
        s,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// True only for this machine's own names, with or without a port. The whole name is
/// compared: `127.0.0.1.example.com` is somebody else's domain.
fn is_local(host: &str) -> bool {
    let name = match host.split_once(':') {
        Some((name, port)) if port.parse::<u16>().is_ok() => name,
        Some(_) => return false,
        None => host,
    };
    name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost")
}

fn is_local_origin(origin: &str) -> bool {
    origin.strip_prefix("http://").is_some_and(is_local)
}

fn handle(mut stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (mut length, mut origin, mut host) = (0usize, String::new(), String::new());
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap_or(("", ""));
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = v.trim().parse().unwrap_or(0),
            "origin" => origin = v.trim().to_string(),
            "host" => host = v.trim().to_string(),
            _ => {}
        }
    }
    // Only this machine's own page: blocks DNS rebinding and cross-site posts.
    if !is_local(&host) {
        return respond(&mut stream, 403, "text/plain", "forbidden");
    }
    if method == "GET" {
        return match path {
            "/" | "/index.html" => respond(&mut stream, 200, "text/html", HTML),
            "/api/state" => {
                let body = shared.state_json();
                respond(&mut stream, 200, "application/json", &body)
            }
            _ => respond(&mut stream, 404, "text/plain", "not found"),
        };
    }
    if method != "POST" || (!origin.is_empty() && !is_local_origin(&origin)) {
        return respond(&mut stream, 403, "text/plain", "forbidden");
    }
    let mut body = vec![0u8; length.min(1 << 16)];
    reader.read_exact(&mut body)?;
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    let cmd = path.rsplit('/').next().unwrap_or("");
    match cmd {
        "settings" => shared.update_settings(&json),
        "skip_notice" => shared.skip_notice(),
        "apply_language" => shared.send(Command::ApplyLanguage(
            json.get("language")
                .and_then(|v| v.as_str())
                .unwrap_or("tr")
                .to_string(),
        )),
        "read_language" => shared.send(Command::ReadLanguage),
        "post_notice" => shared.send(Command::PostNotice),
        "open_folder" => shared.send(Command::OpenFolder),
        _ => return respond(&mut stream, 404, "text/plain", "not found"),
    }
    respond(&mut stream, 200, "application/json", "{}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::State;
    use std::sync::{atomic::AtomicBool, mpsc, Arc, Mutex};

    /// Sends one raw request through `handle` over a real socket and returns the status code.
    fn status(request: &str) -> u16 {
        let (tx, _rx) = mpsc::channel();
        let shared = Shared {
            state: Arc::new(Mutex::new(State::default())),
            tx,
            stop: Arc::new(AtomicBool::new(false)),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let (server, _) = listener.accept().unwrap();
        handle(server, &shared).unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        reply.split_whitespace().nth(1).unwrap().parse().unwrap()
    }

    fn get(host: &str) -> u16 {
        status(&format!("GET /api/state HTTP/1.1\r\nHost: {host}\r\n\r\n"))
    }

    fn post(origin: &str) -> u16 {
        status(&format!(
            "POST /api/skip_notice HTTP/1.1\r\nHost: 127.0.0.1:8771\r\nOrigin: {origin}\r\n\
             Content-Length: 2\r\n\r\n{{}}"
        ))
    }

    #[test]
    fn answers_only_to_local_host_names() {
        for host in ["127.0.0.1:8771", "127.0.0.1", "localhost:8771", "LOCALHOST"] {
            assert_eq!(get(host), 200, "{host}");
        }
        for host in [
            "127.0.0.1.example.com",
            "127.0.0.1.example.com:8771",
            "localhost.example.com:8771",
            "example.com",
            "127.0.0.1:8771.example.com",
            "",
        ] {
            assert_eq!(get(host), 403, "{host}");
        }
        assert_eq!(status("GET /api/state HTTP/1.1\r\n\r\n"), 403);
    }

    #[test]
    fn refuses_posts_from_other_sites() {
        assert_eq!(post("http://127.0.0.1:8771"), 200);
        assert_eq!(post("http://localhost:8771"), 200);
        for origin in [
            "http://127.0.0.1.example.com",
            "http://localhost.example.com:8771",
            "https://example.com",
            "null",
        ] {
            assert_eq!(post(origin), 403, "{origin}");
        }
    }
}
