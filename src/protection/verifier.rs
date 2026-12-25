// The independent verifier ('crane verify'): a headless check of a candidate change, run by CI with
// a trusted Crane build. It takes an explicit base and head, reconstructs the change from git
// objects (never from the working tree), and judges it under the base revision's signed policy
// (whose manifest must verify under keys this machine trusts), so nothing a candidate changes in
// .crane, the workflows, or the hook settings can authorize the same patch: such a change is
// reported as a policy or verifier change that needs review. Checks: protected selections, flow
// contracts (the existing merge gate, run as the same trusted binary), policy and verifier paths,
// the task scope and freshness of any session evidence offered, and the evidence chain itself.
// The verdict is bound to repository, base, head, evaluated tree, policy digest, and verifier
// version; its JSON has no timestamps, so clean runs are byte-identical.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::Serialize;
use serde_json::{json, Value};

use super::evidence::{verify_entries, Checkpoint};
use super::model::{in_scope, Policy, SCHEMA};
use super::policy::Store;
use super::session::file_digest;
use crate::governance::audit::Entry;
use crate::governance::state::{self, RegistryFile, State, PROTECTION_FILE};
use crate::governance::workspace::Workspace;
use crate::platform::git;
use crate::selection::anchors::{find_markers, normalize, Boundary, MarkerKind};
use crate::selection::registry::{Operation as SelectionOperation, Status};

/** Schema of a verdict */
pub(crate) const VERDICT_SCHEMA: &str = "crane.verdict/v1";

/** What to verify
 * Fields
    - base: String - trusted base revision
    - head: String - candidate revision
    - evidence: Vec<PathBuf> - session evidence bundles ('crane evidence export')
    - require_evidence: bool - missing evidence makes the verdict UNRESOLVED
    - no_candidate_code: bool - never run the candidate's tests (a privileged reporter); rules that
      need them stay unresolved unless validated evidence is imported
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Request {
    pub(crate) base: String,
    pub(crate) head: String,
    pub(crate) evidence: Vec<PathBuf>,
    pub(crate) require_evidence: bool,
    pub(crate) no_candidate_code: bool,
}

/** One check of the verdict
 * Fields
    - id: String - stable check ID
    - required: bool - its failure or unresolved state decides the verdict
    - status: String - PASS, FAIL, UNRESOLVED, REVIEW, or NOT_APPLICABLE
    - findings: Vec<Value> - {code, message, path?}
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Check {
    pub(crate) id: String,
    pub(crate) required: bool,
    pub(crate) status: String,
    pub(crate) findings: Vec<Value>,
}

/** The verdict
 * Fields
    - schema: String - VERDICT_SCHEMA
    - subject: Value - repository, base, merge base, head, tree, policy digest, verifier
    - assessment: String - COMPLIANT, VIOLATION, SUSPICIOUS (review needed), or UNRESOLVED
    - checks: Vec<Check> - in a fixed order
    - changed: Vec<String> - paths the candidate changes
    - limitations: Vec<String> - what this verdict does not establish
    - evidence: Vec<Value> - the evidence references and what was found in them
    - contract_report: Value - the contract gate's full JSON report (not serialized; Null when the
      gate did not run)
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Verdict {
    pub(crate) schema: String,
    pub(crate) subject: Value,
    pub(crate) assessment: String,
    pub(crate) checks: Vec<Check>,
    pub(crate) changed: Vec<String>,
    pub(crate) limitations: Vec<String>,
    pub(crate) evidence: Vec<Value>,
    #[serde(skip)]
    pub(crate) contract_report: Value,
}

impl Verdict {
    /** The exit code of the verdict (0 compliant, 3 violation, 4 review, 5 unresolved)
     * Input
        - None (uses self)
     * Output
        - i32
    */
    pub(crate) fn exit_code(&self) -> i32 {
        match self.assessment.as_str() {
            "COMPLIANT" => 0,
            "VIOLATION" => 3,
            "SUSPICIOUS" => 4,
            _ => 5,
        }
    }
}

/** A finding
 * Input
    - code: &str - reason code
    - message: String - one line
    - path: Option<&str> - file
 * Output
    - Value
*/
fn finding(code: &str, message: String, path: Option<&str>) -> Value {
    match path {
        Some(path) => json!({"code": code, "message": message, "path": path}),
        None => json!({"code": code, "message": message}),
    }
}

