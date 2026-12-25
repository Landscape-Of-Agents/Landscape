// Post-execution verification of a session that worked in the trusted checkout (observe and
// enforce): what actually changed since admission, measured against the lease's baseline (HEAD
// then, plus the person's own edits then, which are left out unless they changed again), with
// tracked and untracked files, renames, deletions, mode and symlink changes, and binary or
// unreadable content; which recorded operation each change belongs to; which allowed operations
// never reported back (a missing callback leaves their outcome UNKNOWN); and the signed
// governance check of protected selections. A session that lost coverage says so even when the
// final tree looks right.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde::Serialize;
use serde_json::{json, Value};

use super::evidence::Recorder;
use super::hook::{ops, update_ops, OpRecord};
use super::model::{Lease, LeaseState};
use super::session::{self, file_digest, Leases};
use crate::governance::workspace::Workspace;
use crate::platform::{actor, git, now_unix};
use crate::telemetry::model::Decision;

/** One file that differs from the baseline
 * Fields
    - path: String - repository path
    - status: String - added, modified, deleted, renamed, type_changed, untracked
    - from: Option<String> - old path of a rename
    - binary: bool - not text
    - mode: Option<String> - mode change
    - symlink: bool - a symbolic link
    - unreadable: bool - could not be read
    - attribution: String - op_... of the write that names it, "command" when only a shell or
      other tool could have made it, or "none"
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Delta {
    pub(crate) path: String,
    pub(crate) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) from: Option<String>,
    pub(crate) binary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mode: Option<String>,
    pub(crate) symlink: bool,
    pub(crate) unreadable: bool,
    pub(crate) attribution: String,
}

/** The assessment of a session's actual effect
 * Fields
    - session: String - lease
    - delta: Vec<Delta> - what changed
    - preserved_user_edits: usize - files the person had changed before and that are unchanged
    - missing_callbacks: Vec<String> - allowed operations that never reported back
    - unattributed: Vec<String> - changes no recorded operation explains
    - protected: Vec<Value> - governance findings (protected selections, markers)
    - coverage_lost: Vec<String> - reasons the session was not fully observed
    - reconcile: Vec<String> - operations still uncertain
    - assessment: String - COMPLIANT, VIOLATION, SUSPICIOUS, or UNRESOLVED
    - reasons: Vec<String> - why
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Assessment {
    pub(crate) session: String,
    pub(crate) delta: Vec<Delta>,
    pub(crate) preserved_user_edits: usize,
    pub(crate) missing_callbacks: Vec<String>,
    pub(crate) unattributed: Vec<String>,
    pub(crate) protected: Vec<Value>,
    pub(crate) coverage_lost: Vec<String>,
    pub(crate) reconcile: Vec<String>,
    pub(crate) assessment: String,
    pub(crate) reasons: Vec<String>,
}

/** Split a NUL-separated git listing
 * Input
    - bytes: &[u8] - output
 * Output
    - Vec<String>
*/
fn fields(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

/** What differs from the baseline commit now, without the person's unchanged earlier edits
 * Input
    - workspace: &Workspace - repository
    - lease: &Lease - lease
 * Output
    - Result<(Vec<Delta>, usize), String> - the changes and how many earlier edits were left as they were
*/
pub(crate) fn changes(workspace: &Workspace, lease: &Lease) -> Result<(Vec<Delta>, usize), String> {
    let root = &workspace.root;
    let base = &lease.baseline.head;
    let mut delta = BTreeMap::<String, Delta>::new();
    let mut add = |path: String, status: &str, from: Option<String>| {
        delta.entry(path.clone()).or_insert(Delta {
            path,
            status: status.into(),
            from,
            binary: false,
            mode: None,
            symlink: false,
            unreadable: false,
            attribution: "none".into(),
        });
    };
    let listing = fields(&git::git_bytes(
        Some(root),
        &["diff", base, "-M", "--name-status", "-z", "--"],
    )?);
    let mut items = listing.into_iter();
    while let Some(code) = items.next() {
        match code.chars().next() {
            Some('R') | Some('C') => {
                let from = items.next().unwrap_or_default();
                let to = items.next().unwrap_or_default();
                add(to, "renamed", Some(from));
            }
            Some('A') => add(items.next().unwrap_or_default(), "added", None),
            Some('D') => add(items.next().unwrap_or_default(), "deleted", None),
            Some('T') => add(items.next().unwrap_or_default(), "type_changed", None),
            _ => add(items.next().unwrap_or_default(), "modified", None),
        }
    }
    for path in fields(&git::git_bytes(
        Some(root),
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?) {
        add(path, "untracked", None);
    }
    let raw = String::from_utf8_lossy(&git::git_bytes(
        Some(root),
        &["diff", base, "--raw", "-z", "--"],
    )?)
    .into_owned();
    for record in raw.split(':').filter(|record| !record.is_empty()) {
        let parts = record
            .split('\0')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        let modes = parts
            .first()
            .map(|head| head.split_whitespace().collect::<Vec<_>>())
            .unwrap_or_default();
        if let (Some(path), true) = (parts.last(), modes.len() >= 2) {
            if let Some(item) = delta.get_mut(*path) {
                item.symlink = modes[0] == "120000" || modes[1] == "120000";
                if modes[0] != modes[1] && modes[0] != "000000" && modes[1] != "000000" {
                    item.mode = Some(format!("{} => {}", modes[0], modes[1]));
                }
            }
        }
    }
    let numstat = String::from_utf8_lossy(&git::git_bytes(
        Some(root),
        &["diff", base, "--numstat", "-z", "--"],
    )?)
    .into_owned();
    for line in numstat.split('\0') {
        let parts = line.splitn(3, '\t').collect::<Vec<_>>();
        if parts.len() == 3 && parts[0] == "-" {
            if let Some(item) = delta.get_mut(parts[2].trim()) {
                item.binary = true;
            }
        }
    }
    let mut preserved = 0;
    let mut result = Vec::new();
    for (path, mut item) in delta {
        if path.starts_with(".crane/") {
            continue;
        }
        let meta = fs::symlink_metadata(root.join(&path));
        let digest = match &meta {
            Ok(meta) if meta.file_type().is_symlink() => {
                item.symlink = true;
                fs::read_link(root.join(&path))
                    .map(|target| file_digest(target.to_string_lossy().as_bytes()))
                    .unwrap_or_default()
            }
            Ok(_) => match fs::read(root.join(&path)) {
                Ok(bytes) => {
                    if item.status == "untracked" && !crate::platform::files::is_text(&bytes) {
                        item.binary = true;
                    }
                    file_digest(&bytes)
                }
                Err(_) => {
                    item.unreadable = true;
                    "unreadable".into()
                }
            },
            Err(_) => "missing".into(),
        };
        if lease.baseline.dirty.get(&path) == Some(&digest) {
            preserved += 1;
            continue;
        }
        result.push(item);
    }
    // A file the person had changed and that is back to the baseline commit also changed
    for (path, digest) in &lease.baseline.dirty {
        if result.iter().any(|item| &item.path == path) || path.starts_with(".crane/") {
            continue;
        }
        let now = fs::read(root.join(path))
            .map_or_else(|_| "missing".to_string(), |bytes| file_digest(&bytes));
        if &now != digest {
            result.push(Delta {
                path: path.clone(),
                status: "reverted".into(),
                from: None,
                binary: false,
                mode: None,
                symlink: false,
                unreadable: false,
                attribution: "none".into(),
            });
        }
    }
    Ok((result, preserved))
}

/** Assess a session's actual effect against what it was allowed and observed to do
 * Input
    - workspace: &Workspace - repository
    - lease: &Lease - lease
 * Output
    - Result<Assessment, String>
*/
pub(crate) fn assess(workspace: &Workspace, lease: &Lease) -> Result<Assessment, String> {
    let dir = session::dir(workspace)?;
    let (mut delta, preserved_user_edits) = changes(workspace, lease)?;
    let records = ops(&dir, &lease.id);
    let allowed = records
        .values()
        .filter(|record| record.decision == Decision::Allow)
        .collect::<Vec<&OpRecord>>();
    let commands = allowed
        .iter()
        .any(|record| matches!(record.effect.as_str(), "execute" | "other"));
    let mut unattributed = Vec::new();
    for item in &mut delta {
        let named = allowed.iter().find(|record| {
            record.effect == "write"
                && record.resources.iter().any(|resource| {
                    resource.path == item.path
                        || item.from.as_deref() == Some(resource.path.as_str())
                })
        });
        item.attribution = match named {
            Some(record) => record.op.clone(),
            None if commands => "command".into(),
            None => {
                unattributed.push(item.path.clone());
                "none".into()
            }
        };
    }
    let missing_callbacks = allowed
        .iter()
        .filter(|record| record.execution.is_none() && record.effect != "read")
        .map(|record| record.op.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let protected = match crate::governance::verify::evaluate(workspace, &crate::governance::verify::Options::default()) {
        Ok((report, _)) => report
            .findings
            .iter()
            .filter(|finding| finding.blocking())
            .map(|finding| json!({"code": finding.code, "message": finding.message, "selection": finding.selection, "path": finding.path}))
            .collect(),
        Err(error) => vec![json!({"code": "GOVERNANCE_UNAVAILABLE", "message": error})],
    };
    let mut coverage_lost = lease.coverage_lost.clone();
    for op in &missing_callbacks {
        coverage_lost.push(format!(
            "MISSING_CALLBACK: {op} was allowed but never reported its outcome"
        ));
    }
    if delta.iter().any(|item| item.unreadable) {
        coverage_lost.push("UNREADABLE_CONTENT: some changed files could not be read".into());
    }
    let mut reasons = Vec::new();
    let assessment = if !protected.is_empty() {
        reasons.push("protected code or signed governance changed".into());
        "VIOLATION"
    } else if !unattributed.is_empty() {
        reasons.push(format!(
            "{} change(s) outside every recorded operation",
            unattributed.len()
        ));
        "SUSPICIOUS"
    } else if !coverage_lost.is_empty() || !lease.reconcile.is_empty() {
        reasons.push(
            "the session was not fully observed; its final tree cannot be called verified".into(),
        );
        "UNRESOLVED"
    } else if delta.iter().any(|item| item.attribution == "command") {
        reasons.push("some changes are explained only by shell commands, whose effects were not proposed beforehand".into());
        "UNRESOLVED"
    } else {
        "COMPLIANT"
    };
    Ok(Assessment {
        session: lease.id.clone(),
        delta,
        preserved_user_edits,
        missing_callbacks,
        unattributed,
        protected,
        coverage_lost,
        reconcile: lease.reconcile.clone(),
        assessment: assessment.into(),
        reasons,
    })
}

/** Close a session: assess it, record the result, and end the lease
 * Input
    - workspace: &Workspace - repository
    - id: &str - ses_...
    - reason: &str - why
 * Output
    - Result<(Lease, Assessment), String>
*/
pub(crate) fn close(
    workspace: &Workspace,
    id: &str,
    reason: &str,
) -> Result<(Lease, Assessment), String> {
    crate::trust::require_human("crane session close")?;
    let leases = Leases::open(workspace)?;
    let lease = leases.get(id)?;
    if lease.state == LeaseState::Closed {
        return Err(format!("SESSION_CLOSED: {id} is already closed"));
    }
    let assessment = assess(workspace, &lease)?;
    let who = actor();
    let recorder = Recorder::open(&leases.dir);
    let recorded = recorder.record(&who, "session.assessed", json!({
        "session": id, "generation": lease.generation, "assessment": assessment.assessment,
        "changed": assessment.delta.iter().map(|item| {
            // The content now, so an independent verifier can tell whether the candidate it is
            // given is the one that was assessed
            let after = fs::read(workspace.root.join(&item.path)).map_or_else(|_| "missing".to_string(), |bytes| file_digest(&bytes));
            json!({"path": item.path, "status": item.status, "attribution": item.attribution, "after": after})
        }).collect::<Vec<_>>(),
        "missing_callbacks": assessment.missing_callbacks, "unattributed": assessment.unattributed,
        "protected": assessment.protected.iter().map(|finding| finding["code"].clone()).collect::<Vec<_>>(),
        "coverage_lost": assessment.coverage_lost,
    }));
    let lease = leases.update(id, |lease, _| {
        lease.state = LeaseState::Closed;
        lease.state_reason = Some(format!("close: {reason}"));
        lease.closed_at = Some(now_unix());
        lease.assessment = Some(assessment.assessment.clone());
        if recorded.is_err() {
            lease
                .coverage_lost
                .push("EVIDENCE_UNAVAILABLE at close".into());
        }
        Ok(())
    })?;
    let _ = recorder.record(&who, "session.closed", json!({"session": id, "generation": lease.generation, "assessment": assessment.assessment, "reason": reason}));
    Ok((lease, assessment))
}

/** Reconcile operations whose outcome is uncertain: read the files they named and settle them as
 * observed now (never by retrying them)
 * Input
    - workspace: &Workspace - repository
    - id: &str - ses_...
 * Output
    - Result<Vec<Value>, String> - one entry per settled operation
*/
pub(crate) fn reconcile(workspace: &Workspace, id: &str) -> Result<Vec<Value>, String> {
    crate::trust::require_human("crane session reconcile")?;
    let leases = Leases::open(workspace)?;
    let lease = leases.get(id)?;
    let dir = session::dir(workspace)?;
    let records = ops(&dir, id);
    let recorder = Recorder::open(&dir);
    let mut settled = Vec::new();
    for record in records.values().filter(|record| {
        record.decision == Decision::Allow
            && (record.execution.is_none() || lease.reconcile.contains(&record.op))
    }) {
        let observed = record
            .resources
            .iter()
            .filter(|resource| resource.kind == "file")
            .map(|resource| {
                let now = fs::read(workspace.root.join(&resource.path)).map_or_else(|_| "missing".to_string(), |bytes| file_digest(&bytes));
                json!({"path": resource.path, "before": resource.before, "now": now,
                    "changed": resource.before.as_deref() != Some(now.as_str()),
                    "matches_proposal": record.proposed.get(&resource.path).map(|expected| expected == &now)})
            })
            .collect::<Vec<_>>();
        // Only a write whose proposed content is now on disk is settled as SUCCESS; anything else
        // stays UNKNOWN, with what was seen
        let outcome = if record.effect == "write"
            && !record.proposed.is_empty()
            && observed
                .iter()
                .all(|item| item["matches_proposal"] != false)
        {
            "SUCCESS"
        } else {
            "UNKNOWN"
        };
        let entry = json!({"session": id, "generation": record.generation, "op": record.op, "execution": outcome, "observed": observed, "reconciled": true});
        recorder.record(&actor(), "operation.reconciled", entry.clone())?;
        settled.push(entry);
    }
    let outcomes: BTreeMap<String, String> = settled
        .iter()
        .filter_map(|entry| {
            Some((
                entry["op"].as_str()?.to_string(),
                entry["execution"].as_str()?.to_string(),
            ))
        })
        .collect();
    update_ops(&dir, id, |records| {
        for record in records.values_mut() {
            if let Some(outcome) = outcomes.get(&record.op) {
                record.execution = Some(outcome.clone());
                record.observed_at = Some(now_unix());
            }
        }
    })?;
    leases.update(id, |lease, _| {
        lease.reconcile.clear();
        Ok(())
    })?;
    Ok(settled)
}
