//! Configuration tools and design rules.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

use super::{get_str, req_str, Ctx};
use crate::config;

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        "load_user_config" => load_user(),
        "save_user_config" => save_user(args),
        "load_project_config" => load_project(args, ctx),
        "save_project_config" => save_project(args, ctx),
        "get_effective_config" => effective(args, ctx),
        "add_design_rule" => add_rule(args, ctx),
        "list_design_rules" => list_rules(args, ctx),
        _ => return None,
    })
}

fn project_dir(args: &Value, ctx: &Ctx) -> Option<PathBuf> {
    get_str(args, "project_dir")
        .map(PathBuf::from)
        .or_else(|| ctx.config.project_dir.clone())
}

fn load_user() -> Result<Value> {
    let (cfg, source) = config::load_user()?;
    Ok(json!({
        "config": cfg,
        "source": source,
        "path": config::user_config_path().display().to_string(),
    }))
}

fn save_user(args: &Value) -> Result<Value> {
    let (mut cfg, _) = config::load_user()?;
    apply_key(&mut cfg, args)?;
    let path = config::save_user(&cfg)?;
    Ok(json!({ "status": "saved", "path": path.display().to_string(), "config": cfg }))
}

fn load_project(args: &Value, ctx: &Ctx) -> Result<Value> {
    match project_dir(args, ctx) {
        Some(dir) => {
            let (cfg, source) = config::load_project(&dir)?;
            Ok(json!({
                "config": cfg,
                "source": source,
                "path": config::project_config_path(&dir).display().to_string(),
            }))
        }
        None => Ok(json!({
            "config": config::Config::default(),
            "source": "not_configured",
            "note": "no project_dir given and none configured",
        })),
    }
}

fn save_project(args: &Value, ctx: &Ctx) -> Result<Value> {
    let dir = project_dir(args, ctx).context("save_project_config requires project_dir")?;
    let (mut cfg, _) = config::load_project(&dir)?;
    apply_key(&mut cfg, args)?;
    let path = config::save_project(&dir, &cfg)?;
    Ok(json!({ "status": "saved", "path": path.display().to_string(), "config": cfg }))
}

fn effective(args: &Value, ctx: &Ctx) -> Result<Value> {
    let dir = project_dir(args, ctx);
    let sourced = config::effective(dir.as_deref())?;
    Ok(json!({
        "config": sourced.config,
        "sources": {
            "user": sourced.user_source,
            "project": sourced.project_source,
        },
        "paths": {
            "user": config::user_config_path().display().to_string(),
            "project": dir
                .as_ref()
                .map(|d| config::project_config_path(d).display().to_string()),
        },
    }))
}

/// Set one dotted key path on the config via a JSON round trip.
fn apply_key(cfg: &mut config::Config, args: &Value) -> Result<()> {
    let key = req_str(args, "key_path")?;
    let value = args.get("value").cloned().unwrap_or(Value::Null);
    if value.is_null() {
        bail!("missing required argument: value");
    }
    let mut tree = serde_json::to_value(&*cfg)?;
    let obj = tree
        .as_object_mut()
        .context("config did not serialise to an object")?;
    if !obj.contains_key(&key) {
        let known: Vec<&String> = obj.keys().collect();
        bail!(
            "unknown config key '{key}'; known keys: {}",
            known
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    obj.insert(key, value);
    *cfg = serde_json::from_value(tree).context("value has the wrong type for that key")?;
    Ok(())
}

fn add_rule(args: &Value, ctx: &Ctx) -> Result<Value> {
    let rule = req_str(args, "rule")?;
    let scope = get_str(args, "scope").unwrap_or_else(|| "project".to_string());
    let dir = project_dir(args, ctx);
    if scope == "project" && dir.is_none() {
        bail!("project-scoped rules need project_dir");
    }
    let r = config::add_rule(dir.as_deref(), &rule, &scope)?;
    Ok(json!({ "status": "added", "rule": r }))
}

fn list_rules(args: &Value, ctx: &Ctx) -> Result<Value> {
    let dir = project_dir(args, ctx);
    let rules = config::list_rules(dir.as_deref())?;
    Ok(json!({ "count": rules.len(), "rules": rules }))
}
