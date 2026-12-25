// Session administration: admission, status, renewal, pause, resume, revocation, expiry, and
// close of session leases. Leases live in this machine's trust directory (outside the repository,
// outside every worker, and refused to agents by the hooks' protected paths), each signed with the
// installation key, under a monotonic generation counter: a revoked, replaced, or resumed lease's
// old generation never becomes valid again, and neither do approvals or worker grants issued under
// it. Admission checks the signed policy (trusted signer, integrity, an active version), the
// requested mode against the minimum, and every requested ceiling against the policy's; nothing is
// clamped silently. Each later use re-evaluates the lease against the current policy (retired:
// stop; changed: the stricter of the two applies) and against its own state and expiry.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::evidence::Recorder;
use super::model::{covers, intersect_globs, Baseline, Lease, LeaseState, Mode, Policy, SCHEMA};
use super::policy::{Store, Version};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::platform::files::{write_atomic, Lock};
use crate::platform::{actor, git, now_unix};
use crate::trust::crypto::{digest, digest_json, verify_signature};
use crate::trust::require_human;

/** Signature domain of a lease */
const LEASE_DOMAIN: &str = "protection/lease/v1";

/** Environment variable naming the lease a process works under (set by 'crane session run') */
pub(crate) const SESSION_ENV: &str = "CRANE_SESSION";

/** The protection directory of a repository on this machine
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<PathBuf, String>
*/
pub(crate) fn dir(workspace: &Workspace) -> Result<PathBuf, String> {
    Ok(workspace.trust()?.runtime().join("protection"))
}

/** What a person asks for when starting a session
 * Fields
    - agent: String - adapter
    - task: String - task ID
    - mode: Option<Mode> - None: the policy's minimum
    - minutes: u64 - time limit (seconds are rounded into it; see seconds)
    - seconds: Option<u64> - an exact time limit in seconds (short demo and test leases)
    - operations: Option<u64> - budget, None: the policy's maximum
    - effects: Option<Vec<String>> - None: the policy's
    - scopes: Option<Vec<String>> - task write scopes, None: the policy's
    - network: Option<Vec<String>> - destinations, None: none
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Request {
    pub(crate) agent: String,
    pub(crate) task: String,
    pub(crate) mode: Option<Mode>,
    pub(crate) minutes: u64,
    pub(crate) seconds: Option<u64>,
    pub(crate) operations: Option<u64>,
    pub(crate) effects: Option<Vec<String>>,
    pub(crate) scopes: Option<Vec<String>>,
    pub(crate) network: Option<Vec<String>>,
}

/** A lease as it applies now
 * Fields
    - lease: Lease - the lease (state brought up to date)
    - policy: Policy - the policy that applies (the stricter of admission and current)
    - version: Version - the current signed version
    - notes: Vec<String> - why the effective limits differ from the lease
*/
#[derive(Debug, Clone)]
pub(crate) struct Effective {
    pub(crate) lease: Lease,
    pub(crate) policy: Policy,
    pub(crate) version: Version,
    pub(crate) notes: Vec<String>,
}

/** Digest a file's bytes
 * Input
    - bytes: &[u8] - content
 * Output
    - String
*/
pub(crate) fn file_digest(bytes: &[u8]) -> String {
    digest("protection/file/v1", &[bytes])[..32].to_string()
}

/** The worktree's starting state: HEAD and every file that already differs from it
 * Input
    - root: &Path - worktree
 * Output
    - Result<Baseline, String>
*/
pub(crate) fn baseline(root: &Path) -> Result<Baseline, String> {
    let head = git::head(root)?;
    let dirty = git::changed_files(root)?
        .into_iter()
        .filter(|path| !path.starts_with(".crane/"))
        .map(|path| {
            let state = fs::read(root.join(&path))
                .map_or_else(|_| "missing".to_string(), |bytes| file_digest(&bytes));
            (path, state)
        })
        .collect::<BTreeMap<_, _>>();
    let digest = digest_json(
        "protection/baseline/v1",
        &json!({"head": head, "dirty": dirty}),
    )[..32]
        .to_string();
    Ok(Baseline {
        head,
        dirty,
        digest,
    })
}

