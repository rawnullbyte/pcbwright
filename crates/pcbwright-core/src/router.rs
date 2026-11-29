//! On-demand toolset loading.
//!
//! The server starts with a small starter kit loaded; everything else appears in
//! `tools/list` only after `load_toolset`. This keeps the model's context small,
//! which is the whole reason the original splits 228 tools into 21 toolsets.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

use crate::catalog::{catalog, ToolDef};

#[derive(Debug)]
pub struct ToolRouter {
    loaded: BTreeSet<String>,
    /// When true every toolset is visible, mirroring `auto_load_toolsets` with an
    /// eager list covering the catalog.
    load_all: bool,
}

impl ToolRouter {
    pub fn new(eager: &[String]) -> ToolRouter {
        let mut loaded = BTreeSet::new();
        for name in eager {
            if catalog().toolset(name).is_some() {
                loaded.insert(name.clone());
            }
        }
        ToolRouter {
            loaded,
            load_all: false,
        }
    }

    pub fn load(&mut self, name: &str) -> Result<Vec<String>> {
        if name == "all" || name == "*" {
            self.load_all = true;
            let names = catalog().mapping.keys().cloned().collect::<Vec<_>>();
            for n in &names {
                self.loaded.insert(n.clone());
            }
            return Ok(names);
        }
        let ts = catalog()
            .toolset(name)
            .ok_or_else(|| anyhow::anyhow!("unknown toolset '{name}'"))?;
        self.loaded.insert(ts.name.clone());
        Ok(catalog().mapping.get(&ts.name).cloned().unwrap_or_default())
    }

    pub fn unload(&mut self, name: &str) -> Result<usize> {
        if !self.loaded.remove(name) {
            bail!("toolset '{name}' is not loaded");
        }
        Ok(catalog().mapping.get(name).map(|v| v.len()).unwrap_or(0))
    }

    pub fn is_loaded(&self, toolset: &str) -> bool {
        self.load_all || self.loaded.contains(toolset)
    }

    pub fn loaded_names(&self) -> Vec<&str> {
        self.loaded.iter().map(|s| s.as_str()).collect()
    }

    /// Tools visible in `tools/list`: meta tools plus every loaded toolset.
    pub fn visible_tools(&self) -> Vec<&'static ToolDef> {
        let c = catalog();
        let mut out: Vec<&'static ToolDef> = c.meta_tools();
        for (ts, tools) in &c.mapping {
            if !self.is_loaded(ts) {
                continue;
            }
            for t in tools {
                if let Some(def) = c.tool(t) {
                    out.push(def);
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn tool(&self, name: &str) -> Option<&'static ToolDef> {
        self.visible_tools().into_iter().find(|t| t.name == name)
    }

    /// Whether `name` exists at all, loaded or not.
    pub fn exists(&self, name: &str) -> bool {
        catalog().tool(name).is_some()
    }

    pub fn toolboxes(&self) -> Value {
        let c = catalog();
        let sets: Vec<Value> = c
            .toolsets
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "category": t.category,
                    "description": t.description,
                    "tool_count": c.mapping.get(&t.name).map(|v| v.len()).unwrap_or(0),
                    "loaded": self.is_loaded(&t.name),
                })
            })
            .collect();
        json!({
            "loaded_count": self.loaded_names().len(),
            "toolsets": sets,
            "hint": "Only loaded toolsets contribute tools to tools/list. Call load_toolset(name) to expose a toolset's tools. Call unload_toolset(name) to prune tools you no longer need (keeps context small)."
        })
    }
}
