//! PCBwright core: the MCP server, its tool router, and the KiCad tool
//! implementations.
//!
//! Reconstructed from the PCBwright-EDA v0.15.0 release binary. The tool catalog
//! (`catalog.json`) is a verbatim capture from the shipped server, so the MCP
//! surface here is identical to the original. Tool *behaviour* is reimplemented
//! against the documented KiCad file formats; tools that need a live KiCad
//! session or an external binary report that clearly instead of pretending.

pub mod catalog;
pub mod cli;
pub mod config;
pub mod jlcpcb;
pub mod mcp;
pub mod observability;
pub mod router;
pub mod tools;

pub use catalog::{catalog, Catalog, ToolDef};
pub use config::Config;
pub use mcp::Server;
