// crane governance sign: an admin approves the current .crane/governance.yaml (zones, flows, and
// context packs) by covering it with a new signed manifest. Until then an edited file fails
// verification, and agents cannot change code, so nobody can loosen a zone or flow unnoticed.

use crate::governance::sign::sign_with;
use crate::governance::workspace::Workspace;
use crate::governance::zones::Lifecycle;
use crate::trust::require_human;
use serde_json::json;

/** Run a governance command: sign, or graph
 * Input
    - args: &[String] - "sign", or "graph" with an optional --json
 * Output
    - Result<(), String>
    - Error if run by an agent, by a machine that is not an admin, or the file is invalid or has
      blocking findings (unknown references, duplicate identifiers, unresolved flows, stage cycles)
*/
pub(crate) fn governance(args: &[String]) -> Result<(), String> {
    if let [op, input, reason, format, json] = args {
        if matches!(op.as_str(), "flow-zone-add" | "flow-zone-edit")
            && format == "--format"
            && json == "json"
        {
            return edit_zone(op, input, reason);
        }
    }
    if args.first().map(String::as_str) == Some("graph") {
        return graph(&args[1..]);
    }
    if args.first().map(String::as_str) != Some("sign") || args.len() != 1 {
        return Err("usage: crane governance sign | crane governance graph [--json]".into());
    }
    require_human("crane governance sign")?;
    let workspace = Workspace::locate()?;
    let (state, governance, markers) =
        sign_with(&workspace, "crane governance sign", json!(null), |_| Ok(()))?;
    let active = |status: Lifecycle| status == Lifecycle::Active;
    let zones_active = governance
        .zones
        .iter()
        .filter(|zone| active(zone.status))
        .count();
    let flows_active = governance
        .flows
        .iter()
        .filter(|flow| active(flow.status))
        .count();
    println!(
        "Signed .crane/governance.yaml at generation {}: {} zones ({zones_active} active), {} flows ({flows_active} active), {} context packs, {} zone/flow source blocks",
        state.generation(),
        governance.zones.len(),
        governance.flows.len(),
        governance.context_packs.len(),
        markers.len()
    );
    // The boundary as signed, for 'crane scope diff' (best effort; never undoes the signature)
    let _ = crate::scope::snapshot::record_current(&workspace);
    Ok(())
}

/** Print the governance graph: zones, flows in stage order, and the selections inside them (nested
 * selections under their parent), kept acyclic, with the agents recently active in each
 * Input
    - args: &[String] - optional --json
 * Output
    - Result<(), String>
    - Error if the governance state cannot be read
*/
fn graph(args: &[String]) -> Result<(), String> {
    let parsed = crate::cli::args::Args::parse(args, &[], &["json"])?;
    parsed.expect_positional(0, "crane governance graph [--json]")?;
    let graph = crate::governance::graph::build(&Workspace::locate()?)?;
    if parsed.flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&graph).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
    let count = |kind: &str| nodes.iter().filter(|node| node["kind"] == kind).count();
    println!(
        "Governance graph at generation {}: {} zones, {} flows, {} selections, {} edges ({})",
        graph["generation"],
        count("zone"),
        count("flow"),
        count("selection"),
        graph["edges"].as_array().map_or(0, Vec::len),
        if graph["acyclic"] == true {
            "acyclic"
        } else {
            "cycles left out"
        }
    );
    for edge in graph["edges"].as_array().into_iter().flatten() {
        println!(
            "  {} -[{}]-> {}",
            edge["from"].as_str().unwrap_or_default(),
            edge["kind"].as_str().unwrap_or_default(),
            edge["to"].as_str().unwrap_or_default()
        );
    }
    for edge in graph["rejected"].as_array().into_iter().flatten() {
        println!(
            "  left out: {}",
            edge["reason"].as_str().unwrap_or_default()
        );
    }
    for entry in graph["activity"].as_array().into_iter().flatten() {
        println!(
            "  {} {}: {} tool calls ({} denied) by {} agent(s){}",
            entry["kind"].as_str().unwrap_or_default(),
            entry["id"].as_str().unwrap_or_default(),
            entry["calls"],
            entry["denied"],
            entry["agents"].as_array().map_or(0, Vec::len),
            if entry["active"] == true {
                ", active now"
            } else {
                ""
            }
        );
    }
    Ok(())
}

/// A dashboard request is applied only by a local human with signing rights.
/// Preserve non-zone settings and refuse to sign unrelated pending edits.
fn edit_zone(op: &str, input: &str, reason: &str) -> Result<(), String> {
    use crate::governance::{
        state::{integrity, State},
        zones,
    };
    use crate::platform::files::write_atomic;
    use std::fs;
    require_human("apply zone request")?;
    let w = Workspace::locate()?;
    let state = State::load(&w)?;
    if let Some(problem) = integrity(&w, &state, &w.trust()?)
        .into_iter()
        .find(|f| f.blocking())
    {
        return Err(problem.message);
    }
    let params = crate::brick::requests::check(
        op,
        &serde_json::from_str(input).map_err(|e| e.to_string())?,
        reason,
    )?;
    let path = w.file(zones::FILE);
    let original = match fs::read_to_string(&path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let mut doc: serde_yaml::Value =
        serde_yaml::from_str(original.as_deref().unwrap_or("version: 1\n"))
            .map_err(|e| e.to_string())?;
    if doc["zones"].is_null() {
        doc["zones"] = serde_yaml::Value::Sequence(vec![]);
    }
    let rows = doc["zones"]
        .as_sequence_mut()
        .ok_or("expected a list of zones")?;
    let id = params["zone"].as_str().unwrap_or_default();
    let index = rows.iter().position(|r| r["id"].as_str() == Some(id));
    let row = match (op, index) {
        ("flow-zone-add", None) => {
            rows.push(
                serde_yaml::to_value(
                    json!({"id":id,"status":"active","selectors":{"paths":[params["pattern"]]}}),
                )
                .map_err(|e| e.to_string())?,
            );
            rows.last_mut().unwrap()
        }
        ("flow-zone-edit", Some(i)) => &mut rows[i],
        _ => return Err("zone already exists or no longer exists. Refresh the dashboard.".into()),
    };
    for (field, key) in [
        ("autonomy_ceiling", "ceiling"),
        ("criticality", "criticality"),
        ("parent", "parent"),
    ] {
        row[field] = if params[key] == "" {
            serde_yaml::Value::Null
        } else {
            serde_yaml::Value::String(params[key].as_str().unwrap_or_default().to_owned())
        };
    }
    let updated = serde_yaml::to_string(&doc).map_err(|e| e.to_string())?;
    write_atomic(&path, updated.as_bytes())?;
    if let Err(error) = sign_with(
        &w,
        "crane governance zone",
        json!({"zone":id,"reason":reason}),
        |_| Ok(()),
    ) {
        if let Some(old) = original {
            write_atomic(&path, old.as_bytes())?;
        } else {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        return Err(error);
    }
    println!(
        "{}",
        json!({"status":"ok","summary":format!("Signed zone {id}. Review and commit governance.yaml.")})
    );
    Ok(())
}
