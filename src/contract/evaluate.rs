// The one evaluator. Preview ('simulate'), the CLI, the hooks, the editor, and CI all call
// evaluate() with a snapshot of the code (a revision or the working tree) and the contracts to
// apply (signed versions, or a draft for a preview with no authority). Each rule is established by
// its evidence methods, each method gives one result (rule, subject, revision, stage, method,
// outcome, refs, limitations, next action), and outcomes aggregate conservatively: a violation
// anywhere is a violation, missing or stale evidence is unresolved, a signed exception is shown as
// applied and never as a pass, and nothing passes because of a color or an old run.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{json, Value};

use super::adapter::{self, Run, TestStatus};
use super::behavior;
use super::model::{Assertion, Contract, Method, Outcome, Rule, Severity, Stage, Step};
use super::store::{Exception, Store, Version};
use super::structural::{self, Analysis, Spec};
use crate::governance::workspace::Workspace;
use crate::platform::{git, glob};
use crate::trust::crypto::{digest, digest_json};

/** Layout of the verification report */
pub(crate) const REPORT_SCHEMA: &str = "crane.contract.report/v1";

/** File extensions the structural analysis reads */
const SOURCE_EXTENSIONS: &[&str] = &[".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"];

/** The code being evaluated
 * Fields
    - root: PathBuf - repository
    - revision: Option<String> - the commit, or None for the working tree
    - head: String - the commit (HEAD for the working tree)
    - files: Vec<String> - every repository path
*/
pub(crate) struct Snapshot {
    pub(crate) root: std::path::PathBuf,
    pub(crate) revision: Option<String>,
    pub(crate) head: String,
    pub(crate) files: Vec<String>,
}

impl Snapshot {
    /** The working tree
     * Input
        - workspace: &Workspace - repository
     * Output
        - Result<Snapshot, String>
    */
    pub(crate) fn worktree(workspace: &Workspace) -> Result<Self, String> {
        Ok(Self {
            root: workspace.root.clone(),
            revision: None,
            head: git::head(&workspace.root).unwrap_or_default(),
            files: git::list_files(&workspace.root)?,
        })
    }

    /** A commit
     * Input
        - workspace: &Workspace - repository
        - revision: &str - a commit, branch, or tag
     * Output
        - Result<Snapshot, String>
    */
    pub(crate) fn revision(workspace: &Workspace, revision: &str) -> Result<Self, String> {
        let commit = git::git_in(
            &workspace.root,
            &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
        )
        .map_err(|_| format!("REVISION_UNKNOWN: {revision} is not a commit here"))?;
        let listing = git::git_in(&workspace.root, &["ls-tree", "-r", "--name-only", &commit])?;
        Ok(Self {
            root: workspace.root.clone(),
            revision: Some(commit.clone()),
            head: commit,
            files: listing.lines().map(str::to_string).collect(),
        })
    }

    /** Read a file of the snapshot
     * Input
        - path: &str - repository path
     * Output
        - Option<String>
    */
    pub(crate) fn read(&self, path: &str) -> Option<String> {
        match &self.revision {
            Some(revision) => git::show(&self.root, revision, path)
                .ok()
                .flatten()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            None => std::fs::read_to_string(self.root.join(path)).ok(),
        }
    }

    /** The source files of a contract's scope, with their text; the origins a forbid rule names
     *  are read too, so a path that starts there can be found
     * Input
        - contract: &Contract - contract
     * Output
        - Vec<(String, String)>
    */
    pub(crate) fn scope(&self, contract: &Contract) -> Vec<(String, String)> {
        let origins = contract
            .rules
            .iter()
            .filter_map(|rule| match &rule.assertion {
                Assertion::Forbid { from, .. } => Some(from.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        self.files
            .iter()
            .filter(|file| {
                SOURCE_EXTENSIONS
                    .iter()
                    .any(|extension| file.ends_with(extension))
            })
            .filter(|file| {
                contract
                    .scope
                    .iter()
                    .map(String::as_str)
                    .chain(origins.iter().copied())
                    .any(|pattern| glob::matches(pattern, file))
            })
            .filter_map(|file| self.read(file).map(|text| (file.clone(), text)))
            .collect()
    }

    /** The files under a contract's test path, with their text
     * Input
        - contract: &Contract - contract
     * Output
        - Vec<(String, String)>
    */
    pub(crate) fn tests(&self, contract: &Contract) -> Vec<(String, String)> {
        let Some(tests) = &contract.tests else {
            return Vec::new();
        };
        let prefix = tests.path.trim_end_matches('/');
        self.files
            .iter()
            .filter(|file| *file == prefix || file.starts_with(&format!("{prefix}/")))
            .filter(|file| {
                SOURCE_EXTENSIONS
                    .iter()
                    .any(|extension| file.ends_with(extension))
            })
            .filter_map(|file| self.read(file).map(|text| (file.clone(), text)))
            .collect()
    }

    /** A digest of the files a set of contracts reads (the working tree's identity)
     * Input
        - contracts: &[Contract] - contracts
     * Output
        - String
    */
    pub(crate) fn digest(&self, contracts: &[Contract]) -> String {
        let mut parts = BTreeMap::new();
        for contract in contracts {
            for (file, text) in self.scope(contract).into_iter().chain(self.tests(contract)) {
                parts.insert(file, digest("contracts/file/v1", &[text.as_bytes()]));
            }
        }
        digest_json("contracts/worktree/v1", &json!(parts))
    }
}

/** A contract to apply and where it comes from
 * Fields
    - contract: Contract - compiled contract
    - version: u32 - signed version (0 for a draft)
    - policy_version: String - its policy version
    - signed: Option<Version> - the signed version (None for a draft)
*/
#[derive(Debug, Clone)]
pub(crate) struct Applied {
    pub(crate) contract: Contract,
    pub(crate) version: u32,
    pub(crate) policy_version: String,
    pub(crate) signed: Option<Version>,
}

/** How to evaluate
 * Fields
    - stage: Stage - the decision point
    - run_tests: bool - run the registered adapter
    - trace: Option<(String, bool)> - a trace and whether it is authorized (supplied traces are not)
    - now: u64 - Unix seconds (exception expiry)
    - base: Option<String> - the base revision whose signed policy applies (merge gate)
    - policy_changed: bool - the candidate changes .crane/contracts.json (ignored, reported)
*/
#[derive(Debug, Clone)]
pub(crate) struct Options {
    pub(crate) stage: Stage,
    pub(crate) run_tests: bool,
    pub(crate) trace: Option<(String, bool)>,
    pub(crate) now: u64,
    pub(crate) base: Option<String>,
    pub(crate) policy_changed: bool,
}

/** A coverage gap as a result shows it
 * Fields
    - code: String - reason code
    - message: String - what is unknown
    - evidence: String - what would settle it
*/
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct GapView {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) evidence: String,
}

/** A next action a result offers (every surface shows the same ones)
 * Fields
    - label: String - for people
    - kind: String - open, run, inspect, or review
    - command: String - the CLI command ("" for open)
    - file: String - the file to open ("" otherwise)
    - line: usize - its line
*/
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct Action {
    pub(crate) label: String,
    pub(crate) kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) command: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) file: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) line: usize,
}

