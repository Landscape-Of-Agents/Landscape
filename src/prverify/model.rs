// The canonical PR verification report ("landscape.verification/v1"): one versioned object that the
// CLI, the GitHub publisher, the VS Code preview, and DataSea all render. It holds the evaluation
// subject, each control with its applicability, method and state, every finding with its reason
// and remedy, coverage, the effective exceptions, the verdict and the gate outcome. Nothing in it is
// GitHub-specific; publication state is kept apart (ledger.rs), because it changes after the
// evaluation and is not part of what the attestation signs.

use serde::{Deserialize, Serialize};

/** Schema of the report */
pub(crate) const SCHEMA: &str = "landscape.verification/v1";

/** Name of the check every surface shows */
pub(crate) const CHECK_NAME: &str = "Landscape / Verification";

/** Version of the verifier that produces reports (part of every subject) */
pub(crate) const VERIFIER_VERSION: &str = concat!("crane-pr-verifier/", env!("CARGO_PKG_VERSION"));

/** What was evaluated, resolved from trusted repository metadata and the git objects
 * Fields
    - repository_id: String - Crane's repository identity
    - repository: Option<String> - "owner/name" on the hosting platform, when known
    - installation: Option<u64> - platform installation that delivered the event
    - pull_request: Option<u64> - pull request number
    - target_base: String - tip of the target branch the request named (a commit)
    - comparison_base: String - the commit the change is measured from (the merge base)
    - head: String - the candidate commit
    - evaluated: String - the evaluated tree (PR diff) or merge-group commit (merge candidate)
    - applies_to: String - "pr_diff" or "merge_candidate"
    - policy_version: String - digest of the base revision's signed policy ("unverified" without)
    - verifier_version: String - VERIFIER_VERSION
    - event_id: Option<String> - delivery that caused the evaluation
    - attempt: u32 - evaluation attempt for this subject (1 for the first)
    - task: Option<String> - task bound by verified session evidence (never by PR text)
    - sessions: Vec<String> - linked session IDs
    - flows: Vec<String> - Flows the change touches
    - zones: Vec<String> - Zones the change touches
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Subject {
    pub(crate) repository_id: String,
    pub(crate) repository: Option<String>,
    pub(crate) installation: Option<u64>,
    pub(crate) pull_request: Option<u64>,
    pub(crate) target_base: String,
    pub(crate) comparison_base: String,
    pub(crate) head: String,
    pub(crate) evaluated: String,
    pub(crate) applies_to: String,
    pub(crate) policy_version: String,
    pub(crate) verifier_version: String,
    pub(crate) event_id: Option<String>,
    pub(crate) attempt: u32,
    pub(crate) task: Option<String>,
    pub(crate) sessions: Vec<String>,
    pub(crate) flows: Vec<String>,
    pub(crate) zones: Vec<String>,
}

impl Subject {
    /** The durable idempotency key of the evaluation subject: the same repository, pull request,
     * target base, head and evaluated commit always give the same key, whatever the delivery
     * Input
        - None (uses self)
     * Output
        - String "sub_" and 24 hex digits
    */
    pub(crate) fn key(&self) -> String {
        let digest = crate::trust::crypto::digest(
            "crane.prverify.subject",
            &[
                self.repository_id.as_bytes(),
                self.pull_request
                    .map(|number| number.to_string())
                    .unwrap_or_default()
                    .as_bytes(),
                self.target_base.as_bytes(),
                self.head.as_bytes(),
                self.evaluated.as_bytes(),
                self.applies_to.as_bytes(),
            ],
        );
        format!("sub_{}", &digest[..24])
    }
}

