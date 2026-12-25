// The governance state and its signed manifest. Every Crane command that changes governance (init, checkpoint, protect, target, defaults, policy moves, context bindings) goes through commit(), which verifies the current state first, applies the change, appends an audit entry, and signs a new manifest whose generation is one higher. The manifest covers the registry records, checkpoints, configuration, context bindings, and audit chain by digest, and this machine's rollback anchor (in the trust directory) records the latest generation seen, so modification, deletion, rollback, and forks of .crane are all detected by integrity().

use std::fs;
use std::io::ErrorKind;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::admins;
use super::audit::{self, Entry};
use super::checkpoints::CheckpointLog;
use super::config::Config;
use super::context::Bindings;
use super::workspace::Workspace;
use super::{Finding, Severity};
use crate::platform::files::{append_line, read_lines, write_atomic, Lock};
use crate::platform::{actor, git, io_error, now_unix};
use crate::selection::registry::{parse_map, render_map, Record, REGISTRY_FORMAT};
use crate::trust::crypto::{digest_json, verify_signature, SigningIdentity};
use crate::trust::{require_human, TrustStore};

/** Digest and signature domain of the manifest */
const MANIFEST_DOMAIN: &str = "registry/manifest/v1";

/** The signed manifest heading .crane/registry.json
 * Fields
    - format: u64 - registry layout version
    - repository_id: String - repository identity digest
    - public_key: String - Ed25519 public key that signed this generation
    - generation: u64 - incremented by every governance change
    - previous_head: String - head of the previous generation
    - records_digest: String - digest of every record's id and record digest
    - checkpoints_digest: String - digest of .crane/checkpoints.json
    - config_digest: String - digest of .crane/config.json
    - context_digest: String - digest of .crane/context.json
    - audit_head: String - head of .crane/audit.jsonl
    - governance_digest: String - digest of .crane/governance.yaml (zones, flows, context packs);
      empty in manifests signed before it was covered, so their heads still verify
    - skills_digest: String - digest of .crane/skills.json (the shared skill store); empty while
      there is no store, so manifests without one keep their heads
    - bricks_digest: String - digest of .crane/bricks.json (the signed Brick store); empty while
      there is no store, so manifests without one keep their heads
    - flows_digest: String - digest of .crane/flows.json (the signed flow knowledge: traces,
      context, priority, people, tests, watcher limits, models); empty while there is none
    - anchors_digest: String - digest of .crane/anchors.json (the reviewed semantic anchors);
      empty while there is none, so manifests signed before anchors keep their heads
    - network_digest: String - digest of .crane/network.json (the signed agent network topology);
      empty while there is none, so manifests signed before the network keep their heads
    - contracts_digest: String - digest of .crane/contracts.json (the signed flow contracts, their
      versions, exceptions, and sign-offs); empty while there is none, so older manifests keep
      their heads
    - protection_digest: String - digest of .crane/protection.json (the signed session protection
      policy: minimum mode, ceilings, tools, scopes, isolation limits, and its version history);
      empty while there is none, so older manifests keep their heads
    - updated_at: u64 - Unix seconds
    - updated_by: String - actor
    - head: String - SHA-512 of this manifest without head and signature
    - signature: String - Ed25519 signature over head
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub(crate) format: u64,
    pub(crate) repository_id: String,
    pub(crate) public_key: String,
    pub(crate) generation: u64,
    pub(crate) previous_head: String,
    pub(crate) records_digest: String,
    pub(crate) checkpoints_digest: String,
    pub(crate) config_digest: String,
    pub(crate) context_digest: String,
    pub(crate) audit_head: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) governance_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) skills_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) bricks_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) flows_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) anchors_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) network_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) contracts_digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) protection_digest: String,
    pub(crate) updated_at: u64,
    pub(crate) updated_by: String,
    pub(crate) head: String,
    pub(crate) signature: String,
}

impl Manifest {
    /** Compute the manifest head from every field but head and signature
     * Input
        - None (uses self)
     * Output
        - String of 128 hex characters
    */
    fn compute_head(&self) -> String {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(object) = value.as_object_mut() {
            object.remove("head");
            object.remove("signature");
        }
        digest_json(MANIFEST_DOMAIN, &value)
    }
}

