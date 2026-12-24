// The topology's life: a draft anyone edits (.crane/drafts/network.json), a permissions diff
// against the active topology, and activation, which only a person with an admin key performs
// through governance::state::commit after confirming the exact policy version shown by the diff.
// The active topology is .crane/network.json, covered by the signed manifest. The layout (node
// positions drawn in DataSea or the editor) is kept apart in .crane/network-layout.json and is never
// signed, so moving a box never changes policy.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::model::Topology;
use super::validate::{self, Finding};
use crate::governance::state::{State, NETWORK_CHANGED};
use crate::governance::workspace::Workspace;
use crate::platform::files::write_atomic;
use crate::platform::{actor, now_unix};
use crate::trust::require_human;

/** Format of .crane/network.json */
pub(crate) const STORE_FORMAT: &str = "crane-network-store/v1";

/** Draft file inside .crane */
pub(crate) const DRAFT_FILE: &str = "drafts/network.json";

/** Layout file inside .crane (never signed) */
pub(crate) const LAYOUT_FILE: &str = "network-layout.json";

/** The active, signed topology
 * Fields
    - format: String - STORE_FORMAT
    - version: u64 - incremented by every approval
    - policy_version: String - the topology's policy version
    - topology: Topology - the topology
    - approved_by: String - person who approved it
    - approved_at: u64 - Unix seconds
    - reason: String - why it was approved
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Active {
    pub(crate) format: String,
    pub(crate) version: u64,
    pub(crate) policy_version: String,
    pub(crate) topology: Topology,
    pub(crate) approved_by: String,
    pub(crate) approved_at: u64,
    pub(crate) reason: String,
}

/** The active topology of a governance state
 * Input
    - state: &State - governance state
 * Output
    - Result<Option<Active>, String> None when the repository has not enabled the network
*/
pub(crate) fn active(state: &State) -> Result<Option<Active>, String> {
    state
        .network
        .as_ref()
        .map(|value| {
            serde_json::from_value::<Active>(value.clone())
                .map_err(|error| format!(".crane/network.json is malformed ({error})"))
        })
        .transpose()
}

/** Read the draft topology
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<Option<Topology>, String>
*/
pub(crate) fn draft(workspace: &Workspace) -> Result<Option<Topology>, String> {
    let path = workspace.file(DRAFT_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!(".crane/{DRAFT_FILE} is malformed ({error})")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("could not read .crane/{DRAFT_FILE}: {error}")),
    }
}

