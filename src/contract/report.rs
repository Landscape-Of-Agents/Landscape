// What a machine uploads to DataSea about flow contracts: the signed contracts (name, flow, version,
// policy version, owner, gate, and each rule's ID, template, severity, and AgentScript), and the
// recent verification runs on this machine, each with its revision, stage, applied contract
// versions, policy digest, outcome, and per-result headline, location, message, and witness steps
// (file, line, function, note). Source code, trace payloads, and test output never leave the
// machine; messages pass the secret screen. Each run says whether it is still current (same commit
// and same signed policy at upload time): DataSea never shows an old run as a pass for today's code.

use serde_json::{json, Value};

use super::store::Store;
use super::syntax;
use crate::governance::state::State;
use crate::governance::workspace::Workspace;

/** Layout of the uploaded report */
pub(crate) const REPORT: &str = "crane.contracts.status/v1";

/** File of the recent runs inside the repository's runtime directory */
pub(crate) const RUNS: &str = "contracts-runs.json";

/** Most runs kept and uploaded */
pub(crate) const MAX_RUNS: usize = 20;

/** Redact and cap text before it leaves the machine
 * Input
    - text: &str - text
 * Output
    - String
*/
fn shared(text: &str) -> String {
    let (clean, _) = crate::telemetry::redact::redact(text);
    clean.chars().take(400).collect()
}

/** The upload form of a verification report (no source, no trace payloads)
 * Input
    - report: &Value - the evaluator's report
    - saved_at: u64 - Unix seconds the run finished
 * Output
    - Value
*/
pub(crate) fn summarize(report: &Value, saved_at: u64) -> Value {
    let results = report["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|result| {
            let witness = result["witness"]
                .as_array()
                .into_iter()
                .flatten()
                .take(24)
                .map(|step| json!({"file": step["file"], "line": step["line"], "symbol": step["symbol"], "note": shared(step["note"].as_str().unwrap_or_default())}))
                .collect::<Vec<_>>();
            json!({
                "rule": result["rule"], "contract": result["contract"], "contract_version": result["contract_version"],
                "flow": result["flow"], "method": result["method"], "outcome": result["outcome"], "severity": result["severity"],
                "enforced": result["enforced"], "headline": shared(result["headline"].as_str().unwrap_or_default()),
                "location": shared(result["location"].as_str().unwrap_or_default()), "message": shared(result["message"].as_str().unwrap_or_default()),
                "next": shared(result["next"].as_str().unwrap_or_default()), "gap": result["gap"]["code"], "witness": witness,
                "revision": result["revision"],
            })
        })
        .collect::<Vec<_>>();
    json!({
        "saved_at": saved_at,
        "revision": report["subject"]["revision"], "worktree": !report["subject"]["worktree_digest"].is_null(),
        "base": report["subject"]["base"], "policy_digest": report["subject"]["policy_digest"],
        "contracts": report["subject"]["contracts"], "flows": report["subject"]["flows"],
        "stage": report["stage"], "outcome": report["outcome"], "passes": report["passes"],
        "authorization": report["authorization"], "assessment": report["assessment"], "execution": report["execution"],
        "counts": report["counts"], "results": results,
    })
}

/** Remember a run for the upload (bounded, newest first)
 * Input
    - workspace: &Workspace - repository
    - report: &Value - the evaluator's report
    - saved_at: u64 - Unix seconds
 * Output
    - None
*/
pub(crate) fn remember(workspace: &Workspace, report: &Value, saved_at: u64) {
    let Ok(trust) = workspace.trust() else { return };
    let path = trust.runtime().join(RUNS);
    let mut runs = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
        .unwrap_or_default();
    runs.insert(0, summarize(report, saved_at));
    runs.truncate(MAX_RUNS);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&runs) {
        let _ = crate::platform::files::write_atomic(&path, text.as_bytes());
    }
}

/** Collect the contracts report of a repository
 * Input
    - workspace: &Workspace - repository
 * Output
    - Value {report, enabled, contracts, runs, head, policy_digest}; enabled false without signed
      contracts (runs are still sent when there are any)
*/
pub(crate) fn collect(workspace: &Workspace) -> Value {
    let state = match State::load(workspace) {
        Ok(state) => state,
        Err(error) => return json!({"report": REPORT, "enabled": false, "error": shared(&error)}),
    };
    let store = match Store::of(&state) {
        Ok(store) => store,
        Err(error) => return json!({"report": REPORT, "enabled": false, "error": shared(&error)}),
    };
    let head = crate::platform::git::head(&workspace.root).unwrap_or_default();
    let policy_digest = store.policy_digest();
    let contracts = store
        .contracts
        .iter()
        .map(|(name, entry)| {
            let active = entry.active.and_then(|active| entry.versions.iter().find(|version| version.version == active));
            let latest = active.or_else(|| entry.versions.last());
            json!({
                "name": name,
                "flow": latest.map(|version| version.contract.flow.clone()),
                "state": if active.is_some() { "active" } else { "retired" },
                "version": entry.active,
                "versions": entry.versions.len(),
                "policy_version": active.map(|version| version.policy_version.clone()),
                "owner": latest.map(|version| version.contract.owner.clone()),
                "gate": latest.map(|version| version.contract.gate.word()),
                "protect": latest.map(|version| syntax::render_call(&version.contract.protect)),
                "approved_by": active.map(|version| version.approved_by.clone()),
                "approved_at": active.map(|version| version.approved_at),
                "rules": latest.map(|version| version.contract.rules.iter().map(|rule| json!({"id": rule.id, "title": rule.title, "template": rule.assertion.template(), "severity": rule.severity, "evidence": rule.evidence, "text": syntax::render_rule(rule)})).collect::<Vec<_>>()).unwrap_or_default(),
                "exceptions": store.exceptions.iter().filter(|exception| exception.contract == *name && exception.revoked_at.is_none()).map(|exception| json!({"id": exception.id, "rule": exception.rule, "scope": exception.scope, "revision": exception.revision, "until": exception.until})).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let runs = workspace
        .trust()
        .ok()
        .and_then(|trust| std::fs::read_to_string(trust.runtime().join(RUNS)).ok())
        .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|mut run| {
            // Current only when it evaluated today's commit under today's signed policy
            let current = run["revision"].as_str() == Some(head.as_str())
                && !run["worktree"].as_bool().unwrap_or(false)
                && (run["policy_digest"].as_str() == Some(policy_digest.as_str())
                    || !run["base"].is_null());
            run["current"] = json!(current);
            run
        })
        .collect::<Vec<_>>();
    json!({
        "report": REPORT,
        "enabled": !store.active().is_empty(),
        "head": head,
        "policy_digest": policy_digest,
        "contracts": contracts,
        "runs": runs,
    })
}
