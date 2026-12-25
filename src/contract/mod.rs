// Flow contracts: enforceable engineering properties of a flow. A code owner selects the protected
// operation of a flow, states what must hold before it (a required check, a forbidden path, an
// allowed transition, a preserved value, a required test, an owner approval), and chooses how it
// is established (structural paths, behavioral traces, the registered test adapter, a signed
// sign-off) and where it is enforced (pre-edit explanation, post-edit recompute, the merge gate).
// Contracts are AgentScript ('contract' blocks, src/contract/syntax.rs) compiled to one typed
// representation (model.rs), validated against the code at a known revision (validate.rs), signed
// through the existing trust path (store.rs), and evaluated by one evaluator (evaluate.rs) for the
// CLI, the hooks, the editor, DataSea, and CI. Repositories without contracts behave as before.

pub(crate) mod adapter;
pub(crate) mod behavior;
pub(crate) mod evaluate;
pub(crate) mod hooks;
pub(crate) mod model;
pub(crate) mod report;
pub(crate) mod store;
pub(crate) mod structural;
pub(crate) mod syntax;
pub(crate) mod validate;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use evaluate::{Applied, Snapshot};
use model::{Contract, Diagnostic};
use store::Store;

use crate::governance::state::State;
use crate::governance::workspace::Workspace;

/** The repository facts validation needs for one contract
 * Input
    - workspace: &Workspace - repository
    - snapshot: &Snapshot - code
    - contract: &Contract - contract
 * Output
    - validate::Facts
*/
pub(crate) fn facts(
    workspace: &Workspace,
    snapshot: &Snapshot,
    contract: &Contract,
) -> validate::Facts {
    let flows = crate::governance::zones::load(workspace)
        .map(|governance| {
            governance
                .flows
                .iter()
                .map(|flow| flow.id.clone())
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let tests = snapshot
        .tests(contract)
        .iter()
        .flat_map(|(_, text)| validate::test_names(text))
        .collect();
    validate::Facts {
        flows,
        files: snapshot.files.clone(),
        definitions: structural::index(&snapshot.scope(contract)),
        tests,
    }
}

/** Compile and validate AgentScript against the working tree
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state (for the other active contracts)
    - text: &str - AgentScript
 * Output
    - Result<(Vec<Contract>, Vec<Diagnostic>), String>
*/
pub(crate) fn check(
    workspace: &Workspace,
    state: &State,
    text: &str,
) -> Result<(Vec<Contract>, Vec<Diagnostic>), String> {
    let parsed = syntax::parse(text);
    let mut diagnostics = parsed.diagnostics;
    let store = Store::of(state)?;
    let others = store
        .active()
        .into_iter()
        .map(|version| version.contract.clone())
        .collect::<Vec<_>>();
    let snapshot = Snapshot::worktree(workspace)?;
    diagnostics.extend(validate::validate(
        &parsed.contracts,
        &others,
        &|contract| facts(workspace, &snapshot, contract),
    ));
    diagnostics.sort_by(|left, right| {
        (left.line, left.column, &left.code).cmp(&(right.line, right.column, &right.code))
    });
    Ok((parsed.contracts, diagnostics))
}

/** The signed contracts of a store, as evaluator input (optionally one contract)
 * Input
    - store: &Store - signed store
    - name: Option<&str> - one contract
 * Output
    - Vec<Applied>
*/
pub(crate) fn signed(store: &Store, name: Option<&str>) -> Vec<Applied> {
    store
        .active()
        .into_iter()
        .filter(|version| name.is_none_or(|name| version.contract.name == name))
        .map(|version| Applied {
            contract: version.contract.clone(),
            version: version.version,
            policy_version: version.policy_version.clone(),
            signed: Some(version.clone()),
        })
        .collect()
}

/** Compiled drafts as evaluator input (no authority)
 * Input
    - contracts: Vec<Contract> - compiled drafts
 * Output
    - Vec<Applied>
*/
pub(crate) fn drafted(contracts: Vec<Contract>) -> Vec<Applied> {
    contracts
        .into_iter()
        .map(|contract| Applied {
            policy_version: store::policy_version(&contract),
            contract,
            version: 0,
            signed: None,
        })
        .collect()
}
