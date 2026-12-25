// The contract store. Drafts are AgentScript files in .crane/drafts/contracts/ and carry no
// authority: nothing enforces a draft. Approving a draft signs a new version into
// .crane/contracts.json through the existing trust path (an admin key, never an agent), with the
// symbols it resolved at that revision and the digests of its required test files, and marks the
// previous version superseded. Rollback re-activates an older version as a new signed change, so
// history is never rewritten. Exceptions (one rule, a file scope, one revision, an expiry) and
// owner sign-offs (one contract version, one revision) are signed the same way; nothing read from
// code comments, agents, or pull request text can create one.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::model::Contract;
use crate::governance::state::{commit, State, CONTRACTS_FILE};
use crate::governance::workspace::Workspace;
use crate::platform::{actor, now_unix};
use crate::trust::crypto::digest_json;
use crate::trust::require_human;

/** Layout of .crane/contracts.json */
pub(crate) const STORE_FORMAT: &str = "crane.contracts/v1";

/** Folder of contract drafts inside .crane */
pub(crate) const DRAFTS: &str = "drafts/contracts";

/** Audit action of every change of the contract store */
pub(crate) const CONTRACTS_CHANGED_ACTION: &str = "flow.contract.changed";

/** A symbol a version resolved when it was approved
 * Fields
    - name: String - function name
    - file: String - where it was defined
    - line: usize - line
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pinned {
    pub(crate) name: String,
    pub(crate) file: String,
    pub(crate) line: usize,
}

/** One signed version of a contract
 * Fields
    - version: u32 - 1, 2, ...
    - policy_version: String - digest of the compiled contract (what the approver confirmed)
    - source: String - the formatted AgentScript
    - contract: Contract - the compiled contract
    - resolved_at: String - the revision its selectors were resolved at
    - symbols: Vec<Pinned> - the symbols they resolved to
    - test_files: BTreeMap<String, String> - required test files and their digests (a candidate
      that changes one cannot weaken the rule)
    - approved_by: String - actor
    - approved_at: u64 - Unix seconds
    - reason: String - why
    - supersedes: Option<u32> - the version it replaced
    - status: String - active, superseded, rolled_back, or retired
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Version {
    pub(crate) version: u32,
    pub(crate) policy_version: String,
    pub(crate) source: String,
    pub(crate) contract: Contract,
    pub(crate) resolved_at: String,
    pub(crate) symbols: Vec<Pinned>,
    pub(crate) test_files: BTreeMap<String, String>,
    pub(crate) approved_by: String,
    pub(crate) approved_at: u64,
    pub(crate) reason: String,
    pub(crate) supersedes: Option<u32>,
    pub(crate) status: String,
}

/** A contract's versions
 * Fields
    - active: Option<u32> - the enforced version, None when retired
    - versions: Vec<Version> - every version, oldest first
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub(crate) active: Option<u32>,
    pub(crate) versions: Vec<Version>,
}

/** A signed, narrow, time-bound exception
 * Fields
    - id: String - exc_...
    - contract: String - contract
    - rule: String - rule ID
    - scope: String - a glob every witness file must match
    - revision: String - the revision it applies to (a full or abbreviated commit)
    - until: u64 - Unix seconds after which it no longer applies
    - reason: String - why
    - approved_by: String - actor
    - approved_at: u64 - Unix seconds
    - revoked_at: Option<u64> - when it was revoked
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Exception {
    pub(crate) id: String,
    pub(crate) contract: String,
    pub(crate) rule: String,
    pub(crate) scope: String,
    pub(crate) revision: String,
    pub(crate) until: u64,
    pub(crate) reason: String,
    pub(crate) approved_by: String,
    pub(crate) approved_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revoked_at: Option<u64>,
}

/** An owner's sign-off of one revision under one contract version
 * Fields
    - contract: String - contract
    - version: u32 - contract version
    - revision: String - commit
    - signed_by: String - actor
    - signed_at: u64 - Unix seconds
    - reason: String - why
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Signoff {
    pub(crate) contract: String,
    pub(crate) version: u32,
    pub(crate) revision: String,
    pub(crate) signed_by: String,
    pub(crate) signed_at: u64,
    pub(crate) reason: String,
}

/** The content of .crane/contracts.json
 * Fields
    - format: String - STORE_FORMAT
    - contracts: BTreeMap<String, Entry> - contracts by name
    - exceptions: Vec<Exception> - exceptions
    - signoffs: Vec<Signoff> - owner sign-offs
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Store {
    pub(crate) format: String,
    pub(crate) contracts: BTreeMap<String, Entry>,
    #[serde(default)]
    pub(crate) exceptions: Vec<Exception>,
    #[serde(default)]
    pub(crate) signoffs: Vec<Signoff>,
}

impl Store {
    /** Read the store from a JSON value
     * Input
        - value: Option<&Value> - .crane/contracts.json
     * Output
        - Result<Store, String> (an empty store when absent)
    */
    pub(crate) fn from_value(value: Option<&Value>) -> Result<Self, String> {
        match value {
            None => Ok(Self {
                format: STORE_FORMAT.into(),
                ..Self::default()
            }),
            Some(value) => {
                let store: Self = serde_json::from_value(value.clone())
                    .map_err(|error| format!(".crane/{CONTRACTS_FILE} is malformed ({error})"))?;
                if store.format != STORE_FORMAT {
                    return Err(format!(
                        ".crane/{CONTRACTS_FILE} has format '{}', which this Crane does not read",
                        store.format
                    ));
                }
                Ok(store)
            }
        }
    }

    /** Read the store of a loaded state
     * Input
        - state: &State - governance state
     * Output
        - Result<Store, String>
    */
    pub(crate) fn of(state: &State) -> Result<Self, String> {
        Self::from_value(state.contracts.as_ref())
    }

    /** The active version of every contract
     * Input
        - None (uses self)
     * Output
        - Vec<&Version> in name order
    */
    pub(crate) fn active(&self) -> Vec<&Version> {
        self.contracts
            .values()
            .filter_map(|entry| {
                entry.active.and_then(|active| {
                    entry
                        .versions
                        .iter()
                        .find(|version| version.version == active)
                })
            })
            .collect()
    }

    /** The digest of what is enforced: active versions, exceptions, and sign-offs
     * Input
        - None (uses self)
     * Output
        - String ("" when nothing is active)
    */
    pub(crate) fn policy_digest(&self) -> String {
        let active = self
            .active()
            .iter()
            .map(|version| json!({"contract": version.contract.name, "version": version.version, "policy_version": version.policy_version}))
            .collect::<Vec<_>>();
        if active.is_empty() {
            return String::new();
        }
        digest_json(
            "contracts/policy/v1",
            &json!({"active": active, "exceptions": self.exceptions, "signoffs": self.signoffs}),
        )
    }
}

