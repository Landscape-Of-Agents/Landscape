// The signed session protection policy, .crane/protection.json. A draft
// (.crane/drafts/protection.json) carries no authority. 'crane session policy approve' signs it
// through the existing trust path (an admin key, a person, the policy version typed back), and the
// previous version becomes superseded. Retiring leaves no active version, so every lease admitted
// under it stops; a retired version is never reactivated by accident: approving the same content
// again needs --reactivate. 'disable' removes the store through a signed generation once nothing is
// active, so the repository is back where it was before the feature was enabled.

use std::fs;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::model::Policy;
use crate::governance::state::{commit, State, PROTECTION_FILE};
use crate::governance::workspace::Workspace;
use crate::platform::{actor, now_unix};
use crate::trust::crypto::digest_json;
use crate::trust::require_human;

/** Layout of .crane/protection.json */
pub(crate) const STORE_FORMAT: &str = "crane.protection.policy/v1";

/** The draft inside .crane */
pub(crate) const DRAFT: &str = "drafts/protection.json";

/** Audit action of every change of the policy store */
pub(crate) const PROTECTION_CHANGED_ACTION: &str = "session.policy.changed";

/** One signed version of the policy
 * Fields
    - version: u32 - 1, 2, ...
    - policy_version: String - pv_... digest of the policy (what the approver confirmed)
    - policy: Policy - the policy
    - status: String - active, superseded, or retired
    - approved_by: String - actor
    - approved_at: u64 - Unix seconds
    - reason: String - why
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Version {
    pub(crate) version: u32,
    pub(crate) policy_version: String,
    pub(crate) policy: Policy,
    pub(crate) status: String,
    pub(crate) approved_by: String,
    pub(crate) approved_at: u64,
    pub(crate) reason: String,
}

/** The signed store
 * Fields
    - format: String - STORE_FORMAT
    - active: Option<u32> - the enforced version, None when retired
    - versions: Vec<Version> - every version ever signed
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Store {
    pub(crate) format: String,
    pub(crate) active: Option<u32>,
    pub(crate) versions: Vec<Version>,
}

impl Store {
    /** Read the store from the governance state
     * Input
        - state: &State - loaded state
     * Output
        - Result<Option<Store>, String> - None when the feature is not enabled
    */
    pub(crate) fn of(state: &State) -> Result<Option<Self>, String> {
        Self::from_value(state.protection.as_ref())
    }

    /** Read the store from a JSON value
     * Input
        - value: Option<&Value> - .crane/protection.json
     * Output
        - Result<Option<Store>, String>
    */
    pub(crate) fn from_value(value: Option<&Value>) -> Result<Option<Self>, String> {
        value
            .map(|value| {
                serde_json::from_value(value.clone()).map_err(|error| {
                    format!("STORE_MALFORMED: .crane/{PROTECTION_FILE} is malformed ({error})")
                })
            })
            .transpose()
    }

    /** The active version
     * Input
        - None (uses self)
     * Output
        - Option<&Version>
    */
    pub(crate) fn current(&self) -> Option<&Version> {
        let active = self.active?;
        self.versions
            .iter()
            .find(|version| version.version == active)
    }

    /** Find a version by its policy version
     * Input
        - policy_version: &str - pv_...
     * Output
        - Option<&Version>
    */
    pub(crate) fn find(&self, policy_version: &str) -> Option<&Version> {
        self.versions
            .iter()
            .find(|version| version.policy_version == policy_version)
    }
}

/** The policy version of a policy: a digest the approver types back
 * Input
    - policy: &Policy - policy
 * Output
    - String - pv_ and 16 hex characters
*/
pub(crate) fn policy_version(policy: &Policy) -> String {
    let value = serde_json::to_value(policy).unwrap_or(Value::Null);
    format!("pv_{}", &digest_json("protection/policy/v1", &value)[..16])
}

/** Read the draft
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<Policy, String> - Error "NO_DRAFT: ..." when there is none
*/
pub(crate) fn draft(workspace: &Workspace) -> Result<Policy, String> {
    let path = workspace.file(DRAFT);
    let text = fs::read_to_string(&path).map_err(|_| {
        format!(
            "NO_DRAFT: .crane/{DRAFT} does not exist; run 'crane session policy init' to start one"
        )
    })?;
    serde_json::from_str(&text)
        .map_err(|error| format!("DRAFT_MALFORMED: .crane/{DRAFT} is not a valid policy ({error})"))
}