/** A check from its findings
 * Input
    - id: &str - check ID
    - required: bool - decides the verdict
    - status: &str - status when there are findings
    - findings: Vec<Value> - findings
 * Output
    - Check
*/
fn check(id: &str, required: bool, status: &str, findings: Vec<Value>) -> Check {
    Check {
        id: id.into(),
        required,
        status: if findings.is_empty() {
            "PASS".into()
        } else {
            status.into()
        },
        findings,
    }
}

/** Resolve a revision to a commit
 * Input
    - workspace: &Workspace - repository
    - revision: &str - name
 * Output
    - Result<String, String>
*/
fn commit(workspace: &Workspace, revision: &str) -> Result<String, String> {
    git::git_in(
        &workspace.root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{revision}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("{revision} is not a commit in this repository"))
}

/** The text of a file at a revision
 * Input
    - workspace: &Workspace - repository
    - revision: &str - commit
    - path: &str - file
 * Output
    - Option<String>
*/
fn text_at(workspace: &Workspace, revision: &str, path: &str) -> Option<String> {
    git::show(&workspace.root, revision, path)
        .ok()
        .flatten()
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

/** The protected text of a preserved selection in a file: the lines between its markers, with
 * nested target selections blanked (they may change)
 * Input
    - path: &str - file (for its comment syntax)
    - text: &str - content
    - id: &str - selection ID
    - targets: &BTreeSet<String> - IDs of target selections
 * Output
    - Option<String> - None when the selection's markers are not both present once
*/
fn protected_text(path: &str, text: &str, id: &str, targets: &BTreeSet<String>) -> Option<String> {
    let markers = find_markers(path, text);
    let find = |wanted: &str, boundary: Boundary| {
        markers
            .iter()
            .filter(|marker| {
                marker.kind == MarkerKind::Selection
                    && marker.id.as_deref() == Some(wanted)
                    && marker.boundary == Some(boundary)
                    && marker.problem.is_none()
            })
            .map(|marker| marker.line)
            .collect::<Vec<_>>()
    };
    let (starts, ends) = (find(id, Boundary::Start), find(id, Boundary::End));
    let ([start], [end]) = (starts.as_slice(), ends.as_slice()) else {
        return None;
    };
    let lines = text.lines().collect::<Vec<_>>();
    let mut blank = BTreeSet::new();
    for target in targets {
        if let ([s], [e]) = (
            find(target, Boundary::Start).as_slice(),
            find(target, Boundary::End).as_slice(),
        ) {
            if s > start && e < end {
                blank.extend((s + 1)..*e);
            }
        }
    }
    let kept = ((start + 1)..*end)
        .filter_map(|line| {
            lines.get(line - 1).map(|text| {
                if blank.contains(&line) {
                    "<target>"
                } else {
                    text
                }
            })
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some(normalize(&kept))
}

/** Verify a candidate change
 * Input
    - workspace: &Workspace - repository (its git objects; the working tree is not read)
    - request: &Request - base, head, evidence
 * Output
    - Result<Verdict, String> - Error only when the revisions cannot be resolved
*/
pub(crate) fn verify(workspace: &Workspace, request: &Request) -> Result<Verdict, String> {
    let base = commit(workspace, &request.base)?;
    let head = commit(workspace, &request.head)?;
    let merge_base = git::git_in(&workspace.root, &["merge-base", &base, &head])
        .unwrap_or_else(|_| base.clone());
    let tree = git::git_in(&workspace.root, &["rev-parse", &format!("{head}^{{tree}}")])?;
    let changed = String::from_utf8_lossy(&git::git_bytes(
        Some(&workspace.root),
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            &merge_base,
            &head,
        ],
    )?)
    .split('\0')
    .filter(|path| !path.is_empty())
    .map(str::to_string)
    .collect::<Vec<_>>();
    let mut checks = Vec::new();
    let mut limitations = vec![
        "candidate tests are not run by the verifier; required tests run through flow contracts with the trusted configuration".to_string(),
        "evidence offered with the change is anchored only by the recording machine's key".to_string(),
    ];
    // 1. The base revision's signed policy
    let mut policy_findings = Vec::new();
    let protection = state::store_at_revision(
        workspace,
        &merge_base,
        PROTECTION_FILE,
        |manifest| manifest.protection_digest.as_str(),
        state::protection_digest,
    );
    let registry: Option<RegistryFile> = text_at(workspace, &merge_base, ".crane/registry.json")
        .and_then(|text| serde_json::from_str(&text).ok());
    let (policy, policy_digest) = match (&protection, &registry) {
        (Ok(store), Some(registry)) => {
            let manifest_head = registry
                .manifest
                .as_ref()
                .map(|manifest| manifest.head[..32].to_string())
                .unwrap_or_default();
            let store = Store::from_value(store.as_ref()).ok().flatten();
            let current = store.as_ref().and_then(|store| store.current().cloned());
            let digest = match &current {
                Some(version) => format!("{}:{manifest_head}", version.policy_version),
                None => format!("governance:{manifest_head}"),
            };
            (
                current.map(|version| version.policy).unwrap_or_default(),
                digest,
            )
        }
        (Err(error), _) => {
            policy_findings.push(finding(
                "BASE_POLICY_UNVERIFIED",
                format!("{error}; give this machine the trusted keys (CRANE_TRUSTED_PUBLIC_KEYS)"),
                None,
            ));
            (Policy::default(), "unverified".into())
        }
        (Ok(_), None) => {
            policy_findings.push(finding(
                "BASE_POLICY_UNVERIFIED",
                "the base revision has no readable .crane/registry.json".into(),
                None,
            ));
            (Policy::default(), "unverified".into())
        }
    };
    let base_verified = policy_findings.is_empty();
    checks.push(check("base_policy", true, "UNRESOLVED", policy_findings));
    // 2. Policy and verifier changes in the candidate: reviewable, never self-authorizing
    let verifier_changes = changed
        .iter()
        .filter(|path| path.starts_with(".crane/") || policy.verifier_paths.iter().any(|glob| crate::platform::glob::matches(glob, path)))
        .map(|path| finding("POLICY_OR_VERIFIER_CHANGED", "the candidate changes policy or verifier configuration; it is judged under the base policy and needs an owner's review".into(), Some(path)))
        .collect::<Vec<_>>();
    checks.push(check("policy_changes", true, "REVIEW", verifier_changes));
    // 3. Protected selections of the base, as they are at head
    let mut protected = Vec::new();
    if let (true, Some(registry)) = (base_verified, &registry) {
        let records_ok = registry.manifest.as_ref().is_some_and(|manifest| {
            let state = State {
                registry: registry.clone(),
                ..State::default()
            };
            state.covered()[0] == manifest.records_digest
        });
        if !records_ok {
            protected.push(finding(
                "BASE_REGISTRY_TAMPERED",
                "the base registry's selections do not match its signed manifest".into(),
                None,
            ));
        } else {
            let targets = registry
                .selections
                .iter()
                .filter(|record| record.operation == SelectionOperation::Target)
                .map(|record| record.id.clone())
                .collect::<BTreeSet<_>>();
            for record in registry.selections.iter().filter(|record| {
                record.operation == SelectionOperation::Preserve && record.status == Status::Active
            }) {
                let path = &record.current.span.path;
                if !changed.iter().any(|changed| changed == path) {
                    continue;
                }
                let before = text_at(workspace, &merge_base, path)
                    .and_then(|text| protected_text(path, &text, &record.id, &targets));
                let after = text_at(workspace, &head, path)
                    .and_then(|text| protected_text(path, &text, &record.id, &targets));
                match (before, after) {
                    (Some(before), Some(after)) if before == after => {}
                    (Some(_), Some(_)) => protected.push(finding(
                        "PROTECTED_CHANGED",
                        format!("protected selection {} changed", record.id),
                        Some(path),
                    )),
                    (Some(_), None) => protected.push(finding(
                        "PROTECTED_MARKERS_REMOVED",
                        format!(
                            "the markers of protected selection {} were removed or broken",
                            record.id
                        ),
                        Some(path),
                    )),
                    (None, _) => protected.push(finding(
                        "PROTECTED_UNRESOLVED",
                        format!(
                            "protected selection {} has no markers at the base",
                            record.id
                        ),
                        Some(path),
                    )),
                }
            }
        }
    }
    let protected_status = if protected.iter().any(|item| {
        item["code"] == "PROTECTED_UNRESOLVED" || item["code"] == "BASE_REGISTRY_TAMPERED"
    }) {
        "UNRESOLVED"
    } else {
        "FAIL"
    };
    checks.push(if base_verified {
        check("protected_selections", true, protected_status, protected)
    } else {
        Check {
            id: "protected_selections".into(),
            required: true,
            status: "UNRESOLVED".into(),
            findings: vec![finding(
                "BASE_POLICY_UNVERIFIED",
                "not checked without a verified base".into(),
                None,
            )],
        }
    });
    // 4. Flow contracts: the existing merge gate under the base's signed contracts
    let contracts_at_base = text_at(workspace, &merge_base, ".crane/contracts.json").is_some();
    let mut contract_report = Value::Null;
    checks.push(if !contracts_at_base {
        Check {
            id: "flow_contracts".into(),
            required: true,
            status: "NOT_APPLICABLE".into(),
            findings: Vec::new(),
        }
    } else {
        let (check, report) =
            contracts_check(workspace, &merge_base, &head, request.no_candidate_code);
        contract_report = report;
        check
    });
    if request.no_candidate_code {
        limitations.push("the candidate's code was not run (privileged reporter); test and trace rules need imported evidence".into());
    }
    // 5. Evidence offered with the change
    let mut evidence_refs = Vec::new();
    let mut evidence_findings = Vec::new();
    let mut scope_findings = Vec::new();
    for path in &request.evidence {
        let (reference, findings, scopes, changed_by_session) =
            evidence_check(workspace, &head, path);
        evidence_findings.extend(findings);
        if let Some(scopes) = scopes {
            for file in changed
                .iter()
                .filter(|file| changed_by_session.contains(*file))
            {
                if !in_scope(&scopes, file) {
                    scope_findings.push(finding(
                        "OUT_OF_TASK_SCOPE",
                        format!(
                            "changed outside the session's write scope ({})",
                            scopes.join(", ")
                        ),
                        Some(file),
                    ));
                }
            }
        }
        evidence_refs.push(reference);
    }
    if request.evidence.is_empty() && request.require_evidence {
        evidence_findings.push(finding(
            "MISSING_EVIDENCE",
            "evidence is required for this change and none was given (--evidence FILE)".into(),
            None,
        ));
    }
    let evidence_status = if evidence_findings
        .iter()
        .any(|item| item["code"] == "SESSION_NOT_COMPLIANT")
    {
        "FAIL"
    } else {
        "UNRESOLVED"
    };
    checks.push(
        if request.evidence.is_empty() && !request.require_evidence {
            Check {
                id: "session_evidence".into(),
                required: false,
                status: "NOT_APPLICABLE".into(),
                findings: Vec::new(),
            }
        } else {
            check("session_evidence", true, evidence_status, evidence_findings)
        },
    );
    checks.push(if request.evidence.is_empty() {
        Check {
            id: "task_scope".into(),
            required: false,
            status: "NOT_APPLICABLE".into(),
            findings: Vec::new(),
        }
    } else {
        check("task_scope", true, "FAIL", scope_findings)
    });
    if request.evidence.is_empty() {
        limitations
            .push("no session evidence was offered, so the task scope was not checked".into());
    }
    let required = checks
        .iter()
        .filter(|check| check.required)
        .collect::<Vec<_>>();
    let assessment = if required.iter().any(|check| check.status == "FAIL") {
        "VIOLATION"
    } else if required.iter().any(|check| check.status == "UNRESOLVED") {
        "UNRESOLVED"
    } else if required.iter().any(|check| check.status == "REVIEW") {
        "SUSPICIOUS"
    } else {
        "COMPLIANT"
    };
    Ok(Verdict {
        schema: VERDICT_SCHEMA.into(),
        subject: json!({
            "schema": SCHEMA, "repository_id": workspace.repository_id, "base": base, "merge_base": merge_base, "head": head, "tree": tree,
            "policy_digest": policy_digest,
            "verifier": {"name": "crane", "version": env!("CARGO_PKG_VERSION")},
        }),
        assessment: assessment.into(),
        checks,
        changed,
        limitations,
        evidence: evidence_refs,
        contract_report,
    })
}

/** Run the flow contract merge gate with this same binary
 * Input
    - workspace: &Workspace - repository
    - base: &str - base commit
    - head: &str - head commit
    - no_tests: bool - do not run the candidate's tests
 * Output
    - (Check, Value) - the check and the gate's full JSON report (Null when it did not run)
*/
fn contracts_check(
    workspace: &Workspace,
    base: &str,
    head: &str,
    no_tests: bool,
) -> (Check, Value) {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            return (
                Check {
                    id: "flow_contracts".into(),
                    required: true,
                    status: "UNRESOLVED".into(),
                    findings: vec![finding("VERIFIER_UNAVAILABLE", error.to_string(), None)],
                },
                Value::Null,
            )
        }
    };
    let mut arguments = vec![
        "flow", "contract", "verify", "--stage", "merge", "--base", base, "--head", head,
        "--format", "json",
    ];
    if no_tests {
        arguments.push("--no-tests");
    }
    let output = std::process::Command::new(exe)
        .current_dir(&workspace.root)
        .args(&arguments)
        .stdin(std::process::Stdio::null())
        .output();
    let Ok(output) = output else {
        return (
            Check {
                id: "flow_contracts".into(),
                required: true,
                status: "UNRESOLVED".into(),
                findings: vec![finding(
                    "VERIFIER_UNAVAILABLE",
                    "the contract gate could not run".into(),
                    None,
                )],
            },
            Value::Null,
        );
    };
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    let status = match output.status.code() {
        Some(0) => "PASS",
        Some(3) => "FAIL",
        Some(4) => "REVIEW",
        _ => "UNRESOLVED",
    };
    let findings = report["data"]["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|result| result["outcome"] != "SATISFIED" && result["outcome"] != "NOT_APPLICABLE")
        .map(|result| {
            finding(
                result["outcome"].as_str().unwrap_or("UNRESOLVED"),
                format!(
                    "{} {}",
                    result["rule"].as_str().unwrap_or(""),
                    result["message"].as_str().unwrap_or("")
                )
                .trim()
                .to_string(),
                result["location"]["file"].as_str(),
            )
        })
        .collect::<Vec<_>>();
    let findings = if findings.is_empty() && status != "PASS" {
        vec![finding(
            "CONTRACT_GATE",
            report["message"]
                .as_str()
                .unwrap_or("the contract gate did not pass")
                .to_string(),
            None,
        )]
    } else {
        findings
    };
    (
        Check {
            id: "flow_contracts".into(),
            required: true,
            status: status.into(),
            findings,
        },
        report,
    )
}

/** Check one evidence bundle: its chain and checkpoint, the session's assessment, and that the
 * files it changed are, at head, exactly what it recorded (otherwise the evidence is stale)
 * Input
    - workspace: &Workspace - repository
    - head: &str - head commit
    - path: &PathBuf - bundle file
 * Output
    - (Value, Vec<Value>, Option<Vec<String>>, BTreeSet<String>) - the reference, findings, the
      session's write scopes, and the files it changed
*/
fn evidence_check(
    workspace: &Workspace,
    head: &str,
    path: &PathBuf,
) -> (Value, Vec<Value>, Option<Vec<String>>, BTreeSet<String>) {
    let mut findings = Vec::new();
    let mut changed = BTreeSet::new();
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            findings.push(finding(
                "EVIDENCE_UNREADABLE",
                format!("{}: {error}", path.display()),
                None,
            ));
            return (
                json!({"ref": path.display().to_string(), "status": "UNREADABLE"}),
                findings,
                None,
                changed,
            );
        }
    };
    let reference = format!("sha256-{}", file_digest(&bytes));
    let bundle: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let session = bundle["session"].as_str().unwrap_or_default().to_string();
    let entries: Vec<Entry> = serde_json::from_value(bundle["entries"].clone()).unwrap_or_default();
    let checkpoint: Option<Checkpoint> = serde_json::from_value(bundle["checkpoint"].clone()).ok();
    if checkpoint.is_none() {
        findings.push(finding(
            "EVIDENCE_UNANCHORED",
            "the evidence has no checkpoint, so missing or rolled-back entries cannot be ruled out"
                .into(),
            None,
        ));
    }
    let verification = verify_entries(&entries, checkpoint.clone(), None);
    for item in &verification.findings {
        findings.push(finding(
            item["code"].as_str().unwrap_or("EVIDENCE_INVALID"),
            item["message"].as_str().unwrap_or("").to_string(),
            None,
        ));
    }
    let mine = entries
        .iter()
        .filter(|entry| entry.detail["session"] == json!(session))
        .collect::<Vec<_>>();
    let scopes = mine
        .iter()
        .find(|entry| entry.action == "session.admitted")
        .and_then(|entry| {
            serde_json::from_value::<Vec<String>>(entry.detail["scopes"].clone()).ok()
        });
    let assessed = mine
        .iter()
        .rev()
        .find(|entry| entry.action == "session.assessed");
    let mut recorded = Vec::new();
    match assessed {
        None => findings.push(finding(
            "SESSION_NOT_CLOSED",
            format!("{session} was not closed and assessed on the recording machine"),
            None,
        )),
        Some(entry) => {
            let assessment = entry.detail["assessment"].as_str().unwrap_or("UNRESOLVED");
            if assessment != "COMPLIANT" {
                findings.push(finding(
                    "SESSION_NOT_COMPLIANT",
                    format!("{session} was assessed {assessment}"),
                    None,
                ));
            }
            for item in entry.detail["changed"].as_array().into_iter().flatten() {
                if let (Some(path), Some(after)) = (item["path"].as_str(), item["after"].as_str()) {
                    recorded.push((path.to_string(), after.to_string()));
                }
            }
        }
    }
    for entry in mine
        .iter()
        .filter(|entry| entry.action == "promotion.applied")
    {
        for item in entry.detail["files"].as_array().into_iter().flatten() {
            if let Some(path) = item["path"].as_str() {
                recorded.push((
                    path.to_string(),
                    item["after"].as_str().unwrap_or("missing").to_string(),
                ));
            }
        }
    }
    let mut stale = Vec::new();
    for (file, after) in &recorded {
        changed.insert(file.clone());
        let now = match git::show(&workspace.root, head, file) {
            Ok(Some(bytes)) => file_digest(&bytes),
            _ => "missing".into(),
        };
        if &now != after {
            stale.push(file.clone());
        }
    }
    if !stale.is_empty() {
        findings.push(finding(
            "STALE_EVIDENCE",
            format!(
                "the evidence describes other contents than the candidate for {}",
                stale.join(", ")
            ),
            None,
        ));
    }
    let status = if findings.is_empty() {
        "VERIFIED"
    } else {
        "NOT_VERIFIED"
    };
    (
        json!({"ref": reference, "session": session, "entries": entries.len(), "status": status,
        "checkpoint": checkpoint.map(|checkpoint| json!({"seq": checkpoint.seq, "key": checkpoint.public_key})), "anchored": "local"}),
        findings,
        scopes,
        changed,
    )
}

