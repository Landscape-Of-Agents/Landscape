// Flow contracts at the agent's decision points. Before an edit (pre-edit) the agent is told which
// signed contracts cover the files it touches and what they require; nothing is blocked, so a
// harmless intermediate edit goes through. After an edit (post-edit) the structural evidence of
// those contracts is recomputed on the working tree and what fails is reported with the witness and
// the next step; tests are not run in a hook. The merge gate ('crane flow contract verify') makes the
// full, independent evaluation. A repository without signed contracts gets nothing from here.

use std::collections::BTreeSet;

use super::evaluate::{self, Options, Snapshot};
use super::model::{Assertion, Method, Outcome, Stage};
use super::store::Store;
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::platform::glob;

/** The active contracts whose scope covers one of the touched files
 * Input
    - state: &State - governance state
    - touched: &BTreeSet<String> - repository paths
 * Output
    - Vec<evaluate::Applied>
*/
fn covering(state: &State, touched: &BTreeSet<String>) -> Vec<evaluate::Applied> {
    if state.contracts.is_none() || touched.is_empty() {
        return Vec::new();
    }
    let Ok(store) = Store::of(state) else {
        return Vec::new();
    };
    super::signed(&store, None)
        .into_iter()
        .filter(|applied| {
            touched.iter().any(|file| {
                applied
                    .contract
                    .scope
                    .iter()
                    .any(|pattern| glob::matches(pattern, file))
            })
        })
        .collect()
}

/** Pre-edit guidance: what the signed contracts covering the touched files require (never blocks)
 * Input
    - state: &State - governance state
    - touched: &BTreeSet<String> - repository paths
 * Output
    - Option<String>
*/
pub(crate) fn pre_edit(state: &State, touched: &BTreeSet<String>) -> Option<String> {
    let applied = covering(state, touched);
    if applied.is_empty() {
        return None;
    }
    let mut lines = vec!["Crane flow contracts cover these files (guidance; the merge gate enforces them, a harmless intermediate edit is not blocked):".to_string()];
    for applied in &applied {
        let contract = &applied.contract;
        lines.push(format!(
            "- {} v{} on flow {} protects {}({}):",
            contract.name,
            applied.version,
            contract.flow,
            contract.protect.name,
            contract.protect.args.join(", ")
        ));
        for rule in &contract.rules {
            let text = match &rule.assertion {
                Assertion::RequiredCheck { check, expect, .. } => format!(
                    "before {} every path must check {}({}) == {expect} for the same subject",
                    contract.protect.name,
                    check.name,
                    check.args.join(", ")
                ),
                Assertion::Forbid { from, .. } => {
                    format!("{} must not be reached from {from}", contract.protect.name)
                }
                Assertion::Once { per, .. } => format!(
                    "{} applies once per {}",
                    contract.protect.name,
                    per.join(", ")
                ),
                Assertion::Elapsed { from, text, .. } => {
                    format!("{} only {text} after {from}", contract.protect.name)
                }
                Assertion::Preserve { field } => format!("never assign {field} after creation"),
                Assertion::RequireTest { name } => format!("test \"{name}\" must pass"),
                Assertion::Approval { .. } => "the owner signs off the revision".into(),
            };
            lines.push(format!(
                "  {} ({}): {text}",
                rule.id,
                match rule.severity {
                    super::model::Severity::Blocking => "blocking",
                    super::model::Severity::Advisory => "advisory",
                }
            ));
        }
    }
    Some(lines.join("\n"))
}

/** Post-edit recompute: the structural results of the contracts covering the written files
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
    - written: &BTreeSet<String> - repository paths the edit wrote
 * Output
    - Option<String> what fails, None when everything modeled holds or nothing is covered
*/
pub(crate) fn post_edit(
    workspace: &Workspace,
    state: &State,
    written: &BTreeSet<String>,
) -> Option<String> {
    let applied = covering(state, written);
    if applied.is_empty() {
        return None;
    }
    // Structural evidence only: tests and traces are the merge gate's
    let structural = applied
        .into_iter()
        .map(|mut applied| {
            for rule in &mut applied.contract.rules {
                rule.evidence.retain(|method| *method == Method::Static);
            }
            applied
                .contract
                .rules
                .retain(|rule| !rule.evidence.is_empty());
            applied
        })
        .collect::<Vec<_>>();
    let snapshot = Snapshot::worktree(workspace).ok()?;
    let store = Store::of(state).ok()?;
    let options = Options {
        stage: Stage::PostEdit,
        run_tests: false,
        trace: None,
        now: crate::platform::now_unix(),
        base: None,
        policy_changed: false,
    };
    let report = evaluate::evaluate(workspace, &snapshot, &structural, &store, &options);
    let failing = report
        .results
        .iter()
        .filter(|result| matches!(result.outcome, Outcome::Violation | Outcome::Unresolved))
        .collect::<Vec<_>>();
    if failing.is_empty() {
        return None;
    }
    let mut lines = vec![format!("Crane flow contracts, recomputed after this edit (structural evidence; the merge gate will block {}):", if failing.iter().any(|result| result.severity == super::model::Severity::Blocking) { "this" } else { "nothing here" })];
    for result in failing {
        lines.push(format!("- {} [{}]", result.headline, result.outcome.name()));
        if !result.location.is_empty() {
            lines.push(format!("  {}", result.location));
        }
        lines.push(format!("  {}", result.message));
        if let Some(step) = result.witness.last() {
            lines.push(format!("  at {}:{}", step.file, step.line));
        }
        lines.push(format!("  next: {}", result.next));
    }
    Some(lines.join("\n"))
}