/** Report whether a number is zero (for serde)
 * Input
    - value: &usize - number
 * Output
    - bool
*/
fn is_zero(value: &usize) -> bool {
    *value == 0
}

/** The result of one rule by one method
 * Fields
    - rule: String - rule ID
    - contract: String - contract
    - contract_version: u32 - signed version (0 for a draft)
    - policy_version: String - the contract's policy version
    - flow: String - the flow
    - template: String - the assertion template
    - title: String - the rule's title
    - severity: Severity - blocking or advisory
    - enforced: bool - this stage enforces it (a blocking rule at or after the contract's gate)
    - stage: Stage - the decision point
    - method: Method - the evidence method
    - outcome: Outcome - outcome
    - revision: String - the evaluated commit
    - subject: BTreeMap<String, String> - the subject keys as bound on the witness path
    - headline: String - "ESC-02 Required eligibility check missing"
    - location: String - "fastTrackEscalation → unlockLevel(ticketId, level)"
    - message: String - what was found
    - witness: Vec<Step> - the shortest path or the events that show it
    - gap: Option<GapView> - the coverage gap, when unresolved because of one
    - refs: BTreeMap<String, String> - contract version, exception, test run, trace
    - limitations: Vec<String> - what this result does not cover
    - next: String - the smallest next step
    - actions: Vec<Action> - open, run, inspect, review
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RuleResult {
    pub(crate) rule: String,
    pub(crate) contract: String,
    pub(crate) contract_version: u32,
    pub(crate) policy_version: String,
    pub(crate) flow: String,
    pub(crate) template: String,
    pub(crate) title: String,
    pub(crate) severity: Severity,
    pub(crate) enforced: bool,
    pub(crate) stage: Stage,
    pub(crate) method: Method,
    pub(crate) outcome: Outcome,
    pub(crate) revision: String,
    pub(crate) subject: BTreeMap<String, String>,
    pub(crate) headline: String,
    pub(crate) location: String,
    pub(crate) message: String,
    pub(crate) witness: Vec<Step>,
    pub(crate) gap: Option<GapView>,
    pub(crate) refs: BTreeMap<String, String>,
    pub(crate) limitations: Vec<String>,
    pub(crate) next: String,
    pub(crate) actions: Vec<Action>,
}

/** What was modeled for one contract
 * Fields
    - contract: String - contract
    - files: usize - source files in scope
    - functions: usize - functions found
    - entries: Vec<String> - entries analyzed
    - paths: usize - modeled paths reaching the protected operation
    - gaps: usize - coverage gaps
    - tests: Option<Run> - the adapter run, when one ran
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Coverage {
    pub(crate) contract: String,
    pub(crate) files: usize,
    pub(crate) functions: usize,
    pub(crate) entries: Vec<String>,
    pub(crate) paths: usize,
    pub(crate) gaps: usize,
    pub(crate) tests: Option<Run>,
}

/** The versioned subject of a report
 * Fields
    - repository_id: String - repository
    - revision: String - evaluated commit (HEAD for the working tree)
    - worktree_digest: Option<String> - set when the working tree was evaluated
    - base: Option<String> - the base revision whose signed policy applied
    - policy_digest: String - digest of the applied policy ("draft:..." for a draft preview)
    - flows: Vec<String> - flows covered
    - contracts: Vec<Value> - {name, version, policy_version}
    - task_id, session_id, agent_id: Option<String> - from CRANE_TASK_ID, CRANE_SESSION_ID, CRANE_AGENT_ID
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Subject {
    pub(crate) repository_id: String,
    pub(crate) revision: String,
    pub(crate) worktree_digest: Option<String>,
    pub(crate) base: Option<String>,
    pub(crate) policy_digest: String,
    pub(crate) flows: Vec<String>,
    pub(crate) contracts: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) task_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) agent_id: Option<String>,
}

/** The verification report (deterministic: no timestamps, sorted results)
 * Fields
    - schema: String - REPORT_SCHEMA
    - subject: Subject - what was evaluated under which policy
    - stage: Stage - decision point
    - authority: String - "signed" or "draft" (a draft decides nothing)
    - outcome: Outcome - the worst outcome of an enforced blocking rule (or of all rules when none is enforced)
    - authorization: String - ALLOW, REQUIRE_APPROVAL, DENY, or ERROR
    - execution: String - SUCCESS, PARTIAL, FAILURE, or UNKNOWN
    - assessment: String - COMPLIANT, VIOLATION, SUSPICIOUS, or UNRESOLVED
    - passes: bool - the gate passes at this stage
    - counts: BTreeMap<String, usize> - results per outcome
    - rules: Vec<Value> - one line per rule: {rule, contract, outcome, severity, enforced}
    - results: Vec<RuleResult> - per rule and method
    - coverage: Vec<Coverage> - what was modeled
    - limitations: Vec<String> - what the whole evaluation does not cover
    - policy_changed_in_candidate: bool - the candidate changes the policy (not applied to itself)
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Report {
    pub(crate) schema: String,
    pub(crate) subject: Subject,
    pub(crate) stage: Stage,
    pub(crate) authority: String,
    pub(crate) outcome: Outcome,
    pub(crate) authorization: String,
    pub(crate) execution: String,
    pub(crate) assessment: String,
    pub(crate) passes: bool,
    pub(crate) counts: BTreeMap<String, usize>,
    pub(crate) rules: Vec<Value>,
    pub(crate) results: Vec<RuleResult>,
    pub(crate) coverage: Vec<Coverage>,
    pub(crate) limitations: Vec<String>,
    pub(crate) policy_changed_in_candidate: bool,
}

/** The specification the structural analysis looks for
 * Input
    - contract: &Contract - contract
 * Output
    - Spec
*/
pub(crate) fn spec(contract: &Contract) -> Spec {
    Spec {
        op: contract.protect.name.clone(),
        checks: contract
            .rules
            .iter()
            .filter_map(|rule| match &rule.assertion {
                Assertion::RequiredCheck { check, .. } => Some(check.name.clone()),
                _ => None,
            })
            .collect(),
        invalidators: contract
            .invalidate
            .iter()
            .map(|call| call.name.clone())
            .collect(),
        preserve: contract
            .rules
            .iter()
            .filter_map(|rule| match &rule.assertion {
                Assertion::Preserve { field } => Some(field.clone()),
                _ => None,
            })
            .collect(),
    }
}