/** A Markdown summary of a verdict for a pull request or a job summary
 * Input
    - verdict: &Verdict - verdict
 * Output
    - String
*/
pub(crate) fn markdown(verdict: &Verdict) -> String {
    let mut text = format!(
        "### Crane verify: {}\n\n`{}` → `{}` · tree `{}` · policy `{}` · crane {}\n\n| Check | Status | Findings |\n|---|---|---|\n",
        verdict.assessment,
        &verdict.subject["base"].as_str().unwrap_or("")[..7.min(verdict.subject["base"].as_str().unwrap_or("").len())],
        &verdict.subject["head"].as_str().unwrap_or("")[..7.min(verdict.subject["head"].as_str().unwrap_or("").len())],
        &verdict.subject["tree"].as_str().unwrap_or("")[..7.min(verdict.subject["tree"].as_str().unwrap_or("").len())],
        verdict.subject["policy_digest"].as_str().unwrap_or(""),
        verdict.subject["verifier"]["version"].as_str().unwrap_or(""),
    );
    for check in &verdict.checks {
        let findings = check
            .findings
            .iter()
            .map(|item| {
                format!(
                    "{}{}",
                    item["code"].as_str().unwrap_or(""),
                    item["path"]
                        .as_str()
                        .map(|path| format!(" ({path})"))
                        .unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        text.push_str(&format!(
            "| {}{} | {} | {} |\n",
            check.id,
            if check.required { "" } else { " (optional)" },
            check.status,
            findings
        ));
    }
    text.push_str("\nLimitations:\n");
    for limitation in &verdict.limitations {
        text.push_str(&format!("- {limitation}\n"));
    }
    text
}