/** Write the draft topology (unsigned; it changes nothing until approved)
 * Input
    - workspace: &Workspace - repository
    - topology: &Topology - draft
 * Output
    - Result<(), String>
*/
pub(crate) fn save_draft(workspace: &Workspace, topology: &Topology) -> Result<(), String> {
    let path = workspace.file(DRAFT_FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(topology).map_err(|error| error.to_string())? + "\n";
    write_atomic(&path, text.as_bytes())
}

/** What approving the draft would do
 * Fields
    - policy_version: String - the draft's policy version (what the approver confirms)
    - findings: Vec<Finding> - validation findings
    - changes: Vec<String> - permissions diff against the active topology
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Review {
    pub(crate) policy_version: String,
    pub(crate) findings: Vec<Finding>,
    pub(crate) changes: Vec<String>,
}

/** Review a draft against the active topology
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
    - draft: &Topology - draft
 * Output
    - Result<Review, String>
*/
pub(crate) fn review(
    workspace: &Workspace,
    state: &State,
    draft: &Topology,
) -> Result<Review, String> {
    let mut findings = validate::validate(draft, now_unix());
    if draft.repository_id != workspace.repository_id {
        findings.insert(
            0,
            Finding {
                severity: "error",
                code: "SCOPE_MISMATCH".into(),
                message: format!(
                    "the topology is for repository '{}' but this repository is '{}'",
                    draft.repository_id, workspace.repository_id
                ),
                path: Vec::new(),
            },
        );
    }
    let current = active(state)?;
    Ok(Review {
        policy_version: draft.policy_version(),
        findings,
        changes: validate::diff(current.as_ref().map(|active| &active.topology), draft),
    })
}

/** Activate the draft: a person with an admin key confirms the exact policy version the diff
 * showed, and the topology is signed into .crane/network.json
 * Input
    - workspace: &Workspace - repository
    - confirm: &str - the policy version the approver reviewed
    - reason: &str - why
 * Output
    - Result<Active, String> errors start with a reason code ("CODE: message")
*/
pub(crate) fn approve(
    workspace: &Workspace,
    confirm: &str,
    reason: &str,
) -> Result<Active, String> {
    require_human("crane network approve")?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let state = State::load(workspace)?;
    let draft = draft(workspace)?.ok_or(
        "NO_DRAFT: there is no draft; create one with 'crane network init --preset review'",
    )?;
    let review = review(workspace, &state, &draft)?;
    let errors = review
        .findings
        .iter()
        .filter(|finding| finding.severity == "error")
        .map(|finding| format!("{} {}", finding.code, finding.message))
        .collect::<Vec<_>>();
    if !errors.is_empty() {
        return Err(format!("VALIDATION_FAILED: {}", errors.join("; ")));
    }
    if confirm != review.policy_version {
        return Err(format!(
            "CONFIRMATION_MISMATCH: the draft's policy version is {}, but {confirm} was confirmed; run 'crane network diff' and confirm the version it shows",
            review.policy_version
        ));
    }
    let previous = active(&state)?;
    if previous
        .as_ref()
        .is_some_and(|active| active.topology == draft)
    {
        return Err("NO_CHANGE: the draft equals the active topology".into());
    }
    let activated = Active {
        format: STORE_FORMAT.into(),
        version: previous.as_ref().map_or(1, |active| active.version + 1),
        policy_version: review.policy_version.clone(),
        topology: draft,
        approved_by: actor(),
        approved_at: now_unix(),
        reason: reason.to_string(),
    };
    let value = serde_json::to_value(&activated).map_err(|error| error.to_string())?;
    crate::governance::state::commit(
        workspace,
        "crane network approve",
        NETWORK_CHANGED,
        json!({"change": "approve", "version": activated.version, "policy_version": activated.policy_version, "changes": review.changes, "reason": reason}),
        move |state, _| {
            state.network = Some(value);
            Ok(())
        },
    )?;
    Ok(activated)
}

/** Disable the network (the rollback of activation): a person with an admin key removes the
 * signed topology; the broker store is left in place for inspection and is unused afterwards
 * Input
    - workspace: &Workspace - repository
    - reason: &str - why
 * Output
    - Result<u64, String> the version that was active
*/
pub(crate) fn disable(workspace: &Workspace, reason: &str) -> Result<u64, String> {
    require_human("crane network disable")?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let state = State::load(workspace)?;
    let previous = active(&state)?.ok_or("NOT_ENABLED: the agent network is not active")?;
    crate::governance::state::commit(
        workspace,
        "crane network disable",
        NETWORK_CHANGED,
        json!({"change": "disable", "version": previous.version, "policy_version": previous.policy_version, "reason": reason}),
        |state, _| {
            state.network = None;
            Ok(())
        },
    )?;
    Ok(previous.version)
}

/** Read the saved layout
 * Input
    - workspace: &Workspace - repository
 * Output
    - Value (an empty object when none was saved)
*/
pub(crate) fn layout(workspace: &Workspace) -> Value {
    std::fs::read_to_string(workspace.file(LAYOUT_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}))
}

/** Save the layout: node positions only, never policy
 * Input
    - workspace: &Workspace - repository
    - layout: &Value - {"nodes": {"ID": {"x": N, "y": N}}, "collapsed": ["fleet:ID"]}
 * Output
    - Result<(), String>
*/
pub(crate) fn save_layout(workspace: &Workspace, layout: &Value) -> Result<(), String> {
    let mut clean = json!({"nodes": {}, "collapsed": []});
    if let Some(nodes) = layout["nodes"].as_object() {
        for (id, place) in nodes {
            if !validate::valid_name(id) {
                return Err(format!("LAYOUT_INVALID: '{id}' is not a node name"));
            }
            let (Some(x), Some(y)) = (place["x"].as_f64(), place["y"].as_f64()) else {
                return Err(format!("LAYOUT_INVALID: '{id}' needs numeric x and y"));
            };
            clean["nodes"][id] = json!({"x": x.round(), "y": y.round()});
        }
    }
    clean["collapsed"] = json!(validate::strings(&layout["collapsed"]));
    let text = serde_json::to_string_pretty(&clean).map_err(|error| error.to_string())? + "\n";
    write_atomic(&workspace.file(LAYOUT_FILE), text.as_bytes())
}
