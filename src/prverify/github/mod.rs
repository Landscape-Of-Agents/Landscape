// The GitHub App integration of PR verification: a client of the platform-free report, ledger and
// evaluator. Nothing in this directory takes part in the verdict.
//
//   mod.rs      the App's signed configuration and the webhook: signature over the raw body,
//               installation and repository identity, event type, delivery ID, supported action;
//               each event becomes ledger triggers
//   client.rs   the HTTP transport (GitHub REST), App JWT and installation tokens, rate limits
//   publish.rs  the Checks API publisher (queued/in-progress first, then the result, annotations
//               in batches of 50, resumable after a partial write) and the CI artifact fallback
//   worker.rs   the durable job handler: fetch trusted snapshots, evaluate without publication
//               secrets, persist, re-read the subject, publish; backfill and reconcile
//   serve.rs    the webhook receiver (cargo feature "github-app")
//
// The configuration lives in the trust directory, signed by this machine's installation key, so
// neither a repository nor an agent can enable, widen or silence the check by editing a file.
// Secrets never enter it: the webhook secret and the App's private key are read from the
// environment (CRANE_GITHUB_WEBHOOK_SECRET or CRANE_GITHUB_WEBHOOK_SECRET_FILE,
// CRANE_GITHUB_APP_PRIVATE_KEY_FILE) by the receiver and the publisher only.

pub(crate) mod client;
pub(crate) mod publish;
#[cfg(feature = "github-app")]
pub(crate) mod serve;
pub(crate) mod worker;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::ledger::{Ledger, Trigger};
use crate::platform::files::write_atomic;

/** Schema of the App configuration */
pub(crate) const CONFIG_SCHEMA: &str = "crane.github-app/v1";

/** Signature domain of the App configuration */
const CONFIG_DOMAIN: &str = "crane.github-app.config";

/** Largest webhook body accepted (GitHub caps payloads at 25 MB) */
pub(crate) const MAX_BODY: usize = 25 * 1024 * 1024;

/** Days a ruleset check stays valid for claiming that the check blocks merging */
pub(crate) const RULESET_VALID_DAYS: u64 = 7;

/** Environment variables that hold publication secrets (removed before any evaluation runs) */
pub(crate) const SECRET_VARIABLES: &[&str] = &[
    "CRANE_GITHUB_WEBHOOK_SECRET",
    "CRANE_GITHUB_WEBHOOK_SECRET_FILE",
    "CRANE_GITHUB_APP_PRIVATE_KEY_FILE",
    "CRANE_GITHUB_TOKEN",
    "GITHUB_TOKEN",
    "GH_TOKEN",
];

/** One enabled repository
 * Fields
    - full_name: String - "OWNER/NAME"
    - github_id: u64 - GitHub's repository ID (events must carry it)
    - installation: u64 - installation ID (events must carry it)
    - path: String - local clone the worker fetches into and evaluates from
    - mode: String - report-only or required
    - ruleset_verified_at: Option<u64> - when a ruleset requiring the check from this App was seen
    - trusted_keys: Vec<String> - public keys trusted to sign the repository's policy
    - test_evidence_keys: Vec<String> - public keys trusted to sign test evidence
    - no_applicable_passes: bool - a change no control applies to may pass
    - require_agent_evidence: bool - session evidence is mandatory
    - active: bool - false after the installation lost access
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Repository {
    pub(crate) full_name: String,
    pub(crate) github_id: u64,
    pub(crate) installation: u64,
    pub(crate) path: String,
    pub(crate) mode: String,
    pub(crate) ruleset_verified_at: Option<u64>,
    pub(crate) trusted_keys: Vec<String>,
    pub(crate) test_evidence_keys: Vec<String>,
    pub(crate) no_applicable_passes: bool,
    pub(crate) require_agent_evidence: bool,
    pub(crate) active: bool,
}

impl Repository {
    /** Whether a verified ruleset requires the check now (only then may it claim to block)
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn enforced(&self) -> bool {
        self.mode == "required"
            && self.ruleset_verified_at.is_some_and(|at| {
                crate::platform::now_unix().saturating_sub(at) <= RULESET_VALID_DAYS * 86_400
            })
    }

    /** The evaluation settings of this repository
     * Input
        - None (uses self)
     * Output
        - super::evaluate::Settings
    */
    pub(crate) fn settings(&self) -> super::evaluate::Settings {
        super::evaluate::Settings {
            no_applicable_passes: self.no_applicable_passes,
            require_agent_evidence: self.require_agent_evidence,
            test_evidence_keys: self.test_evidence_keys.clone(),
            max_evidence_age: 24 * 60 * 60,
            enforced: self.enforced(),
            source: "app configuration".into(),
        }
    }
}

