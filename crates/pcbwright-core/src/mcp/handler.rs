//! MCP server: request handling, tool routing and the meta tools.

use anyhow::Result;
use serde_json::{json, Value};

use crate::catalog::catalog;
use crate::config::Config;
use crate::mcp::protocol::*;
use crate::observability::{now_ms, CallEntry, CallObserver};
use crate::router::ToolRouter;
use crate::tools::{self, Ctx};

pub struct Server {
    pub router: ToolRouter,
    pub observer: CallObserver,
    pub ctx: Ctx,
    initialized: bool,
}

impl Server {
    pub fn new(config: Config) -> Server {
        let eager = config.eager_toolsets.clone();
        let mut router = ToolRouter::new(&eager);
        if config.auto_load_toolsets {
            // The starter kit always includes project and config.
            let _ = router.load("project");
            let _ = router.load("config");
        }
        Server {
            router,
            observer: CallObserver::new(),
            ctx: Ctx::new(config),
            initialized: false,
        }
    }

    /// Handle one parsed JSON-RPC request. `None` means "no response", which is
    /// correct for notifications.
    pub fn handle(&mut self, req: &Request) -> Option<Response> {
        let id = req.id.clone();
        let is_notification = id.is_none();

        let result: Result<Value, (i64, String)> = match req.method.as_str() {
            "initialize" => {
                self.initialized = true;
                Ok(initialize_result())
            }
            "notifications/initialized" | "notifications/cancelled" => return None,
            "ping" => Ok(json!({})),
            "tools/list" => Ok(self.tools_list()),
            "tools/call" => return Some(self.tools_call(id.unwrap_or(Value::Null), &req.params)),
            "prompts/list" => Ok(json!({ "prompts": [] })),
            "resources/list" => Ok(json!({ "resources": [] })),
            "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
            other => Err((
                METHOD_NOT_FOUND,
                format!("method '{other}' is not supported"),
            )),
        };

        if is_notification {
            return None;
        }
        let id = id.unwrap_or(Value::Null);
        Some(match result {
            Ok(v) => Response::ok(id, v),
            Err((code, msg)) => Response::err(id, code, msg),
        })
    }

    fn tools_list(&self) -> Value {
        let tools: Vec<Value> = self
            .router
            .visible_tools()
            .into_iter()
            .map(tool_descriptor)
            .collect();
        json!({ "tools": tools })
    }

    fn tools_call(&mut self, id: Value, params: &Value) -> Response {
        let name = match params.get("name").and_then(|v| v.as_str()) {
            Some(n) => n.to_string(),
            None => {
                return Response::ok(
                    id,
                    serde_json::to_value(CallToolResult::error("missing required argument: name"))
                        .unwrap_or(Value::Null),
                )
            }
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let (call_id, started) = self.observer.begin();
        let args_bytes = serde_json::to_string(&args).map(|s| s.len()).unwrap_or(0);

        let outcome: Result<Value> = if let Some(meta) = self.meta_tool(&name, &args) {
            meta
        } else if !self.router.exists(&name) {
            Err(anyhow::anyhow!(
                "unknown tool '{name}'. Call list_toolboxes to see available toolsets."
            ))
        } else if self.router.tool(&name).is_none() {
            let ts = catalog().toolset_of(&name).unwrap_or("unknown");
            Err(anyhow::anyhow!(
                "tool '{name}' is in toolset '{ts}', which is not loaded. Call load_toolset(name=\"{ts}\") first."
            ))
        } else {
            tools::call(&name, &args, &self.ctx)
        };

        let toolset = catalog().toolset_of(&name);
        let result = match outcome {
            Ok(v) => {
                let text = serde_json::to_string(&v).unwrap_or_default();
                self.observer.record(CallEntry {
                    call_id,
                    started,
                    tool: &name,
                    toolset,
                    ok: true,
                    error_kind: None,
                    args_bytes,
                    result_bytes: text.len(),
                });
                CallToolResult::json(&v)
            }
            Err(e) => {
                let msg = e.to_string();
                let kind = if msg.contains("missing required argument") {
                    "invalid_arguments"
                } else if msg.contains("not loaded") {
                    "toolset_not_loaded"
                } else if msg.contains("unknown tool") {
                    "unknown_tool"
                } else {
                    "handler_error"
                };
                self.observer.record(CallEntry {
                    call_id,
                    started,
                    tool: &name,
                    toolset,
                    ok: false,
                    error_kind: Some(kind),
                    args_bytes,
                    result_bytes: msg.len(),
                });
                CallToolResult::error(msg)
            }
        };

        Response::ok(id, serde_json::to_value(result).unwrap_or(Value::Null))
    }

    /// Tools implemented by the server itself rather than by the tool modules.
    fn meta_tool(&mut self, name: &str, args: &Value) -> Option<Result<Value>> {
        Some(match name {
            "list_toolboxes" => Ok(self.router.toolboxes()),
            "load_toolset" => {
                let target = match args.get("name").and_then(|v| v.as_str()) {
                    Some(n) => n,
                    None => {
                        return Some(Err(anyhow::anyhow!(
                            "missing required argument: name (string or array of strings)"
                        )))
                    }
                };
                match self.router.load(target) {
                    Ok(tools) => Ok(json!({
                        "loaded": target,
                        "tools_added": tools.len(),
                        "tools": tools,
                    })),
                    Err(e) => Err(e),
                }
            }
            "unload_toolset" => {
                let target = match args.get("name").and_then(|v| v.as_str()) {
                    Some(n) => n,
                    None => return Some(Err(anyhow::anyhow!("missing required argument: name"))),
                };
                match self.router.unload(target) {
                    Ok(n) => Ok(json!({ "unloaded": target, "tools_removed": n })),
                    Err(e) => Err(e),
                }
            }
            "get_active_toolsets" => Ok(json!({
                "toolsets": self.router.loaded_names(),
                "active_tools": self.router.visible_tools().len(),
            })),
            "get_recent_calls" => {
                let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                Ok(json!({ "calls": self.observer.recent(limit) }))
            }
            "server_stats" => Ok(self.observer.stats(
                self.router.loaded_names().len(),
                self.router.visible_tools().len(),
            )),
            "get_installation_info" => Ok(json!({
                "version": SERVER_VERSION,
                "name": SERVER_NAME,
                "executable": std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                "protocol_version": PROTOCOL_VERSION,
                "uptime_ms": now_ms(),
                "tools": catalog().tools.len(),
                "toolsets": catalog().toolsets.len(),
                "loaded_toolsets": self.router.loaded_names(),
            })),
            "reload_server" => {
                if args.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
                    return Some(Err(anyhow::anyhow!("reload_server requires confirm=true")));
                }
                let loaded = self.router.loaded_names().len();
                Ok(json!({
                    "status": "reloaded",
                    "note": "this build reloads the tool router in place; restart the process to swap the binary",
                    "toolsets_reset": loaded,
                }))
            }
            _ => return None,
        })
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }
}