/** Digest the test files of a contract (pinned at approval)
 * Input
    - snapshot: &Snapshot - code
    - contract: &Contract - contract
 * Output
    - BTreeMap<String, String> file to digest
*/
pub(crate) fn test_digests(snapshot: &Snapshot, contract: &Contract) -> BTreeMap<String, String> {
    snapshot
        .tests(contract)
        .into_iter()
        .map(|(file, text)| (file, digest("contracts/test/v1", &[text.as_bytes()])))
        .collect()
}

/** The partial result every method starts from
 * Input
    - applied: &Applied - the contract
    - rule: &Rule - the rule
    - method: Method - evidence method
    - options: &Options - stage
    - revision: &str - evaluated commit
 * Output
    - RuleResult
*/
fn base_result(
    applied: &Applied,
    rule: &Rule,
    method: Method,
    options: &Options,
    revision: &str,
) -> RuleResult {
    let contract = &applied.contract;
    let enforced = rule.severity == Severity::Blocking
        && options.stage != Stage::PreEdit
        && options.stage >= contract.gate;
    let mut refs = BTreeMap::new();
    refs.insert(
        "contract_ref".into(),
        format!("{}@v{}", contract.name, applied.version),
    );
    refs.insert("policy_version".into(), applied.policy_version.clone());
    RuleResult {
        rule: rule.id.clone(),
        contract: contract.name.clone(),
        contract_version: applied.version,
        policy_version: applied.policy_version.clone(),
        flow: contract.flow.clone(),
        template: rule.assertion.template().into(),
        title: rule.title.clone(),
        severity: rule.severity,
        enforced,
        stage: options.stage,
        method,
        outcome: Outcome::Unresolved,
        revision: revision.into(),
        subject: BTreeMap::new(),
        headline: String::new(),
        location: String::new(),
        message: String::new(),
        witness: Vec::new(),
        gap: None,
        refs,
        limitations: Vec::new(),
        next: String::new(),
        actions: Vec::new(),
    }
}

/** The rule's name for a headline
 * Input
    - rule: &Rule - rule
 * Output
    - String
*/
fn label(rule: &Rule) -> String {
    if !rule.title.is_empty() {
        return rule.title.clone();
    }
    match &rule.assertion {
        Assertion::RequiredCheck { check, .. } => check.name.clone(),
        Assertion::RequireTest { name } => name.clone(),
        other => other.template().replace('_', " "),
    }
}

