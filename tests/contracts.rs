// Flow contracts through the real binary, on the synthetic ticket service
// (tests/fixtures/contracts/tickets) and its variants (tests/fixtures/contracts/variants). An admin
// approves the EscalationEligibility contract on main; each test then changes the code on a branch
// and runs the gate the way CI does ('crane flow contract verify --base main --head HEAD'), so the
// base revision's signed contracts apply and nothing in the candidate can weaken them.
//
// Tests that run the registered node suite need node on PATH. Without it they say so on stderr and
// check only what needs no test run, unless CRANE_REQUIRE_NODE=1 (set by the CI feature job), where
// a missing node fails them.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use common::{git, text, Fixture};
use serde_json::Value;

/** Name of the contract in the fixture */
const NAME: &str = "EscalationEligibility";

/** Copy a directory tree
 * Input
    - from: &Path - source directory
    - to: &Path - destination directory
 * Output
    - None (panics on failure)
*/
fn copy_tree(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/** The fixture directory
 * Input
    - path: &str - path under tests/fixtures/contracts
 * Output
    - std::path::PathBuf
*/
fn fixture_path(path: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/contracts")
        .join(path)
}

/** Run crane with --format json and return the exit code and envelope
 * Input
    - fixture: &Fixture - repository
    - args: &[&str] - arguments after "crane"
 * Output
    - (Option<i32>, Value)
*/
fn envelope(fixture: &Fixture, args: &[&str]) -> (Option<i32>, Value) {
    let mut full = args.to_vec();
    full.extend(["--format", "json"]);
    let output = fixture.run(&full);
    let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "crane {args:?} printed no JSON ({error}):\n{}",
            text(&output)
        )
    });
    (output.status.code(), value)
}

/** Run crane, expect exit 0, and return the envelope's data
 * Input
    - fixture: &Fixture - repository
    - args: &[&str] - arguments
 * Output
    - Value
*/
fn data(fixture: &Fixture, args: &[&str]) -> Value {
    let (code, value) = envelope(fixture, args);
    assert_eq!(code, Some(0), "crane {args:?}: {value:#}");
    value["data"].clone()
}