/** The App configuration
 * Fields
    - schema: String - CONFIG_SCHEMA
    - app_id: u64 - GitHub App ID
    - api_url: String - REST root ("https://api.github.com", or a GitHub Enterprise Server URL)
    - web_url: String - web root for links ("https://github.com")
    - evidence_url: Option<String> - DataSea root for restricted evidence links
    - repositories: Vec<Repository> - enabled repositories
    - signer: String - public key that signed it
    - signature: String - Ed25519 signature
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) schema: String,
    pub(crate) app_id: u64,
    pub(crate) api_url: String,
    pub(crate) web_url: String,
    pub(crate) evidence_url: Option<String>,
    pub(crate) repositories: Vec<Repository>,
    pub(crate) signer: String,
    pub(crate) signature: String,
}

/** The App's state directory (configuration and ledger)
 * Input
    - None
 * Output
    - Result<PathBuf, String> - CRANE_PRVERIFY_STATE, else CRANE_HOME/apps/github
*/
pub(crate) fn state_dir() -> Result<PathBuf, String> {
    match std::env::var_os("CRANE_PRVERIFY_STATE") {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(crate::trust::crane_home()?.join("apps").join("github")),
    }
}

impl Config {
    /** The configuration's signed bytes (everything but the signature)
     * Input
        - None (uses self)
     * Output
        - Vec<u8>
    */
    fn message(&self) -> Vec<u8> {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            object.remove("signature");
        }
        crate::trust::crypto::canonical_json(&value).into_bytes()
    }

    /** Load and verify the configuration
     * Input
        - dir: &std::path::Path - state directory
     * Output
        - Result<Config, String> - Error APP_NOT_CONFIGURED or CONFIG_TAMPERED
    */
    pub(crate) fn load(dir: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(dir.join("config.json")).map_err(|_| {
            "APP_NOT_CONFIGURED: run 'crane app init --app-id ID' first".to_string()
        })?;
        let config: Config =
            serde_json::from_slice(&bytes).map_err(|error| format!("CONFIG_TAMPERED: {error}"))?;
        let own = crate::trust::installation_key()?.public_hex();
        if config.signer != own {
            return Err(
                "CONFIG_TAMPERED: the configuration was not signed by this machine's key".into(),
            );
        }
        crate::trust::crypto::verify_signature(
            &config.signer,
            CONFIG_DOMAIN,
            &config.message(),
            &config.signature,
        )
        .map_err(|_| {
            "CONFIG_TAMPERED: the configuration's signature does not verify".to_string()
        })?;
        Ok(config)
    }

    /** Sign and save the configuration (a person on the machine that runs the App)
     * Input
        - dir: &std::path::Path - state directory
     * Output
        - Result<(), String>
    */
    pub(crate) fn save(&mut self, dir: &std::path::Path) -> Result<(), String> {
        let identity = crate::trust::installation_key()?;
        self.schema = CONFIG_SCHEMA.into();
        self.signer = identity.public_hex();
        self.signature = identity.sign(CONFIG_DOMAIN, &self.message());
        std::fs::create_dir_all(dir).map_err(crate::platform::io_error)?;
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        write_atomic(&dir.join("config.json"), text.as_bytes())
    }

    /** The enabled repository an event names, checked against both its installation and its
     * GitHub repository ID (tenants stay apart even when names are reused)
     * Input
        - installation: u64 - installation in the event
        - github_id: u64 - repository ID in the event
     * Output
        - Option<&Repository>
    */
    pub(crate) fn repository(&self, installation: u64, github_id: u64) -> Option<&Repository> {
        self.repositories.iter().find(|repo| {
            repo.installation == installation && repo.github_id == github_id && repo.active
        })
    }
}

