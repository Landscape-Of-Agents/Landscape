// Isolated workers and promotion. A worker works in a disposable clone of the trusted checkout
// (created from the lease's baseline: HEAD plus the person's own uncommitted edits), under a grant
// bound to the lease's generation. Its result is captured as one patch (tracked and untracked
// files, renames, deletions, mode and symlink changes, binary content) and checked with the same
// guard the hooks use (selections, zones, flows, anchors, Bricks), plus the task scope and the
// policy and verifier paths. Only a verified patch is applied to the trusted checkout, and only
// after the files it touches are re-read under a lock and found exactly as the worker started from
// them; afterwards they are read back. A refused patch is a rejected promotion, kept in quarantine
// with View diff, Discard, and Request review; nothing is ever reset in the trusted checkout.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::evidence::Recorder;
use super::model::{in_scope, Lease};
use super::session::{file_digest, Effective, Leases};
use crate::governance::workspace::Workspace;
use crate::hooks::action::{AgentAction, FileChange, Operation as ToolOperation, Proposed};
use crate::platform::files::{write_atomic, Lock};
use crate::platform::git;
use crate::platform::now_unix;
use crate::telemetry::model::Decision;
use crate::trust::crypto::digest;

/** Git options for every command the host runs in a worker's checkout: no hooks, no fsmonitor,
 * so nothing the worker wrote can run on the host */
const SAFE_GIT: &[&str] = &[
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.autocrlf=false",
    "-c",
    "user.name=crane",
    "-c",
    "user.email=crane@localhost",
];

/** A worker's authority, bound to one lease generation
 * Fields
    - session: String - lease
    - generation: u64 - the lease generation it was issued under
    - issued_at: u64 - Unix seconds
    - base: String - the checkout commit its changes are measured from
    - start: BTreeMap<String, String> - digest of every file the person had changed at the start
      (the trusted checkout must still hold exactly these before a promotion touches them)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Grant {
    pub(crate) session: String,
    pub(crate) generation: u64,
    pub(crate) issued_at: u64,
    pub(crate) base: String,
    pub(crate) start: BTreeMap<String, String>,
}

/** A changed file in a worker's patch
 * Fields
    - path: String - repository path
    - status: String - added, modified, deleted, renamed, or type_changed
    - from: Option<String> - the old path of a rename
    - binary: bool - not text
    - mode: Option<String> - a mode change ("100644 => 100755")
    - symlink: bool - a symbolic link is created or changed
    - after: Option<String> - content digest after (None when deleted)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Changed {
    pub(crate) path: String,
    pub(crate) status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) from: Option<String>,
    pub(crate) binary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mode: Option<String>,
    pub(crate) symlink: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<String>,
}

/** A captured worker result
 * Fields
    - digest: String - digest of the patch bytes
    - bytes: Vec<u8> - the binary patch (git format)
    - files: Vec<Changed> - what it changes
    - ignored: Vec<String> - new files the repository ignores (generated output; never promoted)
*/
#[derive(Debug, Clone)]
pub(crate) struct Patch {
    pub(crate) digest: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) files: Vec<Changed>,
    pub(crate) ignored: Vec<String>,
}

/** One reason a patch may not be promoted as it is
 * Fields
    - path: String - file
    - decision: Decision - DENY (rejected) or REQUIRE_APPROVAL (an owner may release it)
    - rule: String - reason code
    - reason: String - one line
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) path: String,
    pub(crate) decision: Decision,
    pub(crate) rule: String,
    pub(crate) reason: String,
}

/** The worker directory of a session
 * Input
    - dir: &Path - protection directory
    - session: &str - ses_...
 * Output
    - PathBuf
*/
pub(crate) fn worker_dir(dir: &Path, session: &str) -> PathBuf {
    dir.join("workers").join(session)
}

/** Run git in a worker checkout with the safe options
 * Input
    - checkout: &Path - checkout
    - args: &[&str] - git arguments
 * Output
    - Result<Vec<u8>, String>
*/
fn safe_git(checkout: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut all = SAFE_GIT.to_vec();
    all.extend_from_slice(args);
    git::git_bytes(Some(checkout), &all)
}