/** The content of .crane/registry.json
 * Fields
    - manifest: Option<Manifest> - signed manifest, None before init completes
    - selections: Vec<Record> - selection records
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RegistryFile {
    pub(crate) manifest: Option<Manifest>,
    pub(crate) selections: Vec<Record>,
}

/** Everything the manifest covers, loaded from .crane
 * Fields
    - config: Config - .crane/config.json
    - checkpoints: CheckpointLog - .crane/checkpoints.json
    - context: Bindings - .crane/context.json
    - registry: RegistryFile - .crane/registry.json
    - audit: Vec<Entry> - .crane/audit.jsonl
    - governance_digest: String - digest of .crane/governance.yaml as it is now
    - governance_present: bool - .crane/governance.yaml exists
    - skills: Option<Value> - .crane/skills.json (the shared skill store), None when absent
    - skills_digest: String - its digest ("" when absent, "unreadable" when malformed)
    - bricks: Option<Value> - .crane/bricks.json (the signed Brick store), None when absent
    - bricks_digest: String - its digest ("" when absent, "unreadable" when malformed)
    - flows: Option<Value> - .crane/flows.json (the signed flow knowledge), None when absent
    - flows_digest: String - its digest ("" when absent, "unreadable" when malformed)
    - anchors: Option<Value> - .crane/anchors.json (the reviewed semantic anchors), None when absent
    - anchors_digest: String - its digest ("" when absent, "unreadable" when malformed)
    - network: Option<Value> - .crane/network.json (the signed agent network), None when absent
    - network_digest: String - its digest ("" when absent, "unreadable" when malformed)
    - contracts: Option<Value> - .crane/contracts.json (the signed flow contracts), None when absent
    - contracts_digest: String - its digest ("" when absent, "unreadable" when malformed)
    - protection: Option<Value> - .crane/protection.json (the signed session protection policy),
      None when absent
    - protection_digest: String - its digest ("" when absent, "unreadable" when malformed)
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    pub(crate) config: Config,
    pub(crate) checkpoints: CheckpointLog,
    pub(crate) context: Bindings,
    pub(crate) registry: RegistryFile,
    pub(crate) audit: Vec<Entry>,
    pub(crate) governance_digest: String,
    pub(crate) governance_present: bool,
    pub(crate) skills: Option<Value>,
    pub(crate) skills_digest: String,
    pub(crate) bricks: Option<Value>,
    pub(crate) bricks_digest: String,
    pub(crate) flows: Option<Value>,
    pub(crate) flows_digest: String,
    pub(crate) anchors: Option<Value>,
    pub(crate) anchors_digest: String,
    pub(crate) network: Option<Value>,
    pub(crate) network_digest: String,
    pub(crate) contracts: Option<Value>,
    pub(crate) contracts_digest: String,
    pub(crate) protection: Option<Value>,
    pub(crate) protection_digest: String,
}

/** File of the shared skill store inside .crane */
pub(crate) const SKILLS_FILE: &str = "skills.json";

/** Finding code of a .crane/skills.json that differs from the signed manifest */
pub(crate) const SKILLS_CHANGED: &str = "skills_store_changed";

/** File of the signed Brick store inside .crane */
pub(crate) const BRICKS_FILE: &str = "bricks.json";

/** Finding code of a .crane/bricks.json that differs from the signed manifest */
pub(crate) const BRICKS_CHANGED: &str = "bricks_store_changed";

/** File of the signed flow knowledge inside .crane */
pub(crate) const FLOWS_FILE: &str = "flows.json";

/** Finding code of a .crane/flows.json that differs from the signed manifest */
pub(crate) const FLOWS_CHANGED: &str = "flows_store_changed";

/** File of the reviewed semantic anchors inside .crane */
pub(crate) const ANCHORS_FILE: &str = "anchors.json";

/** Finding code of a .crane/anchors.json that differs from the signed manifest */
pub(crate) const ANCHORS_CHANGED: &str = "anchors_store_changed";

/** File of the signed agent network topology inside .crane */
pub(crate) const NETWORK_FILE: &str = "network.json";

/** Finding code of a .crane/network.json that differs from the signed manifest */
pub(crate) const NETWORK_CHANGED: &str = "network_store_changed";

/** File of the signed flow contracts inside .crane */
pub(crate) const CONTRACTS_FILE: &str = "contracts.json";

/** Finding code of a .crane/contracts.json that differs from the signed manifest */
pub(crate) const CONTRACTS_CHANGED: &str = "contracts_store_changed";

/** Digest the signed flow contracts
 * Input
    - contracts: Option<&Value> - the store
 * Output
    - String, "" when there is no store
*/
pub(crate) fn contracts_digest(contracts: Option<&Value>) -> String {
    contracts.map_or_else(String::new, |value| {
        digest_json("contracts/store/v1", value)
    })
}

/** File of the signed session protection policy inside .crane */
pub(crate) const PROTECTION_FILE: &str = "protection.json";

/** Finding code of a .crane/protection.json that differs from the signed manifest */
pub(crate) const PROTECTION_CHANGED: &str = "protection_store_changed";

/** Digest the signed session protection policy
 * Input
    - protection: Option<&Value> - the store
 * Output
    - String, "" when there is no store
*/
pub(crate) fn protection_digest(protection: Option<&Value>) -> String {
    protection.map_or_else(String::new, |value| {
        digest_json("protection/store/v1", value)
    })
}

/** Digest the signed agent network topology
 * Input
    - network: Option<&Value> - the store
 * Output
    - String, "" when there is no store
*/
pub(crate) fn network_digest(network: Option<&Value>) -> String {
    network.map_or_else(String::new, |value| digest_json("network/store/v1", value))
}

/** Digest the reviewed semantic anchors
 * Input
    - anchors: Option<&Value> - the store
 * Output
    - String, "" when there is no store
*/
pub(crate) fn anchors_digest(anchors: Option<&Value>) -> String {
    anchors.map_or_else(String::new, |value| digest_json("anchors/store/v1", value))
}

/** Digest the signed flow knowledge
 * Input
    - flows: Option<&Value> - the store
 * Output
    - String, "" when there is no store
*/
pub(crate) fn flows_digest(flows: Option<&Value>) -> String {
    flows.map_or_else(String::new, |value| digest_json("flows/store/v1", value))
}

/** Digest the signed Brick store
 * Input
    - bricks: Option<&Value> - the store
 * Output
    - String, "" when there is no store
*/
pub(crate) fn bricks_digest(bricks: Option<&Value>) -> String {
    bricks.map_or_else(String::new, |value| digest_json("bricks/store/v1", value))
}

