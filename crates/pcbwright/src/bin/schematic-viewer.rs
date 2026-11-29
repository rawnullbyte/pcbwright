//! `schematic-viewer` — live schematic preview.
//!
//! The release ships this as a Tauri app: it watches the sheet, renders it to
//! SVG through `kicad-cli`, and shows it in a window that refreshes as the AI
//! edits. This build keeps the same contract (same binary name, same
//! `open_schematic_viewer` hand-off, same watch-and-rerender loop) but renders
//! into the default browser instead of embedding a webview, so it needs no
//! toolkit beyond what `kicad-cli` already requires.
//!
//! Usage:
//!   schematic-viewer <file.kicad_sch> [--port N] [--no-open] [--once]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!(
            "schematic-viewer <file.kicad_sch> [--port N] [--no-open] [--once]\n\
             \n\
             Renders the sheet to SVG with kicad-cli, serves it on a local port, and\n\
             re-renders whenever the file changes. Opens the browser unless --no-open."
        );
        std::process::exit(if args.is_empty() { 1 } else { 0 });
    }

    let schematic = PathBuf::from(&args[0]);
    if !schematic.is_file() {
        eprintln!("schematic-viewer: {} does not exist", schematic.display());
        std::process::exit(1);
    }
    if schematic.extension().and_then(|e| e.to_str()) != Some("kicad_sch") {
        eprintln!("schematic-viewer: expected a .kicad_sch file");
        std::process::exit(1);
    }

    let port = flag_value(&args, "--port")
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(0);
    let open = !args.iter().any(|a| a == "--no-open");
    let once = args.iter().any(|a| a == "--once");

    let state = Arc::new(Mutex::new(ViewerState {
        schematic: schematic.clone(),
        svg: String::new(),
        error: None,
        revision: 0,
        rendered_at: None,
    }));

    // First render before serving, so the first page view is already correct.
    refresh(&state);

    if once {
        let s = state.lock().unwrap();
        match &s.error {
            Some(e) => {
                eprintln!("render failed: {e}");
                std::process::exit(1);
            }
            None => {
                println!("rendered {} bytes of SVG", s.svg.len());
                std::process::exit(0);
            }
        }
    }

    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("schematic-viewer: cannot bind: {e}");
            std::process::exit(1);
        }
    };
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{}/", addr);
    println!("schematic-viewer: watching {}", schematic.display());
    println!("schematic-viewer: {url}");

    // Watch the sheet in the background and re-render on change.
    {
        let state = Arc::clone(&state);
        std::thread::spawn(move || {
            let mut last = modified(&state.lock().unwrap().schematic);
            loop {
                std::thread::sleep(std::time::Duration::from_millis(400));
                let now = modified(&state.lock().unwrap().schematic);
                if now != last {
                    last = now;
                    refresh(&state);
                }
            }
        });
    }

    if open {
        open_browser(&url);
    }

    for stream in listener.incoming().flatten() {
        let state = Arc::clone(&state);
        std::thread::spawn(move || {
            let _ = handle(stream, &state);
        });
    }
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().cloned();
        }
        if let Some(rest) = a.strip_prefix(&format!("{flag}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

struct ViewerState {
    schematic: PathBuf,
    svg: String,
    error: Option<String>,
    revision: u64,
    rendered_at: Option<SystemTime>,
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

/// Render the sheet to SVG through kicad-cli and cache the result.
fn refresh(state: &Arc<Mutex<ViewerState>>) {
    let (schematic, revision) = {
        let s = state.lock().unwrap();
        (s.schematic.clone(), s.revision + 1)
    };

    let out_dir = std::env::temp_dir().join(format!(
        "pcbwright-viewer-{}-{}",
        std::process::id(),
        revision
    ));
    let _ = std::fs::create_dir_all(&out_dir);

    let cli = std::env::var("KICAD_CLI").unwrap_or_else(|_| "kicad-cli".to_string());
    let result = std::process::Command::new(&cli)
        .args(["sch", "export", "svg"])
        .arg(&schematic)
        .arg("-o")
        .arg(&out_dir)
        .output();

    let stem = schematic
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("sheet");
    let svg_path = out_dir.join(format!("{stem}.svg"));

    let (svg, error) = match result {
        Ok(o) if o.status.success() && svg_path.is_file() => {
            match std::fs::read_to_string(&svg_path) {
                Ok(text) => (text, None),
                Err(e) => (
                    String::new(),
                    Some(format!("cannot read rendered SVG: {e}")),
                ),
            }
        }
        Ok(o) => {
            let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            (
                String::new(),
                Some(if msg.is_empty() {
                    format!("kicad-cli exited with {}", o.status)
                } else {
                    msg
                }),
            )
        }
        Err(e) => (
            String::new(),
            Some(format!("cannot run {cli}: {e}. Is KiCad 10 installed?")),
        ),
    };

    // Remove the previous render so the temp directory does not grow.
    if revision > 1 {
        let old = std::env::temp_dir().join(format!(
            "pcbwright-viewer-{}-{}",
            std::process::id(),
            revision - 1
        ));
        let _ = std::fs::remove_dir_all(old);
    }

    let mut s = state.lock().unwrap();
    s.svg = svg;
    s.error = error;
    s.revision = revision;
    s.rendered_at = Some(SystemTime::now());
}

fn handle(mut stream: TcpStream, state: &Arc<Mutex<ViewerState>>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();

    // Drain headers.
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
    }

    let (status, content_type, body) = match path.as_str() {
        "/" | "/index.html" => ("200 OK", "text/html; charset=utf-8", page(state)),
        "/state.json" => ("200 OK", "application/json", state_json(state)),
        "/svg" => {
            let s = state.lock().unwrap();
            ("200 OK", "image/svg+xml; charset=utf-8", s.svg.clone())
        }
        _ => ("404 Not Found", "text/plain", "not found".to_string()),
    };

    let mut out = String::new();
    out.push_str(&format!("HTTP/1.1 {status}\r\n"));
    out.push_str(&format!("Content-Type: {content_type}\r\n"));
    out.push_str(&format!("Content-Length: {}\r\n", body.len()));
    out.push_str("Cache-Control: no-store\r\n");
    out.push_str("Connection: close\r\n\r\n");
    out.push_str(&body);
    stream.write_all(out.as_bytes())?;
    stream.flush()
}

fn state_json(state: &Arc<Mutex<ViewerState>>) -> String {
    let s = state.lock().unwrap();
    format!(
        "{{\"revision\":{},\"error\":{},\"bytes\":{}}}",
        s.revision,
        match &s.error {
            Some(e) => format!("{:?}", e),
            None => "null".to_string(),
        },
        s.svg.len()
    )
}

fn page(state: &Arc<Mutex<ViewerState>>) -> String {
    let s = state.lock().unwrap();
    let name = s
        .schematic
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("schematic");
    let dir = s
        .schematic
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let revision = s.revision;
    let error = s.error.clone();
    let svg = s.svg.clone();

    let body = match &error {
        Some(e) => format!(
            r#"<div class="error"><h2>Render failed</h2><pre>{}</pre></div>"#,
            escape(e)
        ),
        None if svg.is_empty() => {
            r#"<div class="error"><h2>Nothing rendered yet</h2></div>"#.to_string()
        }
        None => format!(r#"<div class="canvas">{svg}</div>"#),
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>{name} — PCBwright preview</title>
<style>
  :root {{ color-scheme: dark light; }}
  body {{ margin: 0; font: 14px/1.5 ui-sans-serif, system-ui, sans-serif;
         background: #14161a; color: #e6e6e6; }}
  header {{ display: flex; gap: 1rem; align-items: baseline;
            padding: .6rem 1rem; background: #1c1f25; border-bottom: 1px solid #2a2f38; }}
  header h1 {{ font-size: 14px; margin: 0; font-weight: 600; }}
  header .meta {{ color: #8b93a1; font-size: 12px; }}
  header .dot {{ width: 8px; height: 8px; border-radius: 50%; background: #3fb950;
                 display: inline-block; margin-right: .4rem; }}
  header .dot.stale {{ background: #d29922; }}
  .canvas {{ display: flex; justify-content: center; padding: 1.5rem; }}
  .canvas svg {{ max-width: 100%; height: auto; background: #fff;
                 border-radius: 6px; box-shadow: 0 2px 24px #0006; }}
  .error {{ margin: 2rem; padding: 1rem 1.25rem; border-radius: 8px;
            background: #3d1d1d; border: 1px solid #6e2b2b; }}
  .error pre {{ white-space: pre-wrap; font-size: 12px; color: #ffb3b3; margin: .5rem 0 0; }}
</style>
</head>
<body>
<header>
  <h1><span class="dot" id="dot"></span>{name}</h1>
  <span class="meta">{dir}</span>
  <span class="meta">revision <b id="rev">{revision}</b></span>
</header>
{body}
<script>
// Poll the server and reload when the sheet is re-rendered. The server
// re-renders on every file change, so this is the whole live-update path.
let current = {revision};
async function tick() {{
  try {{
    const r = await fetch('/state.json', {{ cache: 'no-store' }});
    const s = await r.json();
    document.getElementById('dot').classList.remove('stale');
    if (s.revision !== current) {{
      current = s.revision;
      location.reload();
    }}
  }} catch (e) {{
    document.getElementById('dot').classList.add('stale');
  }}
}}
setInterval(tick, 700);
</script>
</body>
</html>"#
    )
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn open_browser(url: &str) {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("open", &[url])]
    } else if cfg!(target_os = "windows") {
        &[("cmd", &["/C", "start", "", url])]
    } else {
        &[("xdg-open", &[url]), ("sensible-browser", &[url])]
    };

    for (bin, args) in candidates {
        if std::process::Command::new(bin)
            .args(*args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return;
        }
    }
    eprintln!("schematic-viewer: open {url} in your browser");
}
