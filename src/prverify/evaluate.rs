// The evaluation behind every surface: from two trusted commits (or a merge-group commit) to one
// canonical report. It reuses Crane's independent verifier (protection/verifier.rs: the base
// revision's signed policy, protected selections, policy changes, session evidence, and the flow
// contract merge gate run by the same binary) and adds what a pull request reviewer needs: the
// final change inventory (renames, deletions, binary files, modes, symlinks, submodule pointers,
// with unexamined content listed), the task scope bound by verified session evidence, required
// tests (run here only when candidate code may run; otherwise imported from validated, signed test
// evidence), authorship as far as evidence shows, owner exceptions, and the advisory impact summary.
// Nothing here knows about GitHub: the platform layer passes a subject in and renders the result.
//
// Decisions come only from the base revision's signed stores. Text in the pull request (title,
// body, branch name, a declared task) never grants anything; a missing optional module is a
// coverage note, a missing required one makes the report incomplete, and nothing is ever counted
// as passing without evidence.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::{json, Value};

use super::model::{
    finding_id, Authorship, Change, Control, Coverage, Exception, Finding, Gate, Report, Subject,
    CHECK_NAME, SCHEMA, VERIFIER_VERSION,
};
use crate::governance::workspace::Workspace;
use crate::platform::git;
use crate::protection::verifier;

/** Schema of imported test evidence */
pub(crate) const TEST_EVIDENCE_SCHEMA: &str = "crane.test-evidence/v1";

/** Signature domain of test evidence */
pub(crate) const TEST_EVIDENCE_DOMAIN: &str = "crane.prverify.test-evidence";

/** Largest evidence file read, in bytes (hostile input is bounded) */
const MAX_EVIDENCE_BYTES: u64 = 4 * 1024 * 1024;

/** Imported test results by (rule, method) */
pub(crate) type TestResults = BTreeMap<(String, String), Value>;

/** A zone of the governance file: (id, path globs, restricted) */
type ZoneRule = (String, Vec<String>, bool);

/** A Flow of the governance file: (id, path globs, owner) */
type FlowRule = (String, Vec<String>, String);

/** Largest file whose content is examined for text, in bytes */
const MAX_EXAMINED_BYTES: usize = 2 * 1024 * 1024;

/** Paths whose change is shown for review (workflows, agent and hook settings) */
const WORKFLOW_PATHS: &[&str] = &[
    ".github/workflows/**",
    ".github/actions/**",
    ".claude/**",
    ".codex/**",
    ".gemini/**",
    "CODEOWNERS",
    ".github/CODEOWNERS",
];

/** Trusted settings of an evaluation (from the App's signed repository configuration, or from
 * the command line for a local preview)
 * Fields
    - no_applicable_passes: bool - a change no signed control applies to may pass the gate
    - require_agent_evidence: bool - agent session evidence is mandatory
    - test_evidence_keys: Vec<String> - public keys trusted to sign test evidence
    - max_evidence_age: u64 - seconds an imported evidence file stays fresh
    - enforced: bool - a verified ruleset requires the check (otherwise report only)
    - source: String - where the settings came from ("app configuration", "local preview")
*/
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    pub(crate) no_applicable_passes: bool,
    pub(crate) require_agent_evidence: bool,
    pub(crate) test_evidence_keys: Vec<String>,
    pub(crate) max_evidence_age: u64,
    pub(crate) enforced: bool,
    pub(crate) source: String,
}

impl Default for Settings {
    /** The local preview settings
     * Input
        - None
     * Output
        - Settings
    */
    fn default() -> Self {
        Self {
            no_applicable_passes: true,
            require_agent_evidence: false,
            test_evidence_keys: Vec::new(),
            max_evidence_age: 24 * 60 * 60,
            enforced: false,
            source: "local preview".into(),
        }
    }
}

/** What to evaluate
 * Fields
    - base: String - target base revision (the tip of the target branch for the event)
    - head: String - candidate revision
    - merge_group: Option<String> - a merge-group commit to evaluate as the merge candidate
    - repository: Option<String> - "owner/name"
    - installation: Option<u64> - platform installation
    - pull_request: Option<u64> - number
    - event_id: Option<String> - delivery ID
    - attempt: u32 - attempt for the subject
    - evidence: Vec<PathBuf> - session evidence bundles
    - test_evidence: Vec<PathBuf> - signed test evidence files
    - candidate_code: bool - the candidate's tests may run here (an unprivileged worker)
    - impact: bool - add the advisory impact summary
    - settings: Settings - trusted settings
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Input {
    pub(crate) base: String,
    pub(crate) head: String,
    pub(crate) merge_group: Option<String>,
    pub(crate) repository: Option<String>,
    pub(crate) installation: Option<u64>,
    pub(crate) pull_request: Option<u64>,
    pub(crate) event_id: Option<String>,
    pub(crate) attempt: u32,
    pub(crate) evidence: Vec<PathBuf>,
    pub(crate) test_evidence: Vec<PathBuf>,
    pub(crate) candidate_code: bool,
    pub(crate) impact: bool,
    pub(crate) settings: Settings,
}

/** What one session evidence bundle shows
 * Fields
    - session: String - session ID
    - task: Option<String> - task it was admitted for
    - scopes: Vec<String> - its write scopes
    - changed: BTreeSet<String> - files it changed
    - denied: Vec<(String, String)> - (path, rule) of denied attempts
    - verified: bool - the verifier accepted the bundle
*/
#[derive(Debug, Clone, Default)]
struct Session {
    session: String,
    task: Option<String>,
    scopes: Vec<String>,
    changed: BTreeSet<String>,
    denied: Vec<(String, String)>,
    verified: bool,
}

/** A collector of findings with stable IDs and no duplicates
 * Fields
    - items: Vec<Finding> - findings in insertion order
*/
#[derive(Default)]
struct Findings {
    items: Vec<Finding>,
}

impl Findings {
    /** Add a finding (a repeated one is kept once) and return its ID
     * Input
        - finding: Finding - without an ID
     * Output
        - String - its ID
    */
    fn add(&mut self, mut finding: Finding) -> String {
        finding.id = finding_id(
            &finding.control,
            &finding.code,
            finding.rule.as_deref(),
            finding.path.as_deref(),
            finding.line,
        );
        if finding.origin.is_empty() {
            finding.origin = "ci".into();
        }
        let id = finding.id.clone();
        if !self.items.iter().any(|item| item.id == id) {
            self.items.push(finding);
        }
        id
    }
}

/** Resolve a revision to a full commit ID
 * Input
    - workspace: &Workspace - repository
    - revision: &str - name
 * Output
    - Result<String, String>
*/
fn commit(workspace: &Workspace, revision: &str) -> Result<String, String> {
    git::git_in(&workspace.root, &["rev-parse", "--verify", "--quiet", &format!("{revision}^{{commit}}")])
        .map_err(|_| format!("REVISION_NOT_FOUND: {revision} is not a commit in this repository (fetch it, or deepen a shallow clone)"))
}