/** Write a draft (no authority), starting from the active policy or the defaults
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
    - force: bool - overwrite an existing draft
 * Output
    - Result<(String, Policy), String> - the draft path and its policy
*/
pub(crate) fn init(
    workspace: &Workspace,
    state: &State,
    force: bool,
) -> Result<(String, Policy), String> {
    let path = workspace.file(DRAFT);
    if path.exists() && !force {
        return Err(format!(
            "DRAFT_EXISTS: .crane/{DRAFT} already exists; edit it, or pass --force to start over"
        ));
    }
    let policy = Store::of(state)?
        .and_then(|store| store.current().map(|version| version.policy.clone()))
        .unwrap_or_default();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(&policy).map_err(|error| error.to_string())?;
    crate::platform::files::write_atomic(&path, format!("{text}\n").as_bytes())?;
    Ok((format!(".crane/{DRAFT}"), policy))
}

/** What approving the draft would change
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
 * Output
    - Result<Value, String> - {policy_version, active, changes: [{field, from, to, effect}], problems}
*/
pub(crate) fn diff(workspace: &Workspace, state: &State) -> Result<Value, String> {
    let policy = draft(workspace)?;
    let store = Store::of(state)?;
    let current = store.as_ref().and_then(|store| store.current().cloned());
    let before = current
        .as_ref()
        .map(|version| serde_json::to_value(&version.policy).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    let after = serde_json::to_value(&policy).map_err(|error| error.to_string())?;
    let mut changes = Vec::new();
    if let Some(fields) = after.as_object() {
        for (field, to) in fields {
            let from = before.get(field).cloned().unwrap_or(Value::Null);
            if &from != to {
                changes.push(json!({
                    "field": field, "from": from, "to": to,
                    "effect": effect(field, &from, to),
                }));
            }
        }
    }
    let version = policy_version(&policy);
    let retired = store
        .as_ref()
        .and_then(|store| store.find(&version))
        .filter(|found| found.status == "retired")
        .map(|found| found.version);
    Ok(json!({
        "policy_version": version,
        "active": current.map(|version| json!({"version": version.version, "policy_version": version.policy_version})),
        "changes": changes,
        "problems": policy.problems(),
        "retired_match": retired,
    }))
}

/** Whether a field change widens or narrows what sessions may do
 * Input
    - field: &str - policy field
    - from: &Value - before (Null when there was no policy)
    - to: &Value - after
 * Output
    - &'static str - "wider", "narrower", "new", or "changed"
*/
fn effect(field: &str, from: &Value, to: &Value) -> &'static str {
    if from.is_null() {
        return "new";
    }
    let rank = |value: &Value| match value.as_str() {
        Some("observe") | Some("allow") => 0,
        Some("enforce") | Some("approval") | Some("isolate") | Some("best_effort") => 1,
        Some("isolated") | Some("deny") | Some("mandatory") => 2,
        _ => 1,
    };
    match field {
        "max_minutes" | "max_operations" | "approval_minutes" => {
            if to.as_u64() > from.as_u64() {
                "wider"
            } else {
                "narrower"
            }
        }
        "minimum_mode" | "execute" | "opaque" | "unknown_tools" | "evidence" => {
            if rank(to) < rank(from) {
                "wider"
            } else {
                "narrower"
            }
        }
        "agents" | "effects" | "write_scopes" | "network" => {
            let set = |value: &Value| {
                value
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<std::collections::BTreeSet<_>>()
                    })
                    .unwrap_or_default()
            };
            if set(to).is_subset(&set(from)) {
                "narrower"
            } else {
                "wider"
            }
        }
        _ => "changed",
    }
}