/** The signed policy that applies, or why none does
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
 * Output
    - Result<Option<(Store, Version)>, String> - None when the feature is not enabled; Error
      "POLICY_UNVERIFIED: ..." when the signed state does not verify, "POLICY_RETIRED: ..." when no
      version is active
*/
pub(crate) fn active_policy(
    workspace: &Workspace,
    state: &State,
) -> Result<Option<(Store, Version)>, String> {
    let Some(store) = Store::of(state)? else {
        return Ok(None);
    };
    let trust = workspace.trust()?;
    let blocking = crate::governance::state::integrity(workspace, state, &trust)
        .into_iter()
        .filter(crate::governance::Finding::blocking)
        .map(|finding| finding.code)
        .collect::<Vec<_>>();
    if !blocking.is_empty() {
        return Err(format!(
            "POLICY_UNVERIFIED: the signed governance state does not verify ({}); run 'crane validate'",
            blocking.join(", ")
        ));
    }
    let version = store
        .current()
        .cloned()
        .ok_or("POLICY_RETIRED: the session protection policy was retired; an owner approves a new version with 'crane session policy approve'")?;
    Ok(Some((store, version)))
}

/** The leases of a repository on this machine
 * Fields
    - dir: PathBuf - protection directory
*/
pub(crate) struct Leases {
    pub(crate) dir: PathBuf,
}

impl Leases {
    /** Open the lease store
     * Input
        - workspace: &Workspace - repository
     * Output
        - Result<Leases, String>
    */
    pub(crate) fn open(workspace: &Workspace) -> Result<Self, String> {
        Ok(Self {
            dir: dir(workspace)?,
        })
    }

    /** The lock serializing every change of leases
     * Input
        - None (uses self)
     * Output
        - Result<Lock, String>
    */
    pub(crate) fn lock(&self) -> Result<Lock, String> {
        Lock::acquire(&self.dir.join("leases.lock"))
    }

    /** Take the next generation (call under the lock)
     * Input
        - None (uses self)
     * Output
        - Result<u64, String>
    */
    pub(crate) fn next_generation(&self) -> Result<u64, String> {
        let path = self.dir.join("generation");
        let current = fs::read_to_string(&path)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let next = current + 1;
        write_atomic(&path, format!("{next}\n").as_bytes())?;
        Ok(next)
    }

    /** Path of a lease file
     * Input
        - id: &str - ses_...
     * Output
        - PathBuf
    */
    fn path(&self, id: &str) -> PathBuf {
        self.dir.join("leases").join(format!("{id}.json"))
    }

    /** Read a lease, checking its signature
     * Input
        - id: &str - ses_...
     * Output
        - Result<Lease, String> - Error "SESSION_UNKNOWN: ..." or "LEASE_TAMPERED: ..."
    */
    pub(crate) fn get(&self, id: &str) -> Result<Lease, String> {
        if !id.starts_with("ses_") || id.contains(['/', '\\', '.']) {
            return Err(format!("SESSION_UNKNOWN: '{id}' is not a session ID"));
        }
        let text = fs::read_to_string(self.path(id))
            .map_err(|_| format!("SESSION_UNKNOWN: no session {id} on this machine"))?;
        let lease: Lease = serde_json::from_str(&text)
            .map_err(|error| format!("LEASE_TAMPERED: {id} is malformed ({error})"))?;
        if !signature_valid(&lease) {
            return Err(format!(
                "LEASE_TAMPERED: {id} was changed outside Crane (its signature does not verify); revoke it and start a new session"
            ));
        }
        Ok(lease)
    }

    /** Write a lease, signing it
     * Input
        - lease: &mut Lease - the lease (signature set here)
     * Output
        - Result<(), String>
    */
    pub(crate) fn save(&self, lease: &mut Lease) -> Result<(), String> {
        sign(lease)?;
        let text = serde_json::to_string_pretty(lease).map_err(|error| error.to_string())?;
        write_atomic(&self.path(&lease.id), text.as_bytes())
    }

    /** Every lease, newest first
     * Input
        - None (uses self)
     * Output
        - Vec<Lease> - unreadable or tampered files are left out (status reports them)
    */
    pub(crate) fn list(&self) -> Vec<Lease> {
        let mut leases = fs::read_dir(self.dir.join("leases"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                name.strip_suffix(".json").and_then(|id| self.get(id).ok())
            })
            .collect::<Vec<_>>();
        leases.sort_by_key(|lease| std::cmp::Reverse(lease.generation));
        leases
    }

