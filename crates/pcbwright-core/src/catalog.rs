//! The tool catalog: every tool this server advertises, with its JSON schema.
//!
//! `catalog.json` holds 232 tool definitions plus the mapping from each
//! on-demand toolset to the tools it contributes. The four tools that could only
//! ever report a missing external dependency — a Freerouting jar, a live KiCad
//! editor session, or a GUI binary — are not advertised at all, so a caller never
//! gets a tool that cannot do its job.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

pub const CATALOG_JSON: &str = include_str!("catalog.json");

#[derive(Debug, Deserialize)]
pub struct Catalog {
    pub version: String,
    pub toolsets: Vec<ToolsetInfo>,
    pub mapping: BTreeMap<String, Vec<String>>,
    pub tools: BTreeMap<String, ToolDef>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ToolsetInfo {
    pub name: String,
    pub category: String,
    pub description: String,
    #[serde(default)]
    pub loaded: bool,
    #[serde(default)]
    pub tool_count: usize,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ToolDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "inputSchema", default)]
    pub input_schema: Value,
}

static CATALOG: OnceLock<Catalog> = OnceLock::new();

pub fn catalog() -> &'static Catalog {
    CATALOG.get_or_init(|| {
        serde_json::from_str(CATALOG_JSON).expect("embedded tool catalog is malformed")
    })
}

impl Catalog {
    pub fn tool(&self, name: &str) -> Option<&ToolDef> {
        self.tools.get(name)
    }

    /// The toolset that owns `tool`, if any.
    pub fn toolset_of(&self, tool: &str) -> Option<&str> {
        self.mapping
            .iter()
            .find(|(_, tools)| tools.iter().any(|t| t == tool))
            .map(|(k, _)| k.as_str())
    }

    pub fn toolset(&self, name: &str) -> Option<&ToolsetInfo> {
        self.toolsets.iter().find(|t| t.name == name)
    }

    /// Tools that belong to no toolset: the always-available meta tools.
    pub fn meta_tools(&self) -> Vec<&ToolDef> {
        let owned: std::collections::BTreeSet<&str> = self
            .mapping
            .values()
            .flatten()
            .map(|s| s.as_str())
            .collect();
        self.tools
            .values()
            .filter(|t| !owned.contains(t.name.as_str()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_loads_with_expected_shape() {
        let c = catalog();
        assert_eq!(c.version, "0.15.0");
        assert_eq!(c.toolsets.len(), 21);
        assert_eq!(c.tools.len(), 232);
        assert_eq!(c.mapping.values().map(|v| v.len()).sum::<usize>(), 224);
        assert_eq!(c.meta_tools().len(), 8);
    }

    #[test]
    fn every_mapped_tool_has_a_schema() {
        let c = catalog();
        for (ts, tools) in &c.mapping {
            for t in tools {
                assert!(c.tool(t).is_some(), "{ts} references unknown tool {t}");
            }
        }
    }

    #[test]
    fn toolset_lookup_round_trips() {
        let c = catalog();
        assert_eq!(c.toolset_of("add_wire"), Some("sch_wiring"));
        assert_eq!(c.toolset_of("load_toolset"), None);
    }
}