/** Read the grant of a worker
 * Input
    - dir: &Path - protection directory
    - session: &str - ses_...
 * Output
    - Option<Grant>
*/
pub(crate) fn grant(dir: &Path, session: &str) -> Option<Grant> {
    fs::read_to_string(worker_dir(dir, session).join("grant.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

/** Create the disposable checkout of a lease (or keep the existing one after a restart, when its
 * grant is of the current generation) and issue the grant
 * Input
    - workspace: &Workspace - the trusted repository
    - dir: &Path - protection directory
    - lease: &Lease - the lease (active, isolated)
 * Output
    - Result<(PathBuf, Grant, Option<Patch>), String> - the checkout, its grant, and the patch of a
      stale checkout (made under an older generation) that the caller must quarantine
*/
pub(crate) fn prepare(
    workspace: &Workspace,
    dir: &Path,
    lease: &Lease,
) -> Result<(PathBuf, Grant, Option<Patch>), String> {
    let worker = worker_dir(dir, &lease.id);
    let checkout = worker.join("checkout");
    let _ = fs::remove_file(worker.join("stop"));
    let mut stale = None;
    if checkout.join(".git").exists() {
        match grant(dir, &lease.id) {
            Some(existing) if existing.generation == lease.generation => {
                return Ok((checkout, existing)).map(|(c, g)| (c, g, None))
            }
            Some(existing) => {
                // Work made under an older generation (before a pause, a revocation) never
                // promotes; it is captured for quarantine and the checkout starts over
                let patch = capture(&checkout, &existing)?;
                if !patch.files.is_empty() {
                    stale = Some(patch);
                }
                fs::remove_dir_all(&checkout).map_err(|error| error.to_string())?;
            }
            None => fs::remove_dir_all(&checkout).map_err(|error| error.to_string())?,
        }
    }
    fs::create_dir_all(&worker).map_err(|error| error.to_string())?;
    let root = workspace.root.to_string_lossy().to_string();
    let target = checkout.to_string_lossy().to_string();
    git::git_bytes(
        None,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "clone",
            "--quiet",
            "--no-hardlinks",
            "--no-checkout",
            &root,
            &target,
        ],
    )?;
    safe_git(
        &checkout,
        &["checkout", "--quiet", "--detach", &lease.baseline.head],
    )?;
    let _ = safe_git(&checkout, &["remote", "remove", "origin"]);
    // The person's own uncommitted edits are part of what the worker starts from
    let mut start = BTreeMap::new();
    for path in lease.baseline.dirty.keys() {
        let source = workspace.root.join(path);
        let destination = checkout.join(path);
        match fs::read(&source) {
            Ok(bytes) => {
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                fs::write(&destination, &bytes).map_err(|error| error.to_string())?;
                start.insert(path.clone(), file_digest(&bytes));
            }
            Err(_) => {
                let _ = fs::remove_file(&destination);
                start.insert(path.clone(), "missing".into());
            }
        }
    }
    safe_git(&checkout, &["add", "-A"])?;
    safe_git(
        &checkout,
        &[
            "commit",
            "--quiet",
            "--allow-empty",
            "--no-verify",
            "-m",
            &format!("crane baseline {}", lease.baseline.digest),
        ],
    )?;
    let base = String::from_utf8_lossy(&safe_git(&checkout, &["rev-parse", "HEAD"])?)
        .trim()
        .to_string();
    let grant = Grant {
        session: lease.id.clone(),
        generation: lease.generation,
        issued_at: now_unix(),
        base,
        start,
    };
    let text = serde_json::to_string_pretty(&grant).map_err(|error| error.to_string())?;
    write_atomic(&worker.join("grant.json"), text.as_bytes())?;
    Ok((checkout, grant, stale))
}

/** Capture everything a worker changed since its grant's base
 * Input
    - checkout: &Path - checkout
    - grant: &Grant - its grant
 * Output
    - Result<Patch, String>
*/
pub(crate) fn capture(checkout: &Path, grant: &Grant) -> Result<Patch, String> {
    safe_git(checkout, &["add", "-A"])?;
    let bytes = safe_git(
        checkout,
        &[
            "diff",
            "--cached",
            "--binary",
            "--full-index",
            "-M",
            &grant.base,
        ],
    )?;
    let status = safe_git(
        checkout,
        &["diff", "--cached", "--name-status", "-z", "-M", &grant.base],
    )?;
    let numstat = safe_git(
        checkout,
        &["diff", "--cached", "--numstat", "-z", "-M", &grant.base],
    )?;
    let summary = String::from_utf8_lossy(&safe_git(
        checkout,
        &["diff", "--cached", "--summary", "-M", &grant.base],
    )?)
    .into_owned();
    let raw = String::from_utf8_lossy(&safe_git(
        checkout,
        &["diff", "--cached", "--raw", "-z", "-M", &grant.base],
    )?)
    .into_owned();
    let mut files = Vec::new();
    let mut fields = status
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned());
    while let Some(code) = fields.next() {
        let (status, from, path) = match code.chars().next() {
            Some('R') | Some('C') => {
                let from = fields.next().unwrap_or_default();
                let to = fields.next().unwrap_or_default();
                ("renamed", Some(from), to)
            }
            Some('A') => ("added", None, fields.next().unwrap_or_default()),
            Some('D') => ("deleted", None, fields.next().unwrap_or_default()),
            Some('T') => ("type_changed", None, fields.next().unwrap_or_default()),
            _ => ("modified", None, fields.next().unwrap_or_default()),
        };
        files.push(Changed {
            path,
            status: status.into(),
            from,
            binary: false,
            mode: None,
            symlink: false,
            after: None,
        });
    }
    // Binary files: numstat shows "-\t-" for them
    let numstat = String::from_utf8_lossy(&numstat).into_owned();
    for line in numstat.split('\0') {
        let parts = line.splitn(3, '\t').collect::<Vec<_>>();
        if parts.len() == 3 && parts[0] == "-" && parts[1] == "-" {
            let path = parts[2].trim();
            if let Some(file) = files
                .iter_mut()
                .find(|file| file.path == path || (path.is_empty() && file.status == "renamed"))
            {
                file.binary = true;
            }
        }
    }
    // Modes: ":old new ..." in the raw listing; 120000 is a symbolic link
    for record in raw.split(':').filter(|record| !record.is_empty()) {
        let head = record.split('\0').next().unwrap_or_default();
        let parts = head.split_whitespace().collect::<Vec<_>>();
        let path = record
            .split('\0')
            .rfind(|part| !part.is_empty())
            .unwrap_or_default();
        if parts.len() >= 2 {
            if let Some(file) = files.iter_mut().find(|file| file.path == path) {
                if parts[0] == "120000" || parts[1] == "120000" {
                    file.symlink = true;
                }
                if parts[0] != parts[1] && parts[0] != "000000" && parts[1] != "000000" {
                    file.mode = Some(format!("{} => {}", parts[0], parts[1]));
                }
            }
        }
    }
    let _ = summary;
    for file in &mut files {
        if file.status != "deleted" {
            file.after = fs::symlink_metadata(checkout.join(&file.path))
                .ok()
                .map(|meta| {
                    if meta.file_type().is_symlink() {
                        fs::read_link(checkout.join(&file.path))
                            .map(|target| file_digest(target.to_string_lossy().as_bytes()))
                            .unwrap_or_default()
                    } else {
                        fs::read(checkout.join(&file.path))
                            .map(|bytes| file_digest(&bytes))
                            .unwrap_or_else(|_| "unreadable".into())
                    }
                });
        }
    }
    let ignored = String::from_utf8_lossy(&safe_git(
        checkout,
        &["status", "--porcelain", "--ignored", "-z"],
    )?)
    .split('\0')
    .filter_map(|entry| entry.strip_prefix("!! ").map(str::to_string))
    .collect::<Vec<_>>();
    safe_git(checkout, &["reset", "--quiet"])?;
    Ok(Patch {
        digest: digest("protection/patch/v1", &[&bytes])[..32].to_string(),
        bytes,
        files,
        ignored,
    })
}

/** Check a patch before it may enter the trusted checkout: the policy and verifier paths, symbolic
 * links, the task scope, and the guard's decision for each file (the same evaluator as the hooks)
 * Input
    - workspace: &Workspace - trusted repository
    - effective: &Effective - the lease as it applies now
    - checkout: &Path - the worker's checkout (new contents are read from it)
    - patch: &Patch - the patch
 * Output
    - Result<Vec<Finding>, String> - empty when it may be promoted
*/
pub(crate) fn verify(
    workspace: &Workspace,
    effective: &Effective,
    checkout: &Path,
    patch: &Patch,
) -> Result<Vec<Finding>, String> {
    let boundary = crate::scope::Boundary::load(workspace.clone())?;
    let mode = boundary.state.config.autonomy.mode.clone();
    let guard = boundary.guard(&mode);
    let mut findings = Vec::new();
    let mut add = |path: &str, decision: Decision, rule: &str, reason: String| {
        findings.push(Finding {
            path: path.into(),
            decision,
            rule: rule.into(),
            reason,
        })
    };
    for file in &patch.files {
        for path in std::iter::once(&file.path).chain(file.from.iter()) {
            if path.starts_with(".crane/")
                || effective
                    .policy
                    .verifier_paths
                    .iter()
                    .any(|glob| crate::platform::glob::matches(glob, path))
            {
                add(path, Decision::Deny, "POLICY_CHANGE_IN_PATCH", "a policy or verifier change cannot be promoted by the session it governs; an owner reviews it as its own change".into());
            }
            if !in_scope(&effective.lease.write_scopes, path) {
                add(
                    path,
                    Decision::Deny,
                    "OUT_OF_TASK_SCOPE",
                    format!(
                        "outside the task's write scope ({})",
                        effective.lease.write_scopes.join(", ")
                    ),
                );
            }
        }
        if file.symlink {
            add(
                &file.path,
                Decision::Deny,
                "SYMLINK_CHANGE",
                "a symbolic link could point outside the repository; links are not promoted".into(),
            );
        }
        let mut proposals = Vec::new();
        if let Some(from) = &file.from {
            proposals.push((from.clone(), Proposed::Delete));
        }
        let proposed = if file.status == "deleted" {
            Proposed::Delete
        } else if file.binary {
            Proposed::Unknown
        } else {
            match fs::read(checkout.join(&file.path))
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
            {
                Some(text) => Proposed::Content(text),
                None => Proposed::Unknown,
            }
        };
        proposals.push((file.path.clone(), proposed));
        for (path, proposed) in proposals {
            let action = AgentAction {
                tool: "crane-promotion".into(),
                operation: ToolOperation::Write,
                files: vec![FileChange {
                    path: workspace.root.join(&path).to_string_lossy().to_string(),
                    proposed,
                }],
                reads: Vec::new(),
                command: None,
                arguments: Vec::new(),
                digest: patch.digest.clone(),
            };
            let decided = guard.decide(&action);
            match decided.verdict.decision {
                Decision::Allow => {}
                decision => {
                    let rule = decided.rules.first().copied().unwrap_or("GUARD");
                    let decision = if decision == Decision::RequireApproval {
                        Decision::RequireApproval
                    } else {
                        Decision::Deny
                    };
                    add(
                        &path,
                        decision,
                        rule,
                        decided.verdict.reasons.first().cloned().unwrap_or_default(),
                    );
                }
            }
        }
    }
    findings.sort_by(|a, b| (&a.path, &a.rule).cmp(&(&b.path, &b.rule)));
    findings.dedup();
    Ok(findings)
}

/** The digest of a trusted file now ("missing" when absent)
 * Input
    - root: &Path - trusted worktree
    - path: &str - repository path
 * Output
    - String
*/
fn trusted_digest(root: &Path, path: &str) -> String {
    fs::read(root.join(path)).map_or_else(|_| "missing".to_string(), |bytes| file_digest(&bytes))
}

/** What a worker started from for one path: the person's edit, or the baseline commit
 * Input
    - workspace: &Workspace - trusted repository
    - lease: &Lease - lease
    - grant: &Grant - grant
    - path: &str - repository path
 * Output
    - String - digest ("missing" when absent)
*/
fn started_from(workspace: &Workspace, lease: &Lease, grant: &Grant, path: &str) -> String {
    if let Some(digest) = grant.start.get(path) {
        return digest.clone();
    }
    match git::show(&workspace.root, &lease.baseline.head, path) {
        Ok(Some(bytes)) => file_digest(&bytes),
        _ => "missing".into(),
    }
}

/** The outcome of a promotion attempt
 * Fields
    - promoted: bool - the patch is in the trusted checkout
    - quarantine: Option<String> - the quarantine ID when it was refused
    - findings: Vec<Finding> - why it was refused
    - files: Vec<Changed> - what it changes
    - digest: String - patch digest
    - execution: String - SUCCESS, FAILURE, or UNKNOWN (the readback disagreed)
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Promotion {
    pub(crate) promoted: bool,
    pub(crate) quarantine: Option<String>,
    pub(crate) findings: Vec<Finding>,
    pub(crate) files: Vec<Changed>,
    pub(crate) digest: String,
    pub(crate) execution: String,
}

/** Promote a worker's patch, or quarantine it
 * Input
    - workspace: &Workspace - trusted repository
    - dir: &Path - protection directory
    - lease_id: &str - lease
    - who: &str - actor
 * Output
    - Result<Promotion, String>
*/
pub(crate) fn promote(
    workspace: &Workspace,
    dir: &Path,
    lease_id: &str,
    who: &str,
) -> Result<Promotion, String> {
    let leases = Leases::open(workspace)?;
    let recorder = Recorder::open(dir);
    let lease = leases.get(lease_id)?;
    let grant = grant(dir, lease_id).ok_or_else(|| format!("NO_WORKER: {lease_id} has no isolated worker; run 'crane session run {lease_id} -- COMMAND'"))?;
    let checkout = worker_dir(dir, lease_id).join("checkout");
    let patch = capture(&checkout, &grant)?;
    let mut findings = Vec::new();
    // The lease must still allow it, under the same generation the worker was granted
    let state = crate::governance::state::State::load(workspace)?;
    let effective = match super::session::effective(workspace, &state, lease.clone()) {
        Ok(effective) => Some(effective),
        Err(error) => {
            let (code, message) = error
                .split_once(": ")
                .unwrap_or(("SESSION_INVALID", &error));
            findings.push(Finding {
                path: String::new(),
                decision: Decision::Deny,
                rule: code.into(),
                reason: message.into(),
            });
            None
        }
    };
    if grant.generation != lease.generation {
        findings.push(Finding { path: String::new(), decision: Decision::Deny, rule: "STALE_GENERATION".into(),
            reason: format!("the worker was granted generation {} but the session is at {}; work from before a pause or revocation never promotes", grant.generation, lease.generation) });
    }
    if patch.files.is_empty() {
        let _ = recorder.record(
            who,
            "promotion.empty",
            json!({"session": lease_id, "generation": lease.generation}),
        );
        return Ok(Promotion {
            promoted: false,
            quarantine: None,
            findings,
            files: Vec::new(),
            digest: patch.digest,
            execution: "SUCCESS".into(),
        });
    }
    if let Some(effective) = &effective {
        if lease.mode != super::model::Mode::Isolated {
            findings.push(Finding {
                path: String::new(),
                decision: Decision::Deny,
                rule: "NOT_ISOLATED".into(),
                reason: "only an isolated session promotes a worker's patch".into(),
            });
        }
        findings.extend(verify(workspace, effective, &checkout, &patch)?);
    }
    if !findings.is_empty() {
        let id = quarantine(dir, &lease, &grant, &patch, &findings, "verification")?;
        let _ = recorder.record(who, "promotion.quarantined", json!({"session": lease_id, "generation": lease.generation, "quarantine": id,
            "patch": patch.digest, "files": patch.files.iter().map(|file| &file.path).collect::<Vec<_>>(),
            "authorization": "QUARANTINE", "rules": findings.iter().map(|finding| &finding.rule).collect::<Vec<_>>()}));
        return Ok(Promotion {
            promoted: false,
            quarantine: Some(id),
            findings,
            files: patch.files,
            digest: patch.digest,
            execution: "NOT_ATTEMPTED".into(),
        });
    }
    apply(
        workspace, dir, &lease, &grant, &checkout, patch, who, &recorder,
    )
}

/** Apply a verified patch to the trusted checkout under the lock: re-read every touched file, apply
 * only when each is exactly what the worker started from, then read them back
 * Input
    - workspace: &Workspace - trusted repository
    - dir: &Path - protection directory
    - lease: &Lease - lease
    - grant: &Grant - grant
    - checkout: &Path - worker checkout
    - patch: Patch - verified patch
    - who: &str - actor
    - recorder: &Recorder - evidence
 * Output
    - Result<Promotion, String>
*/
#[allow(clippy::too_many_arguments)]
fn apply(
    workspace: &Workspace,
    dir: &Path,
    lease: &Lease,
    grant: &Grant,
    checkout: &Path,
    patch: Patch,
    who: &str,
    recorder: &Recorder,
) -> Result<Promotion, String> {
    let _lock = Lock::acquire(&dir.join("promote.lock"))?;
    let mut findings = Vec::new();
    for file in &patch.files {
        for path in std::iter::once(&file.path).chain(file.from.iter()) {
            let now = trusted_digest(&workspace.root, path);
            let start = started_from(workspace, lease, grant, path);
            if now != start {
                findings.push(Finding { path: path.clone(), decision: Decision::Deny, rule: "BASELINE_CHANGED".into(),
                    reason: "the trusted file changed since the worker started (a concurrent edit); revalidate against the current file".into() });
            }
        }
    }
    if !findings.is_empty() {
        let id = quarantine(dir, lease, grant, &patch, &findings, "baseline")?;
        let _ = recorder.record(
            who,
            "promotion.quarantined",
            json!({"session": lease.id, "generation": lease.generation, "quarantine": id,
            "patch": patch.digest, "authorization": "QUARANTINE", "rules": ["BASELINE_CHANGED"]}),
        );
        return Ok(Promotion {
            promoted: false,
            quarantine: Some(id),
            findings,
            files: patch.files,
            digest: patch.digest,
            execution: "NOT_ATTEMPTED".into(),
        });
    }
    let file = std::env::temp_dir().join(format!("crane-promote-{}.patch", patch.digest));
    fs::write(&file, &patch.bytes).map_err(|error| error.to_string())?;
    let path = file.to_string_lossy().to_string();
    let root = &workspace.root;
    let check = git::git_bytes(
        Some(root),
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "apply",
            "--check",
            "--binary",
            &path,
        ],
    );
    let applied = check.and_then(|_| {
        git::git_bytes(
            Some(root),
            &["-c", "core.hooksPath=/dev/null", "apply", "--binary", &path],
        )
    });
    let _ = fs::remove_file(&file);
    if let Err(error) = applied {
        let finding = Finding {
            path: String::new(),
            decision: Decision::Deny,
            rule: "APPLY_FAILED".into(),
            reason: error,
        };
        let id = quarantine(
            dir,
            lease,
            grant,
            &patch,
            std::slice::from_ref(&finding),
            "apply",
        )?;
        let _ = recorder.record(who, "promotion.failed", json!({"session": lease.id, "generation": lease.generation, "quarantine": id, "patch": patch.digest, "execution": "FAILURE"}));
        return Ok(Promotion {
            promoted: false,
            quarantine: Some(id),
            findings: vec![finding],
            files: patch.files,
            digest: patch.digest,
            execution: "FAILURE".into(),
        });
    }
    // Readback: the trusted files must now be exactly the worker's
    let mismatched = patch
        .files
        .iter()
        .filter(|file| {
            trusted_digest(root, &file.path)
                != file.after.clone().unwrap_or_else(|| "missing".into())
                && !file.symlink
        })
        .map(|file| file.path.clone())
        .collect::<Vec<_>>();
    let execution = if mismatched.is_empty() {
        "SUCCESS"
    } else {
        "UNKNOWN"
    };
    // The worker continues from what was promoted
    let _ = safe_git(checkout, &["add", "-A"]);
    let _ = safe_git(
        checkout,
        &[
            "commit",
            "--quiet",
            "--allow-empty",
            "--no-verify",
            "-m",
            &format!("crane promoted {}", patch.digest),
        ],
    );
    if let Ok(head) = safe_git(checkout, &["rev-parse", "HEAD"]) {
        let mut next = grant.clone();
        next.base = String::from_utf8_lossy(&head).trim().to_string();
        for file in &patch.files {
            next.start.insert(
                file.path.clone(),
                file.after.clone().unwrap_or_else(|| "missing".into()),
            );
            if let Some(from) = &file.from {
                next.start.insert(from.clone(), "missing".into());
            }
        }
        if let Ok(text) = serde_json::to_string_pretty(&next) {
            let _ = write_atomic(
                &worker_dir(dir, &lease.id).join("grant.json"),
                text.as_bytes(),
            );
        }
    }
    let _ = recorder.record(who, "promotion.applied", json!({"session": lease.id, "generation": lease.generation, "patch": patch.digest,
        "files": patch.files.iter().map(|file| json!({"path": file.path, "status": file.status, "after": file.after})).collect::<Vec<_>>(),
        "authorization": "ALLOW", "execution": execution, "readback_mismatch": mismatched}));
    Ok(Promotion {
        promoted: true,
        quarantine: None,
        findings: Vec::new(),
        files: patch.files,
        digest: patch.digest,
        execution: execution.into(),
    })
}