    /** Lease files whose signature does not verify
     * Input
        - None (uses self)
     * Output
        - Vec<String> - their IDs
    */
    pub(crate) fn tampered(&self) -> Vec<String> {
        fs::read_dir(self.dir.join("leases"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                let id = name.strip_suffix(".json")?.to_string();
                matches!(self.get(&id), Err(error) if error.starts_with("LEASE_TAMPERED"))
                    .then_some(id)
            })
            .collect()
    }

    /** Change a lease under the lock, re-reading it first
     * Input
        - id: &str - ses_...
        - change: impl FnOnce(&mut Lease, &Leases) -> Result<(), String> - the change
     * Output
        - Result<Lease, String>
    */
    pub(crate) fn update(
        &self,
        id: &str,
        change: impl FnOnce(&mut Lease, &Leases) -> Result<(), String>,
    ) -> Result<Lease, String> {
        let _lock = self.lock()?;
        let mut lease = self.get(id)?;
        change(&mut lease, self)?;
        self.save(&mut lease)?;
        Ok(lease)
    }
}

/** The canonical bytes a lease signature covers
 * Input
    - lease: &Lease - lease
 * Output
    - Result<String, String>
*/
fn signed_bytes(lease: &Lease) -> Result<String, String> {
    let mut value = serde_json::to_value(lease).map_err(|error| error.to_string())?;
    if let Some(object) = value.as_object_mut() {
        object.remove("signature");
    }
    Ok(digest_json(LEASE_DOMAIN, &value))
}

/** Sign a lease with this machine's installation key
 * Input
    - lease: &mut Lease - lease
 * Output
    - Result<(), String>
*/
fn sign(lease: &mut Lease) -> Result<(), String> {
    let key = crate::trust::installation_key()?;
    let bytes = signed_bytes(lease)?;
    lease.signature = format!(
        "{}:{}",
        key.public_hex(),
        key.sign(LEASE_DOMAIN, bytes.as_bytes())
    );
    Ok(())
}

/** Whether a lease's signature holds and was made by this machine's key
 * Input
    - lease: &Lease - lease
 * Output
    - bool
*/
fn signature_valid(lease: &Lease) -> bool {
    let Some((key, signature)) = lease.signature.split_once(':') else {
        return false;
    };
    let Ok(own) = crate::trust::installation_key() else {
        return false;
    };
    key == own.public_hex()
        && signed_bytes(lease).is_ok_and(|bytes| {
            verify_signature(key, LEASE_DOMAIN, bytes.as_bytes(), signature).is_ok()
        })
}

/** The canonical worktree path of a workspace
 * Input
    - workspace: &Workspace - repository
 * Output
    - String
*/
pub(crate) fn worktree(workspace: &Workspace) -> String {
    git::canonical_lenient(&workspace.root)
        .to_string_lossy()
        .replace('\\', "/")
}