/** Read an optional JSON store of .crane and digest it
 * Input
    - workspace: &Workspace - repository
    - name: &str - file name inside .crane
    - digest: fn(Option<&Value>) -> String - the store's digest
 * Output
    - Result<(Option<Value>, String), String> - the store (Null when malformed) and its digest
      ("" when absent, "unreadable" when malformed, never equal to a signed digest)
    - Error if the file exists but cannot be read
*/
fn read_store(
    workspace: &Workspace,
    name: &str,
    digest: fn(Option<&Value>) -> String,
) -> Result<(Option<Value>, String), String> {
    match fs::read_to_string(workspace.file(name)) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value) => {
                let digest = digest(Some(&value));
                Ok((Some(value), digest))
            }
            Err(_) => Ok((Some(Value::Null), "unreadable".to_string())),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((None, String::new())),
        Err(error) => Err(format!("could not read .crane/{name}: {error}")),
    }
}

/** Digest the shared skill store
 * Input
    - skills: Option<&Value> - the store
 * Output
    - String, "" when there is no store
*/
pub(crate) fn skills_digest(skills: Option<&Value>) -> String {
    skills.map_or_else(String::new, |value| digest_json("skills/store/v1", value))
}

/** Audit action of 'crane governance sign', the only change allowed to sign over an edited
 * .crane/governance.yaml */
pub(crate) const GOVERNANCE_SIGNED: &str = "governance.signed";

/** Audit action of 'crane repo rebind': the state is checked against the identity it was signed
 * for (the old remote) and signed again for the new one */
pub(crate) const REPOSITORY_REBOUND: &str = "repository.rebound";

/** Finding code of a .crane/governance.yaml that differs from the signed manifest */
pub(crate) const GOVERNANCE_CHANGED: &str = "governance_yaml_changed";

/** Digest .crane/governance.yaml by its meaning (the parsed zones, flows, and context packs), so
 * comments, formatting, and line endings do not matter but every rule does
 * Input
    - workspace: &Workspace - repository
 * Output
    - String digest; "unreadable" when the file cannot be read or parsed (never equal to a
      signed digest)
*/
fn governance_digest(workspace: &Workspace) -> String {
    super::zones::load(workspace)
        .ok()
        .and_then(|governance| serde_json::to_value(governance).ok())
        .map_or_else(
            || "unreadable".into(),
            |value| digest_json("governance/zones/v1", &value),
        )
}

/** Read and parse a JSON file of .crane, using the default value when the file is missing
 * Input
    - workspace: &Workspace - repository
    - name: &str - file name inside .crane
 * Output
    - Result<T, String>
    - Error if the file exists but cannot be read or parsed
*/
fn read_json<T: for<'de> Deserialize<'de> + Default>(
    workspace: &Workspace,
    name: &str,
) -> Result<T, String> {
    match fs::read_to_string(workspace.file(name)) {
        Ok(text) if has_conflict_markers(&text) => Err(conflicted(name)),
        Ok(text) => serde_json::from_str(&text).map_err(|error| {
            format!(".crane/{name} is malformed ({error}); it may have been tampered with")
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(format!("could not read .crane/{name}: {error}")),
    }
}

/** Report whether text contains Git merge conflict markers
 * Input
    - text: &str - file content
 * Output
    - bool
*/
fn has_conflict_markers(text: &str) -> bool {
    text.lines()
        .any(|line| line.starts_with("<<<<<<< ") || line.starts_with(">>>>>>> "))
}

/** Explain how to resolve a merge conflict in .crane: two admins changed the rules on different
 * branches, so each side has its own signed generation and only one can be kept
 * Input
    - name: &str - file name inside .crane
 * Output
    - String
*/
fn conflicted(name: &str) -> String {
    format!(
        ".crane/{name} has unresolved merge conflicts: two admins changed the rules on different branches. Keep one side for the whole directory ('git checkout --theirs .crane' or '--ours'), commit, run 'crane init' to accept that signed state, then re-apply your change with crane so it is signed again"
    )
}

impl State {
    /** Load the governance state from .crane
     * Input
        - workspace: &Workspace - repository
     * Output
        - Result<State, String>
        - Error if a file is unreadable or malformed
    */
    pub(crate) fn load(workspace: &Workspace) -> Result<Self, String> {
        for name in ["audit.jsonl", "map"] {
            if fs::read_to_string(workspace.file(name))
                .is_ok_and(|text| has_conflict_markers(&text))
            {
                return Err(conflicted(name));
            }
        }
        let audit = read_lines(&workspace.file("audit.jsonl"))?
            .into_iter()
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|error| format!(".crane/audit.jsonl has a malformed entry ({error})"))
            })
            .collect::<Result<Vec<Entry>, String>>()?;
        let (skills, skills_digest) = read_store(workspace, SKILLS_FILE, self::skills_digest)?;
        let (bricks, bricks_digest) = read_store(workspace, BRICKS_FILE, self::bricks_digest)?;
        let (flows, flows_digest) = read_store(workspace, FLOWS_FILE, self::flows_digest)?;
        let (anchors, anchors_digest) = read_store(workspace, ANCHORS_FILE, self::anchors_digest)?;
        let (network, network_digest) = read_store(workspace, NETWORK_FILE, self::network_digest)?;
        let (contracts, contracts_digest) =
            read_store(workspace, CONTRACTS_FILE, self::contracts_digest)?;
        let (protection, protection_digest) =
            read_store(workspace, PROTECTION_FILE, self::protection_digest)?;
        Ok(Self {
            config: read_json(workspace, "config.json")?,
            checkpoints: read_json(workspace, "checkpoints.json")?,
            context: read_json(workspace, "context.json")?,
            registry: read_json(workspace, "registry.json")?,
            audit,
            governance_digest: governance_digest(workspace),
            governance_present: workspace.file(super::zones::FILE).exists(),
            skills,
            skills_digest,
            bricks,
            bricks_digest,
            flows,
            flows_digest,
            anchors,
            anchors_digest,
            network,
            network_digest,
            contracts,
            contracts_digest,
            protection,
            protection_digest,
        })
    }

    /** Find a selection record by identifier
     * Input
        - id: &str - selection identifier
     * Output
        - Option<&Record>
    */
    pub(crate) fn record(&self, id: &str) -> Option<&Record> {
        self.registry
            .selections
            .iter()
            .find(|record| record.id == id)
    }

    /** Return the registry generation, 0 before init
     * Input
        - None (uses self)
     * Output
        - u64
    */
    pub(crate) fn generation(&self) -> u64 {
        self.registry
            .manifest
            .as_ref()
            .map_or(0, |manifest| manifest.generation)
    }

    /** Compute the digests the manifest covers
     * Input
        - None (uses self)
     * Output
        - [String; 5] records, checkpoints, config, context digests and the audit head
    */
    pub(crate) fn covered(&self) -> [String; 5] {
        let mut records = self
            .registry
            .selections
            .iter()
            .map(|record| json!([record.id, record.record_digest]))
            .collect::<Vec<_>>();
        records.sort_by_key(|pair| pair[0].as_str().unwrap_or_default().to_string());
        [
            digest_json("registry/records/v1", &Value::Array(records)),
            digest_json(
                "governance/checkpoints/v1",
                &serde_json::to_value(&self.checkpoints).unwrap_or(Value::Null),
            ),
            digest_json(
                "governance/config/v1",
                &serde_json::to_value(&self.config).unwrap_or(Value::Null),
            ),
            digest_json(
                "governance/context/v1",
                &serde_json::to_value(&self.context).unwrap_or(Value::Null),
            ),
            audit::head(&self.audit),
        ]
    }
}