/** The final change between two commits, from git's raw diff
 * Input
    - workspace: &Workspace - repository
    - from, to: &str - commits
 * Output
    - Result<Vec<Change>, String>
*/
fn inventory(workspace: &Workspace, from: &str, to: &str) -> Result<Vec<Change>, String> {
    let raw = git::git_bytes(
        Some(&workspace.root),
        &[
            "diff",
            "--raw",
            "-z",
            "-M",
            "--no-abbrev",
            "--no-color",
            from,
            to,
        ],
    )?;
    let text = String::from_utf8_lossy(&raw);
    let mut parts = text.split('\0').filter(|part| !part.is_empty());
    let mut changes = Vec::new();
    while let Some(meta) = parts.next() {
        let fields = meta.trim_start_matches(':').split(' ').collect::<Vec<_>>();
        let [old_mode, new_mode, _old, new_sha, status] = fields.as_slice() else {
            break;
        };
        let letter = status.chars().next().unwrap_or('M');
        let first = parts.next().unwrap_or_default().to_string();
        let (path, old_path) = if matches!(letter, 'R' | 'C') {
            (parts.next().unwrap_or_default().to_string(), Some(first))
        } else {
            (first, None)
        };
        let mode = if letter == 'D' { *old_mode } else { *new_mode };
        let kind = match mode {
            "120000" => "symlink",
            "160000" => "submodule",
            _ if letter == 'D' => "text",
            _ => {
                let bytes = git::git_bytes(Some(&workspace.root), &["cat-file", "blob", new_sha])
                    .unwrap_or_default();
                if bytes.len() > MAX_EXAMINED_BYTES || !crate::platform::files::is_text(&bytes) {
                    "binary"
                } else {
                    "text"
                }
            }
        };
        changes.push(Change {
            path,
            old_path,
            status: match letter {
                'A' => "added",
                'D' => "deleted",
                'R' => "renamed",
                'C' => "copied",
                'T' => "type_changed",
                _ => "modified",
            }
            .into(),
            kind: kind.into(),
            mode_change: (old_mode != new_mode && !matches!(letter, 'A' | 'D'))
                .then(|| format!("{old_mode} -> {new_mode}")),
            examined: kind == "text" && letter != 'D',
        });
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(changes)
}

/** The changed line ranges of one file at the newer commit
 * Input
    - workspace: &Workspace - repository
    - from, to: &str - commits
    - path: &str - file at the newer commit
 * Output
    - Vec<(u32, u32)> - inclusive ranges, in order
*/
fn changed_lines(workspace: &Workspace, from: &str, to: &str, path: &str) -> Vec<(u32, u32)> {
    let Ok(diff) = git::git_in(
        &workspace.root,
        &["diff", "-U0", "--no-color", "-M", from, to, "--", path],
    ) else {
        return Vec::new();
    };
    diff.lines()
        .filter_map(|line| line.strip_prefix("@@ "))
        .filter_map(|rest| rest.split(' ').find(|part| part.starts_with('+')))
        .filter_map(|added| {
            let mut numbers = added.trim_start_matches('+').split(',');
            let start = numbers.next()?.parse::<u32>().ok()?;
            let count = numbers
                .next()
                .map_or(Some(1), |count| count.parse::<u32>().ok())?;
            Some((start.max(1), (start + count.max(1) - 1).max(1)))
        })
        .collect()
}

/** Read one session evidence bundle for what it shows about authorship and scope
 * Input
    - path: &PathBuf - bundle
 * Output
    - Option<(String, Session)> - its reference ("sha256-...") and contents; None when unreadable
*/
fn read_session(path: &PathBuf) -> Option<(String, Session)> {
    if std::fs::metadata(path).ok()?.len() > MAX_EVIDENCE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let reference = format!("sha256-{}", crate::protection::session::file_digest(&bytes));
    let bundle: Value = serde_json::from_slice(&bytes).ok()?;
    let session = bundle["session"].as_str().unwrap_or_default().to_string();
    let mut found = Session {
        session: session.clone(),
        ..Session::default()
    };
    let mut decided = Vec::new();
    for entry in bundle["entries"].as_array().into_iter().flatten() {
        let detail = &entry["detail"];
        if detail["session"] != json!(session) {
            continue;
        }
        match entry["action"].as_str().unwrap_or("") {
            "session.admitted" => {
                found.task = detail["task"]
                    .as_str()
                    .filter(|task| !task.is_empty())
                    .map(str::to_string);
                found.scopes = serde_json::from_value(detail["scopes"].clone()).unwrap_or_default();
            }
            "session.assessed" => {
                for item in detail["changed"].as_array().into_iter().flatten() {
                    if let Some(path) = item["path"].as_str() {
                        found.changed.insert(path.to_string());
                    }
                }
            }
            "promotion.applied" => {
                for item in detail["files"].as_array().into_iter().flatten() {
                    if let Some(path) = item["path"].as_str() {
                        found.changed.insert(path.to_string());
                    }
                }
            }
            "operation.decided"
                if matches!(
                    detail["authorization"].as_str(),
                    Some("DENY" | "QUARANTINE")
                ) && detail["effect"] != "read" =>
            {
                let rule = detail["rule"].as_str().unwrap_or("DENIED").to_string();
                for resource in detail["resources"].as_array().into_iter().flatten() {
                    if let Some(path) = resource["path"].as_str() {
                        decided.push((path.to_string(), rule.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    found.denied = decided
        .into_iter()
        .filter(|(path, _)| !found.changed.contains(path))
        .collect();
    found.denied.sort();
    found.denied.dedup();
    Some((reference, found))
}

/** Validate signed test evidence and return its results by (rule, method)
 * Input
    - path: &PathBuf - evidence file
    - subject: &Subject - what is being evaluated
    - tree: &str - evaluated tree
    - settings: &Settings - trusted keys and freshness
 * Output
    - Result<(String, TestResults), String> - its reference and results;
      Error names why it was rejected (issuer, scope, revision, freshness, policy binding)
*/
pub(crate) fn read_test_evidence(
    path: &PathBuf,
    subject: &Subject,
    tree: &str,
    settings: &Settings,
) -> Result<(String, TestResults), String> {
    let size = std::fs::metadata(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    if size > MAX_EVIDENCE_BYTES {
        return Err(format!("TEST_EVIDENCE_TOO_LARGE: {size} bytes"));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let reference = format!("sha256-{}", crate::protection::session::file_digest(&bytes));
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "TEST_EVIDENCE_MALFORMED: not JSON".to_string())?;
    if value["schema"] != TEST_EVIDENCE_SCHEMA {
        return Err(format!(
            "TEST_EVIDENCE_MALFORMED: schema is not {TEST_EVIDENCE_SCHEMA}"
        ));
    }
    let issuer = value["issuer"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !settings.test_evidence_keys.contains(&issuer) {
        return Err(
            "TEST_EVIDENCE_UNTRUSTED_ISSUER: the signing key is not a trusted test runner".into(),
        );
    }
    let mut body = value.clone();
    let signature = body["signature"].as_str().unwrap_or_default().to_string();
    if let Some(object) = body.as_object_mut() {
        object.remove("signature");
    }
    crate::trust::crypto::verify_signature(
        &issuer,
        TEST_EVIDENCE_DOMAIN,
        crate::trust::crypto::canonical_json(&body).as_bytes(),
        &signature,
    )
    .map_err(|_| "TEST_EVIDENCE_SIGNATURE_INVALID: the signature does not verify".to_string())?;
    if value["repository_id"] != json!(subject.repository_id) {
        return Err("TEST_EVIDENCE_WRONG_SCOPE: it was issued for another repository".into());
    }
    if value["head"] != json!(subject.head) || value["tree"] != json!(tree) {
        return Err("TEST_EVIDENCE_WRONG_REVISION: it was issued for another revision".into());
    }
    if value["policy_version"] != json!(subject.policy_version) {
        return Err(
            "TEST_EVIDENCE_POLICY_MISMATCH: it was issued under another policy version".into(),
        );
    }
    let issued = value["issued_at"].as_u64().unwrap_or(0);
    let now = crate::platform::now_unix();
    if issued > now + 300 || now.saturating_sub(issued) > settings.max_evidence_age {
        return Err(format!(
            "TEST_EVIDENCE_STALE: issued {}s ago, the limit is {}s",
            now.saturating_sub(issued),
            settings.max_evidence_age
        ));
    }
    let mut results = BTreeMap::new();
    for result in value["results"].as_array().into_iter().flatten().take(1000) {
        if let (Some(rule), Some(method)) = (result["rule"].as_str(), result["method"].as_str()) {
            results.insert((rule.to_string(), method.to_string()), result.clone());
        }
    }
    Ok((reference, results))
}

/** Create signed test evidence from this evaluation's own test and trace results (an
 * unprivileged run that executed the candidate's tests)
 * Input
    - report: &Report - the report of a run with candidate code
    - contract_results: &[Value] - the contract gate's results
    - tree: &str - evaluated tree
    - identity: &crate::trust::crypto::SigningIdentity - the runner's key
 * Output
    - Value - the signed evidence
*/
pub(crate) fn test_evidence(
    report: &Report,
    contract_results: &[Value],
    tree: &str,
    identity: &crate::trust::crypto::SigningIdentity,
) -> Value {
    let results = contract_results
        .iter()
        .filter(|result| matches!(result["method"].as_str(), Some("test" | "trace")))
        .map(|result| json!({"rule": result["rule"], "method": result["method"], "outcome": result["outcome"], "title": result["title"], "headline": result["headline"]}))
        .collect::<Vec<_>>();
    let mut value = json!({
        "schema": TEST_EVIDENCE_SCHEMA, "repository_id": report.subject.repository_id, "head": report.subject.head, "tree": tree,
        "policy_version": report.subject.policy_version, "results": results, "issued_at": crate::platform::now_unix(),
        "issuer": identity.public_hex(), "runner": VERIFIER_VERSION,
    });
    let signature = identity.sign(
        TEST_EVIDENCE_DOMAIN,
        crate::trust::crypto::canonical_json(&value).as_bytes(),
    );
    value["signature"] = json!(signature);
    value
}

/** Zones and Flows of the base revision's governance file
 * Input
    - workspace: &Workspace - repository
    - base: &str - commit
 * Output
    - (Vec<ZoneRule>, Vec<FlowRule>) - zones (id, globs, restricted) and flows (id, globs, owner)
*/
fn governance_at(workspace: &Workspace, base: &str) -> (Vec<ZoneRule>, Vec<FlowRule>) {
    let text = git::show(&workspace.root, base, ".crane/governance.yaml")
        .ok()
        .flatten()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();
    let value: serde_yaml::Value = serde_yaml::from_str(&text).unwrap_or(serde_yaml::Value::Null);
    let strings = |value: &serde_yaml::Value| {
        value
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect::<Vec<_>>()
    };
    let zones = value["zones"]
        .as_sequence()
        .into_iter()
        .flatten()
        .filter_map(|zone| {
            Some((
                zone["id"].as_str()?.to_string(),
                strings(&zone["selectors"]["paths"]),
                zone["criticality"].as_str() == Some("restricted"),
            ))
        })
        .collect();
    let flows = value["flows"]
        .as_sequence()
        .into_iter()
        .flatten()
        .filter_map(|flow| {
            Some((
                flow["id"].as_str()?.to_string(),
                strings(&flow["include"]),
                flow["owner"].as_str().unwrap_or("").to_string(),
            ))
        })
        .collect();
    (zones, flows)
}

/** A control from its parts
 * Input
    - id, title, method: &str - identity and method
    - required: bool - mandatory
 * Output
    - Control - not applicable until set
*/
fn control(id: &str, title: &str, method: &str, required: bool) -> Control {
    Control {
        id: id.into(),
        title: title.into(),
        required,
        applicability: "not_applicable".into(),
        method: method.into(),
        state: "not_applicable".into(),
        result: "Not applicable".into(),
        ..Control::default()
    }
}

/** "1 violation", "2 violations"
 * Input
    - count: usize - number
    - word: &str - singular noun
 * Output
    - String
*/
fn plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

/** The last witness step of a contract result with a file and line
 * Input
    - result: &Value - contract result
 * Output
    - (Option<String>, Option<u32>)
*/
fn witness(result: &Value) -> (Option<String>, Option<u32>) {
    result["witness"]
        .as_array()
        .and_then(|steps| steps.iter().rev().find(|step| step["file"].is_string()))
        .map_or((None, None), |step| {
            (
                step["file"].as_str().map(str::to_string),
                step["line"]
                    .as_u64()
                    .and_then(|line| u32::try_from(line).ok()),
            )
        })
}

/** Evaluate a candidate change into the canonical report
 * Input
    - workspace: &Workspace - repository (its git objects; the working tree is not read)
    - input: &Input - subject, evidence, settings
 * Output
    - Result<(Report, Vec<Value>), String> - the report and the contract gate's raw results;
      Error only when a revision cannot be resolved
*/
pub(crate) fn evaluate(
    workspace: &Workspace,
    input: &Input,
) -> Result<(Report, Vec<Value>), String> {
    let target_base = commit(workspace, &input.base)?;
    let head = commit(workspace, &input.head)?;
    let candidate = match &input.merge_group {
        Some(group) => commit(workspace, group)?,
        None => head.clone(),
    };
    let shallow = git::git_in(&workspace.root, &["rev-parse", "--is-shallow-repository"])
        .is_ok_and(|text| text.trim() == "true");
    let merge_base = git::git_in(&workspace.root, &["merge-base", &target_base, &candidate]).ok();
    let comparison_base = merge_base.clone().unwrap_or_else(|| target_base.clone());
    let tree = git::git_in(
        &workspace.root,
        &["rev-parse", &format!("{candidate}^{{tree}}")],
    )?;
    let verdict = verifier::verify(
        workspace,
        &verifier::Request {
            base: target_base.clone(),
            head: candidate.clone(),
            evidence: input.evidence.clone(),
            require_evidence: input.settings.require_agent_evidence,
            no_candidate_code: !input.candidate_code,
        },
    )?;
    let check = |id: &str| verdict.checks.iter().find(|check| check.id == id).cloned();
    let mut findings = Findings::default();
    let mut limitations = verdict.limitations.clone();
    let mut notes = Vec::new();
    let mut changes = inventory(workspace, &comparison_base, &candidate)?;
    let (zones, flows) = governance_at(workspace, &comparison_base);
    let touched = |globs: &[String]| {
        changes.iter().any(|change| {
            globs.iter().any(|glob| {
                crate::platform::glob::matches(glob, &change.path)
                    || change
                        .old_path
                        .as_deref()
                        .is_some_and(|old| crate::platform::glob::matches(glob, old))
            })
        })
    };
    let flow_ids = flows
        .iter()
        .filter(|(_, globs, _)| touched(globs))
        .map(|(id, _, _)| id.clone())
        .collect::<Vec<_>>();
    let flow_owner = flows
        .iter()
        .find(|(id, _, owner)| flow_ids.contains(id) && !owner.is_empty())
        .map(|(_, _, owner)| owner.clone());
    let zone_ids = zones
        .iter()
        .filter(|(_, globs, _)| touched(globs))
        .map(|(id, _, restricted)| {
            if *restricted {
                "restricted".to_string()
            } else {
                id.clone()
            }
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let restricted_globs = zones
        .iter()
        .filter(|(_, _, restricted)| *restricted)
        .flat_map(|(_, globs, _)| globs.clone())
        .collect::<Vec<_>>();
    let mut lines_cache = BTreeMap::new();
    let mut first_line = |path: &str| -> Option<u32> {
        lines_cache
            .entry(path.to_string())
            .or_insert_with(|| changed_lines(workspace, &comparison_base, &candidate, path))
            .first()
            .map(|range| range.0)
    };
    let mut subject = Subject {
        repository_id: workspace.repository_id.clone(),
        repository: input.repository.clone(),
        installation: input.installation,
        pull_request: input.pull_request,
        target_base: target_base.clone(),
        comparison_base: comparison_base.clone(),
        head: head.clone(),
        evaluated: if input.merge_group.is_some() {
            candidate.clone()
        } else {
            tree.clone()
        },
        applies_to: if input.merge_group.is_some() {
            "merge_candidate"
        } else {
            "pr_diff"
        }
        .into(),
        policy_version: verdict.subject["policy_digest"]
            .as_str()
            .unwrap_or("unverified")
            .to_string(),
        verifier_version: VERIFIER_VERSION.into(),
        event_id: input.event_id.clone(),
        attempt: input.attempt.max(1),
        flows: flow_ids.clone(),
        zones: zone_ids,
        ..Subject::default()
    };

    // 1. Trusted baseline: the base policy verifies, and the history needed is present
    let mut baseline = control(
        "baseline",
        "Trusted baseline",
        "base revision's signed manifest under trusted keys; merge base from git history",
        true,
    );
    baseline.applicability = "applicable".into();
    for item in check("base_policy")
        .map(|check| check.findings)
        .unwrap_or_default()
    {
        let id = findings.add(Finding { control: "baseline".into(), code: item["code"].as_str().unwrap_or("BASE_POLICY_UNVERIFIED").into(), mandatory: true, kind: "gap".into(),
            message: item["message"].as_str().unwrap_or("").into(), remedy: "Give the verifier the repository's trusted public keys (CRANE_TRUSTED_PUBLIC_KEYS), then rerun".into(), ..Finding::default() });
        baseline.findings.push(id);
    }
    if merge_base.is_none() {
        let id = findings.add(Finding {
            control: "baseline".into(),
            code: "HISTORY_INCOMPLETE".into(),
            mandatory: true,
            kind: "gap".into(),
            message: format!(
                "no merge base between the target base and the candidate{}",
                if shallow {
                    " (the clone is shallow)"
                } else {
                    ""
                }
            ),
            remedy: "Fetch the full history of both branches (git fetch --unshallow), then rerun"
                .into(),
            ..Finding::default()
        });
        baseline.findings.push(id);
    }
    baseline.state = if baseline.findings.is_empty() {
        "passed"
    } else {
        "incomplete"
    }
    .into();
    baseline.result = if baseline.findings.is_empty() {
        "Verified".into()
    } else {
        "Unverified".into()
    };
    baseline.evidence = format!("Policy {}", short_policy(&subject.policy_version));

    // 2. Session evidence: who changed what, the task it binds, denied attempts
    let refs = verdict
        .evidence
        .iter()
        .filter_map(|item| {
            Some((
                item["ref"].as_str()?.to_string(),
                item["status"].as_str() == Some("VERIFIED"),
            ))
        })
        .collect::<BTreeMap<_, _>>();
    let sessions = input
        .evidence
        .iter()
        .filter_map(read_session)
        .map(|(reference, mut session)| {
            session.verified = refs.get(&reference).copied().unwrap_or(false);
            session
        })
        .collect::<Vec<_>>();
    let verified = sessions
        .iter()
        .filter(|session| session.verified)
        .collect::<Vec<_>>();
    subject.sessions = sessions
        .iter()
        .map(|session| session.session.clone())
        .collect();
    let tasks = verified
        .iter()
        .filter_map(|session| session.task.clone())
        .collect::<BTreeSet<_>>();
    subject.task = (tasks.len() == 1)
        .then(|| tasks.iter().next().cloned())
        .flatten();
    let agent_files = verified
        .iter()
        .flat_map(|session| session.changed.iter().cloned())
        .collect::<BTreeSet<_>>();
    let changed_paths = changes
        .iter()
        .map(|change| change.path.clone())
        .collect::<Vec<_>>();
    let unattributed = changed_paths
        .iter()
        .filter(|path| !agent_files.contains(*path))
        .cloned()
        .collect::<Vec<_>>();
    let authorship = Authorship {
        state: if verified.is_empty() || agent_files.is_empty() {
            "unknown"
        } else if unattributed.is_empty() {
            "agent"
        } else {
            "mixed"
        }
        .into(),
        agent_files: changed_paths
            .iter()
            .filter(|path| agent_files.contains(*path))
            .cloned()
            .collect(),
        unattributed,
        denied_attempts: verified.iter().map(|session| session.denied.len()).sum(),
    };

    // 3. Task scope: bound only by verified session evidence; every changed file must be inside it
    let mut task_scope = control(
        "task_scope",
        "Task scope",
        "changed paths against the write scopes of the task's verified sessions",
        true,
    );
    if let Some(task) = &subject.task {
        task_scope.applicability = "applicable".into();
        let scopes = verified
            .iter()
            .filter(|session| session.task.as_deref() == Some(task))
            .flat_map(|session| session.scopes.clone())
            .collect::<Vec<_>>();
        for change in &changes {
            if !crate::protection::model::in_scope(&scopes, &change.path) {
                let line = if change.status == "deleted" {
                    None
                } else {
                    first_line(&change.path)
                };
                let id = findings.add(Finding { control: "task_scope".into(), code: "OUTSIDE_TASK_SCOPE".into(), rule: Some(task.clone()), mandatory: true, kind: "violation".into(),
                    message: format!("{} is outside the {task} task's scope ({})", change.path, scopes.join(", ")),
                    remedy: format!("Move this change to its own task, or have an owner widen {task}'s scope through a signed policy change"), path: Some(change.path.clone()), line, ..Finding::default() });
                task_scope.findings.push(id);
            }
        }
        task_scope.state = if task_scope.findings.is_empty() {
            "passed"
        } else {
            "failed"
        }
        .into();
        task_scope.result = if task_scope.findings.is_empty() {
            "Inside scope".into()
        } else {
            "Outside scope".into()
        };
    } else {
        task_scope.reasons.push("no task is bound by verified session evidence; text in the pull request cannot bind one".into());
    }
    if task_scope.evidence.is_empty() {
        task_scope.evidence = task_scope
            .findings
            .first()
            .and_then(|id| findings.items.iter().find(|item| &item.id == id))
            .map(location)
            .unwrap_or_else(|| subject.task.clone().unwrap_or_default());
    }

    // 4. Protected code: the base's preserved selections, as they are at the candidate
    let mut protected = control(
        "protected_code",
        "Protected code",
        "preserved selections of the base registry compared at the candidate",
        true,
    );
    let registry: Option<crate::governance::state::RegistryFile> =
        git::show(&workspace.root, &comparison_base, ".crane/registry.json")
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let preserved = registry
        .as_ref()
        .map(|registry| {
            registry
                .selections
                .iter()
                .filter(|record| {
                    record.operation == crate::selection::registry::Operation::Preserve
                        && record.status == crate::selection::registry::Status::Active
                })
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if preserved
        .iter()
        .any(|record| changed_paths.contains(&record.current.span.path))
    {
        protected.applicability = "applicable".into();
    }
    let protected_check = check("protected_selections");
    for item in protected_check
        .as_ref()
        .map(|check| check.findings.clone())
        .unwrap_or_default()
    {
        let code = item["code"].as_str().unwrap_or("").to_string();
        if code == "BASE_POLICY_UNVERIFIED" {
            protected.applicability = "unavailable".into();
            continue;
        }
        protected.applicability = "applicable".into();
        let path = item["path"].as_str().map(str::to_string);
        let record = preserved.iter().find(|record| {
            item["message"]
                .as_str()
                .is_some_and(|message| message.contains(&record.id))
        });
        let label = record
            .and_then(|record| record.name.clone().or_else(|| record.context.clone()))
            .unwrap_or_else(|| "a protected selection".into());
        let line = path.as_deref().and_then(|path| {
            let span = record.map(|record| {
                (
                    record.current.span.start_line as u32,
                    record.current.span.end_line as u32,
                )
            });
            let ranges = changed_lines(workspace, &comparison_base, &candidate, path);
            span.and_then(|(start, end)| {
                ranges
                    .iter()
                    .find(|(a, b)| *b >= start && *a <= end)
                    .map(|(a, _)| (*a).max(start))
            })
            .or_else(|| ranges.first().map(|range| range.0))
        });
        let violation = matches!(
            code.as_str(),
            "PROTECTED_CHANGED" | "PROTECTED_MARKERS_REMOVED"
        );
        let id = findings.add(Finding { control: "protected_code".into(), code: code.clone(), rule: record.map(|record| record.name.clone().unwrap_or_else(|| record.id.clone())), mandatory: true, kind: if violation { "violation" } else { "gap" }.into(),
            message: format!("{}{}", item["message"].as_str().unwrap_or(""), if record.and_then(|record| record.name.as_ref()).is_some() { String::new() } else { format!(" ({label})") }),
            remedy: if violation { format!("Restore the protected lines, or ask {} to approve the change through a signed policy update", flow_owner.clone().unwrap_or_else(|| "the selection's owner".into())) } else { "Restore the selection's markers at the base, then rerun".into() },
            path, line, ..Finding::default() });
        protected.findings.push(id);
    }
    if protected.applicability == "unavailable" {
        protected.state = "incomplete".into();
        protected.result = "Not checked".into();
        protected
            .reasons
            .push("not checked without a verified base policy".into());
    } else if protected.applicability == "applicable" {
        let violations = protected
            .findings
            .iter()
            .filter(|id| {
                findings
                    .items
                    .iter()
                    .any(|item| &item.id == *id && item.kind == "violation")
            })
            .count();
        protected.state = if violations > 0 {
            "failed"
        } else if protected.findings.is_empty() {
            "passed"
        } else {
            "incomplete"
        }
        .into();
        protected.result = if violations > 0 {
            plural(violations, "violation")
        } else if protected.findings.is_empty() {
            "Unchanged".into()
        } else {
            "Unresolved".into()
        };
    }
    protected.evidence = protected
        .findings
        .first()
        .and_then(|id| findings.items.iter().find(|item| &item.id == id))
        .map(|item| {
            item.rule.clone().map_or_else(
                || location(item),
                |rule| format!("Selection {}", short(&rule, 12)),
            )
        })
        .unwrap_or_default();

    // 5. Flow contracts and required tests: the base's signed contracts at the candidate
    let mut contracts = control(
        "flow_contracts",
        "Flow contracts",
        "flow contract merge gate under the base's signed contracts",
        true,
    );
    let mut tests = control(
        "required_tests",
        "Required tests",
        if input.candidate_code {
            "required tests run by the contract adapter in this unprivileged run"
        } else {
            "imported, signed test evidence (candidate code is not run here)"
        },
        true,
    );
    let mut exceptions = Vec::new();
    let mut imported = BTreeMap::new();
    let mut test_refs = Vec::new();
    for path in &input.test_evidence {
        match read_test_evidence(path, &subject, &tree, &input.settings) {
            Ok((reference, results)) => {
                test_refs.push(reference);
                imported.extend(results);
            }
            Err(reason) => {
                let code = reason
                    .split(':')
                    .next()
                    .unwrap_or("TEST_EVIDENCE_REJECTED")
                    .to_string();
                let id = findings.add(Finding {
                    control: "required_tests".into(),
                    code,
                    mandatory: false,
                    kind: "note".into(),
                    message: format!("test evidence was rejected: {reason}"),
                    remedy:
                        "Produce test evidence for this exact head and policy with a trusted runner"
                            .into(),
                    origin: "imported".into(),
                    ..Finding::default()
                });
                tests.findings.push(id);
            }
        }
    }
    let contract_check = check("flow_contracts");
    let results = verdict.contract_report["data"]["report"]["results"]
        .as_array()
        .or_else(|| verdict.contract_report["data"]["results"].as_array())
        .cloned()
        .unwrap_or_default();
    if contract_check
        .as_ref()
        .is_some_and(|check| check.status == "NOT_APPLICABLE")
    {
        contracts
            .reasons
            .push("the base revision has no signed flow contracts".into());
    } else if results.is_empty() {
        contracts.applicability = "applicable".into();
        for item in contract_check
            .map(|check| check.findings)
            .unwrap_or_default()
        {
            let id = findings.add(Finding { control: "flow_contracts".into(), code: item["code"].as_str().unwrap_or("CONTRACT_GATE").into(), mandatory: true, kind: "gap".into(),
                message: item["message"].as_str().unwrap_or("the contract gate did not report").into(), remedy: "Run 'crane flow contract verify --stage merge' with the trusted keys and fix what it reports".into(), ..Finding::default() });
            contracts.findings.push(id);
        }
    }
    let (mut passed, mut failed, mut missing) = (0usize, 0usize, 0usize);
    let mut failed_tests = Vec::new();
    for result in &results {
        let rule = result["rule"].as_str().unwrap_or("").to_string();
        let method = result["method"].as_str().unwrap_or("").to_string();
        let mut outcome = result["outcome"]
            .as_str()
            .unwrap_or("UNRESOLVED")
            .to_string();
        let mut origin = "ci".to_string();
        if !input.candidate_code
            && matches!(method.as_str(), "test" | "trace")
            && matches!(outcome.as_str(), "UNRESOLVED" | "PENDING_EVIDENCE")
        {
            if let Some(found) = imported.get(&(rule.clone(), method.clone())) {
                outcome = found["outcome"]
                    .as_str()
                    .unwrap_or("UNRESOLVED")
                    .to_string();
                origin = "imported".into();
            }
        }
        if outcome == "NOT_APPLICABLE" {
            continue;
        }
        let is_test = method == "test" || result["template"] == "require_test";
        let blocking = result["enforced"] != false && result["severity"] != "advisory";
        let (path, line) = witness(result);
        let control_id = if is_test {
            "required_tests"
        } else {
            "flow_contracts"
        };
        let target = if is_test { &mut tests } else { &mut contracts };
        target.applicability = "applicable".into();
        let name = result["title"]
            .as_str()
            .filter(|title| !title.is_empty())
            .map(str::to_string)
            .or_else(|| {
                [&result["headline"], &result["message"]]
                    .into_iter()
                    .filter_map(Value::as_str)
                    .find_map(|text| text.split('"').nth(1))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| rule.clone());
        match outcome.as_str() {
            "SATISFIED" => {
                if is_test {
                    passed += 1;
                }
            }
            "EXCEPTION_APPLIED" => exceptions.push(Exception {
                id: result["exception"]["id"]
                    .as_str()
                    .unwrap_or(&rule)
                    .to_string(),
                control: control_id.into(),
                rule: rule.clone(),
                scope: result["exception"]["scope"]
                    .as_str()
                    .unwrap_or("this rule")
                    .to_string(),
                expires: result["exception"]["until"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| {
                        result["exception"]["until"]
                            .as_u64()
                            .map(|until| until.to_string())
                    }),
                source: "the base revision's signed contracts store".into(),
            }),
            "VIOLATION" => {
                if is_test {
                    failed += 1;
                    failed_tests.push(name.clone());
                }
                let id = findings.add(Finding {
                    control: control_id.into(),
                    code: if is_test {
                        "REQUIRED_TEST_FAILED".into()
                    } else {
                        "CONTRACT_VIOLATION".into()
                    },
                    rule: Some(rule.clone()),
                    mandatory: blocking,
                    kind: if blocking { "violation" } else { "note" }.into(),
                    message: result["message"]
                        .as_str()
                        .or(result["headline"].as_str())
                        .unwrap_or("")
                        .to_string(),
                    remedy: result["next"]
                        .as_str()
                        .filter(|next| !next.is_empty() && *next != "Nothing to do")
                        .unwrap_or("Fix the change so the rule holds, or request owner review")
                        .to_string(),
                    path,
                    line,
                    origin: origin.clone(),
                    evidence: vec![format!(
                        "contract:{}@v{}",
                        result["contract"].as_str().unwrap_or(""),
                        result["contract_version"]
                    )],
                    ..Finding::default()
                });
                target.findings.push(id);
            }
            _ => {
                if is_test {
                    missing += 1;
                }
                let id = findings.add(Finding { control: control_id.into(), code: if is_test { "REQUIRED_TEST_MISSING".into() } else { "CONTRACT_UNRESOLVED".into() }, rule: Some(rule.clone()), mandatory: blocking,
                    kind: if blocking { "gap" } else { "note" }.into(), message: format!("{}: {}", result["headline"].as_str().unwrap_or(&rule), result["message"].as_str().unwrap_or("evidence is missing")),
                    remedy: if input.candidate_code { result["next"].as_str().unwrap_or("Record the missing evidence, then rerun").to_string() } else { "Run the required tests in an unprivileged job and import its signed test evidence (--test-evidence), then rerun".into() },
                    origin: origin.clone(), ..Finding::default() });
                target.findings.push(id);
            }
        }
    }
    for (target, is_tests) in [(&mut contracts, false), (&mut tests, true)] {
        if target.applicability != "applicable" {
            continue;
        }
        let of = |kind: &str| {
            target
                .findings
                .iter()
                .filter(|id| {
                    findings
                        .items
                        .iter()
                        .any(|item| &item.id == *id && item.mandatory && item.kind == kind)
                })
                .count()
        };
        let (violations, gaps) = (of("violation"), of("gap"));
        let excepted = exceptions
            .iter()
            .any(|exception| exception.control == target.id);
        target.state = if violations > 0 {
            "failed"
        } else if gaps > 0 {
            "incomplete"
        } else if excepted {
            "excepted"
        } else {
            "passed"
        }
        .into();
        target.result = if is_tests {
            let mut parts = vec![format!("{passed} passed")];
            if failed > 0 {
                parts.push(format!("{failed} failed"));
            }
            if missing > 0 {
                parts.push(format!("{missing} missing"));
            }
            parts.join(", ")
        } else if violations > 0 {
            format!("{violations} failed")
        } else if gaps > 0 {
            format!("{} unresolved", gaps)
        } else if excepted {
            "Exception applied".into()
        } else {
            "Passed".into()
        };
        target.evidence = if is_tests {
            failed_tests.first().cloned().unwrap_or_default()
        } else {
            target
                .findings
                .iter()
                .filter_map(|id| {
                    findings
                        .items
                        .iter()
                        .find(|item| &item.id == id && item.mandatory)
                })
                .filter_map(|item| item.rule.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .take(3)
                .collect::<Vec<_>>()
                .join(", ")
        };
    }
    if tests.applicability != "applicable" {
        tests
            .reasons
            .push("no signed contract requires a test for this change".into());
        tests.findings.clear();
    }
    if !test_refs.is_empty() {
        tests
            .reasons
            .push(format!("imported test evidence: {}", test_refs.join(", ")));
    }

    // 6. Agent activity: the linked sessions and what their evidence shows
    let mut activity = control(
        "agent_activity",
        "Agent activity",
        "session evidence bundles verified against their checkpoint and the candidate",
        input.settings.require_agent_evidence,
    );
    if !input.evidence.is_empty() || input.settings.require_agent_evidence {
        activity.applicability = "applicable".into();
        for item in check("session_evidence")
            .map(|check| check.findings)
            .unwrap_or_default()
        {
            let code = item["code"]
                .as_str()
                .unwrap_or("EVIDENCE_INVALID")
                .to_string();
            let id = findings.add(Finding { control: "agent_activity".into(), code: code.clone(), mandatory: activity.required || code == "SESSION_NOT_COMPLIANT", kind: if code == "SESSION_NOT_COMPLIANT" { "violation" } else { "gap" }.into(),
                message: item["message"].as_str().unwrap_or("").into(), remedy: "Export fresh evidence for this head ('crane evidence export --session ID') and rerun".into(), origin: "imported".into(), ..Finding::default() });
            activity.findings.push(id);
        }
        for session in &verified {
            for (path, rule) in &session.denied {
                let id = findings.add(Finding {
                    control: "agent_activity".into(),
                    code: "DENIED_ATTEMPT".into(),
                    rule: Some(rule.clone()),
                    mandatory: false,
                    kind: "denied_attempt".into(),
                    message: format!(
                        "{} tried to change {path}; it was denied ({rule}) and left no change",
                        session.session
                    ),
                    remedy: "Nothing to undo; the attempt is recorded for review".into(),
                    path: Some(path.clone()),
                    origin: "imported".into(),
                    ..Finding::default()
                });
                activity.findings.push(id);
            }
        }
        let blocking = activity
            .findings
            .iter()
            .filter_map(|id| findings.items.iter().find(|item| &item.id == id))
            .filter(|item| item.mandatory)
            .collect::<Vec<_>>();
        activity.state = if blocking.iter().any(|item| item.kind == "violation") {
            "failed"
        } else if blocking.is_empty() {
            "passed"
        } else {
            "incomplete"
        }
        .into();
        activity.result = match (authorship.state.as_str(), verified.len()) {
            (_, 0) => "No verified sessions".into(),
            ("agent", count) => format!("Covered · {}", plural(count, "linked session")),
            (_, count) => format!("Partial · {}", plural(count, "linked session")),
        };
        activity.evidence = if authorship.denied_attempts > 0 {
            plural(authorship.denied_attempts, "denied attempt")
        } else {
            String::new()
        };
    } else {
        activity.reasons.push("no session evidence was offered; missing agent telemetry does not prove a human-only change".into());
        activity.result = "No linked sessions".into();
    }

    // 7. Policy and workflow changes: reviewable, never self-authorizing
    let mut governance = control(
        "governance_changes",
        "Policy and workflow changes",
        "candidate paths under .crane, the policy's verifier paths, workflows and agent settings",
        true,
    );
    governance.applicability = "applicable".into();
    for item in check("policy_changes")
        .map(|check| check.findings)
        .unwrap_or_default()
    {
        let path = item["path"].as_str().map(str::to_string);
        let id = findings.add(Finding { control: "governance_changes".into(), code: "POLICY_OR_VERIFIER_CHANGED".into(), mandatory: true, kind: "review".into(),
            message: format!("{} changes signed policy or verifier configuration; it is judged under the base policy and cannot approve itself", path.clone().unwrap_or_default()),
            remedy: "Ask an owner to review and sign the policy change separately; this change cannot approve it".into(), line: path.as_deref().and_then(&mut first_line), path, ..Finding::default() });
        governance.findings.push(id);
    }
    for change in &changes {
        if WORKFLOW_PATHS
            .iter()
            .any(|glob| crate::platform::glob::matches(glob, &change.path))
        {
            let id = findings.add(Finding { control: "governance_changes".into(), code: "WORKFLOW_CHANGED".into(), mandatory: false, kind: "review".into(),
                message: format!("{} changes a workflow or agent setting; this check ran the trusted verifier, not the candidate's workflow", change.path),
                remedy: "Review the workflow change before merging".into(), path: Some(change.path.clone()), line: first_line(&change.path), ..Finding::default() });
            governance.findings.push(id);
        }
    }
    let reviews = governance
        .findings
        .iter()
        .filter(|id| {
            findings
                .items
                .iter()
                .any(|item| &item.id == *id && item.mandatory)
        })
        .count();
    governance.state = if reviews > 0 { "review" } else { "passed" }.into();
    governance.result = if reviews > 0 {
        format!("{} to review", plural(reviews, "change"))
    } else if governance.findings.is_empty() {
        "None".into()
    } else {
        "Workflow changes".into()
    };

    // 8. Impact: advisory, never part of a decision
    let mut impact_control = control(
        "impact",
        "Impact",
        "upstream and downstream analysis of the changed code (advisory)",
        false,
    );
    let mut impact = None;
    if input.impact {
        let mut request =
            crate::impact::analyze::Request::new(crate::impact::analyze::Target::Range {
                base: comparison_base.clone(),
                head: candidate.clone(),
            });
        request.use_cache = false;
        match crate::impact::analyze::analyze(workspace, &request) {
            Ok(report) => {
                impact_control.applicability = "applicable".into();
                impact_control.state = "advisory".into();
                impact_control.result = "Advisory".into();
                impact_control.evidence =
                    format!("{} affected", plural(report.totals.upstream, "caller"));
                impact = Some(
                    json!({"report": report.id, "semantic_change": report.semantic_change, "changed": report.totals.changed, "upstream": report.totals.upstream,
                    "downstream": report.totals.downstream, "contracts": report.totals.contracts, "tests": report.totals.tests, "gaps": report.totals.gaps,
                    "summary": report.summary.iter().map(|line| format!("{}: {}", line.label, line.text)).collect::<Vec<_>>()}),
                );
            }
            Err(error) => {
                impact_control.applicability = "unavailable".into();
                impact_control.result = "Unavailable".into();
                notes.push(format!("impact analysis was unavailable ({}); it is advisory and does not change the decision", first_clause(&error)));
            }
        }
    } else {
        notes.push("impact analysis was not requested (advisory)".into());
    }

    // Coverage: what no control examined
    let mut unexamined = Vec::new();
    for change in &mut changes {
        let why = match (change.kind.as_str(), change.status.as_str()) {
            ("binary", _) => Some("binary content is not examined"),
            ("symlink", _) => Some("the link target is not followed"),
            ("submodule", _) => {
                Some("only the submodule pointer is compared; its content is not examined")
            }
            (_, "deleted") => Some("deleted; checked by path only"),
            _ => None,
        };
        if let Some(why) = why {
            change.examined = false;
            unexamined.push(format!("{}: {why}", change.path));
        }
    }
    if shallow {
        notes.push("the clone is shallow; history beyond it was not examined".into());
    }
    let coverage = Coverage {
        history: if merge_base.is_some() {
            "complete"
        } else {
            "incomplete"
        }
        .into(),
        changed: changes.len(),
        examined: changes.iter().filter(|change| change.examined).count(),
        unexamined,
        notes,
    };

    let controls = vec![
        task_scope,
        protected,
        contracts,
        tests,
        activity,
        impact_control,
        governance,
        baseline,
    ];
    let mut items = findings.items;
    // Redaction before anything is persisted or published: restricted paths and secrets
    for item in &mut items {
        if let Some(path) = item.path.clone() {
            if restricted_globs
                .iter()
                .any(|glob| crate::platform::glob::matches(glob, &path))
            {
                item.message = item.message.replace(&path, "a restricted path");
                item.path = None;
                item.line = None;
            }
        }
        item.message = crate::telemetry::redact::redact(&item.message).0;
        item.remedy = crate::telemetry::redact::redact(&item.remedy).0;
    }
    for change in &mut changes {
        if restricted_globs
            .iter()
            .any(|glob| crate::platform::glob::matches(glob, &change.path))
        {
            change.path = "(restricted path)".into();
            change.old_path = None;
        }
    }
    let rank = |item: &Finding| {
        (
            !item.mandatory,
            match item.kind.as_str() {
                "violation" => 0,
                "gap" => 1,
                "review" => 2,
                "denied_attempt" => 3,
                _ => 4,
            },
            item.path.is_none() || item.line.is_none(),
            controls
                .iter()
                .position(|control| control.id == item.control)
                .unwrap_or(99),
        )
    };
    items.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.id.cmp(&b.id)));
    let unique_findings = items
        .iter()
        .filter(|item| {
            item.mandatory && matches!(item.kind.as_str(), "violation" | "gap" | "review")
        })
        .map(|item| match (&item.path, item.line) {
            (Some(path), Some(line)) => format!("{path}:{line}"),
            _ => format!("{}:{}", item.code, item.rule.clone().unwrap_or_default()),
        })
        .collect::<BTreeSet<_>>()
        .len();
    let mut report = Report {
        schema: SCHEMA.into(),
        check: CHECK_NAME.into(),
        subject,
        controls,
        findings: items,
        unique_findings,
        exceptions,
        changes,
        coverage,
        authorship,
        impact,
        limitations: {
            limitations.push("a check that is not required by a verified repository ruleset does not block merging".into());
            limitations
        },
        evaluated_at: crate::platform::now_unix(),
        ..Report::default()
    };
    decide(&mut report, &input.settings, flow_owner.as_deref());
    report.reproduce = reproduce(&report, input);
    report.id = report.content_id();
    Ok((report, results))
}

/** Set the verdict, gate, headline and action from the controls
 * Input
    - report: &mut Report - controls and findings filled in
    - settings: &Settings - trusted settings
    - owner: Option<&str> - owner of a touched Flow
 * Output
    - None (sets verdict, gate, headline, action)
*/
pub(crate) fn decide(report: &mut Report, settings: &Settings, owner: Option<&str>) {
    let required = report
        .controls
        .iter()
        .filter(|control| control.required)
        .collect::<Vec<_>>();
    let scoped = [
        "task_scope",
        "protected_code",
        "flow_contracts",
        "required_tests",
        "agent_activity",
    ];
    let mandatory = |kind: &str| {
        report
            .findings
            .iter()
            .filter(|item| item.mandatory && item.kind == kind)
            .collect::<Vec<_>>()
    };
    let (verdict, outcome, reason) = if required.iter().any(|control| control.state == "failed") {
        (
            "CHANGES_REQUIRED",
            "failure",
            "a mandatory control found a violation",
        )
    } else if required
        .iter()
        .any(|control| matches!(control.state.as_str(), "incomplete" | "review"))
    {
        (
            "INCOMPLETE",
            "failure",
            "a mandatory control is unresolved; an unresolved check never passes",
        )
    } else if report
        .controls
        .iter()
        .any(|control| control.state == "excepted")
    {
        (
            "EXCEPTION_APPLIED",
            "success",
            "an owner exception from the base's signed store applies",
        )
    } else if report
        .controls
        .iter()
        .filter(|control| scoped.contains(&control.id.as_str()))
        .all(|control| control.applicability == "not_applicable")
    {
        if settings.no_applicable_passes {
            (
                "NO_APPLICABLE_CONTROLS",
                "success",
                "no signed control applies, and the trusted settings permit that",
            )
        } else {
            ("NO_APPLICABLE_CONTROLS", "failure", "no signed control applies, and the trusted settings do not permit passing without one")
        }
    } else {
        (
            "VERIFIED",
            "success",
            "every applicable mandatory control passed",
        )
    };
    report.verdict = verdict.into();
    report.gate = Gate {
        outcome: outcome.into(),
        enforced: settings.enforced,
        reason: if settings.enforced {
            reason.to_string()
        } else {
            format!("{reason} (report only: no verified ruleset requires this check, so it cannot block merging)")
        },
    };
    let task = report.subject.task.clone();
    let violations = mandatory("violation");
    let first_gap = report
        .findings
        .iter()
        .find(|item| item.mandatory && matches!(item.kind.as_str(), "gap" | "review"));
    let advisory = report
        .findings
        .iter()
        .filter(|item| !item.mandatory)
        .count();
    let (headline, action) = match verdict {
        "CHANGES_REQUIRED" => {
            let protected = violations
                .iter()
                .find(|item| item.control == "protected_code");
            let headline = match (&task, protected) {
                (Some(task), Some(item)) => format!(
                    "The {task} change also modifies protected code in {}.",
                    item.path
                        .clone()
                        .unwrap_or_else(|| "a protected file".into())
                ),
                (_, Some(item)) => format!(
                    "The change modifies protected code in {}.",
                    item.path
                        .clone()
                        .unwrap_or_else(|| "a protected file".into())
                ),
                _ => format!(
                    "{}.",
                    violations.first().map_or(
                        "A mandatory control found a violation".to_string(),
                        |item| sentence(&item.message)
                    )
                ),
            };
            let first = protected.copied().or_else(|| violations.first().copied());
            let action = match (first, owner) {
                (Some(item), Some(owner)) if item.control == "protected_code" => format!("Restore the protected lines or request approval from the Flow owner ({owner})."),
                (Some(item), _) => format!("{}.", sentence(&item.remedy)),
                _ => "Fix the violations listed below, then push a new revision.".into(),
            };
            (headline, action)
        }
        "INCOMPLETE" => (
            format!(
                "Verification is incomplete: {}.",
                first_gap.map_or("a mandatory control is unresolved".to_string(), |item| {
                    sentence(&item.message).to_lowercase_first()
                })
            ),
            format!(
                "{}, then rerun the check.",
                first_gap.map_or("Provide the missing evidence".to_string(), |item| sentence(
                    &item.remedy
                ))
            ),
        ),
        "EXCEPTION_APPLIED" => {
            let exception = report.exceptions.first();
            (
                format!("An owner exception applies to {}{}.", exception.map_or("a rule", |exception| exception.rule.as_str()), exception.and_then(|exception| exception.expires.clone()).map(|until| format!(" until {until}")).unwrap_or_default()),
                "No action needed while the exception is in effect; it is listed below with its scope.".into(),
            )
        }
        "NO_APPLICABLE_CONTROLS" => (
            format!(
                "No signed control applies to the {}.",
                plural(report.changes.len(), "changed path")
            ),
            if outcome == "success" {
                "No action needed.".into()
            } else {
                "Ask an owner to add a control for these paths, or to permit changes without one."
                    .into()
            },
        ),
        _ => (
            format!(
                "All {} passed.",
                plural(
                    report
                        .controls
                        .iter()
                        .filter(|control| control.required && control.applicability == "applicable")
                        .count(),
                    "applicable mandatory control"
                )
            ),
            if advisory > 0 {
                format!(
                    "No action needed; {} below.",
                    plural(advisory, "advisory note")
                )
            } else {
                "No action needed.".into()
            },
        ),
    };
    report.headline = headline;
    report.action = action;
}

/** The local command that recomputes a report from its recorded base, head and policy
 * Input
    - report: &Report - report
    - input: &Input - what was evaluated
 * Output
    - String
*/
fn reproduce(report: &Report, input: &Input) -> String {
    let mut command = format!(
        "crane verify --pr --base {} --head {}",
        report.subject.target_base, report.subject.head
    );
    if let Some(group) = &input.merge_group {
        command.push_str(&format!(" --merge-group {group}"));
    }
    for path in &input.evidence {
        command.push_str(&format!(
            " --evidence {}",
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default()
        ));
    }
    command.push_str(" --format json");
    command
}

/** "path:line", or the path, or the code
 * Input
    - item: &Finding - finding
 * Output
    - String
*/
fn location(item: &Finding) -> String {
    match (&item.path, item.line) {
        (Some(path), Some(line)) => format!("{}:{line}", path.rsplit('/').next().unwrap_or(path)),
        (Some(path), None) => path.rsplit('/').next().unwrap_or(path).to_string(),
        _ => item.code.clone(),
    }
}

/** A text without its trailing period
 * Input
    - text: &str - text
 * Output
    - String
*/
fn sentence(text: &str) -> String {
    text.trim().trim_end_matches('.').to_string()
}

/** The first clause of an error, without its code prefix
 * Input
    - text: &str - error
 * Output
    - String
*/
fn first_clause(text: &str) -> String {
    text.split(';').next().unwrap_or(text).trim().to_string()
}

/** The first characters of a text
 * Input
    - text: &str - text
    - length: usize - characters kept
 * Output
    - String
*/
fn short(text: &str, length: usize) -> String {
    text.chars().take(length).collect()
}

/** A policy version as reviewers read it ("pv_1a2b…" or "governance:…" shortened)
 * Input
    - version: &str - policy digest
 * Output
    - String
*/
pub(crate) fn short_policy(version: &str) -> String {
    match version.split_once(':') {
        Some((name, digest)) => format!("{}:{}", name, short(digest, 8)),
        None => short(version, 12),
    }
}

/** Lowercasing the first letter of a sentence that follows a colon */
trait LowerFirst {
    /** The text with its first character lowercased, unless it starts an identifier in capitals
     * Input
        - None (uses self)
     * Output
        - String
    */
    fn to_lowercase_first(&self) -> String;
}

impl LowerFirst for String {
    /** See the trait
     * Input
        - None (uses self)
     * Output
        - String
    */
    fn to_lowercase_first(&self) -> String {
        let mut chars = self.chars();
        match (chars.next(), chars.next()) {
            (Some(first), Some(second)) if first.is_uppercase() && second.is_lowercase() => {
                format!("{}{}", first.to_lowercase(), &self[first.len_utf8()..])
            }
            _ => self.clone(),
        }
    }
}