/** Verify a webhook signature (X-Hub-Signature-256) over the raw body in constant time
 * Input
    - secret: &[u8] - webhook secret
    - body: &[u8] - raw request body
    - header: &str - "sha256=HEX"
 * Output
    - Result<(), String> - Error SIGNATURE_INVALID
*/
pub(crate) fn verify_signature(secret: &[u8], body: &[u8], header: &str) -> Result<(), String> {
    let hex = header
        .strip_prefix("sha256=")
        .ok_or("SIGNATURE_INVALID: the signature header is not sha256=")?;
    let tag = crate::trust::crypto::unhex(hex)
        .map_err(|_| "SIGNATURE_INVALID: the signature is not hex".to_string())?;
    if secret.is_empty() {
        return Err("SIGNATURE_INVALID: no webhook secret is configured".into());
    }
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    ring::hmac::verify(&key, body, &tag)
        .map_err(|_| "SIGNATURE_INVALID: the signature does not match the body".to_string())
}

/** The webhook secret from the environment
 * Input
    - None
 * Output
    - Result<Vec<u8>, String>
*/
#[cfg_attr(not(feature = "github-app"), allow(dead_code))]
pub(crate) fn webhook_secret() -> Result<Vec<u8>, String> {
    if let Ok(secret) = std::env::var("CRANE_GITHUB_WEBHOOK_SECRET") {
        return Ok(secret.into_bytes());
    }
    let path = std::env::var("CRANE_GITHUB_WEBHOOK_SECRET_FILE")
        .map_err(|_| "SECRET_MISSING: set CRANE_GITHUB_WEBHOOK_SECRET_FILE".to_string())?;
    std::fs::read_to_string(path)
        .map(|text| text.trim().as_bytes().to_vec())
        .map_err(|error| format!("SECRET_MISSING: {error}"))
}

/** What handling a delivery decided
 * Fields
    - status: u16 - HTTP status to answer
    - message: String - reason (also recorded)
    - triggers: Vec<Trigger> - triggers to schedule
    - backfill: Vec<String> - repositories whose open pull requests must be listed and scheduled
    - lost: Vec<String> - repositories the installation lost access to
*/
#[derive(Debug, Default)]
pub(crate) struct Handled {
    pub(crate) status: u16,
    pub(crate) message: String,
    pub(crate) triggers: Vec<Trigger>,
    pub(crate) backfill: Vec<String>,
    pub(crate) lost: Vec<String>,
}

/** A string field of a JSON value
 * Input
    - value: &Value - object
    - pointer: &str - JSON pointer
 * Output
    - String - empty when missing
*/
fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/** Whether a value is a full commit ID
 * Input
    - text: &str - value
 * Output
    - bool
*/
fn is_commit(text: &str) -> bool {
    (text.len() == 40 || text.len() == 64) && text.chars().all(|c| c.is_ascii_hexdigit())
}