/** Run crane, expect a refusal, and return its first reason code
 * Input
    - fixture: &Fixture - repository
    - args: &[&str] - arguments
 * Output
    - String
*/
fn refusal(fixture: &Fixture, args: &[&str]) -> String {
    let (code, value) = envelope(fixture, args);
    assert_ne!(code, Some(0), "crane {args:?} should be refused: {value:#}");
    value["reason_codes"][0]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/** Whether node can run the registered suite here (panics when CI requires it and it cannot)
 * Input
    - None
 * Output
    - bool
*/
fn node() -> bool {
    let available = Command::new("node")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    if !available {
        assert!(
            std::env::var("CRANE_REQUIRE_NODE").ok().as_deref() != Some("1"),
            "CRANE_REQUIRE_NODE=1 but node is not on PATH"
        );
        eprintln!("NOT RUN: node is not on PATH; the parts of this test that run the node suite were skipped");
    }
    available
}

/** The ticket service, initialized, with its flow signed (no contract yet)
 * Input
    - None
 * Output
    - Fixture
*/
fn service() -> Fixture {
    let fixture = Fixture::new();
    copy_tree(&fixture_path("tickets"), &fixture.work);
    fixture.commit("synthetic ticket service");
    fixture.ok(&["repo", "--https", fixture.remote_url().as_str()]);
    fixture.ok(&["init"]);
    fixture.ok(&["checkpoint", "baseline"]);
    fixture.write(
        ".crane/governance.yaml",
        &fs::read_to_string(fixture_path("governance.yaml")).unwrap(),
    );
    fixture.commit("the TicketEscalation flow");
    fixture.ok(&["governance", "sign"]);
    fixture.commit("signed flow");
    fixture
}

/** Approve the current draft of the contract and commit the signed store
 * Input
    - fixture: &Fixture - repository
    - reason: &str - reason
 * Output
    - String the policy version
*/
fn approve(fixture: &Fixture, reason: &str) -> String {
    let diff = data(fixture, &["flow", "contract", "diff", NAME]);
    let version = diff["policy_version"].as_str().unwrap().to_string();
    fixture.ok(&[
        "flow",
        "contract",
        "approve",
        NAME,
        "--confirm",
        &version,
        "--reason",
        reason,
    ]);
    fixture.commit(&format!("approve {NAME} {version}"));
    version
}

/** The service with EscalationEligibility signed on main
 * Input
    - None
 * Output
    - Fixture
*/
fn signed() -> Fixture {
    let fixture = service();
    let source = fixture_path("escalation.contract");
    fixture.ok(&[
        "flow",
        "contract",
        "add",
        "--file",
        source.to_str().unwrap(),
    ]);
    approve(&fixture, "the escalation rules of MER-184");
    fixture
}

/** Check out a new branch from main and apply a variant overlay, committed
 * Input
    - fixture: &Fixture - repository
    - variant: &str - directory under tests/fixtures/contracts/variants
 * Output
    - None
*/
fn branch(fixture: &Fixture, variant: &str) {
    git(&fixture.work, &["checkout", "-q", "-B", variant, "main"]);
    copy_tree(&fixture_path("variants").join(variant), &fixture.work);
    fixture.commit(variant);
}

/** Run the merge gate on the branch against main
 * Input
    - fixture: &Fixture - repository
    - tests: bool - run the registered suite
 * Output
    - (Option<i32>, Value) exit code and report
*/
fn gate(fixture: &Fixture, tests: bool) -> (Option<i32>, Value) {
    let (code, value) = envelope(
        fixture,
        &[
            "flow",
            "contract",
            "verify",
            "--base",
            "main",
            "--head",
            "HEAD",
            if tests { "--tests" } else { "--no-tests" },
        ],
    );
    (code, value["data"]["report"].clone())
}

/** The results of a report for a rule and method
 * Input
    - report: &Value - report
    - rule: &str - rule id
    - method: &str - evidence method
 * Output
    - Vec<Value>
*/
fn results(report: &Value, rule: &str, method: &str) -> Vec<Value> {
    report["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|result| result["rule"] == rule && result["method"] == method)
        .cloned()
        .collect()
}

/** One result of a report
 * Input
    - report: &Value - report
    - rule: &str - rule id
    - method: &str - evidence method
 * Output
    - Value
*/
fn result(report: &Value, rule: &str, method: &str) -> Value {
    results(report, rule, method)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no {rule} {method} result in {report:#}"))
}

/** A repository that has not enabled contracts behaves as before: nothing to enforce, its signed
 *  manifests verify, and no contracts file appears
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn repository_without_contracts_is_unchanged() {
    let fixture = service();
    let (code, value) = envelope(&fixture, &["flow", "contract", "verify"]);
    assert_eq!(code, Some(0), "{value:#}");
    assert_eq!(value["reason_codes"][0], "NOT_ENABLED");
    assert!(!fixture.work.join(".crane/contracts.json").exists());
    fixture.ok(&["validate"]);
    let listed = data(&fixture, &["flow", "contract", "list"]);
    assert_eq!(listed["contracts"].as_array().unwrap().len(), 0);
    let status = data(&fixture, &["flow", "contract", "status"]);
    assert_eq!(status["enabled"], false);
}

/** The valid service passes the gate (with its suite); every bypass is a blocking static violation
 *  with a witness that ends at the protected write
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn valid_code_passes_and_each_bypass_fails() {
    let fixture = signed();
    if node() {
        let (code, value) = envelope(&fixture, &["flow", "contract", "verify", "--tests"]);
        assert_eq!(code, Some(0), "{value:#}");
        assert_eq!(value["data"]["report"]["passes"], true);
        assert_eq!(
            value["data"]["report"]["counts"]["SATISFIED"], 11,
            "{value:#}"
        );
    }
    for (variant, rule, entry) in [
        ("alternate-route", "ESC-02", "fastTrackEscalation"),
        ("bypass-branch", "ESC-02", "requestEscalation"),
        ("ignored-result", "ESC-02", "requestEscalation"),
        ("mismatched-ticket", "ESC-02", "requestEscalation"),
        ("wrong-level", "ESC-04", "requestEscalation"),
    ] {
        branch(&fixture, variant);
        let (code, report) = gate(&fixture, false);
        assert_eq!(code, Some(3), "{variant}: {report:#}");
        assert_eq!(report["authorization"], "DENY", "{variant}");
        assert_eq!(report["assessment"], "VIOLATION", "{variant}");
        let found = result(&report, rule, "static");
        assert_eq!(found["outcome"], "VIOLATION", "{variant}: {found:#}");
        assert_eq!(found["enforced"], true);
        assert!(
            found["location"].as_str().unwrap().starts_with(entry),
            "{variant}: {found:#}"
        );
        let last = found["witness"].as_array().unwrap().last().unwrap().clone();
        assert!(
            last["note"]
                .as_str()
                .unwrap()
                .starts_with("calls unlockLevel("),
            "{variant}: {last:#}"
        );
        assert_eq!(found["revision"], report["subject"]["revision"]);
        assert!(!found["next"].as_str().unwrap().is_empty());
    }
}

/** A computed lookup that may reach the write is a blocking gap that names the evidence it needs,
 *  never a pass
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn dynamic_edge_is_an_unresolved_gap() {
    let fixture = signed();
    branch(&fixture, "dynamic-dispatch");
    let (code, report) = gate(&fixture, false);
    assert_eq!(code, Some(5), "{report:#}");
    assert_eq!(report["passes"], false);
    let gaps = report["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|result| result["gap"]["code"] == "DYNAMIC_DISPATCH")
        .cloned()
        .collect::<Vec<_>>();
    assert!(!gaps.is_empty(), "{report:#}");
    for gap in &gaps {
        assert_eq!(gap["outcome"], "UNRESOLVED");
        assert!(
            !gap["gap"]["evidence"].as_str().unwrap().is_empty(),
            "{gap:#}"
        );
    }
}

/** The CI report is deterministic: the same witness and revision on every run, and the text output
 *  says what the JSON says
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn ci_report_is_stable_and_text_matches_json() {
    let fixture = signed();
    branch(&fixture, "alternate-route");
    let first = fixture.root.path().join("first.json");
    let second = fixture.root.path().join("second.json");
    for file in [&first, &second] {
        let output = fixture.run(&[
            "flow",
            "contract",
            "verify",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--no-tests",
            "--report",
            file.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(3), "{}", text(&output));
    }
    let read =
        |file: &Path| serde_json::from_str::<Value>(&fs::read_to_string(file).unwrap()).unwrap();
    let (a, b) = (read(&first), read(&second));
    assert_eq!(a, b, "two runs of the gate on the same revision differ");
    assert_eq!(a["schema"], "crane.contract.report/v1");
    let found = result(&a, "ESC-02", "static");
    let output = fixture.run(&[
        "flow",
        "contract",
        "verify",
        "--base",
        "main",
        "--head",
        "HEAD",
        "--no-tests",
    ]);
    let printed = text(&output);
    assert!(printed.starts_with("[denied]"), "{printed}");
    assert!(
        printed.contains(found["headline"].as_str().unwrap()),
        "{printed}"
    );
    assert!(
        printed.contains(found["location"].as_str().unwrap()),
        "{printed}"
    );
    for step in found["witness"].as_array().unwrap() {
        assert!(
            printed.contains(&format!(
                "{}:{}",
                step["file"].as_str().unwrap(),
                step["line"]
            )),
            "{printed}"
        );
    }
}

/** An advisory violation is reported apart and never blocks; with the suite run the gate passes
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn advisory_violation_does_not_block() {
    let fixture = signed();
    branch(&fixture, "legacy-advisory");
    let (_, report) = gate(&fixture, false);
    let advisory = result(&report, "ESC-10", "static");
    assert_eq!(advisory["outcome"], "VIOLATION", "{advisory:#}");
    assert_eq!(advisory["severity"], "advisory");
    assert_eq!(advisory["enforced"], false);
    let open = advisory["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["kind"] == "open")
        .unwrap()
        .clone();
    assert_eq!(
        (
            open["file"].as_str().unwrap(),
            open["line"].as_u64().unwrap()
        ),
        ("src/legacy/escalate.js", 7)
    );
    assert_eq!(result(&report, "ESC-02", "static")["outcome"], "SATISFIED");
    if node() {
        let (code, report) = gate(&fixture, true);
        assert_eq!(code, Some(0), "{report:#}");
        assert_eq!(report["passes"], true);
        assert_eq!(result(&report, "ESC-10", "static")["outcome"], "VIOLATION");
    }
}

/** The suite's trace satisfies the behavioral rules: the SLA boundary, the clock that an update
 *  cannot reset, once per ticket and level, and the required tests
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn trace_and_tests_satisfy_behavioral_rules() {
    if !node() {
        return;
    }
    let fixture = signed();
    let (code, value) = envelope(&fixture, &["flow", "contract", "verify", "--tests"]);
    assert_eq!(code, Some(0), "{value:#}");
    let report = &value["data"]["report"];
    for (rule, method) in [
        ("ESC-02", "trace"),
        ("ESC-05", "trace"),
        ("ESC-06", "trace"),
        ("ESC-07", "trace"),
        ("ESC-08", "test"),
        ("ESC-09", "test"),
    ] {
        assert_eq!(
            result(report, rule, method)["outcome"],
            "SATISFIED",
            "{rule} {method}: {report:#}"
        );
    }
    // Without the suite the same rules are unresolved (missing evidence), not passed from an old run
    let (code, value) = envelope(&fixture, &["flow", "contract", "verify", "--no-tests"]);
    assert_eq!(code, Some(5), "{value:#}");
    assert_eq!(
        result(&value["data"]["report"], "ESC-05", "trace")["outcome"],
        "UNRESOLVED"
    );
}

/** An agent can neither draft, approve, nor sign an exception (it can request review); approval
 *  needs the version the diff showed and a reason
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn approval_is_human_confirmed_and_explicit() {
    let fixture = service();
    let source = fixture_path("escalation.contract");
    // Inside an agent session Crane runs no command that changes anything: drafting is refused too
    let drafted = fixture.as_agent(&[
        "flow",
        "contract",
        "add",
        "--file",
        source.to_str().unwrap(),
    ]);
    assert!(!drafted.status.success());
    assert!(
        text(&drafted).contains("cannot be executed by an AI agent"),
        "{}",
        text(&drafted)
    );
    fixture.ok(&[
        "flow",
        "contract",
        "add",
        "--file",
        source.to_str().unwrap(),
    ]);
    let diff = data(&fixture, &["flow", "contract", "diff", NAME]);
    let version = diff["policy_version"].as_str().unwrap().to_string();
    assert_eq!(diff["signature"], "no signed contracts yet");
    assert!(
        !diff["affected_paths"].as_array().unwrap().is_empty(),
        "{diff:#}"
    );
    let agent = fixture.as_agent(&[
        "flow",
        "contract",
        "approve",
        NAME,
        "--confirm",
        &version,
        "--reason",
        "self-approval",
    ]);
    assert!(!agent.status.success());
    assert!(
        text(&agent).contains("cannot be executed by an AI agent"),
        "{}",
        text(&agent)
    );
    assert_eq!(
        refusal(
            &fixture,
            &[
                "flow",
                "contract",
                "approve",
                NAME,
                "--confirm",
                "cv_0000000000000000",
                "--reason",
                "x"
            ]
        ),
        "CONFIRMATION_MISMATCH"
    );
    assert_eq!(
        refusal(
            &fixture,
            &[
                "flow",
                "contract",
                "approve",
                NAME,
                "--confirm",
                &version,
                "--reason",
                " "
            ]
        ),
        "REASON_REQUIRED"
    );
    assert!(
        !fixture.work.join(".crane/contracts.json").exists(),
        "nothing was signed"
    );
    approve(&fixture, "reviewed");
    let excepted = fixture.as_agent(&[
        "flow",
        "contract",
        "except",
        NAME,
        "ESC-02",
        "--scope",
        "src/tickets/handlers.js",
        "--revision",
        "HEAD",
        "--until",
        "1d",
        "--reason",
        "agent wants it",
    ]);
    assert!(!excepted.status.success(), "{}", text(&excepted));
    let exceptions = data(&fixture, &["flow", "contract", "exceptions"]);
    assert_eq!(
        exceptions["exceptions"].as_array().map_or(0, Vec::len),
        0,
        "{exceptions:#}"
    );
}

/** A draft has no authority, a weakening draft is marked so, and a candidate that edits the signed
 *  store or the pinned tests cannot weaken the gate
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn candidate_cannot_weaken_the_merge_rule() {
    let fixture = signed();
    // A draft without ESC-02 changes nothing until an admin approves it, and the diff says it weakens
    let weaker = fs::read_to_string(fixture_path("escalation.contract")).unwrap();
    let start = weaker.find("rule ESC-02").unwrap();
    let end = weaker[start..].find("rule ESC-03").unwrap() + start;
    let weaker = format!("{}{}", &weaker[..start], &weaker[end..]);
    let draft = fixture.root.path().join("weaker.contract");
    fs::write(&draft, &weaker).unwrap();
    fixture.ok(&["flow", "contract", "add", "--file", draft.to_str().unwrap()]);
    let diff = data(&fixture, &["flow", "contract", "diff", NAME]);
    assert!(
        diff["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["rule"] == "ESC-02" && change["weakens"] == true),
        "{diff:#}"
    );
    branch(&fixture, "alternate-route");
    let (code, report) = gate(&fixture, false);
    assert_eq!(code, Some(3));
    assert_eq!(result(&report, "ESC-02", "static")["outcome"], "VIOLATION");
    // The candidate rewrites the signed store too: the base's contract still applies
    let store = fixture
        .read(".crane/contracts.json")
        .replace("ESC-02", "ESC-99");
    fixture.write(".crane/contracts.json", &store);
    fixture.commit("drop ESC-02 from the signed store");
    let (code, report) = gate(&fixture, false);
    assert_eq!(code, Some(3), "{report:#}");
    assert_eq!(report["policy_changed_in_candidate"], true);
    assert_eq!(result(&report, "ESC-02", "static")["outcome"], "VIOLATION");
    // The candidate edits a pinned test: the test rules are unresolved, not passed
    git(
        &fixture.work,
        &["checkout", "-q", "-B", "test-edit", "main"],
    );
    let suite = fixture.read("test/escalation.test.js");
    fixture.write(
        "test/escalation.test.js",
        &format!("{suite}\n// weakened\n"),
    );
    fixture.commit("edit the pinned suite");
    let (_, report) = gate(&fixture, false);
    let pinned = result(&report, "ESC-08", "test");
    assert_eq!(pinned["outcome"], "UNRESOLVED", "{pinned:#}");
    assert_eq!(pinned["refs"]["reason"], "TEST_DEFINITION_CHANGED");
}

/** A tampered signed store is refused outright (no evaluation under a policy nobody signed)
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn tampered_store_is_refused() {
    let fixture = signed();
    let store = fixture
        .read(".crane/contracts.json")
        .replace("\"blocking\"", "\"advisory\"");
    fixture.write(".crane/contracts.json", &store);
    let code = refusal(&fixture, &["flow", "contract", "verify", "--no-tests"]);
    assert_eq!(code, "STORE_UNVERIFIED");
}

/** The last result goes stale when the code changes; explain says so and never reports a pass
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn stale_result_is_marked() {
    let fixture = signed();
    branch(&fixture, "alternate-route");
    let _ = gate(&fixture, false);
    let current = data(&fixture, &["flow", "contract", "explain", "ESC-02"]);
    assert_eq!(current["stale"], false);
    fixture.write("src/tickets/notes.js", "// a later change\n");
    fixture.commit("later change");
    let (code, value) = envelope(&fixture, &["flow", "contract", "explain"]);
    assert_eq!(code, Some(5), "{value:#}");
    assert_eq!(value["reason_codes"][0], "RESULT_STALE");
    assert_eq!(value["data"]["stale"], true);
    assert_eq!(value["data"]["passes"], false);
    let (_, review) = envelope(
        &fixture,
        &["flow", "contract", "explain", "ESC-02", "--request-review"],
    );
    let review = &review["data"];
    assert!(
        review["review_request"]
            .as_str()
            .unwrap()
            .contains("An agent cannot grant either"),
        "{review:#}"
    );
}

/** A signed exception is narrow (rule, scope, revision), shown apart from a pass, rechecked against
 *  its expiry, and refused when broad, open-ended, or in the past
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn exception_is_narrow_and_expires() {
    let fixture = signed();
    branch(&fixture, "alternate-route");
    let head = git(&fixture.work, &["rev-parse", "HEAD"]);
    assert_eq!(
        refusal(
            &fixture,
            &[
                "flow",
                "contract",
                "except",
                NAME,
                "ESC-02",
                "--scope",
                "**",
                "--revision",
                &head,
                "--until",
                "1d",
                "--reason",
                "x"
            ]
        ),
        "SCOPE_TOO_BROAD"
    );
    assert_eq!(
        refusal(
            &fixture,
            &[
                "flow",
                "contract",
                "except",
                NAME,
                "ESC-02",
                "--scope",
                "src/tickets/handlers.js",
                "--revision",
                &head,
                "--until",
                "2000-01-01",
                "--reason",
                "x"
            ]
        ),
        "EXPIRY_IN_PAST"
    );
    assert_eq!(
        refusal(
            &fixture,
            &[
                "flow",
                "contract",
                "except",
                NAME,
                "ESC-02",
                "--scope",
                "src/tickets/handlers.js",
                "--revision",
                &head,
                "--until",
                "400d",
                "--reason",
                "x"
            ]
        ),
        "EXPIRY_TOO_LONG"
    );
    // The gate reads exceptions from the base revision's signed store: an admin signs it on main for
    // the candidate's exact head, narrowly for the files on the witness path
    git(&fixture.work, &["checkout", "-q", "main"]);
    let until = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 12)
        .to_string();
    fixture.ok(&[
        "flow",
        "contract",
        "except",
        NAME,
        "ESC-02",
        "--scope",
        "src/tickets/*.js",
        "--revision",
        &head,
        "--until",
        &until,
        "--reason",
        "hotfix window MER-184",
    ]);
    fixture.commit("exception for the fast-track hotfix");
    git(&fixture.work, &["checkout", "-q", "alternate-route"]);
    let (_, report) = gate(&fixture, false);
    let excepted = result(&report, "ESC-02", "static");
    assert_eq!(excepted["outcome"], "EXCEPTION_APPLIED", "{excepted:#}");
    assert_eq!(excepted["refs"]["original_outcome"], "VIOLATION");
    assert_ne!(
        report["assessment"], "COMPLIANT",
        "an exception is not a pass"
    );
    // A different revision is not covered
    fixture.write("src/tickets/notes.js", "// another commit\n");
    fixture.commit("another commit");
    let (_, report) = gate(&fixture, false);
    assert_eq!(
        result(&report, "ESC-02", "static")["outcome"],
        "VIOLATION",
        "the exception names one revision"
    );
    git(&fixture.work, &["reset", "-q", "--hard", "HEAD~1"]);
    std::thread::sleep(std::time::Duration::from_secs(13));
    let (code, report) = gate(&fixture, false);
    assert_eq!(code, Some(3), "{report:#}");
    assert_eq!(
        result(&report, "ESC-02", "static")["outcome"],
        "VIOLATION",
        "the exception expired"
    );
}

/** History, rollback and retirement: each is a signed version, and retiring the last contract
 *  turns enforcement off again
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn rollback_and_retire() {
    let fixture = signed();
    let stricter = fs::read_to_string(fixture_path("escalation.contract"))
        .unwrap()
        .replace(
            "from \"src/legacy/**\" advisory;",
            "from \"src/legacy/**\";",
        );
    let draft = fixture.root.path().join("v2.contract");
    fs::write(&draft, &stricter).unwrap();
    fixture.ok(&["flow", "contract", "add", "--file", draft.to_str().unwrap()]);
    approve(&fixture, "ESC-10 becomes blocking");
    let history = data(&fixture, &["flow", "contract", "history", NAME]);
    assert_eq!(
        history["versions"].as_array().unwrap().len(),
        2,
        "{history:#}"
    );
    fixture.ok(&[
        "flow",
        "contract",
        "rollback",
        NAME,
        "--to",
        "1",
        "--reason",
        "too strict for the legacy cutover",
    ]);
    let listed = data(&fixture, &["flow", "contract", "list"]);
    assert_eq!(listed["contracts"][0]["active"], 1, "{listed:#}");
    fixture.ok(&[
        "flow",
        "contract",
        "retire",
        NAME,
        "--reason",
        "flow removed",
    ]);
    let (code, value) = envelope(&fixture, &["flow", "contract", "verify", "--no-tests"]);
    assert_eq!(code, Some(0));
    assert_eq!(value["reason_codes"][0], "NOT_ENABLED");
    fixture.ok(&["validate"]);
}

/** The agent's decision points: before an edit the hook explains the contract without blocking;
 *  after an edit that removes the SLA check it reports the violated rule with the next step
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn hooks_explain_before_and_recompute_after() {
    let fixture = signed();
    let file = fixture.work.join("src/tickets/handlers.js");
    let before = serde_json::json!({
        "session_id": "contracts-1", "tool_use_id": "c1", "cwd": fixture.work.to_string_lossy(), "hook_event_name": "PreToolUse",
        "tool_name": "Edit", "tool_input": {"file_path": file.to_string_lossy(), "old_string": "const elapsed", "new_string": "const elapsed"},
    });
    let pre = fixture.hook("claude", "PreToolUse", &before);
    assert!(
        pre.status.success(),
        "pre-edit never blocks: {}",
        text(&pre)
    );
    assert!(
        text(&pre).contains("Crane flow contracts cover these files"),
        "{}",
        text(&pre)
    );
    assert!(text(&pre).contains("ESC-02"), "{}", text(&pre));
    let handlers = fixture.read("src/tickets/handlers.js");
    let broken = handlers.replace("  if (!elapsed) return deny(\"sla_not_elapsed\");\n", "");
    assert_ne!(broken, handlers);
    fixture.write("src/tickets/handlers.js", &broken);
    let mut after = before.clone();
    after["hook_event_name"] = "PostToolUse".into();
    after["tool_response"] = serde_json::json!({"success": true});
    let post = fixture.hook("claude", "PostToolUse", &after);
    let printed = text(&post);
    assert!(printed.contains("ESC-02"), "{printed}");
    assert!(printed.to_lowercase().contains("slaelapsed"), "{printed}");
}

/** Removing the feature: disable is refused while a contract is active; deleting the signed store
 *  by hand fails closed (and governance sign refuses to cover it); after retire, the signed
 *  'disable' removes the store, the manifest carries no contracts digest, the repository
 *  validates, and verify answers NOT_ENABLED, as before the feature was enabled
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn removing_the_feature_restores_the_previous_state() {
    let fixture = signed();
    assert!(fixture
        .read(".crane/registry.json")
        .contains("contracts_digest"));
    let (code, value) = envelope(
        &fixture,
        &["flow", "contract", "disable", "--reason", "too early"],
    );
    assert_ne!(code, Some(0), "{value:#}");
    assert_eq!(value["reason_codes"][0], "CONTRACTS_ACTIVE", "{value:#}");
    fixture.ok(&[
        "flow",
        "contract",
        "retire",
        NAME,
        "--reason",
        "feature removed",
    ]);
    fixture.commit("retire the contract");
    // A store deleted by hand is a broken state, not "off": validate fails and sign refuses
    fs::remove_file(fixture.work.join(".crane/contracts.json")).unwrap();
    let broken = fixture.run(&["validate"]);
    assert!(
        !broken.status.success(),
        "deleting the signed store must fail closed: {}",
        text(&broken)
    );
    let sign = fixture.run(&["governance", "sign"]);
    assert!(
        !sign.status.success(),
        "sign must not cover a deleted store: {}",
        text(&sign)
    );
    git(&fixture.work, &["checkout", "--", ".crane/contracts.json"]);
    fixture.ok(&["validate"]);
    let (code, value) = envelope(&fixture, &["flow", "contract", "disable"]);
    assert_ne!(code, Some(0), "{value:#}");
    assert_eq!(value["reason_codes"][0], "REASON_REQUIRED", "{value:#}");
    fixture.ok(&["flow", "contract", "disable", "--reason", "feature removed"]);
    assert!(!fixture.work.join(".crane/contracts.json").exists());
    fixture.commit("remove flow contracts");
    assert!(
        !fixture
            .read(".crane/registry.json")
            .contains("contracts_digest"),
        "{}",
        fixture.read(".crane/registry.json")
    );
    fixture.ok(&["validate"]);
    let (code, value) = envelope(&fixture, &["flow", "contract", "verify"]);
    assert_eq!(code, Some(0), "{value:#}");
    assert_eq!(value["reason_codes"][0], "NOT_ENABLED");
    let status = data(&fixture, &["flow", "contract", "status"]);
    assert_eq!(status["enabled"], false);
    let (code, value) = envelope(
        &fixture,
        &["flow", "contract", "disable", "--reason", "again"],
    );
    assert_ne!(code, Some(0), "{value:#}");
    assert_eq!(value["reason_codes"][0], "NOT_ENABLED", "{value:#}");
}