/** The policy version of a compiled contract: what an approver confirms
 * Input
    - contract: &Contract - compiled contract
 * Output
    - String ("cv_" and 16 hexadecimal characters)
*/
pub(crate) fn policy_version(contract: &Contract) -> String {
    let value = serde_json::to_value(contract).unwrap_or(Value::Null);
    format!("cv_{}", &digest_json("contracts/contract/v1", &value)[..16])
}

/** The draft file of a contract
 * Input
    - workspace: &Workspace - repository
    - name: &str - contract name
 * Output
    - PathBuf
*/
pub(crate) fn draft_path(workspace: &Workspace, name: &str) -> PathBuf {
    workspace.file(DRAFTS).join(format!("{name}.contract"))
}

/** Read every draft
 * Input
    - workspace: &Workspace - repository
 * Output
    - Vec<(String, String)> (repository path, text), in name order
*/
pub(crate) fn drafts(workspace: &Workspace) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(workspace.file(DRAFTS)) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "contract")
            {
                if let Ok(text) = fs::read_to_string(&path) {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    out.push((format!(".crane/{DRAFTS}/{name}"), text));
                }
            }
        }
    }
    out.sort();
    out
}

/** Save a draft (no authority until it is approved)
 * Input
    - workspace: &Workspace - repository
    - name: &str - contract name
    - text: &str - AgentScript
 * Output
    - Result<String, String> the repository path written
*/
pub(crate) fn save_draft(workspace: &Workspace, name: &str, text: &str) -> Result<String, String> {
    if !super::syntax::is_name(name) || name.contains('.') {
        return Err(format!("'{name}' is not a contract name"));
    }
    let path = draft_path(workspace, name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::platform::files::write_atomic(&path, text.as_bytes())?;
    Ok(format!(".crane/{DRAFTS}/{name}.contract"))
}

/** Apply a change to the store as one signed governance generation
 * Input
    - workspace: &Workspace - repository
    - command: &str - the command (for the agent refusal)
    - detail: Value - audit detail
    - change: impl FnOnce(&mut Store) -> Result<(), String> - the change
 * Output
    - Result<Store, String> the signed store
*/
fn change(
    workspace: &Workspace,
    command: &str,
    detail: Value,
    change: impl FnOnce(&mut Store) -> Result<(), String>,
) -> Result<Store, String> {
    require_human(command)?;
    let mut result = None;
    commit(
        workspace,
        command,
        CONTRACTS_CHANGED_ACTION,
        detail,
        |state, _| {
            let mut store = Store::of(state)?;
            change(&mut store)?;
            state.contracts =
                Some(serde_json::to_value(&store).map_err(|error| error.to_string())?);
            result = Some(store);
            Ok(())
        },
    )?;
    result.ok_or_else(|| "the store was not changed".into())
}

/** Sign a new version of a contract and make it active (the previous one is superseded)
 * Input
    - workspace: &Workspace - repository
    - version: Version - the new version (its number, status, and supersedes are set here)
 * Output
    - Result<Version, String>
*/
pub(crate) fn approve(workspace: &Workspace, mut version: Version) -> Result<Version, String> {
    let name = version.contract.name.clone();
    let detail = json!({"change": "approve", "contract": name, "policy_version": version.policy_version, "reason": version.reason});
    let mut signed = None;
    change(workspace, "crane flow contract approve", detail, |store| {
        let entry = store.contracts.entry(name.clone()).or_default();
        if let Some(current) = entry.active.and_then(|active| {
            entry
                .versions
                .iter()
                .find(|existing| existing.version == active)
        }) {
            if current.policy_version == version.policy_version {
                return Err(format!(
                    "NO_CHANGE: version {} of {name} already enforces {}",
                    current.version, current.policy_version
                ));
            }
        }
        version.version = u32::try_from(entry.versions.len())
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        version.supersedes = entry.active;
        version.status = "active".into();
        for existing in &mut entry.versions {
            if Some(existing.version) == entry.active {
                existing.status = "superseded".into();
            }
        }
        entry.active = Some(version.version);
        entry.versions.push(version.clone());
        signed = Some(version);
        Ok(())
    })?;
    signed.ok_or_else(|| "not approved".into())
}

/** Re-activate an older version (a new signed change; history is kept)
 * Input
    - workspace: &Workspace - repository
    - name: &str - contract
    - to: u32 - version to activate
    - reason: &str - why
 * Output
    - Result<u32, String> the version now active
*/
pub(crate) fn rollback(
    workspace: &Workspace,
    name: &str,
    to: u32,
    reason: &str,
) -> Result<u32, String> {
    let detail = json!({"change": "rollback", "contract": name, "to": to, "reason": reason});
    change(workspace, "crane flow contract rollback", detail, |store| {
        let entry = store
            .contracts
            .get_mut(name)
            .ok_or_else(|| format!("NOT_FOUND: {name} has no signed versions"))?;
        if !entry.versions.iter().any(|version| version.version == to) {
            return Err(format!("NOT_FOUND: {name} has no version {to}"));
        }
        if entry.active == Some(to) {
            return Err(format!("NO_CHANGE: version {to} is already active"));
        }
        for version in &mut entry.versions {
            if Some(version.version) == entry.active {
                version.status = "rolled_back".into();
            }
            if version.version == to {
                version.status = "active".into();
            }
        }
        entry.active = Some(to);
        Ok(())
    })?;
    Ok(to)
}

/** Stop enforcing a contract (its versions stay as history)
 * Input
    - workspace: &Workspace - repository
    - name: &str - contract
    - reason: &str - why
 * Output
    - Result<(), String>
*/
pub(crate) fn retire(workspace: &Workspace, name: &str, reason: &str) -> Result<(), String> {
    let detail = json!({"change": "retire", "contract": name, "reason": reason});
    change(workspace, "crane flow contract retire", detail, |store| {
        let entry = store
            .contracts
            .get_mut(name)
            .ok_or_else(|| format!("NOT_FOUND: {name} has no signed versions"))?;
        let active = entry
            .active
            .ok_or_else(|| format!("NO_CHANGE: {name} is not active"))?;
        for version in &mut entry.versions {
            if version.version == active {
                version.status = "retired".into();
            }
        }
        entry.active = None;
        Ok(())
    })
    .map(|_| ())
}

/** Turn the feature off: remove the signed store through a signed generation, so the manifest
 * drops its digest and the repository is back to its state before contracts were enabled
 * (versions, exceptions, and sign-offs stay in git history and the audit log)
 * Input
    - workspace: &Workspace - repository
    - reason: &str - why
 * Output
    - Result<usize, String> - how many contracts had signed history; Error "NOT_ENABLED: ..."
      when there is no store, "CONTRACTS_ACTIVE: ..." while a contract is still enforced
*/
pub(crate) fn disable(workspace: &Workspace, reason: &str) -> Result<usize, String> {
    require_human("crane flow contract disable")?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let state = State::load(workspace)?;
    if state.contracts.is_none() {
        return Err("NOT_ENABLED: this repository has no signed flow contracts".into());
    }
    let store = Store::of(&state)?;
    let active = store
        .contracts
        .iter()
        .filter(|(_, entry)| entry.active.is_some())
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    if !active.is_empty() {
        return Err(format!(
            "CONTRACTS_ACTIVE: retire {} first ('crane flow contract retire NAME --reason TEXT')",
            active.join(", ")
        ));
    }
    let count = store.contracts.len();
    commit(
        workspace,
        "crane flow contract disable",
        CONTRACTS_CHANGED_ACTION,
        json!({"change": "disable", "contracts": count, "reason": reason}),
        |state, _| {
            state.contracts = None;
            Ok(())
        },
    )?;
    Ok(count)
}

/** Sign an exception
 * Input
    - workspace: &Workspace - repository
    - exception: Exception - its contract, rule, scope, revision, expiry, and reason (the ID,
      approver, and time are set here)
 * Output
    - Result<Exception, String>
*/
pub(crate) fn except(workspace: &Workspace, mut exception: Exception) -> Result<Exception, String> {
    if exception.reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    if exception.scope.trim().is_empty() || exception.scope == "**" || exception.scope == "*" {
        return Err(
            "SCOPE_TOO_BROAD: an exception covers named files, never the whole repository".into(),
        );
    }
    if exception.revision.len() < 7 {
        return Err(
            "REVISION_REQUIRED: give the commit the exception applies to (at least 7 characters)"
                .into(),
        );
    }
    let now = now_unix();
    if exception.until <= now {
        return Err("EXPIRY_IN_PAST: --until must be in the future".into());
    }
    if exception.until > now + 90 * 86_400 {
        return Err("EXPIRY_TOO_LONG: an exception lasts at most 90 days".into());
    }
    exception.approved_by = actor();
    exception.approved_at = now;
    exception.id = format!(
        "exc_{}",
        &digest_json(
            "contracts/exception/v1",
            &json!([
                exception.contract,
                exception.rule,
                exception.scope,
                exception.revision,
                exception.until,
                now
            ])
        )[..12]
    );
    let detail = json!({"change": "except", "id": exception.id, "contract": exception.contract, "rule": exception.rule, "scope": exception.scope, "revision": exception.revision, "until": exception.until, "reason": exception.reason});
    let signed = exception.clone();
    change(
        workspace,
        "crane flow contract except",
        detail,
        move |store| {
            let entry = store.contracts.get(&exception.contract).ok_or_else(|| {
                format!("NOT_FOUND: {} has no signed versions", exception.contract)
            })?;
            let known = entry.versions.iter().any(|version| {
                version
                    .contract
                    .rules
                    .iter()
                    .any(|rule| rule.id == exception.rule)
            });
            if !known {
                return Err(format!(
                    "NOT_FOUND: {} has no rule {}",
                    exception.contract, exception.rule
                ));
            }
            store.exceptions.push(exception);
            Ok(())
        },
    )?;
    Ok(signed)
}

/** Revoke an exception
 * Input
    - workspace: &Workspace - repository
    - id: &str - exception ID
    - reason: &str - why
 * Output
    - Result<(), String>
*/
pub(crate) fn revoke(workspace: &Workspace, id: &str, reason: &str) -> Result<(), String> {
    let detail = json!({"change": "revoke_exception", "id": id, "reason": reason});
    change(
        workspace,
        "crane flow contract exception revoke",
        detail,
        |store| {
            let exception = store
                .exceptions
                .iter_mut()
                .find(|exception| exception.id == id)
                .ok_or_else(|| format!("NOT_FOUND: no exception {id}"))?;
            if exception.revoked_at.is_some() {
                return Err(format!("NO_CHANGE: {id} is already revoked"));
            }
            exception.revoked_at = Some(now_unix());
            Ok(())
        },
    )
    .map(|_| ())
}

/** Sign an owner's sign-off of a revision
 * Input
    - workspace: &Workspace - repository
    - contract: &str - contract
    - revision: &str - commit
    - reason: &str - why
 * Output
    - Result<Signoff, String>
*/
pub(crate) fn signoff(
    workspace: &Workspace,
    contract: &str,
    revision: &str,
    reason: &str,
) -> Result<Signoff, String> {
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let mut signed = None;
    let detail =
        json!({"change": "signoff", "contract": contract, "revision": revision, "reason": reason});
    change(workspace, "crane flow contract signoff", detail, |store| {
        let entry = store
            .contracts
            .get(contract)
            .ok_or_else(|| format!("NOT_FOUND: {contract} has no signed versions"))?;
        let version = entry
            .active
            .ok_or_else(|| format!("NOT_ACTIVE: {contract} is not active"))?;
        let record = Signoff {
            contract: contract.into(),
            version,
            revision: revision.into(),
            signed_by: actor(),
            signed_at: now_unix(),
            reason: reason.into(),
        };
        store.signoffs.push(record.clone());
        signed = Some(record);
        Ok(())
    })?;
    signed.ok_or_else(|| "not signed".into())
}
