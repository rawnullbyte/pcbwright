//! MCP over stdio: one JSON-RPC message per line.

use anyhow::Result;
use std::io::{BufRead, Write};

use pcbwright_core::mcp::protocol::{Request, Response};
use pcbwright_core::Server;

/// Parse one line and produce the response text, if any.
pub fn handle_line(server: &mut Server, line: &str) -> Option<String> {
    let req: Request = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => {
            let resp = Response::err(
                serde_json::Value::Null,
                pcbwright_core::mcp::protocol::PARSE_ERROR,
                format!("invalid JSON-RPC message: {e}"),
            );
            return serde_json::to_string(&resp).ok();
        }
    };
    let resp = server.handle(&req)?;
    serde_json::to_string(&resp).ok()
}

pub fn serve(mut server: Server) -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut line = String::new();
    let mut reader = stdin.lock();

    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        if let Some(out) = handle_line(&mut server, line.trim_end()) {
            writeln!(stdout, "{out}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