/** Evaluate contracts against a snapshot
 * Input
    - workspace: &Workspace - repository
    - snapshot: &Snapshot - code
    - contracts: &[Applied] - contracts to apply
    - store: &Store - exceptions and sign-offs
    - options: &Options - stage, tests, trace
 * Output
    - Report
*/
pub(crate) fn evaluate(
    workspace: &Workspace,
    snapshot: &Snapshot,
    contracts: &[Applied],
    store: &Store,
    options: &Options,
) -> Report {
    let draft = contracts.iter().any(|applied| applied.signed.is_none());
    let compiled = contracts
        .iter()
        .map(|applied| applied.contract.clone())
        .collect::<Vec<_>>();
    let revision = snapshot.head.clone();
    let mut results = Vec::new();
    let mut coverage = Vec::new();
    let mut partial = false;
    for applied in contracts {
        let contract = &applied.contract;
        let files = snapshot.scope(contract);
        let analysis = structural::analyze(&files, &spec(contract));
        let wants_run = contract.rules.iter().any(|rule| {
            rule.evidence.contains(&Method::Test) || rule.evidence.contains(&Method::Trace)
        });
        let run = match (&contract.tests, options.run_tests && wants_run) {
            (Some(tests), true) => Some(adapter::run(
                &snapshot.root,
                snapshot.revision.as_deref(),
                &tests.adapter,
                &tests.path,
            )),
            _ => None,
        };
        if run.as_ref().is_some_and(|run| !run.ran) {
            partial = true;
        }
        // A candidate that changes a pinned test file cannot weaken the rule it supports
        let changed_tests = applied.signed.as_ref().map_or_else(Vec::new, |signed| {
            let now = test_digests(snapshot, contract);
            let mut changed = signed
                .test_files
                .iter()
                .filter(|(file, digest)| now.get(*file) != Some(*digest))
                .map(|(file, _)| file.clone())
                .collect::<Vec<_>>();
            changed.extend(
                now.keys()
                    .filter(|file| !signed.test_files.contains_key(*file))
                    .cloned(),
            );
            changed
        });
        let trace = match (&run, &options.trace) {
            (Some(run), _) if run.ran => {
                Some((behavior::parse(&run.trace), true, "adapter run".to_string()))
            }
            (_, Some((text, authorized))) => Some((
                behavior::parse(text),
                *authorized,
                if *authorized {
                    "authorized trace".to_string()
                } else {
                    "supplied trace (preview only)".to_string()
                },
            )),
            _ => None,
        };
        let test_lines = snapshot
            .tests(contract)
            .into_iter()
            .flat_map(|(file, text)| {
                text.lines()
                    .enumerate()
                    .filter_map(|(index, line)| {
                        super::validate::test_names(line)
                            .into_iter()
                            .next()
                            .map(|name| (name, (file.clone(), index + 1)))
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<BTreeMap<_, _>>();
        for rule in &contract.rules {
            for method in &rule.evidence {
                let mut result = base_result(applied, rule, *method, options, &revision);
                match method {
                    Method::Static => {
                        static_result(&mut result, applied, rule, &analysis, snapshot)
                    }
                    Method::Trace => trace_result(
                        &mut result,
                        contract,
                        rule,
                        trace.as_ref(),
                        options,
                        &changed_tests,
                        run.as_ref(),
                    ),
                    Method::Test => test_result(
                        &mut result,
                        contract,
                        rule,
                        run.as_ref(),
                        options,
                        &changed_tests,
                        &test_lines,
                    ),
                    Method::Approval => {
                        approval_result(&mut result, applied, store, &revision, options)
                    }
                }
                // A changed pinned suite is named on every result it could have decided, run or not
                if matches!(method, Method::Trace | Method::Test)
                    && !changed_tests.is_empty()
                    && matches!(
                        result.outcome,
                        Outcome::Unresolved | Outcome::PendingEvidence
                    )
                {
                    result.outcome = Outcome::Unresolved;
                    result
                        .refs
                        .insert("reason".into(), "TEST_DEFINITION_CHANGED".into());
                }
                apply_exception(&mut result, &store.exceptions, &revision, options.now);
                finish_actions(&mut result, contract, applied.version, &revision);
                results.push(result);
            }
        }
        coverage.push(Coverage {
            contract: contract.name.clone(),
            files: analysis.files,
            functions: analysis.functions,
            entries: analysis.roots.clone(),
            paths: analysis.arrivals.len(),
            gaps: analysis.gaps.len(),
            tests: run,
        });
    }
    // Deterministic order: contract, rule source order, method
    let order = contracts
        .iter()
        .flat_map(|applied| {
            applied
                .contract
                .rules
                .iter()
                .enumerate()
                .map(move |(index, rule)| ((applied.contract.name.clone(), rule.id.clone()), index))
        })
        .collect::<BTreeMap<_, _>>();
    results.sort_by(|left, right| {
        let key = |result: &RuleResult| {
            (
                result.contract.clone(),
                order
                    .get(&(result.contract.clone(), result.rule.clone()))
                    .copied()
                    .unwrap_or(usize::MAX),
                result.method,
            )
        };
        key(left).cmp(&key(right))
    });
    let mut counts = BTreeMap::new();
    for result in &results {
        *counts.entry(result.outcome.name().to_string()).or_insert(0) += 1;
    }
    // Per rule: the worst of its methods
    let mut rules: Vec<Value> = Vec::new();
    let mut seen = BTreeSet::new();
    for result in &results {
        if !seen.insert((result.contract.clone(), result.rule.clone())) {
            continue;
        }
        let worst = results
            .iter()
            .filter(|other| other.contract == result.contract && other.rule == result.rule)
            .map(|other| other.outcome)
            .max_by_key(|outcome| outcome.rank())
            .unwrap_or(Outcome::Unresolved);
        rules.push(json!({"rule": result.rule, "contract": result.contract, "outcome": worst, "severity": result.severity, "enforced": result.enforced, "headline": result.headline}));
    }
    let enforced = results
        .iter()
        .filter(|result| result.enforced)
        .collect::<Vec<_>>();
    let pool = if enforced.is_empty() {
        results.iter().collect::<Vec<_>>()
    } else {
        enforced.clone()
    };
    let outcome = pool
        .iter()
        .map(|result| result.outcome)
        .max_by_key(|outcome| outcome.rank())
        .unwrap_or(Outcome::NotApplicable);
    let blocking_violation = enforced
        .iter()
        .any(|result| result.outcome == Outcome::Violation);
    let blocking_unresolved = enforced.iter().any(|result| {
        matches!(
            result.outcome,
            Outcome::Unresolved | Outcome::PendingEvidence
        )
    });
    let any = |wanted: Outcome| results.iter().any(|result| result.outcome == wanted);
    let assessment = if any(Outcome::Violation) {
        "VIOLATION"
    } else if any(Outcome::Unresolved) || any(Outcome::PendingEvidence) {
        "UNRESOLVED"
    } else if any(Outcome::ExceptionApplied) {
        "SUSPICIOUS"
    } else {
        "COMPLIANT"
    };
    let authorization = if draft || options.stage == Stage::PreEdit {
        "ALLOW"
    } else if blocking_violation {
        "DENY"
    } else if blocking_unresolved {
        "REQUIRE_APPROVAL"
    } else {
        "ALLOW"
    };
    let passes = !draft && !blocking_violation && !blocking_unresolved;
    let mut limitations = vec![
        "structural evidence covers the modeled JavaScript and TypeScript subset of each contract's scope; see each result's limitations".to_string(),
    ];
    if draft {
        limitations.push("a draft has no authority: this preview decides nothing".into());
    }
    if options.policy_changed {
        limitations.push("the candidate changes .crane/contracts.json; the base revision's signed policy applied, so the change cannot approve itself".into());
    }
    if options.stage == Stage::Runtime {
        limitations.push("no trusted runtime mediator is configured: runtime results are detected, not prevented".into());
    }
    let subject = Subject {
        repository_id: workspace.repository_id.clone(),
        revision: revision.clone(),
        worktree_digest: snapshot.revision.is_none().then(|| snapshot.digest(&compiled)),
        base: options.base.clone(),
        policy_digest: if draft {
            format!("draft:{}", digest_json("contracts/draft/v1", &json!(contracts.iter().map(|applied| applied.policy_version.clone()).collect::<Vec<_>>()))[..16].to_owned())
        } else {
            store.policy_digest()
        },
        flows: contracts.iter().map(|applied| applied.contract.flow.clone()).collect::<BTreeSet<_>>().into_iter().collect(),
        contracts: contracts.iter().map(|applied| json!({"name": applied.contract.name, "version": applied.version, "policy_version": applied.policy_version})).collect(),
        task_id: std::env::var("CRANE_TASK_ID").ok().filter(|value| !value.is_empty()),
        session_id: std::env::var("CRANE_SESSION_ID").ok().filter(|value| !value.is_empty()),
        agent_id: std::env::var("CRANE_AGENT_ID").ok().filter(|value| !value.is_empty()),
    };
    Report {
        schema: REPORT_SCHEMA.into(),
        subject,
        stage: options.stage,
        authority: if draft {
            "draft".into()
        } else {
            "signed".into()
        },
        outcome,
        authorization: authorization.into(),
        execution: if partial {
            "PARTIAL".into()
        } else {
            "SUCCESS".into()
        },
        assessment: assessment.into(),
        passes,
        counts,
        rules,
        results,
        coverage,
        limitations,
        policy_changed_in_candidate: options.policy_changed,
    }
}

/** The structural result of a rule
 * Input
    - result: &mut RuleResult - result being built
    - applied: &Applied - contract
    - rule: &Rule - rule
    - analysis: &Analysis - structural analysis of the scope
    - snapshot: &Snapshot - code (for the forbidden-path glob)
 * Output
    - None
*/
fn static_result(
    result: &mut RuleResult,
    applied: &Applied,
    rule: &Rule,
    analysis: &Analysis,
    snapshot: &Snapshot,
) {
    let contract = &applied.contract;
    let op = &contract.protect.name;
    result.limitations = analysis.limitations.clone();
    let gap_result = |result: &mut RuleResult| {
        if let Some(gap) = analysis.gaps.first() {
            result.outcome = Outcome::Unresolved;
            result.headline = format!("{} Coverage gap: {}", rule.id, label(rule));
            result.message = format!(
                "{} The rule cannot be established until it is settled.",
                gap.message
            );
            result.witness = gap.path.clone();
            result.gap = Some(GapView {
                code: gap.code.clone(),
                message: gap.message.clone(),
                evidence: gap.evidence.clone(),
            });
            result.next = format!("Provide the evidence: {}", gap.evidence);
            if analysis.gaps.len() > 1 {
                result.limitations.push(format!(
                    "{} more coverage gap(s) in scope",
                    analysis.gaps.len() - 1
                ));
            }
            true
        } else {
            false
        }
    };
    match &rule.assertion {
        Assertion::RequiredCheck { check, expect, .. } => {
            if !analysis.op_defined {
                result.outcome = Outcome::Unresolved;
                result.headline = format!("{} Protected operation not found", rule.id);
                result.message = format!("{op} is not defined in the contract's scope at {}, so no path to it can be modeled", short(&result.revision));
                result.next = "Fix the contract's scope or the protected operation's name, then validate again".into();
                return;
            }
            let mut violating = Vec::new();
            for arrival in &analysis.arrivals {
                let bound = structural::bindings(&contract.protect.args, arrival);
                let wanted = check
                    .args
                    .iter()
                    .map(|arg| {
                        if arg == "_" {
                            None
                        } else {
                            bound.get(arg).cloned()
                        }
                    })
                    .collect::<Vec<_>>();
                let holds = arrival.facts.iter().any(|fact| {
                    fact.name == check.name
                        && fact.value == *expect
                        && wanted.iter().enumerate().all(|(index, want)| {
                            want.as_ref()
                                .is_none_or(|want| fact.args.get(index) == Some(want))
                        })
                });
                if !holds {
                    let near = arrival
                        .facts
                        .iter()
                        .find(|fact| fact.name == check.name && fact.value == *expect);
                    violating.push((arrival, bound, near));
                }
            }
            violating.sort_by_key(|(arrival, _, _)| arrival.path.len());
            if let Some((arrival, bound, near)) = violating.first() {
                let caller = arrival
                    .path
                    .iter()
                    .rev()
                    .nth(1)
                    .map_or_else(|| arrival.root.clone(), |step| step.symbol.clone());
                let call = arrival
                    .path
                    .last()
                    .map(|step| step.note.trim_start_matches("calls ").to_string())
                    .unwrap_or_default();
                result.outcome = Outcome::Violation;
                result.subject = bound.clone();
                result.headline = format!("{} Required {} check missing", rule.id, label(rule));
                result.location = format!("{caller} \u{2192} {call}");
                let expected = format!("{}({})", check.name, check.args.join(", "));
                result.message = match near {
                    Some(fact) => format!("{caller} can reach {op} after {}({}) returned {expect} for a different subject: the check must cover the same {}.", fact.name, fact.args.join(", "), check.args.iter().filter(|arg| *arg != "_").cloned().collect::<Vec<_>>().join(" and ")),
                    None => format!("{caller} can reach {op} before a successful {} check (required: {expected} == {expect}).", check.name),
                };
                result.witness = arrival.path.clone();
                result.next = if rule.remediation.is_empty() {
                    format!("Call {} for the same subject on this path and stop when it is not {expect}", check.name)
                } else {
                    rule.remediation.clone()
                };
                if violating.len() > 1 {
                    result.limitations.push(format!(
                        "{} more violating path(s); the shortest is shown",
                        violating.len() - 1
                    ));
                }
                return;
            }
            if gap_result(result) {
                return;
            }
            if analysis.arrivals.is_empty() {
                result.outcome = Outcome::NotApplicable;
                result.headline = format!("{} Not applicable", rule.id);
                result.message = format!("no modeled path from an entry reaches {op}");
                result.next =
                    "Nothing to do; the rule applies when a path reaches the operation".into();
                return;
            }
            result.outcome = Outcome::Satisfied;
            result.headline = format!("{} Required {} check present", rule.id, label(rule));
            result.message = format!(
                "every one of {} modeled path(s) from {} entr(ies) checks {} before {op}",
                analysis.arrivals.len(),
                analysis.roots.len(),
                check.name
            );
            result.next = "Nothing to do".into();
        }
        Assertion::Forbid { from, .. } => {
            if !snapshot.files.iter().any(|file| glob::matches(from, file)) {
                result.outcome = Outcome::NotApplicable;
                result.headline = format!("{} Not applicable", rule.id);
                result.message = format!("no file matches {from}");
                result.next = "Nothing to do".into();
                return;
            }
            if let Some(arrival) = analysis
                .arrivals
                .iter()
                .filter(|arrival| glob::matches(from, &arrival.root_file))
                .min_by_key(|arrival| arrival.path.len())
            {
                result.outcome = Outcome::Violation;
                result.headline = format!("{} Forbidden path to {op}", rule.id);
                result.location = format!("{} \u{2192} {op}", arrival.root);
                result.message = format!(
                    "{} in {} reaches {op}, which must not be reached from {from}",
                    arrival.root, arrival.root_file
                );
                result.witness = arrival.path.clone();
                result.next = if rule.remediation.is_empty() {
                    format!("Remove the call path from {from} to {op}")
                } else {
                    rule.remediation.clone()
                };
                return;
            }
            if gap_result(result) {
                return;
            }
            result.outcome = Outcome::Satisfied;
            result.headline = format!("{} No forbidden path", rule.id);
            result.message = format!("no modeled path from {from} reaches {op}");
            result.next = "Nothing to do".into();
        }
        Assertion::Preserve { field } => {
            result.limitations.push(
                "writes through computed property names or other modules are not modeled".into(),
            );
            if let Some(write) = analysis.writes.iter().find(|write| write.field == *field) {
                result.outcome = Outcome::Violation;
                result.headline = format!("{} {field} is overwritten", rule.id);
                result.location = format!("{}:{}", write.step.file, write.step.line);
                result.message = format!(
                    "{}:{} writes {field}, which must keep the value it was created with",
                    write.step.file, write.step.line
                );
                result.witness = vec![write.step.clone()];
                result.next = if rule.remediation.is_empty() {
                    format!("Do not assign {field} after creation")
                } else {
                    rule.remediation.clone()
                };
                return;
            }
            result.outcome = Outcome::Satisfied;
            result.headline = format!("{} {field} preserved", rule.id);
            result.message = format!("nothing in scope assigns {field} after creation");
            result.next = "Nothing to do".into();
        }
        _ => {
            result.outcome = Outcome::Unresolved;
            result.message = "this assertion has no structural evidence".into();
        }
    }
}

/** The behavioral result of a rule
 * Input
    - result: &mut RuleResult - result being built
    - contract: &Contract - contract
    - rule: &Rule - rule
    - trace: Option<&(behavior::Trace, bool, String)> - parsed trace, whether it is authorized, its source
    - options: &Options - stage
    - changed_tests: &[String] - pinned test files the candidate changed
    - run: Option<&Run> - the adapter run
 * Output
    - None
*/
fn trace_result(
    result: &mut RuleResult,
    contract: &Contract,
    rule: &Rule,
    trace: Option<&(behavior::Trace, bool, String)>,
    options: &Options,
    changed_tests: &[String],
    run: Option<&Run>,
) {
    let Some((trace, authorized, source)) = trace else {
        result.outcome = if options.stage == Stage::Merge {
            Outcome::Unresolved
        } else {
            Outcome::PendingEvidence
        };
        result.headline = format!("{} Trace evidence missing", rule.id);
        result.message = match run {
            Some(run) => format!("the registered adapter did not complete: {}", run.error),
            None => "no authorized trace was recorded at this revision".into(),
        };
        result.next = format!(
            "Run 'crane flow contract verify {} --tests' to record one",
            contract.name
        );
        return;
    };
    let finding = behavior::evaluate(contract, &rule.assertion, trace);
    result.refs.insert("trace".into(), source.clone());
    result
        .refs
        .insert("observed".into(), finding.observed.to_string());
    result.limitations = finding.limitations.clone();
    result.limitations.push(
        "events are recorded by the code under test; a forged event would be visible in the change"
            .into(),
    );
    result.outcome = finding.outcome;
    result.message = finding.message.clone();
    result.witness = finding.witness.clone();
    result.headline = match finding.outcome {
        Outcome::Violation => format!("{} Observed violation: {}", rule.id, label(rule)),
        Outcome::Satisfied => format!("{} Held in every observed run", rule.id),
        Outcome::NotApplicable => format!("{} Nothing observed", rule.id),
        _ => format!("{} Observation incomplete", rule.id),
    };
    if finding.outcome == Outcome::NotApplicable {
        // Evidence that observed nothing establishes nothing
        result.outcome = Outcome::Unresolved;
        result.message = format!(
            "{}; the suite never exercised {}",
            finding.message, contract.protect.name
        );
        result.next = format!("Add a test that reaches {}", contract.protect.name);
    }
    if !authorized && options.stage == Stage::Merge && result.outcome == Outcome::Satisfied {
        result.outcome = Outcome::Unresolved;
        result.message = format!(
            "{} (from a supplied trace, which the merge gate does not accept)",
            finding.message
        );
    }
    if !changed_tests.is_empty() && result.outcome == Outcome::Satisfied {
        result.outcome = Outcome::Unresolved;
        result.message = format!("the candidate changed pinned test file(s) {}; their runs cannot establish the rule until the owner approves the change", changed_tests.join(", "));
    }

    result.next = match result.outcome {
        Outcome::Violation => {
            if rule.remediation.is_empty() {
                "Fix the behavior the witness events show, then verify again".into()
            } else {
                rule.remediation.clone()
            }
        }
        Outcome::Satisfied => "Nothing to do".into(),
        _ if result.next.is_empty() => {
            "Record a complete run: each run needs its terminal event".into()
        }
        _ => result.next.clone(),
    };
}

/** The result of a required test
 * Input
    - result: &mut RuleResult - result being built
    - contract: &Contract - contract
    - rule: &Rule - rule
    - run: Option<&Run> - the adapter run
    - options: &Options - stage
    - changed_tests: &[String] - pinned test files the candidate changed
    - test_lines: &BTreeMap<String, (String, usize)> - where each test is defined
 * Output
    - None
*/
fn test_result(
    result: &mut RuleResult,
    contract: &Contract,
    rule: &Rule,
    run: Option<&Run>,
    options: &Options,
    changed_tests: &[String],
    test_lines: &BTreeMap<String, (String, usize)>,
) {
    let Assertion::RequireTest { name } = &rule.assertion else {
        result.message = "this assertion has no test evidence".into();
        return;
    };
    if let Some((file, line)) = test_lines.get(name) {
        result.witness = vec![Step {
            file: file.clone(),
            line: *line,
            symbol: name.clone(),
            note: "required test".into(),
        }];
    }
    result.refs.insert("test".into(), name.clone());
    let Some(run) = run else {
        result.outcome = if options.stage == Stage::Merge {
            Outcome::Unresolved
        } else {
            Outcome::PendingEvidence
        };
        result.headline = format!("{} Required test not run", rule.id);
        result.message = format!("\"{name}\" has no result at this revision");
        result.next = format!("Run 'crane flow contract verify {} --tests'", contract.name);
        return;
    };
    if !run.ran {
        result.outcome = Outcome::Unresolved;
        result.headline = format!("{} Required test could not run", rule.id);
        result.message = run.error.clone();
        result.next =
            "Make the registered adapter runnable here (Node.js 20 or later), then verify again"
                .into();
        return;
    }
    result.refs.insert(
        "test_run".into(),
        format!("{} in {} ms", run.adapter, run.millis),
    );
    let (outcome, headline, message) = match run.tests.get(name) {
        Some(TestStatus::Passed) => (
            Outcome::Satisfied,
            "Required test passed",
            format!("\"{name}\" passed"),
        ),
        Some(TestStatus::Failed) => (
            Outcome::Violation,
            "Required test failed",
            format!("\"{name}\" failed"),
        ),
        Some(TestStatus::Skipped) => (
            Outcome::Unresolved,
            "Required test skipped",
            format!("\"{name}\" was skipped, which is not a pass"),
        ),
        None => (
            Outcome::Unresolved,
            "Required test absent",
            format!("\"{name}\" did not run: it was removed, renamed, or filtered out"),
        ),
    };
    result.outcome = outcome;
    result.headline = format!("{} {headline}", rule.id);
    result.message = message;
    if !changed_tests.is_empty() && outcome == Outcome::Satisfied {
        result.outcome = Outcome::Unresolved;
        result.headline = format!("{} Required test changed", rule.id);
        result.message = format!("\"{name}\" passed, but the candidate changed pinned test file(s) {}, so the pass cannot count until the owner approves the change", changed_tests.join(", "));
    }

    result.next = match result.outcome {
        Outcome::Satisfied => "Nothing to do".into(),
        Outcome::Violation => format!("Fix the code so \"{name}\" passes"),
        _ if !changed_tests.is_empty() => format!("Ask the owner to approve the test change ('crane flow contract approve {}' after review)", contract.name),
        _ => format!("Restore \"{name}\" and run it"),
    };
}

/** The result of an owner approval
 * Input
    - result: &mut RuleResult - result being built
    - applied: &Applied - contract
    - store: &Store - sign-offs
    - revision: &str - evaluated commit
    - options: &Options - stage
 * Output
    - None
*/
fn approval_result(
    result: &mut RuleResult,
    applied: &Applied,
    store: &Store,
    revision: &str,
    options: &Options,
) {
    let found = store.signoffs.iter().find(|signoff| {
        signoff.contract == applied.contract.name
            && signoff.version == applied.version
            && !signoff.revision.is_empty()
            && revision.starts_with(&signoff.revision)
    });
    match found {
        Some(signoff) => {
            result.outcome = Outcome::Satisfied;
            result.headline = format!("{} Owner signed off", result.rule);
            result.message = format!(
                "{} signed off {} under v{}",
                signoff.signed_by,
                short(revision),
                signoff.version
            );
            result.refs.insert(
                "signoff".into(),
                format!("{}@{}", signoff.signed_by, signoff.signed_at),
            );
            result.next = "Nothing to do".into();
        }
        None => {
            result.outcome = if options.stage == Stage::Merge {
                Outcome::Unresolved
            } else {
                Outcome::PendingEvidence
            };
            result.headline = format!("{} Owner approval pending", result.rule);
            result.message = format!(
                "no owner sign-off of {} under v{} (owner: {})",
                short(revision),
                applied.version,
                applied.contract.owner
            );
            result.next = format!("Request owner review; an admin signs with 'crane flow contract signoff {} --revision {}'", applied.contract.name, short(revision));
        }
    }
}

/** Apply a signed, unexpired exception to a violation or a gap (shown as applied, never as a pass)
 * Input
    - result: &mut RuleResult - result
    - exceptions: &[Exception] - signed exceptions
    - revision: &str - evaluated commit
    - now: u64 - Unix seconds
 * Output
    - None
*/
fn apply_exception(result: &mut RuleResult, exceptions: &[Exception], revision: &str, now: u64) {
    if !matches!(result.outcome, Outcome::Violation | Outcome::Unresolved) {
        return;
    }
    let files = result
        .witness
        .iter()
        .filter(|step| !step.file.starts_with("trace:"))
        .map(|step| step.file.clone())
        .collect::<BTreeSet<_>>();
    for exception in exceptions {
        if exception.contract != result.contract
            || exception.rule != result.rule
            || exception.revoked_at.is_some()
        {
            continue;
        }
        if exception.revision.len() < 7 || !revision.starts_with(&exception.revision) {
            continue;
        }
        if files.is_empty()
            || !files
                .iter()
                .all(|file| glob::matches(&exception.scope, file))
        {
            continue;
        }
        if exception.until <= now {
            result.limitations.push(format!(
                "exception {} expired at {} and no longer applies",
                exception.id, exception.until
            ));
            continue;
        }
        result.refs.insert("exception".into(), exception.id.clone());
        result
            .refs
            .insert("original_outcome".into(), result.outcome.name().into());
        result.message = format!(
            "Exception {} applied (until {}, approved by {}): {}",
            exception.id, exception.until, exception.approved_by, result.message
        );
        result.outcome = Outcome::ExceptionApplied;
        result.headline = format!("{} Exception applied", result.rule);
        return;
    }
}

/** Add the actions every surface offers for a result
 * Input
    - result: &mut RuleResult - result
    - contract: &Contract - contract
    - version: u32 - contract version
    - revision: &str - evaluated commit
 * Output
    - None
*/
fn finish_actions(result: &mut RuleResult, contract: &Contract, version: u32, revision: &str) {
    if matches!(result.outcome, Outcome::Satisfied | Outcome::NotApplicable) {
        return;
    }
    // The earliest actionable place: for a forbidden origin, the last step still inside it (the
    // call that leaves it); otherwise the last step of the path (where the write happens)
    let origin = contract
        .rules
        .iter()
        .find(|rule| rule.id == result.rule)
        .and_then(|rule| match &rule.assertion {
            Assertion::Forbid { from, .. } => Some(from.clone()),
            _ => None,
        });
    let in_origin = origin.and_then(|from| {
        result
            .witness
            .iter()
            .rev()
            .find(|step| glob::matches(&from, &step.file))
            .cloned()
    });
    if let Some(step) = in_origin.or_else(|| {
        result
            .witness
            .iter()
            .rev()
            .find(|step| !step.file.starts_with("trace:"))
            .cloned()
    }) {
        let what = if step.symbol.is_empty() {
            step.file.clone()
        } else {
            step.symbol.clone()
        };
        result.actions.push(Action {
            label: format!("Open {what}"),
            kind: "open".into(),
            command: String::new(),
            file: step.file,
            line: step.line,
        });
    }
    if contract.tests.is_some() {
        result.actions.push(Action {
            label: format!("Run {} tests", contract.name),
            kind: "run".into(),
            command: format!("crane flow contract verify {} --tests", contract.name),
            file: String::new(),
            line: 0,
        });
    }
    result.actions.push(Action {
        label: if version == 0 {
            "Inspect draft".into()
        } else {
            format!("Inspect contract v{version}")
        },
        kind: "inspect".into(),
        command: if version == 0 {
            format!("crane flow contract show {} --draft", contract.name)
        } else {
            format!(
                "crane flow contract show {} --version {version}",
                contract.name
            )
        },
        file: String::new(),
        line: 0,
    });
    result.actions.push(Action {
        label: "Request owner review".into(),
        kind: "review".into(),
        command: format!(
            "crane flow contract explain {} --request-review --revision {}",
            result.rule,
            short(revision)
        ),
        file: String::new(),
        line: 0,
    });
}

/** Abbreviate a commit
 * Input
    - revision: &str - commit
 * Output
    - String
*/
pub(crate) fn short(revision: &str) -> String {
    revision.chars().take(12).collect()
}