/** Keep a refused patch for inspection
 * Input
    - dir: &Path - protection directory
    - lease: &Lease - lease
    - grant: &Grant - grant
    - patch: &Patch - patch
    - findings: &[Finding] - why
    - stage: &str - verification, baseline, apply, or stale
 * Output
    - Result<String, String> - the quarantine ID
*/
pub(crate) fn quarantine(
    dir: &Path,
    lease: &Lease,
    grant: &Grant,
    patch: &Patch,
    findings: &[Finding],
    stage: &str,
) -> Result<String, String> {
    let id = format!(
        "q_{}",
        &digest(
            "protection/quarantine/v1",
            &[
                lease.id.as_bytes(),
                patch.digest.as_bytes(),
                &now_unix().to_be_bytes()
            ]
        )[..12]
    );
    let folder = dir.join("quarantine").join(&id);
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    fs::write(folder.join("patch.diff"), &patch.bytes).map_err(|error| error.to_string())?;
    let report = json!({
        "schema": super::model::SCHEMA, "id": id, "session": lease.id, "generation": grant.generation, "task": lease.task, "agent": lease.agent,
        "stage": stage, "state": "quarantined", "created_at": now_unix(), "patch": patch.digest,
        "files": patch.files, "ignored": patch.ignored, "findings": findings,
        "releasable": findings.iter().all(|finding| finding.decision == Decision::RequireApproval),
    });
    write_atomic(
        &folder.join("report.json"),
        serde_json::to_string_pretty(&report)
            .map_err(|error| error.to_string())?
            .as_bytes(),
    )?;
    Ok(id)
}

