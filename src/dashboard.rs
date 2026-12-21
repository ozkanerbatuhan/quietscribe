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
    let local = |h: &str| h.starts_with("127.0.0.1") || h.starts_with("localhost");
    if !local(&host) {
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
    if method != "POST" || (!origin.is_empty() && !local(origin.trim_start_matches("http://"))) {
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