/** Build a critical integrity finding
 * Input
    - code: &str - machine-readable code
    - message: String - explanation
 * Output
    - Finding
*/
fn critical(code: &str, message: String) -> Finding {
    Finding::new(code, Severity::Critical, message)
}

/** Verify the governance state against its signed manifest, the trusted keys, and this machine's
 * rollback anchor: manifest presence, repository binding, trusted signer, head and signature,
 * the digests of every covered file, every record, the map, the checkpoint and audit chains,
 * checkpoint commits, and rollback or fork against the anchor
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
    - trust: &TrustStore - trust directory
 * Output
    - Vec<Finding>, empty when everything verifies (an informational finding is added the first
      time this machine sees the repository)
*/
pub(crate) fn integrity(workspace: &Workspace, state: &State, trust: &TrustStore) -> Vec<Finding> {
    let mut findings = Vec::new();
    let Some(manifest) = &state.registry.manifest else {
        findings.push(critical(
            "registry_missing",
            ".crane/registry.json has no signed manifest (deleted, replaced, or never initialized); run 'crane init'".into(),
        ));
        return findings;
    };
    if manifest.repository_id != workspace.repository_id {
        findings.push(critical(
            "registry_wrong_repository",
            "the registry is bound to another repository (copied .crane or changed origin remote)"
                .into(),
        ));
    }
    let pinned = match trust.trusted_public_keys() {
        Ok(keys) => keys,
        Err(error) => {
            findings.push(critical("trust_unavailable", error));
            return findings;
        }
    };
    let short = |key: &str| key[..key.len().min(16)].to_string();
    // With an admin list, the signers are the owner and the admins, trusted through the owner
    let mut keys = pinned.clone();
    let mut verified_epoch = None;
    if let Some(statement) = &state.config.admins {
        let remembered = admins::remembered_epoch(trust);
        if !pinned.contains(&statement.owner) {
            findings.push(critical(
                "untrusted_owner",
                format!(
                    "this machine does not trust the repository owner's key ({}...); run 'crane init' to review its fingerprint and trust it",
                    short(&statement.owner)
                ),
            ));
        } else if let Err(error) = statement.verify(&workspace.repository_id) {
            findings.push(critical("admins_tampered", error));
        } else if statement.epoch < remembered {
            findings.push(critical(
                "admins_rollback",
                format!(
                    "the admin list was rolled back to version {} after this machine verified version {remembered} (a removed admin may have restored an old list)",
                    statement.epoch
                ),
            ));
        } else {
            keys = statement.keys();
            verified_epoch = Some(statement.epoch);
        }
    }
    if pinned.is_empty() {
        findings.push(critical(
            "no_trusted_key",
            "this machine holds no trusted key for the repository, so signatures cannot be verified; run 'crane init' to review the owner's key fingerprint and trust it (or set CRANE_TRUSTED_PUBLIC_KEYS on CI)".into(),
        ));
    } else if !keys.contains(&manifest.public_key) {
        findings.push(critical(
            "untrusted_signer",
            format!(
                "the registry is signed by a key that is not trusted or not an admin ({}...); run 'crane init' to review it",
                short(&manifest.public_key)
            ),
        ));
    }
    if manifest.compute_head() != manifest.head {
        findings.push(critical(
            "manifest_tampered",
            "the registry manifest was modified after signing".into(),
        ));
    } else if verify_signature(
        &manifest.public_key,
        MANIFEST_DOMAIN,
        manifest.head.as_bytes(),
        &manifest.signature,
    )
    .is_err()
    {
        findings.push(critical(
            "manifest_signature_invalid",
            "the registry manifest signature does not verify".into(),
        ));
    }
    let covered = state.covered();
    for ((name, expected), actual) in [
        ("registry selections", &manifest.records_digest),
        (".crane/checkpoints.json", &manifest.checkpoints_digest),
        (".crane/config.json", &manifest.config_digest),
        (".crane/context.json", &manifest.context_digest),
        (".crane/audit.jsonl", &manifest.audit_head),
    ]
    .into_iter()
    .zip(covered.iter())
    {
        if expected != actual {
            findings.push(critical(
                "governance_file_tampered",
                format!("{name} changed outside Crane (digest does not match the signed manifest)"),
            ));
        }
    }
    if manifest.governance_digest.is_empty() {
        if state.governance_present {
            findings.push(Finding::new(
                "governance_yaml_unsigned",
                Severity::Medium,
                ".crane/governance.yaml (zones and flows) is not covered by the signed manifest yet; an admin can run 'crane governance sign' to protect it".into(),
            ));
        }
    } else if manifest.governance_digest != state.governance_digest {
        findings.push(critical(
            GOVERNANCE_CHANGED,
            ".crane/governance.yaml (zones and flows) changed since it was signed; if an admin made the change, run 'crane governance sign', otherwise restore it with 'git checkout .crane/governance.yaml'".into(),
        ));
    }
    if manifest.skills_digest.is_empty() {
        if state.skills.is_some() {
            findings.push(critical(
                SKILLS_CHANGED,
                format!(".crane/{SKILLS_FILE} (the shared skill store) is not covered by the signed manifest; it is written only by 'crane capability publish|deprecate|revoke', so restore it with 'git checkout .crane/{SKILLS_FILE}' or remove it"),
            ));
        }
    } else if manifest.skills_digest != state.skills_digest {
        findings.push(critical(
            SKILLS_CHANGED,
            format!(".crane/{SKILLS_FILE} (the shared skill store) changed since it was signed; restore it with 'git checkout .crane/{SKILLS_FILE}'"),
        ));
    }
    if manifest.bricks_digest.is_empty() {
        if state.bricks.is_some() {
            findings.push(critical(
                BRICKS_CHANGED,
                format!(".crane/{BRICKS_FILE} (the Brick store) is not covered by the signed manifest; it is written only by 'crane brick activate|attach|detach|revoke|...', so restore it with 'git checkout .crane/{BRICKS_FILE}' or remove it"),
            ));
        }
    } else if manifest.bricks_digest != state.bricks_digest {
        findings.push(critical(
            BRICKS_CHANGED,
            format!(".crane/{BRICKS_FILE} (the Brick store) changed since it was signed; restore it with 'git checkout .crane/{BRICKS_FILE}'"),
        ));
    }
    if manifest.flows_digest.is_empty() {
        if state.flows.is_some() {
            findings.push(critical(
                FLOWS_CHANGED,
                format!(".crane/{FLOWS_FILE} (the flow knowledge) is not covered by the signed manifest; it is written only by 'crane flow approve|context|priority|person|test|limit|models', so restore it with 'git checkout .crane/{FLOWS_FILE}' or remove it"),
            ));
        }
    } else if manifest.flows_digest != state.flows_digest {
        findings.push(critical(
            FLOWS_CHANGED,
            format!(".crane/{FLOWS_FILE} (the flow knowledge) changed since it was signed; restore it with 'git checkout .crane/{FLOWS_FILE}'"),
        ));
    }
    if manifest.anchors_digest.is_empty() {
        if state.anchors.is_some() {
            findings.push(critical(
                ANCHORS_CHANGED,
                format!(".crane/{ANCHORS_FILE} (the reviewed anchors) is not covered by the signed manifest; it is written only by 'crane anchor review|rebind|retire', so restore it with 'git checkout .crane/{ANCHORS_FILE}' or remove it"),
            ));
        }
    } else if manifest.anchors_digest != state.anchors_digest {
        findings.push(critical(
            ANCHORS_CHANGED,
            format!(".crane/{ANCHORS_FILE} (the reviewed anchors) changed since it was signed; restore it with 'git checkout .crane/{ANCHORS_FILE}'"),
        ));
    }
    if manifest.network_digest.is_empty() {
        if state.network.is_some() {
            findings.push(critical(
                NETWORK_CHANGED,
                format!(".crane/{NETWORK_FILE} (the agent network) is not covered by the signed manifest; it is written only by 'crane network approve', so restore it with 'git checkout .crane/{NETWORK_FILE}' or remove it"),
            ));
        }
    } else if manifest.network_digest != state.network_digest {
        findings.push(critical(
            NETWORK_CHANGED,
            format!(".crane/{NETWORK_FILE} (the agent network) changed since it was signed; restore it with 'git checkout .crane/{NETWORK_FILE}'"),
        ));
    }
    if manifest.contracts_digest.is_empty() {
        if state.contracts.is_some() {
            findings.push(critical(
                CONTRACTS_CHANGED,
                format!(".crane/{CONTRACTS_FILE} (the flow contracts) is not covered by the signed manifest; it is written only by 'crane flow contract approve|rollback|retire|except|signoff', so restore it with 'git checkout .crane/{CONTRACTS_FILE}' or remove it"),
            ));
        }
    } else if manifest.contracts_digest != state.contracts_digest {
        findings.push(critical(
            CONTRACTS_CHANGED,
            format!(".crane/{CONTRACTS_FILE} (the flow contracts) changed since it was signed; restore it with 'git checkout .crane/{CONTRACTS_FILE}'"),
        ));
    }
    if manifest.protection_digest.is_empty() {
        if state.protection.is_some() {
            findings.push(critical(
                PROTECTION_CHANGED,
                format!(".crane/{PROTECTION_FILE} (the session protection policy) is not covered by the signed manifest; it is written only by 'crane session policy approve|disable', so restore it with 'git checkout .crane/{PROTECTION_FILE}' or remove it"),
            ));
        }
    } else if manifest.protection_digest != state.protection_digest {
        findings.push(critical(
            PROTECTION_CHANGED,
            format!(".crane/{PROTECTION_FILE} (the session protection policy) changed since it was signed; restore it with 'git checkout .crane/{PROTECTION_FILE}'"),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for record in &state.registry.selections {
        if !seen.insert(record.id.as_str()) {
            findings.push(
                critical(
                    "selection_duplicated",
                    format!("selection {} appears twice in the registry", record.id),
                )
                .with_selection(&record.id),
            );
        }
        if let Err(error) = record.verify(&workspace.repository_id, &keys) {
            findings.push(critical("selection_record_invalid", error).with_selection(&record.id));
        }
    }
    match fs::read_to_string(workspace.file("map")) {
        Err(_) => findings.push(critical("map_missing", ".crane/map is missing".into())),
        Ok(text) => match parse_map(&text) {
            Err(error) => findings.push(critical("map_tampered", error)),
            Ok(mut pairs) => {
                pairs.sort();
                let mut expected = state
                    .registry
                    .selections
                    .iter()
                    .map(|record| (record.id.clone(), record.origin.binding_digest.clone()))
                    .collect::<Vec<_>>();
                expected.sort();
                if pairs != expected {
                    findings.push(critical(
                        "map_tampered",
                        ".crane/map does not match the signed registry (identifier or digest changed, added, or removed)".into(),
                    ));
                }
            }
        },
    }
    if let Err(error) = state.checkpoints.verify_chain() {
        findings.push(critical("checkpoints_tampered", error));
    }
    // Checkpoint commits already seen locally are remembered in the trust directory, so a hook
    // does not start Git for each checkpoint on every tool call
    let known_file = trust.repo_dir.join("known-commits");
    let known = fs::read_to_string(&known_file).unwrap_or_default();
    for checkpoint in &state.checkpoints.checkpoints {
        if known.lines().any(|line| line == checkpoint.commit) {
            continue;
        }
        if git::commit_exists(&workspace.root, &checkpoint.commit) {
            let _ = append_line(&known_file, &checkpoint.commit);
            crate::platform::notes::note(
                "CHECKPOINT_COMMIT_CHECKED",
                json!({"result": "VERIFIED_AND_REMEMBERED", "checkpoint": checkpoint.name, "commit": checkpoint.commit}),
            );
        } else {
            crate::platform::notes::note(
                "CHECKPOINT_COMMIT_CHECKED",
                json!({"result": "MISSING", "checkpoint": checkpoint.name, "commit": checkpoint.commit}),
            );
            findings.push(Finding::new(
                "checkpoint_commit_missing",
                Severity::High,
                format!(
                    "checkpoint '{}' commit {} is not available locally; fetch it",
                    checkpoint.name, checkpoint.commit
                ),
            ));
        }
    }
    if let Err(error) = audit::verify(&state.audit) {
        findings.push(critical("audit_tampered", error));
    }
    if let Some(epoch) = verified_epoch {
        if !findings.iter().any(Finding::blocking) {
            admins::remember_epoch(trust, epoch);
        }
    }
    match trust.anchor() {
        Err(error) => findings.push(critical("anchor_unreadable", error)),
        Ok(None) => findings.push(Finding::new(
            "anchor_first_use",
            Severity::Low,
            "this machine has no rollback anchor for the repository yet; rollback detection starts after the next governance change made here".into(),
        )),
        Ok(Some(anchor)) => {
            if let Err(error) = trust.verify_anchor(&anchor) {
                findings.push(critical("anchor_invalid", error));
            } else if manifest.generation < anchor.generation {
                findings.push(critical(
                    "registry_rollback",
                    format!(
                        "the registry was rolled back: generation {} is older than generation {} already seen on this machine",
                        manifest.generation, anchor.generation
                    ),
                ));
            } else if manifest.generation == anchor.generation && manifest.head != anchor.head {
                findings.push(critical(
                    "registry_fork",
                    format!(
                        "generation {} differs from the generation {} this machine signed (replaced registry)",
                        manifest.generation, anchor.generation
                    ),
                ));
            }
        }
    }
    findings
}

/**
 Apply a governance change: refuse agents, take the governance lock, load the state, refuse to sign over a state that fails integrity (except the very first commit), apply the change, append an audit entry, sign a new manifest one generation higher, write every covered file, and move this machine's rollback anchor
 * Input
    - workspace: &Workspace - repository
    - command: &str - command name for the agent refusal message
    - action: &str - audit action, such as selection.created
    - detail: Value - audit detail (never source content)
    - mutate: impl FnOnce(&mut State, u64) -> Result<(), String> - the change, given the new
      generation number
 * Output
    - Result<State, String> the committed state
    - Error if run by an agent, the state does not verify, the change fails, or a write fails
*/
pub(crate) fn commit(
    workspace: &Workspace,
    command: &str,
    action: &str,
    detail: Value,
    mutate: impl FnOnce(&mut State, u64) -> Result<(), String>,
) -> Result<State, String> {
    // Every signed change is made by a person, under the governance lock, so two changes cannot
    // interleave
    require_human(command)?;
    let trust = workspace.trust()?;
    let _lock = Lock::acquire(&trust.repo_dir.join("governance.lock"))?;
    let mut state = State::load(workspace)?;
    let first = state.registry.manifest.is_none();
    // The first commit creates the signing key; later ones need an existing key that is an admin of
    // the repository
    let identity: SigningIdentity = if first {
        trust.signing_key_or_create()?
    } else {
        trust.require_signing_key()?
    };
    if !first && !admins::signers(&state).contains(&identity.public_hex()) {
        return Err(format!(
            "this machine's key is not an admin of the repository; ask the owner to run 'crane admin add {} name YOUR_NAME'",
            identity.public_hex()
        ));
    }
    // A change is only signed on top of a state that verifies, so a tampered state can never be
    // laundered by signing over it
    if !first {
        // A rebind is checked against the identity the state was signed for, not the new one
        let (checked, checked_trust) = if action == REPOSITORY_REBOUND {
            let old = state
                .registry
                .manifest
                .as_ref()
                .map(|manifest| manifest.repository_id.clone())
                .unwrap_or_default();
            let mut view = workspace.clone();
            view.repository_id = old.clone();
            (view, TrustStore::open(&old)?)
        } else {
            (workspace.clone(), trust.clone())
        };
        let blocking = integrity(&checked, &state, &checked_trust)
            .into_iter()
            .filter(|finding| finding.severity >= Severity::High)
            .filter(|finding| !(action == GOVERNANCE_SIGNED && finding.code == GOVERNANCE_CHANGED))
            .map(|finding| finding.message)
            .collect::<Vec<_>>();
        if !blocking.is_empty() {
            return Err(format!(
                "refusing to sign over a governance state that fails verification: {}; run 'crane validate'",
                blocking.join("; ")
            ));
        }
    }
    // Apply the change as the next generation, re-seal every selection record, and append an audit
    // entry chained to the previous head
    let generation = state.generation() + 1;
    let previous_head = state.registry.manifest.as_ref().map_or_else(
        || audit::GENESIS.to_string(),
        |manifest| manifest.head.clone(),
    );
    mutate(&mut state, generation)?;
    for record in &mut state.registry.selections {
        record.seal(&identity);
    }
    let who = actor();
    let entry = audit::next(&state.audit, now_unix(), &who, action, detail);
    state.audit.push(entry.clone());
    // The manifest covers digests of every part of the state and the audit head, and is signed as a
    // whole
    let [records_digest, checkpoints_digest, config_digest, context_digest, audit_head] =
        state.covered();
    let mut manifest = Manifest {
        format: REGISTRY_FORMAT,
        repository_id: workspace.repository_id.clone(),
        public_key: identity.public_hex(),
        generation,
        previous_head,
        records_digest,
        checkpoints_digest,
        config_digest,
        context_digest,
        audit_head,
        governance_digest: state.governance_digest.clone(),
        skills_digest: skills_digest(state.skills.as_ref()),
        bricks_digest: bricks_digest(state.bricks.as_ref()),
        flows_digest: flows_digest(state.flows.as_ref()),
        anchors_digest: anchors_digest(state.anchors.as_ref()),
        network_digest: network_digest(state.network.as_ref()),
        contracts_digest: contracts_digest(state.contracts.as_ref()),
        protection_digest: protection_digest(state.protection.as_ref()),
        updated_at: now_unix(),
        updated_by: who,
        head: String::new(),
        signature: String::new(),
    };
    manifest.head = manifest.compute_head();
    manifest.signature = identity.sign(MANIFEST_DOMAIN, manifest.head.as_bytes());
    state.registry.manifest = Some(manifest.clone());
    // Write every file atomically, then the human-readable map and the audit log line
    let pretty = |value: Value| serde_json::to_string_pretty(&value).map(|text| text + "\n");
    for (name, value) in [
        ("config.json", serde_json::to_value(&state.config)),
        ("checkpoints.json", serde_json::to_value(&state.checkpoints)),
        ("context.json", serde_json::to_value(&state.context)),
        ("registry.json", serde_json::to_value(&state.registry)),
    ] {
        let text = pretty(value.map_err(io_error)?).map_err(io_error)?;
        write_atomic(&workspace.file(name), text.as_bytes())?;
    }
    if let Some(skills) = &state.skills {
        let text = pretty(skills.clone()).map_err(io_error)?;
        write_atomic(&workspace.file(SKILLS_FILE), text.as_bytes())?;
    }
    if let Some(bricks) = &state.bricks {
        let text = pretty(bricks.clone()).map_err(io_error)?;
        write_atomic(&workspace.file(BRICKS_FILE), text.as_bytes())?;
    }
    if let Some(flows) = &state.flows {
        let text = pretty(flows.clone()).map_err(io_error)?;
        write_atomic(&workspace.file(FLOWS_FILE), text.as_bytes())?;
    }
    if let Some(anchors) = &state.anchors {
        let text = pretty(anchors.clone()).map_err(io_error)?;
        write_atomic(&workspace.file(ANCHORS_FILE), text.as_bytes())?;
    }
    if let Some(network) = &state.network {
        let text = pretty(network.clone()).map_err(io_error)?;
        write_atomic(&workspace.file(NETWORK_FILE), text.as_bytes())?;
    } else if workspace.file(NETWORK_FILE).exists() {
        // 'crane network disable': the signed state no longer has a network, so neither does .crane
        fs::remove_file(workspace.file(NETWORK_FILE)).map_err(io_error)?;
    }
    if let Some(contracts) = &state.contracts {
        let text = pretty(contracts.clone()).map_err(io_error)?;
        write_atomic(&workspace.file(CONTRACTS_FILE), text.as_bytes())?;
    } else if workspace.file(CONTRACTS_FILE).exists() {
        // 'crane flow contract disable': the signed state no longer has contracts
        fs::remove_file(workspace.file(CONTRACTS_FILE)).map_err(io_error)?;
    }
    if let Some(protection) = &state.protection {
        let text = pretty(protection.clone()).map_err(io_error)?;
        write_atomic(&workspace.file(PROTECTION_FILE), text.as_bytes())?;
    } else if workspace.file(PROTECTION_FILE).exists() {
        // 'crane session policy disable': the signed state no longer has a protection policy
        fs::remove_file(workspace.file(PROTECTION_FILE)).map_err(io_error)?;
    }
    write_atomic(
        &workspace.file("map"),
        render_map(&state.registry.selections).as_bytes(),
    )?;
    append_line(
        &workspace.file("audit.jsonl"),
        &serde_json::to_string(&entry).map_err(io_error)?,
    )?;
    // Finally move this machine's rollback anchor to the new generation, so an older signed state
    // cannot be replayed here
    trust.set_anchor(&identity, generation, &manifest.head)?;
    Ok(state)
}

/** Read a signed store as it was at another revision (the merge gate's base), verifying the
 * manifest of that revision: bound to this repository, unmodified, signed by a key this machine
 * trusts (or an admin the trusted owner listed at that revision), and covering the store's digest.
 * A store a candidate patch changes is never read this way from the candidate, so a policy change
 * cannot approve itself.
 * Input
    - workspace: &Workspace - repository
    - revision: &str - commit to read
    - name: &str - file name inside .crane
    - signed: fn(&Manifest) -> &str - the manifest's digest of that store
    - digest: fn(Option<&Value>) -> String - the store's digest
 * Output
    - Result<Option<Value>, String> - the store, None when the revision has none
    - Error when the revision has no verifiable manifest or the store does not match it
*/
pub(crate) fn store_at_revision(
    workspace: &Workspace,
    revision: &str,
    name: &str,
    signed: fn(&Manifest) -> &str,
    digest: fn(Option<&Value>) -> String,
) -> Result<Option<Value>, String> {
    let read = |file: &str| -> Result<Option<Value>, String> {
        match git::show(&workspace.root, revision, &format!(".crane/{file}"))? {
            None => Ok(None),
            Some(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| format!(".crane/{file} at {revision} is malformed ({error})")),
        }
    };
    let registry: RegistryFile = match read("registry.json")? {
        Some(value) => serde_json::from_value(value).map_err(|error| {
            format!(".crane/registry.json at {revision} is malformed ({error})")
        })?,
        None => {
            return Err(format!(
                "{revision} has no .crane/registry.json, so it has no signed policy"
            ))
        }
    };
    let manifest = registry
        .manifest
        .ok_or_else(|| format!("{revision} has no signed manifest"))?;
    if manifest.repository_id != workspace.repository_id {
        return Err(format!(
            "the manifest at {revision} is bound to another repository"
        ));
    }
    if manifest.compute_head() != manifest.head
        || verify_signature(
            &manifest.public_key,
            MANIFEST_DOMAIN,
            manifest.head.as_bytes(),
            &manifest.signature,
        )
        .is_err()
    {
        return Err(format!("the manifest at {revision} does not verify"));
    }
    let trust = workspace.trust()?;
    let mut keys = trust.trusted_public_keys()?;
    if let Some(value) = read("config.json")? {
        if let Ok(config) = serde_json::from_value::<Config>(value) {
            if let Some(statement) = config.admins {
                if keys.contains(&statement.owner)
                    && statement.verify(&workspace.repository_id).is_ok()
                {
                    keys.extend(statement.keys());
                }
            }
        }
    }
    if !keys.contains(&manifest.public_key) {
        return Err(format!(
            "the manifest at {revision} is signed by a key this machine does not trust"
        ));
    }
    let store = read(name)?;
    let expected = signed(&manifest);
    if store.is_none() && expected.is_empty() {
        return Ok(None);
    }
    if digest(store.as_ref()) != expected {
        return Err(format!(
            ".crane/{name} at {revision} does not match its signed manifest"
        ));
    }
    Ok(store)
}
