//! Tool dispatch.
//!
//! Every tool the catalog advertises is callable. Tools whose behaviour needs a
//! live KiCad process, or whose logic could not be recovered from the binary,
//! return a structured `not_implemented` result naming the reason — they never
//! pretend to have done work.

use anyhow::{bail, Result};
use serde_json::Value;

pub mod config;
pub mod export;
pub mod integration;
pub mod library;
pub mod nav;
pub mod pcb;
pub mod project;
pub mod review;
pub mod sch;
pub mod sch_more;
pub mod sync;
pub mod templates;

use crate::config::Config;

pub struct Ctx {
    pub config: Config,
}

impl Ctx {
    pub fn new(config: Config) -> Ctx {
        Ctx { config }
    }
}

/// Dispatch a tool call that is not handled by the MCP layer itself.
pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Result<Value> {
    for module in [
        project::call,
        sch::call,
        sch_more::call,
        templates::call,
        config::call,
        integration::call,
        pcb::call,
        library::call,
        review::call,
        nav::call,
        export::call,
        sync::call,
    ] {
        if let Some(r) = module(name, args, ctx) {
            return r;
        }
    }
    // Reaching here means the catalog advertises a tool with no handler, which
    // is a wiring bug rather than a user-facing state.
    bail!("tool '{name}' is advertised in the catalog but has no handler; this is a bug")
}

// ---------------------------------------------------------------------------
// argument helpers
// ---------------------------------------------------------------------------

pub fn get_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

pub fn req_str(args: &Value, key: &str) -> Result<String> {
    get_str(args, key).ok_or_else(|| anyhow::anyhow!("missing required argument: {key}"))
}

pub fn get_f64(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(|v| match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    })
}

pub fn req_f64(args: &Value, key: &str) -> Result<f64> {
    get_f64(args, key).ok_or_else(|| anyhow::anyhow!("missing required argument: {key}"))
}

pub fn get_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(|v| v.as_bool())
}

pub fn get_array(args: &Value, key: &str) -> Option<Vec<Value>> {
    args.get(key).and_then(|v| v.as_array()).cloned()
}

pub fn ensure_extension(path: &str, ext: &str) -> Result<String> {
    let p = std::path::Path::new(path);
    match p.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case(ext.trim_start_matches('.')) => Ok(path.to_string()),
        _ => bail!(
            "expected a .{} file, got {path}",
            ext.trim_start_matches('.')
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_catalog_tool_is_dispatchable() {
        // Calling with empty arguments must never panic: either it returns a
        // structured result, or a clean "missing required argument" error.
        let ctx = Ctx::new(Config::default());
        for name in crate::catalog::catalog().tools.keys() {
            match call(name, &json!({}), &ctx) {
                Ok(v) => assert!(v.is_object() || v.is_array() || v.is_null(), "{name}"),
                Err(e) => assert!(!e.to_string().is_empty(), "{name} returned an empty error"),
            }
        }
    }

    #[test]
    fn no_tool_is_left_as_a_stub() {
        // Every advertised tool must reach a real implementation. A tool that
        // needs arguments may fail on an empty call, but it must never answer
        // with the old "not_implemented" placeholder.
        let ctx = Ctx::new(Config::default());
        // The meta tools are served by the MCP handler, not by this dispatcher.
        let meta: std::collections::BTreeSet<&str> = crate::catalog::catalog()
            .meta_tools()
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        let mut stubs = Vec::new();
        for name in crate::catalog::catalog().tools.keys() {
            if meta.contains(name.as_str()) {
                continue;
            }
            if let Ok(v) = call(name, &json!({}), &ctx) {
                if v.get("status").and_then(|s| s.as_str()) == Some("not_implemented") {
                    stubs.push(name.clone());
                }
            }
        }
        assert!(stubs.is_empty(), "still stubbed: {stubs:?}");
    }
}