/** Admit a session: check the person, the signed policy, the mode, and every ceiling, record the
 * admission, and write the lease under a new generation (an older lease of the same agent and
 * worktree is replaced)
 * Input
    - workspace: &Workspace - repository
    - request: &Request - what is asked for
 * Output
    - Result<Lease, String> - Error "CODE: message" when refused
*/
pub(crate) fn admit(workspace: &Workspace, request: &Request) -> Result<Lease, String> {
    require_human("crane session start")?;
    let state = State::load(workspace)?;
    let (_, version) = active_policy(workspace, &state)?.ok_or(
        "NOT_ENABLED: this repository has no session protection policy; an owner starts one with 'crane session policy init' and approves it",
    )?;
    let policy = &version.policy;
    if request.task.trim().is_empty() {
        return Err("TASK_REQUIRED: give --task ID".into());
    }
    if !policy.agents.contains(&request.agent) {
        return Err(format!(
            "AGENT_NOT_ALLOWED: the policy admits {} but not {}",
            policy.agents.join(", "),
            request.agent
        ));
    }
    let mode = request.mode.unwrap_or(policy.minimum_mode);
    if mode < policy.minimum_mode {
        return Err(format!(
            "MODE_BELOW_MINIMUM: the policy's minimum mode is {}; a session cannot run in {}",
            policy.minimum_mode.name(),
            mode.name()
        ));
    }
    if mode == Mode::Isolated {
        let health = super::sandbox::health(&dir(workspace)?);
        if !health.healthy {
            return Err(format!(
                "ISOLATION_UNAVAILABLE: {}; {}",
                health.reason, health.remediation
            ));
        }
    }
    let seconds = request.seconds.unwrap_or(request.minutes * 60);
    if seconds == 0 {
        return Err("TTL_REQUIRED: give --ttl (such as 2h or 30m)".into());
    }
    if seconds > policy.max_minutes * 60 {
        return Err(format!(
            "TTL_EXCEEDS_POLICY: the policy allows at most {} minutes",
            policy.max_minutes
        ));
    }
    let operations = request.operations.unwrap_or(policy.max_operations);
    if operations > policy.max_operations {
        return Err(format!(
            "BUDGET_EXCEEDS_POLICY: the policy allows at most {} operations",
            policy.max_operations
        ));
    }
    let effects = request
        .effects
        .clone()
        .unwrap_or_else(|| policy.effects.clone());
    if let Some(effect) = effects
        .iter()
        .find(|effect| !policy.effects.contains(effect))
    {
        return Err(format!(
            "EFFECT_NOT_ALLOWED: the policy does not allow '{effect}' operations"
        ));
    }
    let scopes = request
        .scopes
        .clone()
        .unwrap_or_else(|| policy.write_scopes.clone());
    if let Some(scope) = scopes
        .iter()
        .find(|scope| !policy.write_scopes.iter().any(|outer| covers(outer, scope)))
    {
        return Err(format!(
            "SCOPE_EXCEEDS_POLICY: '{scope}' is outside the policy's write scopes ({})",
            policy.write_scopes.join(", ")
        ));
    }
    let network = request.network.clone().unwrap_or_default();
    if let Some(host) = network.iter().find(|host| !policy.network.contains(host)) {
        return Err(format!(
            "NETWORK_NOT_ALLOWED: the policy does not allow reaching '{host}'"
        ));
    }
    let mut approvals = Vec::new();
    if policy.execute == super::model::Gate::Approval {
        approvals.push("execute".to_string());
    }
    if policy.unknown_tools == super::model::Gate::Approval {
        approvals.push("other".to_string());
    }
    let leases = Leases::open(workspace)?;
    let recorder = Recorder::open(&leases.dir);
    let trust = workspace.trust()?;
    let signer = state
        .registry
        .manifest
        .as_ref()
        .map(|manifest| manifest.public_key.clone())
        .unwrap_or_default();
    let policy_digest = state
        .registry
        .manifest
        .as_ref()
        .map(|manifest| manifest.head[..32].to_string())
        .unwrap_or_default();
    let now = now_unix();
    let base = baseline(&workspace.root)?;
    let _lock = leases.lock()?;
    let generation = leases.next_generation()?;
    let id = format!(
        "ses_{}",
        &digest(
            "protection/session/v1",
            &[
                workspace.repository_id.as_bytes(),
                &generation.to_be_bytes(),
                &now.to_be_bytes(),
                &crate::trust::crypto::random_bytes(8)?
            ]
        )[..20]
    );
    let mut lease = Lease {
        schema: SCHEMA.into(),
        id: id.clone(),
        generation,
        state: LeaseState::Active,
        state_reason: None,
        actor: actor(),
        agent: request.agent.clone(),
        provider_instance: None,
        repository_id: workspace.repository_id.clone(),
        worktree: worktree(workspace),
        baseline: base,
        task: request.task.clone(),
        policy_version: version.policy_version.clone(),
        policy_digest,
        mode,
        created_at: now,
        expires_at: now + seconds,
        operations_max: operations,
        operations_used: 0,
        effects,
        write_scopes: scopes,
        network,
        approvals,
        admission: json!({
            "integrity": "verified",
            "signer": signer,
            "trusted_keys": trust.trusted_public_keys().map(|keys| keys.len()).unwrap_or(0),
            "policy_version": version.policy_version,
            "policy_number": version.version,
            "minimum_mode": policy.minimum_mode,
            "max_minutes": policy.max_minutes,
            "max_operations": policy.max_operations,
            "evidence": policy.evidence,
            "governance_generation": state.generation(),
        }),
        coverage_lost: Vec::new(),
        reconcile: Vec::new(),
        closed_at: None,
        assessment: None,
        signature: String::new(),
    };
    // Durable evidence first: with mandatory evidence, no session starts without it
    let admitted = recorder.record(
        &lease.actor,
        "session.admitted",
        json!({"session": id, "generation": generation, "agent": lease.agent, "task": lease.task, "mode": mode,
            "policy_version": lease.policy_version, "expires_at": lease.expires_at, "baseline": lease.baseline.digest,
            "scopes": lease.write_scopes, "key": format!("admit:{id}")}),
    );
    if let Err(error) = admitted {
        if policy.evidence == "mandatory" {
            return Err(error);
        }
        lease
            .coverage_lost
            .push("EVIDENCE_UNAVAILABLE at admission".into());
    }
    for mut older in leases.list().into_iter().filter(|older| {
        older.agent == lease.agent && older.worktree == lease.worktree && !older.state.ended()
    }) {
        older.state = LeaseState::Replaced;
        older.state_reason = Some(format!("replaced by {id}"));
        leases.save(&mut older)?;
        let _ = recorder.record(
            &lease.actor,
            "session.replaced",
            json!({"session": older.id, "generation": older.generation, "by": id}),
        );
    }
    leases.save(&mut lease)?;
    Ok(lease)
}