/** One finding
 * Fields
    - id: String - stable ID ("f_" and a digest of control, code, rule, path and line)
    - control: String - control ID it belongs to
    - code: String - stable reason code
    - rule: Option<String> - rule ID (a contract rule, a selection, a test)
    - mandatory: bool - it can decide the verdict
    - kind: String - violation, denied_attempt, gap, review, note
    - message: String - plain-language reason
    - remedy: String - what to do
    - path: Option<String> - file, when the finding has one
    - line: Option<u32> - line in the head revision, when line-specific
    - origin: String - ci (computed now from git), imported (validated evidence), local_report
    - evidence: Vec<String> - safe evidence references
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Finding {
    pub(crate) id: String,
    pub(crate) control: String,
    pub(crate) code: String,
    pub(crate) rule: Option<String>,
    pub(crate) mandatory: bool,
    pub(crate) kind: String,
    pub(crate) message: String,
    pub(crate) remedy: String,
    pub(crate) path: Option<String>,
    pub(crate) line: Option<u32>,
    pub(crate) origin: String,
    pub(crate) evidence: Vec<String>,
}

/** One control of the report
 * Fields
    - id: String - stable control ID
    - title: String - what a reviewer reads
    - required: bool - mandatory under the trusted policy (an optional one never decides)
    - applicability: String - applicable, not_applicable, unavailable
    - method: String - how it was evaluated
    - state: String - passed, failed, incomplete, review, excepted, advisory, not_applicable
    - result: String - short result ("1 violation", "2 passed, 1 failed")
    - evidence: String - short evidence pointer ("checks.js:24", "ESC-02")
    - findings: Vec<String> - IDs of its findings
    - reasons: Vec<String> - why it has this state
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Control {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) required: bool,
    pub(crate) applicability: String,
    pub(crate) method: String,
    pub(crate) state: String,
    pub(crate) result: String,
    pub(crate) evidence: String,
    pub(crate) findings: Vec<String>,
    pub(crate) reasons: Vec<String>,
}

/** One changed path of the final change
 * Fields
    - path: String - path at head (at base for a deletion)
    - old_path: Option<String> - path at base for a rename or copy
    - status: String - added, deleted, modified, renamed, copied, type_changed
    - kind: String - text, binary, symlink, submodule
    - mode_change: Option<String> - "100644 -> 100755" when the mode changed
    - examined: bool - its content was examined by at least one control
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) path: String,
    pub(crate) old_path: Option<String>,
    pub(crate) status: String,
    pub(crate) kind: String,
    pub(crate) mode_change: Option<String>,
    pub(crate) examined: bool,
}

/** An owner exception in effect for this evaluation
 * Fields
    - id: String - exception ID
    - control: String - control it applies to
    - rule: String - rule it excepts
    - scope: String - what it covers
    - expires: Option<String> - expiry as recorded
    - source: String - where it was read (always the base revision's signed store)
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Exception {
    pub(crate) id: String,
    pub(crate) control: String,
    pub(crate) rule: String,
    pub(crate) scope: String,
    pub(crate) expires: Option<String>,
    pub(crate) source: String,
}

/** What was and was not examined
 * Fields
    - history: String - complete, or incomplete (shallow clone or missing merge base)
    - changed: usize - changed paths
    - examined: usize - paths at least one control examined
    - unexamined: Vec<String> - "path: why" for each path no control examined
    - notes: Vec<String> - optional modules that were unavailable, and other limits
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Coverage {
    pub(crate) history: String,
    pub(crate) changed: usize,
    pub(crate) examined: usize,
    pub(crate) unexamined: Vec<String>,
    pub(crate) notes: Vec<String>,
}

/** Who made the change, as far as evidence shows
 * Fields
    - state: String - agent (every changed file is covered by verified session evidence), mixed
      (some are), or unknown (none are); missing telemetry never proves a human-only change
    - agent_files: Vec<String> - files a verified session changed
    - unattributed: Vec<String> - changed files no evidence covers
    - denied_attempts: usize - operations a session tried that were denied and left no change
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Authorship {
    pub(crate) state: String,
    pub(crate) agent_files: Vec<String>,
    pub(crate) unattributed: Vec<String>,
    pub(crate) denied_attempts: usize,
}

/** The gate outcome, kept apart from the visible report and from publication
 * Fields
    - outcome: String - success, failure, or pending (never neutral or skipped for a mandatory
      control)
    - enforced: bool - a verified ruleset requires this check (false: report only)
    - reason: String - why the gate has this outcome
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Gate {
    pub(crate) outcome: String,
    pub(crate) enforced: bool,
    pub(crate) reason: String,
}

/** The report
 * Fields
    - schema: String - SCHEMA
    - id: String - "vr_" and a digest of the evaluation content (stable across reruns that find
      the same; timestamps, event and attempt are left out of it)
    - check: String - CHECK_NAME
    - subject: Subject - what was evaluated
    - verdict: String - VERIFIED, NO_APPLICABLE_CONTROLS, EXCEPTION_APPLIED, CHANGES_REQUIRED,
      INCOMPLETE, or IN_PROGRESS
    - gate: Gate - the required check's outcome
    - headline: String - one sentence: what happened
    - action: String - one sentence: what to do next
    - controls: Vec<Control> - in a fixed order
    - findings: Vec<Finding> - unique findings, most actionable first
    - unique_findings: usize - distinct mandatory problems across controls (a line reported by
      several controls counts once)
    - exceptions: Vec<Exception> - effective owner exceptions
    - changes: Vec<Change> - the final change
    - coverage: Coverage - what was examined
    - authorship: Authorship - who made the change, as far as evidence shows
    - impact: Option<serde_json::Value> - compact upstream/downstream summary (advisory)
    - reproduce: String - the exact local command that recomputes this report
    - limitations: Vec<String> - what this report does not establish
    - evaluated_at: u64 - Unix seconds
    - deadline: Option<u64> - Unix seconds by which an IN_PROGRESS report must finish
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Report {
    pub(crate) schema: String,
    pub(crate) id: String,
    pub(crate) check: String,
    pub(crate) subject: Subject,
    pub(crate) verdict: String,
    pub(crate) gate: Gate,
    pub(crate) headline: String,
    pub(crate) action: String,
    pub(crate) controls: Vec<Control>,
    pub(crate) findings: Vec<Finding>,
    pub(crate) unique_findings: usize,
    pub(crate) exceptions: Vec<Exception>,
    pub(crate) changes: Vec<Change>,
    pub(crate) coverage: Coverage,
    pub(crate) authorship: Authorship,
    pub(crate) impact: Option<serde_json::Value>,
    pub(crate) reproduce: String,
    pub(crate) limitations: Vec<String>,
    pub(crate) evaluated_at: u64,
    pub(crate) deadline: Option<u64>,
}

impl Report {
    /** The content digest that names the report: everything but timestamps, event and attempt
     * Input
        - None (uses self)
     * Output
        - String "vr_" and 24 hex digits
    */
    pub(crate) fn content_id(&self) -> String {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            for volatile in ["id", "evaluated_at", "deadline"] {
                object.remove(volatile);
            }
            if let Some(subject) = object
                .get_mut("subject")
                .and_then(|subject| subject.as_object_mut())
            {
                subject.remove("event_id");
                subject.remove("attempt");
            }
        }
        format!(
            "vr_{}",
            &crate::trust::crypto::digest_json("crane.prverify.report", &value)[..24]
        )
    }

    /** The exit code of the report (0 verified or permitted, 3 changes required, 5 incomplete or
     * pending), the conventions of 'crane verify'
     * Input
        - None (uses self)
     * Output
        - i32
    */
    pub(crate) fn exit_code(&self) -> i32 {
        match self.gate.outcome.as_str() {
            "success" => 0,
            _ if self.verdict == "CHANGES_REQUIRED" => 3,
            _ => 5,
        }
    }
}

/** A stable finding ID
 * Input
    - control, code: &str - control and reason code
    - rule, path: Option<&str> - rule and file
    - line: Option<u32> - line
 * Output
    - String "f_" and 16 hex digits
*/
pub(crate) fn finding_id(
    control: &str,
    code: &str,
    rule: Option<&str>,
    path: Option<&str>,
    line: Option<u32>,
) -> String {
    let digest = crate::trust::crypto::digest(
        "crane.prverify.finding",
        &[
            control.as_bytes(),
            code.as_bytes(),
            rule.unwrap_or("").as_bytes(),
            path.unwrap_or("").as_bytes(),
            line.map(|line| line.to_string())
                .unwrap_or_default()
                .as_bytes(),
        ],
    );
    format!("f_{}", &digest[..16])
}