/** Handle one delivery: verify it, check its tenant and type, and translate it into triggers
 * Input
    - config: &Config - App configuration
    - ledger: &Ledger - for redelivery detection and open-record lookups
    - secret: &[u8] - webhook secret
    - headers: &[(String, String)] - request headers (names in any case)
    - body: &[u8] - raw body
 * Output
    - Handled - never panics on hostile input
*/
pub(crate) fn handle(
    config: &Config,
    ledger: &Ledger,
    secret: &[u8],
    headers: &[(String, String)],
    body: &[u8],
) -> Handled {
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_string())
            .unwrap_or_default()
    };
    let refuse = |status: u16, message: String| Handled {
        status,
        message,
        ..Handled::default()
    };
    if body.len() > MAX_BODY {
        return refuse(413, "BODY_TOO_LARGE".into());
    }
    if let Err(reason) = verify_signature(secret, body, &header("X-Hub-Signature-256")) {
        return refuse(401, reason);
    }
    let event = header("X-GitHub-Event");
    let delivery = header("X-GitHub-Delivery");
    if delivery.is_empty()
        || delivery.len() > 100
        || !delivery
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return refuse(
            400,
            "DELIVERY_MISSING: X-GitHub-Delivery is missing or malformed".into(),
        );
    }
    let Ok(payload) = serde_json::from_slice::<Value>(body) else {
        return refuse(400, "PAYLOAD_MALFORMED".into());
    };
    if event == "ping" {
        return refuse(200, "pong".into());
    }
    let installation = payload
        .pointer("/installation/id")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if matches!(event.as_str(), "installation" | "installation_repositories") {
        let action = text(&payload, "/action");
        let names = |pointer: &str| {
            payload
                .pointer(pointer)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|repo| repo["full_name"].as_str().map(str::to_string))
                .collect::<Vec<_>>()
        };
        let known = |name: &String| {
            config
                .repositories
                .iter()
                .any(|repo| &repo.full_name == name && repo.installation == installation)
        };
        return match action.as_str() {
            "created" | "added" | "unsuspend" => Handled {
                status: 202,
                message: format!("{event}.{action}: backfill"),
                backfill: names(if event == "installation" {
                    "/repositories"
                } else {
                    "/repositories_added"
                })
                .into_iter()
                .filter(known)
                .collect(),
                ..Handled::default()
            },
            "deleted" | "removed" | "suspend" => Handled {
                status: 202,
                message: format!("{event}.{action}: access lost"),
                lost: names(if event == "installation" {
                    "/repositories"
                } else {
                    "/repositories_removed"
                })
                .into_iter()
                .filter(known)
                .collect(),
                ..Handled::default()
            },
            _ => refuse(202, format!("{event}.{action} is not used")),
        };
    }
    let github_id = payload
        .pointer("/repository/id")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let Some(repo) = config.repository(installation, github_id) else {
        return refuse(202, "NOT_ENABLED: the repository is not enabled for this installation; nothing was evaluated".into());
    };
    if text(&payload, "/repository/full_name") != repo.full_name {
        return refuse(
            202,
            "REPOSITORY_MISMATCH: the repository name does not match its enabled ID".into(),
        );
    }
    match ledger.claim_delivery(&delivery) {
        Ok(true) => {}
        Ok(false) => {
            return refuse(
                200,
                format!("DUPLICATE_DELIVERY: {delivery} was already handled"),
            )
        }
        Err(error) => return refuse(503, format!("LEDGER_UNAVAILABLE: {error}")),
    }
    let repository_id = repository_identity(repo);
    let base = Trigger {
        repository: repo.full_name.clone(),
        repository_id,
        installation,
        event_id: delivery.clone(),
        ..Trigger::default()
    };
    let action = text(&payload, "/action");
    let from_pull = |pull: &Value, kind: &str| -> Option<Trigger> {
        let trigger = Trigger {
            kind: kind.into(),
            number: pull["number"].as_u64(),
            base_ref: pull["base"]["ref"].as_str()?.to_string(),
            target_base: pull["base"]["sha"].as_str()?.to_string(),
            head: pull["head"]["sha"].as_str()?.to_string(),
            ..base.clone()
        };
        (is_commit(&trigger.target_base) && is_commit(&trigger.head) && trigger.number.is_some())
            .then_some(trigger)
    };
    let mut handled = Handled {
        status: 202,
        message: format!("{event}.{action}"),
        ..Handled::default()
    };
    match event.as_str() {
        "pull_request" => {
            let kind = match action.as_str() {
                "opened" => Some("open"),
                "reopened" => Some("reopen"),
                "synchronize" => Some("synchronize"),
                "ready_for_review" => Some("ready"),
                "edited" if payload.pointer("/changes/base").is_some() => Some("retarget"),
                "closed" => Some("close"),
                _ => None,
            };
            match kind.and_then(|kind| from_pull(&payload["pull_request"], kind)) {
                Some(trigger) => handled.triggers.push(trigger),
                None => {
                    handled.message =
                        format!("pull_request.{action} does not change what is verified")
                }
            }
        }
        "check_run" | "check_suite" => {
            let object = &payload[event.as_str()];
            let ours = event == "check_suite" || object["name"] == super::model::CHECK_NAME;
            let rerun = matches!(action.as_str(), "rerequested" | "requested_action");
            if !ours || !(rerun || action == "requested") {
                handled.message = format!("{event}.{action} is not for this check");
            } else {
                let kind = if rerun { "rerun" } else { "open" };
                let pulls = object["pull_requests"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                if pulls.is_empty() {
                    // Fork pull requests are not listed: rerun the open records using this head
                    let head = text(object, "/head_sha");
                    for (record, visible) in ledger.sharing(&repo.full_name, &head) {
                        if let Some(visible) = visible {
                            handled.triggers.push(Trigger {
                                kind: kind.into(),
                                number: record.number,
                                base_ref: record.base_ref.clone(),
                                target_base: visible.target_base.clone(),
                                head: visible.head.clone(),
                                merge_group: visible.merge_group.clone(),
                                ..base.clone()
                            });
                        }
                    }
                }
                for pull in pulls {
                    let head = if is_commit(&text(&pull, "/head/sha")) {
                        text(&pull, "/head/sha")
                    } else {
                        text(object, "/head_sha")
                    };
                    let mut pull = pull.clone();
                    pull["head"]["sha"] = json!(head);
                    if let Some(trigger) = from_pull(&pull, kind) {
                        handled.triggers.push(trigger);
                    }
                }
            }
        }
        "push" => {
            // The target branch moved: every open pull request on it is evaluated again
            let branch = text(&payload, "/ref")
                .strip_prefix("refs/heads/")
                .unwrap_or_default()
                .to_string();
            let after = text(&payload, "/after");
            if !branch.is_empty() && is_commit(&after) && after.chars().any(|c| c != '0') {
                for record in ledger.records().into_iter().filter(|record| {
                    record.open
                        && record.repository == repo.full_name
                        && record.base_ref == branch
                        && record.number.is_some()
                }) {
                    if let Some(visible) = record.visible() {
                        handled.triggers.push(Trigger {
                            kind: "base_moved".into(),
                            number: record.number,
                            base_ref: branch.clone(),
                            target_base: after.clone(),
                            head: visible.head.clone(),
                            ..base.clone()
                        });
                    }
                }
            }
            handled.message = format!(
                "push to {branch}: {} pull request(s) to re-evaluate",
                handled.triggers.len()
            );
        }
        "merge_group" => {
            let group = &payload["merge_group"];
            let trigger = Trigger {
                kind: if action == "destroyed" {
                    "destroy"
                } else {
                    "merge_group"
                }
                .into(),
                base_ref: text(group, "/base_ref")
                    .trim_start_matches("refs/heads/")
                    .to_string(),
                target_base: text(group, "/base_sha"),
                head: text(group, "/head_sha"),
                merge_group: Some(text(group, "/head_sha")),
                ..base.clone()
            };
            if matches!(action.as_str(), "checks_requested" | "destroyed")
                && is_commit(&trigger.target_base)
                && is_commit(&trigger.head)
            {
                handled.triggers.push(trigger);
            } else {
                handled.message = format!("merge_group.{action} is not used");
            }
        }
        _ => handled.message = format!("UNSUPPORTED_EVENT: {event}"),
    }
    handled
}

/** Crane's repository identity for an enabled repository (from its local clone)
 * Input
    - repo: &Repository - repository
 * Output
    - String - empty when the clone cannot be read
*/
pub(crate) fn repository_identity(repo: &Repository) -> String {
    let root = PathBuf::from(&repo.path);
    let roots = crate::platform::git::root_commits(&root).unwrap_or_default();
    let remote = crate::platform::git::origin_url(&root);
    crate::governance::workspace::identity(&roots, remote.as_deref())
}

/** The least-privilege GitHub App manifest for this integration
 * Input
    - url: &str - the receiver's public URL
 * Output
    - Value
*/
pub(crate) fn manifest(url: &str) -> Value {
    json!({
        "name": "Landscape Verification",
        "url": url,
        "hook_attributes": {"url": format!("{}/github/webhook", url.trim_end_matches('/')), "active": true},
        "public": false,
        "default_permissions": {"checks": "write", "pull_requests": "read", "contents": "read", "metadata": "read", "merge_queues": "read"},
        "default_events": ["pull_request", "check_run", "check_suite", "push", "merge_group"],
        "request_oauth_on_install": false,
        "setup_on_update": false,
    })
}