/** Bring a lease up to date and work out what applies now: its own state and expiry, then the
 * current signed policy (retired: stop; changed: the stricter limits of the two)
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
    - lease: Lease - lease
 * Output
    - Result<Effective, String> - Error "CODE: message" when nothing may run under it
*/
pub(crate) fn effective(
    workspace: &Workspace,
    state: &State,
    mut lease: Lease,
) -> Result<Effective, String> {
    if lease.state == LeaseState::Active && now_unix() >= lease.expires_at {
        let leases = Leases::open(workspace)?;
        lease = leases.update(&lease.id, |lease, _| {
            if lease.state == LeaseState::Active {
                lease.state = LeaseState::Expired;
                lease.state_reason = Some("its time limit passed".into());
            }
            Ok(())
        })?;
        let _ = Recorder::open(&leases.dir).record("crane", "session.expired", json!({"session": lease.id, "generation": lease.generation, "key": format!("expire:{}", lease.id)}));
    }
    match lease.state {
        LeaseState::Active => {}
        LeaseState::Paused => {
            return Err(format!(
                "SESSION_PAUSED: {} is paused; a person resumes it with 'crane session resume {}'",
                lease.id, lease.id
            ))
        }
        LeaseState::Revoked => {
            return Err(format!(
                "SESSION_REVOKED: {} was revoked ({})",
                lease.id,
                lease.state_reason.clone().unwrap_or_default()
            ))
        }
        LeaseState::Expired => {
            return Err(format!(
                "SESSION_EXPIRED: {} expired; start a new session with 'crane session start'",
                lease.id
            ))
        }
        LeaseState::Replaced => {
            return Err(format!(
                "SESSION_REPLACED: {} was replaced ({})",
                lease.id,
                lease.state_reason.clone().unwrap_or_default()
            ))
        }
        LeaseState::Closed => return Err(format!("SESSION_CLOSED: {} is closed", lease.id)),
    }
    let (store, version) = active_policy(workspace, state)?
        .ok_or("POLICY_RETIRED: the session protection policy was removed from this repository")?;
    let admitted = store.find(&lease.policy_version).ok_or_else(|| {
        format!(
            "POLICY_RETIRED: {} is not a signed policy version of this repository",
            lease.policy_version
        )
    })?;
    if admitted.status == "retired" {
        return Err(format!(
            "POLICY_RETIRED: {} was retired",
            lease.policy_version
        ));
    }
    let mut notes = Vec::new();
    let mut policy = admitted.policy.clone();
    if version.policy_version != lease.policy_version {
        // A newer version never widens a running lease; its stricter ceilings apply now
        let current = &version.policy;
        notes.push(format!(
            "POLICY_CHANGED: {} replaced {}; the stricter limits apply",
            version.policy_version, lease.policy_version
        ));
        policy.minimum_mode = policy.minimum_mode.max(current.minimum_mode);
        policy.max_minutes = policy.max_minutes.min(current.max_minutes);
        policy.max_operations = policy.max_operations.min(current.max_operations);
        policy.agents.retain(|agent| current.agents.contains(agent));
        policy
            .effects
            .retain(|effect| current.effects.contains(effect));
        policy.write_scopes = intersect_globs(&policy.write_scopes, &current.write_scopes);
        policy.network.retain(|host| current.network.contains(host));
        let strict = |a: super::model::Gate, b: super::model::Gate| {
            let rank = |gate: super::model::Gate| match gate {
                super::model::Gate::Allow => 0,
                super::model::Gate::Approval => 1,
                super::model::Gate::Deny => 2,
            };
            if rank(a) >= rank(b) {
                a
            } else {
                b
            }
        };
        policy.execute = strict(policy.execute, current.execute);
        policy.unknown_tools = strict(policy.unknown_tools, current.unknown_tools);
        if current.opaque == super::model::Opaque::Deny {
            policy.opaque = super::model::Opaque::Deny;
        }
        if current.evidence == "mandatory" {
            policy.evidence = "mandatory".into();
        }
        if lease.mode < policy.minimum_mode {
            return Err(format!(
                "MODE_BELOW_MINIMUM: the policy now requires {} at least; start a new session in that mode",
                policy.minimum_mode.name()
            ));
        }
        if !policy.agents.contains(&lease.agent) {
            return Err(format!(
                "AGENT_NOT_ALLOWED: the current policy no longer admits {}",
                lease.agent
            ));
        }
        let deadline = lease.created_at + policy.max_minutes * 60;
        if now_unix() >= deadline {
            return Err(format!(
                "SESSION_EXPIRED: the current policy allows {} minutes, which have passed",
                policy.max_minutes
            ));
        }
    }
    lease
        .effects
        .retain(|effect| policy.effects.contains(effect));
    lease.write_scopes = intersect_globs(&lease.write_scopes, &policy.write_scopes);
    lease.network.retain(|host| policy.network.contains(host));
    lease.operations_max = lease.operations_max.min(policy.max_operations);
    Ok(Effective {
        lease,
        policy,
        version,
        notes,
    })
}

