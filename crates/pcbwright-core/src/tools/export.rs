//! Export tools: everything that shells out to `kicad-cli`.

use anyhow::Result;
use serde_json::Value;

use super::Ctx;
use crate::cli::{self, Cli};

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    let cli = || Cli::new(ctx.config.kicad_cli.as_deref());
    Some(match name {
        // pcb_export toolset
        "export_gerber" => cli().and_then(|c| cli::export_gerber(&c, args)),
        "export_position_file" => cli().and_then(|c| cli::export_position_file(&c, args)),
        "export_pdf" => cli().and_then(|c| cli::export_pdf(&c, args)),
        "export_svg" => cli().and_then(|c| cli::export_svg(&c, args)),
        "export_3d" => cli().and_then(|c| cli::export_3d(&c, args)),
        "export_dxf" => cli().and_then(|c| cli::export_dxf(&c, args)),
        "export_gencad" => cli().and_then(|c| cli::export_gencad(&c, args)),
        "export_ipc2581" => cli().and_then(|c| cli::export_ipc2581(&c, args)),
        "export_odb" => cli().and_then(|c| cli::export_odb(&c, args)),
        "export_netlist" => cli().and_then(|c| cli::export_netlist(&c, args)),
        "export_specctra_dsn" => cli().and_then(|c| cli::export_specctra_dsn(&c, args)),
        "export_bom" => cli().and_then(|c| cli::export_bom(&c, args)),
        "get_drc_violations" => cli().and_then(|c| cli::get_drc_violations(&c, args)),
        "refill_zones" => cli().and_then(|c| cli::refill_zones(&c, args)),

        // sch_export toolset
        "export_schematic_svg" => cli().and_then(|c| cli::export_schematic_svg(&c, args)),
        "export_schematic_pdf" => cli().and_then(|c| cli::export_schematic_pdf(&c, args)),
        "generate_netlist" => cli().and_then(|c| cli::generate_netlist(&c, args)),

        // verification toolset
        "run_drc" => cli().and_then(|c| cli::run_drc(&c, args)),
        "run_erc" => cli().and_then(|c| cli::run_erc(&c, args)),

        _ => return None,
    })
}