/** Every quarantined patch, newest first
 * Input
    - dir: &Path - protection directory
 * Output
    - Vec<Value> - reports
*/
pub(crate) fn quarantined(dir: &Path) -> Vec<Value> {
    let mut reports = fs::read_dir(dir.join("quarantine"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| fs::read_to_string(entry.path().join("report.json")).ok())
        .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
        .collect::<Vec<_>>();
    reports.sort_by(|a, b| {
        b["created_at"]
            .as_u64()
            .cmp(&a["created_at"].as_u64())
            .then(a["id"].as_str().cmp(&b["id"].as_str()))
    });
    reports
}

/** Read one quarantine report and its diff
 * Input
    - dir: &Path - protection directory
    - id: &str - q_...
 * Output
    - Result<(Value, String), String>
*/
pub(crate) fn quarantine_item(dir: &Path, id: &str) -> Result<(Value, String), String> {
    if !id.starts_with("q_") || id.contains(['/', '\\', '.']) {
        return Err(format!("QUARANTINE_UNKNOWN: '{id}' is not a quarantine ID"));
    }
    let folder = dir.join("quarantine").join(id);
    let report = fs::read_to_string(folder.join("report.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .ok_or_else(|| format!("QUARANTINE_UNKNOWN: no quarantined patch {id}"))?;
    let diff = fs::read(folder.join("patch.diff"))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    Ok((report, diff))
}

/** Change a quarantined patch's state (discard deletes the patch; review records the request)
 * Input
    - dir: &Path - protection directory
    - id: &str - q_...
    - state: &str - discarded or review_requested
    - who: &str - actor
    - reason: &str - why
 * Output
    - Result<Value, String> - the updated report
*/
pub(crate) fn set_quarantine(
    dir: &Path,
    id: &str,
    state: &str,
    who: &str,
    reason: &str,
) -> Result<Value, String> {
    let (mut report, _) = quarantine_item(dir, id)?;
    if report["state"] == "discarded" {
        return Err(format!("QUARANTINE_DISCARDED: {id} was already discarded"));
    }
    let folder = dir.join("quarantine").join(id);
    if state == "discarded" {
        let _ = fs::remove_file(folder.join("patch.diff"));
    }
    report["state"] = json!(state);
    report["history"] = json!([
        report["history"].as_array().cloned().unwrap_or_default(),
        vec![json!({"state": state, "by": who, "at": now_unix(), "reason": reason})]
    ]
    .concat());
    write_atomic(
        &folder.join("report.json"),
        serde_json::to_string_pretty(&report)
            .map_err(|error| error.to_string())?
            .as_bytes(),
    )?;
    Ok(report)
}
