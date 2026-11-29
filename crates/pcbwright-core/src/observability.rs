//! Call log backing `get_recent_calls` and `server_stats`.

use serde::Serialize;
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_BUFFERED: usize = 500;

#[derive(Debug, Clone, Serialize)]
pub struct CallRecord {
    pub call_id: u64,
    pub tool: String,
    pub toolset: Option<String>,
    pub started_at_ms: u128,
    pub dur_ms: u128,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    pub args_bytes: usize,
    pub result_bytes: usize,
}

/// One tool call, as handed to [`CallObserver::record`].
#[derive(Debug, Clone, Copy)]
pub struct CallEntry<'a> {
    pub call_id: u64,
    pub started: u128,
    pub tool: &'a str,
    pub toolset: Option<&'a str>,
    pub ok: bool,
    pub error_kind: Option<&'a str>,
    pub args_bytes: usize,
    pub result_bytes: usize,
}

#[derive(Debug, Default)]
pub struct CallObserver {
    records: VecDeque<CallRecord>,
    next_id: u64,
    total: u64,
    errors: u64,
    started: Option<u128>,
}

impl CallObserver {
    pub fn new() -> CallObserver {
        CallObserver {
            started: Some(now_ms()),
            ..Default::default()
        }
    }

    pub fn begin(&mut self) -> (u64, u128) {
        self.next_id += 1;
        (self.next_id, now_ms())
    }

    pub fn record(&mut self, entry: CallEntry<'_>) {
        self.total += 1;
        if !entry.ok {
            self.errors += 1;
        }
        self.records.push_back(CallRecord {
            call_id: entry.call_id,
            tool: entry.tool.to_string(),
            toolset: entry.toolset.map(|s| s.to_string()),
            started_at_ms: entry.started,
            dur_ms: now_ms().saturating_sub(entry.started),
            status: if entry.ok { "ok" } else { "error" },
            error_kind: entry.error_kind.map(|s| s.to_string()),
            args_bytes: entry.args_bytes,
            result_bytes: entry.result_bytes,
        });
        while self.records.len() > MAX_BUFFERED {
            self.records.pop_front();
        }
    }

    pub fn recent(&self, limit: usize) -> Vec<&CallRecord> {
        let n = if limit == 0 {
            self.records.len()
        } else {
            limit
        };
        self.records.iter().rev().take(n).collect()
    }

    pub fn stats(&self, active_toolsets: usize, active_tools: usize) -> serde_json::Value {
        serde_json::json!({
            "total_calls": self.total,
            "error_calls": self.errors,
            "ok_calls": self.total - self.errors,
            "total_active_toolsets": active_toolsets,
            "total_active_tools": active_tools,
            "uptime_ms": now_ms().saturating_sub(self.started.unwrap_or_else(now_ms)),
        })
    }
}

pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