/** Sign the draft as the new active version: a person with an admin key, confirming the policy
 * version 'diff' showed
 * Input
    - workspace: &Workspace - repository
    - confirm: &str - the policy version typed back
    - reason: &str - why
    - reactivate: bool - approving the content of a retired version is intended
 * Output
    - Result<Version, String> - Error "CODE: message" when refused
*/
pub(crate) fn approve(
    workspace: &Workspace,
    confirm: &str,
    reason: &str,
    reactivate: bool,
) -> Result<Version, String> {
    require_human("crane session policy approve")?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let policy = draft(workspace)?;
    let problems = policy.problems();
    if !problems.is_empty() {
        return Err(format!("POLICY_INVALID: {}", problems.join("; ")));
    }
    let version_id = policy_version(&policy);
    if confirm != version_id {
        return Err(format!(
            "CONFIRMATION_MISMATCH: the draft's policy version is {version_id}; run 'crane session policy diff' and confirm that"
        ));
    }
    let state = State::load(workspace)?;
    let store = Store::of(&state)?.unwrap_or_else(|| Store {
        format: STORE_FORMAT.into(),
        ..Store::default()
    });
    if store
        .current()
        .is_some_and(|current| current.policy_version == version_id)
    {
        return Err(format!(
            "NO_CHANGE: {version_id} is already the active policy"
        ));
    }
    if let Some(retired) = store
        .find(&version_id)
        .filter(|found| found.status == "retired")
    {
        if !reactivate {
            return Err(format!(
                "RETIRED_POLICY: {version_id} is version {} and was retired; a retired policy is never reactivated silently, pass --reactivate to sign it again as a new version",
                retired.version
            ));
        }
    }
    let mut result = None;
    commit(
        workspace,
        "crane session policy approve",
        PROTECTION_CHANGED_ACTION,
        json!({"change": "approve", "policy_version": version_id, "reason": reason, "reactivate": reactivate}),
        |state, _| {
            let mut store = Store::of(state)?.unwrap_or_else(|| Store {
                format: STORE_FORMAT.into(),
                ..Store::default()
            });
            for version in &mut store.versions {
                if version.status == "active" {
                    version.status = "superseded".into();
                }
            }
            let number = store
                .versions
                .iter()
                .map(|version| version.version)
                .max()
                .unwrap_or(0)
                + 1;
            let version = Version {
                version: number,
                policy_version: version_id.clone(),
                policy: policy.clone(),
                status: "active".into(),
                approved_by: actor(),
                approved_at: now_unix(),
                reason: reason.into(),
            };
            store.versions.push(version.clone());
            store.active = Some(number);
            state.protection =
                Some(serde_json::to_value(&store).map_err(|error| error.to_string())?);
            result = Some(version);
            Ok(())
        },
    )?;
    result.ok_or_else(|| "the policy was not signed".into())
}

/** Retire the active version: every lease admitted under it stops, and no new session is admitted
 * Input
    - workspace: &Workspace - repository
    - reason: &str - why
 * Output
    - Result<String, String> - the retired policy version
*/
pub(crate) fn retire(workspace: &Workspace, reason: &str) -> Result<String, String> {
    require_human("crane session policy retire")?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let state = State::load(workspace)?;
    let store = Store::of(&state)?
        .ok_or("NOT_ENABLED: this repository has no session protection policy")?;
    let current = store
        .current()
        .ok_or("NO_CHANGE: no policy version is active")?
        .policy_version
        .clone();
    commit(
        workspace,
        "crane session policy retire",
        PROTECTION_CHANGED_ACTION,
        json!({"change": "retire", "policy_version": current, "reason": reason}),
        |state, _| {
            let mut store = Store::of(state)?.ok_or("NOT_ENABLED: no policy")?;
            for version in &mut store.versions {
                if version.status == "active" {
                    version.status = "retired".into();
                }
            }
            store.active = None;
            state.protection =
                Some(serde_json::to_value(&store).map_err(|error| error.to_string())?);
            Ok(())
        },
    )?;
    Ok(current)
}

/** Turn the feature off: remove the signed store through a signed generation once nothing is
 * active (versions stay in git history and the audit log)
 * Input
    - workspace: &Workspace - repository
    - reason: &str - why
 * Output
    - Result<usize, String> - how many versions the store had
*/
pub(crate) fn disable(workspace: &Workspace, reason: &str) -> Result<usize, String> {
    require_human("crane session policy disable")?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let state = State::load(workspace)?;
    let store = Store::of(&state)?
        .ok_or("NOT_ENABLED: this repository has no session protection policy")?;
    if let Some(current) = store.current() {
        return Err(format!(
            "POLICY_ACTIVE: retire {} first ('crane session policy retire --reason TEXT')",
            current.policy_version
        ));
    }
    let count = store.versions.len();
    commit(
        workspace,
        "crane session policy disable",
        PROTECTION_CHANGED_ACTION,
        json!({"change": "disable", "versions": count, "reason": reason}),
        |state, _| {
            state.protection = None;
            Ok(())
        },
    )?;
    Ok(count)
}
