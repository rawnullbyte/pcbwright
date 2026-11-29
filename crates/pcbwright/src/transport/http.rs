//! MCP over HTTP: JSON-RPC POSTed to `/mcp`.
//!
//! Deliberately dependency-free: MCP's Streamable HTTP transport for a
//! request/response server is a POST with a JSON body and a JSON reply, so a
//! small HTTP/1.1 implementation is enough and keeps the build lean.

use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use pcbwright_core::Server;

pub fn serve(server: Server, address: &str) -> Result<()> {
    let listener = TcpListener::bind(address).with_context(|| format!("cannot bind {address}"))?;
    eprintln!("pcbwright listening on http://{address}/mcp");

    let shared = Arc::new(Mutex::new(server));
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let server = Arc::clone(&shared);
                std::thread::spawn(move || {
                    if let Err(e) = handle_connection(server, s) {
                        eprintln!("connection error: {e}");
                    }
                });
            }
            Err(e) => eprintln!("accept error: {e}"),
        }
    }
    Ok(())
}

fn handle_connection(server: Arc<Mutex<Server>>, mut stream: TcpStream) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    let mut wants_close = false;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            break;
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let lower = header.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("connection:") && lower.contains("close") {
            wants_close = true;
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    let respond =
        |stream: &mut TcpStream, status: &str, payload: &str, close: bool| -> Result<()> {
            let mut out = String::new();
            out.push_str(&format!("HTTP/1.1 {status}\r\n"));
            out.push_str("Content-Type: application/json\r\n");
            out.push_str(&format!("Content-Length: {}\r\n", payload.len()));
            out.push_str("Access-Control-Allow-Origin: *\r\n");
            out.push_str("Access-Control-Allow-Headers: content-type, mcp-session-id\r\n");
            out.push_str("Access-Control-Allow-Methods: POST, GET, OPTIONS\r\n");
            if close {
                out.push_str("Connection: close\r\n");
            }
            out.push_str("\r\n");
            out.push_str(payload);
            stream.write_all(out.as_bytes())?;
            stream.flush()?;
            Ok(())
        };

    match method.as_str() {
        "OPTIONS" => respond(&mut stream, "204 No Content", "", true),
        "GET" if path == "/health" => {
            respond(&mut stream, "200 OK", "{\"status\":\"ok\"}", wants_close)
        }
        "GET" => respond(
            &mut stream,
            "405 Method Not Allowed",
            "{\"error\":\"use POST /mcp with a JSON-RPC body\"}",
            wants_close,
        ),
        "POST" => {
            let text = String::from_utf8_lossy(&body).to_string();
            let reply = {
                let mut srv = server.lock().unwrap_or_else(|e| e.into_inner());
                crate::transport::stdio::handle_line(&mut srv, text.trim())
            };
            match reply {
                Some(json) => respond(&mut stream, "200 OK", &json, wants_close),
                // Notifications produce no body; 202 is the MCP-correct answer.
                None => respond(&mut stream, "202 Accepted", "", wants_close),
            }
        }
        _ => respond(
            &mut stream,
            "405 Method Not Allowed",
            "{\"error\":\"method not allowed\"}",
            true,
        ),
    }
}