/** Find the lease a hook call works under: the one CRANE_SESSION names, otherwise the newest
 * lease of this agent in this worktree that has not ended (a paused or expired one is returned so
 * the call is refused with its reason)
 * Input
    - workspace: &Workspace - repository
    - agent: &str - adapter name
 * Output
    - Result<Option<Lease>, String>
*/
pub(crate) fn for_agent(workspace: &Workspace, agent: &str) -> Result<Option<Lease>, String> {
    let leases = Leases::open(workspace)?;
    if let Ok(id) = std::env::var(SESSION_ENV) {
        if !id.trim().is_empty() {
            return leases.get(id.trim()).map(Some);
        }
    }
    let here = worktree(workspace);
    // One pass over the lease files (each signature is checked once). A lease of this agent and
    // worktree whose signature fails is named, never skipped: skipping it would turn tampering into
    // "no session"
    let mut found: Option<Lease> = None;
    for entry in fs::read_dir(leases.dir.join("leases"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        match leases.get(id) {
            Ok(lease) => {
                let candidate = lease.worktree == here
                    && lease.agent == agent
                    && !matches!(lease.state, LeaseState::Replaced | LeaseState::Closed);
                if candidate
                    && found
                        .as_ref()
                        .is_none_or(|best| lease.generation > best.generation)
                {
                    found = Some(lease);
                }
            }
            Err(error) if error.starts_with("LEASE_TAMPERED") => {
                let claimed: Value =
                    serde_json::from_str(&fs::read_to_string(entry.path()).unwrap_or_default())
                        .unwrap_or(Value::Null);
                if claimed["worktree"] == json!(here) && claimed["agent"] == json!(agent) {
                    return Err(format!("LEASE_TAMPERED: the lease {id} was changed outside Crane; a person revokes it and starts a new session"));
                }
            }
            Err(_) => {}
        }
    }
    Ok(found)
}

/** Change a lease's state as a person (pause, resume, revoke, renew), with evidence. Resuming and
 * revoking take a new generation, so approvals and worker grants of the old one stop working
 * Input
    - workspace: &Workspace - repository
    - id: &str - ses_...
    - verb: &str - pause, resume, revoke, or renew
    - reason: &str - why
    - seconds: Option<u64> - renew: the new time limit from now
 * Output
    - Result<Lease, String>
*/
pub(crate) fn control(
    workspace: &Workspace,
    id: &str,
    verb: &str,
    reason: &str,
    seconds: Option<u64>,
) -> Result<Lease, String> {
    require_human(&format!("crane session {verb}"))?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    let state = State::load(workspace)?;
    let leases = Leases::open(workspace)?;
    let recorder = Recorder::open(&leases.dir);
    let who = actor();
    let lease = leases.update(id, |lease, leases| {
        match verb {
            "pause" => {
                if lease.state != LeaseState::Active {
                    return Err(format!("NOT_ACTIVE: {id} is {}", lease.state.name()));
                }
                lease.state = LeaseState::Paused;
            }
            "resume" => {
                if lease.state != LeaseState::Paused {
                    return Err(format!("NOT_PAUSED: {id} is {}", lease.state.name()));
                }
                if now_unix() >= lease.expires_at {
                    return Err(format!("SESSION_EXPIRED: {id} expired while paused; start a new session"));
                }
                lease.state = LeaseState::Active;
                lease.generation = leases.next_generation()?;
            }
            "revoke" => {
                if lease.state.ended() {
                    return Err(format!("NOT_ACTIVE: {id} is already {}", lease.state.name()));
                }
                lease.state = LeaseState::Revoked;
                // Burn a generation: anything issued under the old one is invalid everywhere
                leases.next_generation()?;
            }
            "renew" => {
                if lease.state != LeaseState::Active {
                    return Err(format!("NOT_ACTIVE: {id} is {}; renewal does not revive a session", lease.state.name()));
                }
                let seconds = seconds.ok_or("TTL_REQUIRED: give --ttl")?;
                let (_, version) = active_policy(workspace, &state)?.ok_or("POLICY_RETIRED: no policy")?;
                if seconds > version.policy.max_minutes * 60 {
                    return Err(format!("TTL_EXCEEDS_POLICY: the policy allows at most {} minutes", version.policy.max_minutes));
                }
                if lease.policy_version != version.policy_version {
                    return Err(format!("POLICY_CHANGED: the policy is now {}; start a new session to work under it", version.policy_version));
                }
                lease.expires_at = now_unix() + seconds;
            }
            other => return Err(format!("unknown session control '{other}'")),
        }
        lease.state_reason = Some(format!("{verb}: {reason}"));
        Ok(())
    })?;
    let _ = recorder.record(&who, &format!("session.{}", match verb { "pause" => "paused", "resume" => "resumed", "revoke" => "revoked", _ => "renewed" }),
        json!({"session": id, "generation": lease.generation, "reason": reason, "expires_at": lease.expires_at}));
    if verb == "revoke" {
        // Contain: a running isolated worker sees the revocation and stops (sandbox::run polls)
        let _ = super::sandbox::signal_stop(&leases.dir, id);
    }
    Ok(lease)
}

/** A lease as the person and the surfaces see it
 * Input
    - lease: &Lease - lease
 * Output
    - Value
*/
pub(crate) fn view(lease: &Lease) -> Value {
    let now = now_unix();
    json!({
        "id": lease.id, "generation": lease.generation, "state": lease.state.name(), "state_reason": lease.state_reason,
        "actor": lease.actor, "agent": lease.agent, "task": lease.task, "mode": lease.mode,
        "policy_version": lease.policy_version, "created_at": lease.created_at, "expires_at": lease.expires_at,
        "remaining_seconds": lease.expires_at.saturating_sub(now),
        "operations": {"used": lease.operations_used, "max": lease.operations_max},
        "effects": lease.effects, "write_scopes": lease.write_scopes, "network": lease.network, "approvals": lease.approvals,
        "baseline": {"head": lease.baseline.head, "dirty": lease.baseline.dirty.len(), "digest": lease.baseline.digest},
        "coverage_lost": lease.coverage_lost, "reconcile": lease.reconcile,
        "closed_at": lease.closed_at, "assessment": lease.assessment,
    })
}
