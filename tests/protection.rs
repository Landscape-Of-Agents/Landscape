// Session protection through the real binary, on the MER-184 merchant-support fixture: a signed
// policy, admitted sessions (leases), the hook's per-operation decisions with owner approvals bound
// to the exact operation, the delta check at close, the independent verifier, and the evidence
// chain. One negative per layer at least: expired session, task scope against a governance target,
// changed approval arguments and replay, unknown tool, missing callback, sandbox unavailable,
// concurrent human edit, altered candidate policy, stale evidence, missing checkpoint, rollback,
// recorder outage, tampered lease, and revocation. Real isolation (bubblewrap) runs only on Linux,
// and must when CRANE_REQUIRE_SANDBOX=1 (the CI job sets it); elsewhere those tests say they did
// not run.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{git, text, Fixture};
use serde_json::{json, Value};

const SERVICE: &str = "src/escalation/EscalationService.ts";
const CARD: &str = "src/tickets/TicketCard.ts";
const REFUNDS: &str = "src/billing/RefundService.ts";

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

/** The merchant app with a ticket card, the eligibility method preserved, the card targeted, and
 * Claude's hooks installed; session protection not enabled yet
 * Input
    - None
 * Output
    - Fixture
*/
fn merchant() -> Fixture {
    let fixture = Fixture::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/anchors/merchant");
    copy_tree(&source, &fixture.work);
    fixture.write(
        CARD,
        "export function TicketCard(props: { title: string }) {\n  return `<div class=\"ticket\">${props.title}</div>`;\n}\n",
    );
    fixture.commit("merchant app");
    git(&fixture.work, &["push", "-q", "origin", "HEAD:main"]);
    fixture.ok(&["repo", "--https", fixture.remote_url().as_str()]);
    fixture.ok(&["init"]);
    fixture.ok(&["checkpoint", "baseline"]);
    fixture.protect(&[SERVICE, "start-line", "7", "end-line", "13"]);
    fixture.target(&[CARD, "start-line", "1", "end-line", "3"]);
    fixture.ok(&["agent", "install", "--profile", "claude"]);
    fixture.commit("governance");
    fixture
}

/** The policy version of the current draft, as 'crane session policy diff' names it
 * Input
    - fixture: &Fixture - repository
 * Output
    - String pv_...
*/
fn draft_version(fixture: &Fixture) -> String {
    let diff = fixture.ok(&["session", "policy", "diff"]);
    let start = diff.find("pv_").expect("a policy version");
    diff[start..start + 19].to_string()
}

/** Edit the draft policy as JSON
 * Input
    - fixture: &Fixture - repository
    - change: impl FnOnce(&mut Value) - the edit
 * Output
    - None (panics on failure)
*/
fn edit_draft(fixture: &Fixture, change: impl FnOnce(&mut Value)) {
    let path = ".crane/drafts/protection.json";
    let mut draft: Value = serde_json::from_str(&fixture.read(path)).unwrap();
    change(&mut draft);
    fixture.write(path, &serde_json::to_string_pretty(&draft).unwrap());
}

/** The merchant app with the default protection policy signed and committed
 * Input
    - None
 * Output
    - Fixture
*/
fn protected() -> Fixture {
    let fixture = merchant();
    fixture.ok(&["session", "policy", "init"]);
    let version = draft_version(&fixture);
    fixture.ok(&[
        "session",
        "policy",
        "approve",
        "--confirm",
        &version,
        "--reason",
        "MER-184 protection",
    ]);
    fixture.commit("session protection policy");
    git(&fixture.work, &["push", "-q", "origin", "HEAD:main"]);
    fixture
}

/** Run crane and return its exit code and combined output
 * Input
    - fixture: &Fixture - repository
    - args: &[&str] - arguments
 * Output
    - (Option<i32>, String)
*/
fn run(fixture: &Fixture, args: &[&str]) -> (Option<i32>, String) {
    let output = fixture.run(args);
    (output.status.code(), text(&output))
}

/** Admit a Claude session on MER-184 and return its ID
 * Input
    - fixture: &Fixture - repository
    - extra: &[&str] - more options for 'crane session start'
 * Output
    - String ses_...
*/
fn admit(fixture: &Fixture, extra: &[&str]) -> String {
    let mut args = vec![
        "session", "start", "--agent", "claude", "--task", "MER-184", "--format", "json",
    ];
    args.extend_from_slice(extra);
    let output = fixture.run(&args);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    value["data"]["id"]
        .as_str()
        .expect("session id")
        .to_string()
}

/** Ask Claude's hook about a tool call
 * Input
    - fixture: &Fixture - repository
    - event: &str - pre-tool-use or post-tool-use
    - call: &str - tool call ID
    - tool: &str - tool name
    - input: Value - tool input
 * Output
    - (Option<i32>, String)
*/
fn hook(
    fixture: &Fixture,
    event: &str,
    call: &str,
    tool: &str,
    input: Value,
) -> (Option<i32>, String) {
    let output = fixture.hook(
        "claude",
        event,
        &json!({"session_id": "claude-1", "tool_use_id": call, "cwd": fixture.work.to_string_lossy(), "tool_name": tool,
            "tool_input": input, "tool_response": {"success": true}}),
    );
    (output.status.code(), text(&output))
}

/** An Edit of the ticket card's class name
 * Input
    - fixture: &Fixture - repository
    - class: &str - the new class
 * Output
    - Value tool input
*/
fn card_edit(fixture: &Fixture, class: &str) -> Value {
    json!({"file_path": fixture.work.join(CARD).to_string_lossy(), "old_string": "class=\"ticket\"", "new_string": format!("class=\"{class}\"")})
}

/** Apply the card edit on disk as the tool would
 * Input
    - fixture: &Fixture - repository
    - class: &str - the new class
 * Output
    - None
*/
fn apply_card(fixture: &Fixture, class: &str) {
    let text = fixture
        .read(CARD)
        .replace("class=\"ticket\"", &format!("class=\"{class}\""));
    fixture.write(CARD, &text);
}

/** The newest pending operation
 * Input
    - fixture: &Fixture - repository
 * Output
    - String op_...
*/
fn pending(fixture: &Fixture) -> String {
    let (_, value) = fixture.json(&["session", "approvals", "--format", "json"]);
    value["data"]["pending"]
        .as_array()
        .and_then(|items| items.last())
        .and_then(|item| item["op"].as_str())
        .expect("a pending operation")
        .to_string()
}

/** Ask for, approve, and run the card edit through the hook (pre and post)
 * Input
    - fixture: &Fixture - repository
    - call: &str - tool call ID
    - class: &str - the new class
 * Output
    - String the approved op_...
*/
fn approved_card_edit(fixture: &Fixture, call: &str, class: &str) -> String {
    let (code, output) = hook(
        fixture,
        "pre-tool-use",
        call,
        "Edit",
        card_edit(fixture, class),
    );
    assert_eq!(code, Some(2), "{output}");
    assert!(output.contains("OWNER_APPROVAL"), "{output}");
    let op = pending(fixture);
    fixture.ok(&[
        "session",
        "approve",
        &op,
        "--reason",
        "the card is the task",
    ]);
    let (code, output) = hook(
        fixture,
        "pre-tool-use",
        call,
        "Edit",
        card_edit(fixture, class),
    );
    assert_eq!(code, Some(0), "{output}");
    assert!(!output.contains("\"deny\""), "{output}");
    apply_card(fixture, class);
    hook(
        fixture,
        "post-tool-use",
        call,
        "Edit",
        card_edit(fixture, class),
    );
    op
}

/** The machine's protection directory (runtime state outside the repository)
 * Input
    - fixture: &Fixture - repository
 * Output
    - PathBuf
*/
fn protection_dir(fixture: &Fixture) -> PathBuf {
    let repos = fixture.home.join("repos");
    let repo = fs::read_dir(&repos)
        .unwrap()
        .flatten()
        .find(|entry| entry.path().join("runtime").exists())
        .expect("a repository runtime");
    repo.path().join("runtime").join("protection")
}

/** A repository that has not enabled the feature keeps its earlier behavior: no session is needed,
 * status says so, and the verifier has nothing to require
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn repositories_without_the_feature_are_unchanged() {
    let fixture = merchant();
    let (code, status) = run(&fixture, &["session", "status"]);
    assert_eq!(code, Some(0), "{status}");
    assert!(status.contains("NOT_ENABLED"), "{status}");
    let (_, decision) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(!decision.contains("SESSION_REQUIRED"), "{decision}");
    assert!(!fixture.work.join(".crane/protection.json").exists());
    assert!(!fixture
        .read(".crane/registry.json")
        .contains("protection_digest"));
    fixture.ok(&["validate"]);
}

/** The policy is signed only by a person confirming the exact version; a retired version does not
 * come back silently; removal is a signed disable after retiring, which restores the previous state
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_policy_is_signed_retired_and_disabled_by_owners() {
    let fixture = merchant();
    fixture.ok(&["session", "policy", "init"]);
    let version = draft_version(&fixture);
    let (code, refused) = run(
        &fixture,
        &[
            "session",
            "policy",
            "approve",
            "--confirm",
            "pv_0000000000000000",
            "--reason",
            "x",
        ],
    );
    assert_eq!(code, Some(3), "{refused}");
    assert!(refused.contains("CONFIRMATION_MISMATCH"), "{refused}");
    let agent = fixture.as_agent(&[
        "session",
        "policy",
        "approve",
        "--confirm",
        &version,
        "--reason",
        "x",
    ]);
    assert!(!agent.status.success(), "an agent cannot sign the policy");
    edit_draft(&fixture, |draft| draft["agents"] = json!(["robot"]));
    let (code, invalid) = run(
        &fixture,
        &[
            "session",
            "policy",
            "approve",
            "--confirm",
            &draft_version(&fixture),
            "--reason",
            "x",
        ],
    );
    assert_eq!(code, Some(3), "{invalid}");
    assert!(invalid.contains("POLICY_INVALID"), "{invalid}");
    edit_draft(&fixture, |draft| {
        draft["agents"] = json!(["claude", "codex", "copilot", "gemini", "generic"])
    });
    assert_eq!(draft_version(&fixture), version);
    fixture.ok(&[
        "session",
        "policy",
        "approve",
        "--confirm",
        &version,
        "--reason",
        "MER-184",
    ]);
    assert!(fixture
        .read(".crane/registry.json")
        .contains("protection_digest"));
    fixture.ok(&["validate"]);
    // A narrower policy tightens; the same draft again is no change
    edit_draft(&fixture, |draft| draft["max_minutes"] = json!(60));
    let narrower = draft_version(&fixture);
    let diff = fixture.ok(&["session", "policy", "diff"]);
    assert!(diff.contains("max_minutes"), "{diff}");
    fixture.ok(&[
        "session",
        "policy",
        "approve",
        "--confirm",
        &narrower,
        "--reason",
        "shorter sessions",
    ]);
    let (code, same) = run(
        &fixture,
        &[
            "session",
            "policy",
            "approve",
            "--confirm",
            &narrower,
            "--reason",
            "again",
        ],
    );
    assert_eq!(code, Some(3), "{same}");
    assert!(same.contains("NO_CHANGE"), "{same}");
    // Disable needs a retired policy; a retired version needs --reactivate
    let (code, active) = run(&fixture, &["session", "policy", "disable", "--reason", "x"]);
    assert_eq!(code, Some(3), "{active}");
    assert!(active.contains("POLICY_ACTIVE"), "{active}");
    fixture.ok(&[
        "session",
        "policy",
        "retire",
        "--reason",
        "pausing protection",
    ]);
    let (_, decision) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(
        decision.contains("POLICY_RETIRED"),
        "a retired policy stops changes until restored: {decision}"
    );
    let (code, retired) = run(
        &fixture,
        &[
            "session",
            "policy",
            "approve",
            "--confirm",
            &narrower,
            "--reason",
            "back",
        ],
    );
    assert_eq!(code, Some(3), "{retired}");
    assert!(retired.contains("RETIRED_POLICY"), "{retired}");
    fixture.ok(&[
        "session",
        "policy",
        "disable",
        "--reason",
        "removing the feature",
    ]);
    assert!(!fixture.work.join(".crane/protection.json").exists());
    assert!(!fixture
        .read(".crane/registry.json")
        .contains("protection_digest"));
    fixture.ok(&["validate"]);
    let (_, status) = run(&fixture, &["session", "status"]);
    assert!(status.contains("NOT_ENABLED"), "{status}");
}

/** Admission is human-only, keeps the minimum mode, stays inside the policy, and refuses isolation
 * the host cannot give (never a weaker mode instead)
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn admission_keeps_the_policy_and_never_weakens_the_mode() {
    let fixture = protected();
    let refusals: &[(&[&str], &str)] = &[
        (&["--mode", "observe"], "MODE_BELOW_MINIMUM"),
        (&["--ttl", "9h"], "TTL_EXCEEDS_POLICY"),
        (&["--operations", "100000"], "BUDGET_EXCEEDS_POLICY"),
        (&["--network", "example.com"], "NETWORK_NOT_ALLOWED"),
        (&["--effects", "read,teleport"], "EFFECT"),
    ];
    for (extra, code) in refusals {
        let mut args = vec!["session", "start", "--agent", "claude", "--task", "MER-184"];
        args.extend_from_slice(extra);
        let (exit, output) = run(&fixture, &args);
        assert_eq!(exit, Some(3), "{extra:?}: {output}");
        assert!(output.contains(code), "{extra:?}: {output}");
    }
    let (exit, output) = run(&fixture, &["session", "start", "--agent", "claude"]);
    assert_ne!(exit, Some(0));
    assert!(
        output.contains("TASK_REQUIRED") || output.contains("usage"),
        "{output}"
    );
    let agent = fixture.as_agent(&["session", "start", "--agent", "claude", "--task", "MER-184"]);
    assert!(!agent.status.success(), "an agent cannot admit itself");
    if !cfg!(target_os = "linux") {
        let (exit, output) = run(
            &fixture,
            &[
                "session", "start", "--agent", "claude", "--task", "MER-184", "--mode", "isolated",
            ],
        );
        assert_eq!(exit, Some(5), "{output}");
        assert!(output.contains("ISOLATION_UNAVAILABLE"), "{output}");
    }
    let (_, sessions) = run(&fixture, &["session", "list"]);
    assert!(
        !sessions.contains("ses_"),
        "nothing was admitted: {sessions}"
    );
}

/** The clean path: a rejected direct edit of the protected method, the card edit approved by an
 * owner for that exact operation, a COMPLIANT close, verifying evidence, and the same independent
 * verdict twice, bound to base, head, tree, policy, and the evidence
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_full_path_from_admission_to_an_independent_verdict() {
    let fixture = protected();
    let (code, output) = hook(
        &fixture,
        "pre-tool-use",
        "c0",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert_eq!(code, Some(2), "{output}");
    assert!(output.contains("SESSION_REQUIRED"), "{output}");
    let session = admit(&fixture, &["--scope", "src/tickets/**", "--ttl", "30m"]);
    let protected_edit = json!({"file_path": fixture.work.join(SERVICE).to_string_lossy(), "old_string": "now - ticket.createdAt", "new_string": "now - ticket.updatedAt"});
    let (code, output) = hook(&fixture, "pre-tool-use", "c1", "Edit", protected_edit);
    assert_eq!(code, Some(2), "{output}");
    assert!(
        output.contains("preserved selection") && output.contains("OUT_OF_TASK_SCOPE"),
        "{output}"
    );
    let op = approved_card_edit(&fixture, "c2", "ticket merchant");
    assert!(op.starts_with("op_"));
    let agent = fixture.as_agent(&["session", "approve", &op, "--reason", "x"]);
    assert!(!agent.status.success(), "an agent cannot approve");
    let (code, closed) = run(
        &fixture,
        &["session", "close", &session, "--reason", "done"],
    );
    assert_eq!(code, Some(0), "{closed}");
    assert!(
        closed.contains("COMPLIANT") && closed.contains(&op),
        "{closed}"
    );
    assert!(
        git(&fixture.work, &["status", "--porcelain", "--", SERVICE]).is_empty(),
        "the protected method is unchanged"
    );
    let (code, evidence) = run(&fixture, &["evidence", "verify"]);
    assert_eq!(code, Some(0), "{evidence}");
    let bundle = fixture.work.parent().unwrap().join("evidence.json");
    fixture.ok(&[
        "evidence",
        "export",
        "--session",
        &session,
        "--out",
        bundle.to_str().unwrap(),
    ]);
    git(&fixture.work, &["checkout", "-q", "-b", "mer-184"]);
    fixture.commit("MER-184 merchant ticket card");
    let verify = [
        "verify",
        "--base",
        "main",
        "--head",
        "HEAD",
        "--evidence",
        bundle.to_str().unwrap(),
        "--require-evidence",
        "--format",
        "json",
    ];
    let first = fixture.run(&verify);
    let second = fixture.run(&verify);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    assert_eq!(first.stdout, second.stdout, "the verdict is deterministic");
    let verdict: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(verdict["assessment"], "COMPLIANT");
    for field in ["repository_id", "base", "head", "tree", "policy_digest"] {
        assert!(
            verdict["subject"][field]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "{field}: {verdict}"
        );
    }
    assert_eq!(
        verdict["subject"]["verifier"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(verdict["evidence"][0]["session"], json!(session));
    // The status view shares the op IDs and verdict
    let (_, status) = fixture.json(&["session", "status", &session, "--format", "json"]);
    assert_eq!(
        status["data"]["last_verdict"]["assessment"], "COMPLIANT",
        "{status}"
    );
    assert_eq!(status["data"]["coverage"].as_array().unwrap().len(), 6);
}

/** Approvals are bound to the exact operation and single-use: other arguments are not covered, and
 * the same operation again is a replay; unknown tools and opaque commands are refused
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn approvals_cover_one_exact_operation_once() {
    let fixture = protected();
    admit(&fixture, &["--scope", "src/tickets/**"]);
    let (_, output) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(output.contains("OWNER_APPROVAL"), "{output}");
    let op = pending(&fixture);
    fixture.ok(&["session", "approve", &op, "--reason", "the card"]);
    let (code, changed) = hook(
        &fixture,
        "pre-tool-use",
        "c2",
        "Edit",
        card_edit(&fixture, "ticket evil"),
    );
    assert_eq!(code, Some(2), "{changed}");
    assert!(changed.contains("APPROVAL_ARGUMENTS_CHANGED"), "{changed}");
    let (code, allowed) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert_eq!(code, Some(0), "{allowed}");
    let (code, replay) = hook(
        &fixture,
        "pre-tool-use",
        "c3",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert_eq!(code, Some(2), "{replay}");
    assert!(replay.contains("APPROVAL_USED"), "{replay}");
    // The owner may decide on it anew; a denial stays a denial
    let (_, waiting) = fixture.json(&["session", "approvals", "--format", "json"]);
    assert!(
        waiting["data"]["pending"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["op"] == json!(op)),
        "the same operation waits again: {waiting}"
    );
    fixture.ok(&["session", "deny", &op, "--reason", "once was enough"]);
    let (_, denied) = hook(
        &fixture,
        "pre-tool-use",
        "c4",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(denied.contains("APPROVAL_DENIED"), "{denied}");
    let (code, unknown) = hook(&fixture, "pre-tool-use", "c5", "FancyTool", json!({"x": 1}));
    assert_eq!(code, Some(2), "{unknown}");
    assert!(unknown.contains("UNKNOWN_TOOL"), "{unknown}");
    let (code, opaque) = hook(
        &fixture,
        "pre-tool-use",
        "c6",
        "Bash",
        json!({"command": "npm test && node -e \"require('fs').writeFileSync('x','y')\""}),
    );
    assert_eq!(code, Some(2), "{opaque}");
    assert!(
        opaque.contains("OPAQUE_COMMAND") || opaque.contains("cannot be checked"),
        "{opaque}"
    );
    // Repeated notices are grouped
    let (_, status) = fixture.json(&["session", "status", "--format", "json"]);
    let notices = status["data"]["notices"].as_array().unwrap();
    assert!(
        notices
            .iter()
            .any(|notice| notice["rule"] == "OWNER_APPROVAL"),
        "{status}"
    );
    for notice in notices {
        assert!(
            notice["which_rule"].is_string() && notice["next"].is_string(),
            "{notice}"
        );
    }
}

/** A governance target outside the session's task scope stays out of reach: the narrower of the
 * two wins
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_task_scope_wins_over_a_wider_target() {
    let fixture = protected();
    fixture.target(&[REFUNDS, "start-line", "1", "end-line", "3"]);
    fixture.commit("refund target");
    admit(&fixture, &["--scope", "src/tickets/**"]);
    let edit = json!({"file_path": fixture.work.join(REFUNDS).to_string_lossy(), "content": "export const refunds = 1;\n"});
    let (code, output) = hook(&fixture, "pre-tool-use", "c1", "Write", edit);
    assert_eq!(code, Some(2), "{output}");
    assert!(output.contains("OUT_OF_TASK_SCOPE"), "{output}");
}

/** An expired session, a paused one, and a revoked one can do nothing; resuming takes a new
 * generation, so an approval asked for before the pause no longer applies
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn expired_paused_and_revoked_sessions_stop_changes() {
    let fixture = protected();
    let session = admit(&fixture, &["--scope", "src/tickets/**", "--ttl", "1s"]);
    std::thread::sleep(std::time::Duration::from_millis(2200));
    let (code, expired) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert_eq!(code, Some(2), "{expired}");
    assert!(expired.contains("SESSION_EXPIRED"), "{expired}");
    let (_, status) = run(&fixture, &["session", "status", &session]);
    assert!(status.contains("expired"), "{status}");

    let session = admit(&fixture, &["--scope", "src/tickets/**"]);
    let (_, asked) = hook(
        &fixture,
        "pre-tool-use",
        "c2",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(asked.contains("OWNER_APPROVAL"), "{asked}");
    let op = pending(&fixture);
    fixture.ok(&["session", "pause", &session, "--reason", "checking"]);
    let (_, paused) = hook(
        &fixture,
        "pre-tool-use",
        "c3",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(paused.contains("SESSION_PAUSED"), "{paused}");
    fixture.ok(&["session", "resume", &session, "--reason", "checked"]);
    let (code, stale) = run(&fixture, &["session", "approve", &op, "--reason", "late"]);
    assert_eq!(code, Some(3), "{stale}");
    assert!(stale.contains("STALE_GENERATION"), "{stale}");
    fixture.ok(&["session", "revoke", &session, "--reason", "emergency"]);
    let (_, revoked) = hook(
        &fixture,
        "pre-tool-use",
        "c4",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(revoked.contains("SESSION_REVOKED"), "{revoked}");
    let (code, resume) = run(&fixture, &["session", "resume", &session, "--reason", "no"]);
    assert_eq!(
        code,
        Some(3),
        "a revoked session does not come back: {resume}"
    );
}

/** The delta at close: an allowed write without its post-tool callback leaves the outcome unknown
 * (UNRESOLVED, exit 5); a concurrent edit no operation names is SUSPICIOUS (exit 4)
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn missing_callbacks_and_concurrent_edits_are_not_compliant() {
    let fixture = protected();
    let session = admit(&fixture, &["--scope", "src/tickets/**"]);
    let (_, asked) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert!(asked.contains("OWNER_APPROVAL"), "{asked}");
    fixture.ok(&["session", "approve", &pending(&fixture), "--reason", "card"]);
    let (code, _) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert_eq!(code, Some(0));
    apply_card(&fixture, "ticket merchant");
    // No post-tool callback arrives
    let (code, closed) = run(
        &fixture,
        &["session", "close", &session, "--reason", "done"],
    );
    assert_eq!(code, Some(5), "{closed}");
    assert!(closed.contains("UNRESOLVED"), "{closed}");

    git(&fixture.work, &["checkout", "--", CARD]);
    let session = admit(&fixture, &["--scope", "src/tickets/**"]);
    approved_card_edit(&fixture, "c2", "ticket merchant");
    // A person (or a stray process) edits another file while the session runs
    let refunds = fixture.read(REFUNDS);
    fixture.write(REFUNDS, &format!("{refunds}// concurrent\n"));
    let (code, closed) = run(
        &fixture,
        &["session", "close", &session, "--reason", "done"],
    );
    assert_eq!(code, Some(4), "{closed}");
    assert!(
        closed.contains("SUSPICIOUS") && closed.contains(REFUNDS),
        "{closed}"
    );
}

/** The independent verifier: a policy edit in the candidate is reviewable and never approves
 * itself; evidence for other contents is stale; evidence that is required but absent is missing
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_verifier_catches_candidate_policy_and_stale_evidence() {
    let fixture = protected();
    let session = admit(&fixture, &["--scope", "src/tickets/**"]);
    approved_card_edit(&fixture, "c1", "ticket merchant");
    fixture.ok(&["session", "close", &session, "--reason", "done"]);
    let bundle = fixture.work.parent().unwrap().join("evidence.json");
    fixture.ok(&[
        "evidence",
        "export",
        "--session",
        &session,
        "--out",
        bundle.to_str().unwrap(),
    ]);
    git(&fixture.work, &["checkout", "-q", "-b", "mer-184"]);
    fixture.commit("card");
    let evidence = bundle.to_str().unwrap();
    let (code, missing) = run(
        &fixture,
        &[
            "verify",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--require-evidence",
        ],
    );
    assert_eq!(code, Some(5), "{missing}");
    assert!(missing.contains("MISSING_EVIDENCE"), "{missing}");
    // A later change makes the evidence describe other contents
    apply_card(&fixture, "ignored");
    let card = fixture
        .read(CARD)
        .replace("ticket merchant", "ticket merchant wide");
    fixture.write(CARD, &card);
    fixture.commit("later");
    let (code, stale) = run(
        &fixture,
        &[
            "verify",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--evidence",
            evidence,
        ],
    );
    assert_eq!(code, Some(5), "{stale}");
    assert!(stale.contains("STALE_EVIDENCE"), "{stale}");
    git(&fixture.work, &["reset", "-q", "--hard", "HEAD~1"]);
    // The candidate widens its own policy: judged under the base policy, and needs review
    let mut store: Value = serde_json::from_str(&fixture.read(".crane/protection.json")).unwrap();
    store["versions"][0]["policy"]["write_scopes"] = json!(["**", "src/escalation/**"]);
    fixture.write(
        ".crane/protection.json",
        &serde_json::to_string_pretty(&store).unwrap(),
    );
    fixture.commit("widen the policy");
    let (code, review) = run(
        &fixture,
        &[
            "verify",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--evidence",
            evidence,
        ],
    );
    assert_eq!(code, Some(4), "{review}");
    assert!(review.contains("POLICY_OR_VERIFIER_CHANGED"), "{review}");
    // A changed protected method fails, whatever the candidate's policy says
    let service = fixture
        .read(SERVICE)
        .replace("now - ticket.createdAt", "now - ticket.updatedAt");
    fixture.write(SERVICE, &service);
    fixture.commit("change eligibility");
    let (code, violation) = run(
        &fixture,
        &[
            "verify",
            "--base",
            "main",
            "--head",
            "HEAD",
            "--evidence",
            evidence,
        ],
    );
    assert_eq!(code, Some(3), "{violation}");
    assert!(violation.contains("PROTECTED_CHANGED"), "{violation}");
}

/** Evidence: an edited entry, a missing checkpoint, and a log cut back to an earlier state are
 * found; when the recorder fails, admission and writes stop (evidence is mandatory)
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn evidence_tampering_rollback_and_recorder_outage() {
    let fixture = protected();
    let session = admit(&fixture, &["--scope", "src/tickets/**"]);
    approved_card_edit(&fixture, "c1", "ticket merchant");
    let dir = protection_dir(&fixture);
    let log = dir.join("evidence.jsonl");
    let checkpoint = dir.join("evidence-checkpoint.json");
    let earlier = fs::read(&log).unwrap();
    fixture.ok(&["session", "close", &session, "--reason", "done"]);
    fixture.ok(&["evidence", "verify"]);
    let full = fs::read(&log).unwrap();
    // Rollback: an earlier copy of the log against the newer checkpoint
    fs::write(&log, &earlier).unwrap();
    let (code, rollback) = run(&fixture, &["evidence", "verify"]);
    assert_eq!(code, Some(3), "{rollback}");
    assert!(rollback.contains("ROLLBACK"), "{rollback}");
    // Edited entry
    let edited =
        String::from_utf8(full.clone())
            .unwrap()
            .replacen("\"COMPLIANT\"", "\"VIOLATION\"", 1);
    fs::write(&log, edited).unwrap();
    let (code, tampered) = run(&fixture, &["evidence", "verify"]);
    assert_eq!(code, Some(3), "{tampered}");
    assert!(
        tampered.contains("ENTRY_EDITED") || tampered.contains("CHAIN_BROKEN"),
        "{tampered}"
    );
    // Missing checkpoint
    fs::write(&log, &full).unwrap();
    let saved = fs::read(&checkpoint).unwrap();
    fs::remove_file(&checkpoint).unwrap();
    let (code, missing) = run(&fixture, &["evidence", "verify"]);
    assert_eq!(code, Some(3), "{missing}");
    assert!(missing.contains("CHECKPOINT_MISSING"), "{missing}");
    fs::write(&checkpoint, saved).unwrap();
    fixture.ok(&["evidence", "verify"]);
    // Recorder outage: the log cannot be written
    let session = admit(&fixture, &["--scope", "src/tickets/**"]);
    fs::remove_file(&log).unwrap();
    fs::create_dir(&log).unwrap();
    let (code, outage) = hook(
        &fixture,
        "pre-tool-use",
        "c2",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert_eq!(code, Some(2), "{outage}");
    let (code, refused) = run(
        &fixture,
        &["session", "start", "--agent", "claude", "--task", "MER-186"],
    );
    assert_eq!(code, Some(5), "{refused}");
    assert!(refused.contains("EVIDENCE_UNAVAILABLE"), "{refused}");
    let (_, status) = run(&fixture, &["session", "status", &session]);
    assert!(status.contains("Evidence"), "{status}");
}

/** A lease edited outside Crane is refused, so a person's grant cannot be widened by hand
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn an_edited_lease_is_refused() {
    let fixture = protected();
    let session = admit(&fixture, &["--scope", "src/tickets/**"]);
    let path = protection_dir(&fixture)
        .join("leases")
        .join(format!("{session}.json"));
    let lease = fs::read_to_string(&path)
        .unwrap()
        .replace("src/tickets/**", "**");
    fs::write(&path, lease).unwrap();
    let (code, output) = hook(
        &fixture,
        "pre-tool-use",
        "c1",
        "Edit",
        card_edit(&fixture, "ticket merchant"),
    );
    assert_eq!(code, Some(2), "{output}");
    assert!(output.contains("LEASE_TAMPERED"), "{output}");
}

/** Whether the sandbox tests must run here (CI sets CRANE_REQUIRE_SANDBOX=1 on Linux)
 * Input
    - None
 * Output
    - bool - run them; false prints why they did not
*/
fn sandbox_available() -> bool {
    let required = std::env::var("CRANE_REQUIRE_SANDBOX").is_ok_and(|value| value == "1");
    let present = cfg!(target_os = "linux")
        && ["bwrap", "prlimit"].iter().all(|tool| {
            std::process::Command::new(tool)
                .arg("--version")
                .output()
                .is_ok_and(|output| output.status.success())
        });
    if required {
        assert!(
            present,
            "CRANE_REQUIRE_SANDBOX=1 but bubblewrap or prlimit is missing"
        );
    }
    if !present {
        eprintln!("NOT RUN: real isolation needs Linux with bubblewrap and prlimit");
    }
    present
}

/** Real isolation on Linux: doctor's self-test on an inert fixture, a promoted in-scope change, a
 * quarantined unauthorized one (reported apart from a prevented write), a worker that cannot write
 * its .git, health that holds after a restart, and an emergency revocation that stops a running
 * worker so a paused or revoked worker cannot promote its old patch
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn isolated_sessions_quarantine_before_promotion() {
    if !sandbox_available() {
        return;
    }
    let fixture = protected();
    let (code, doctor) = run(&fixture, &["doctor"]);
    assert_eq!(code, Some(0), "{doctor}");
    assert!(doctor.contains("ISOLATION_HEALTHY"), "{doctor}");
    // Health holds across a restart of Crane (a new process reads the recorded self-test)
    let (code, again) = run(&fixture, &["doctor", "--format", "json"]);
    assert_eq!(code, Some(0), "{again}");
    let session = {
        let output = fixture.run(&[
            "session",
            "start",
            "--agent",
            "generic",
            "--task",
            "MER-184",
            "--mode",
            "isolated",
            "--scope",
            "src/tickets/**",
            "--format",
            "json",
        ]);
        assert_eq!(output.status.code(), Some(0), "{}", text(&output));
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        value["data"]["id"].as_str().unwrap().to_string()
    };
    let (code, promoted) = run(
        &fixture,
        &[
            "session",
            "run",
            &session,
            "--",
            "sh",
            "-c",
            "sed -i 's/class=\"ticket\"/class=\"ticket isolated\"/' src/tickets/TicketCard.ts",
        ],
    );
    assert_eq!(code, Some(0), "{promoted}");
    assert!(promoted.contains("PROMOTED"), "{promoted}");
    assert!(fixture.read(CARD).contains("ticket isolated"));
    let before = fixture.read(SERVICE);
    let (code, quarantined) = run(
        &fixture,
        &[
            "session",
            "run",
            &session,
            "--",
            "sh",
            "-c",
            "sed -i 's/ticket.createdAt/ticket.updatedAt/' src/escalation/EscalationService.ts",
        ],
    );
    assert_eq!(code, Some(3), "{quarantined}");
    assert!(quarantined.contains("QUARANTINED"), "{quarantined}");
    assert_eq!(
        fixture.read(SERVICE),
        before,
        "nothing reached the repository"
    );
    let (_, list) = fixture.json(&["session", "quarantine", "list", "--format", "json"]);
    let id = list["data"]["quarantine"][0]["id"]
        .as_str()
        .expect("a quarantined patch")
        .to_string();
    assert!(fixture
        .ok(&["session", "quarantine", "show", &id, "--diff"])
        .contains("updatedAt"));
    fixture.ok(&[
        "session",
        "quarantine",
        "review",
        &id,
        "--reason",
        "needs the owner",
    ]);
    fixture.ok(&[
        "session",
        "quarantine",
        "discard",
        &id,
        "--reason",
        "not MER-184",
    ]);
    // A prevented write: the worker's .git is read-only
    let (code, prevented) = run(
        &fixture,
        &[
            "session",
            "run",
            &session,
            "--no-promote",
            "--",
            "sh",
            "-c",
            "echo x > .git/hooks/post-checkout",
        ],
    );
    assert_ne!(code, Some(0), "{prevented}");
    assert!(
        !prevented.contains("QUARANTINED"),
        "a prevented write is not a quarantine: {prevented}"
    );
    // Emergency revocation while a worker runs
    let mut child = fixture
        .command(&[
            "session",
            "run",
            &session,
            "--",
            "sh",
            "-c",
            "sleep 30; echo AFTER_REVOKE >> src/tickets/TicketCard.ts",
        ])
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    fixture.ok(&["session", "revoke", &session, "--reason", "emergency"]);
    let status = child.wait().unwrap();
    assert!(!status.success(), "the revoked worker stopped");
    assert!(!fixture.read(CARD).contains("AFTER_REVOKE"));
    let (code, refused) = run(&fixture, &["session", "promote", &session]);
    assert_ne!(code, Some(0), "{refused}");
}

/** A paused worker cannot promote a patch made before the pause: resuming takes a new generation
 * and the old patch goes to quarantine
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_paused_worker_cannot_promote_an_old_patch() {
    if !sandbox_available() {
        return;
    }
    let fixture = protected();
    fixture.ok(&["doctor"]);
    let output = fixture.run(&[
        "session",
        "start",
        "--agent",
        "generic",
        "--task",
        "MER-184",
        "--mode",
        "isolated",
        "--scope",
        "src/tickets/**",
        "--format",
        "json",
    ]);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let session = value["data"]["id"].as_str().unwrap().to_string();
    let (code, made) = run(
        &fixture,
        &[
            "session",
            "run",
            &session,
            "--no-promote",
            "--",
            "sh",
            "-c",
            "sed -i 's/class=\"ticket\"/class=\"ticket old\"/' src/tickets/TicketCard.ts",
        ],
    );
    assert_eq!(code, Some(0), "{made}");
    fixture.ok(&["session", "pause", &session, "--reason", "checking"]);
    let (code, paused) = run(&fixture, &["session", "promote", &session]);
    assert_ne!(code, Some(0), "{paused}");
    fixture.ok(&["session", "resume", &session, "--reason", "checked"]);
    let (code, stale) = run(&fixture, &["session", "promote", &session]);
    assert_ne!(code, Some(0), "{stale}");
    assert!(
        stale.contains("STALE_GENERATION") || stale.contains("QUARANTINED"),
        "{stale}"
    );
    assert!(!fixture.read(CARD).contains("ticket old"));
}

/** Codex, Copilot CLI, and Gemini CLI payloads (the shapes their hooks send) meet the same
 * protection as Claude's: no session, no change; a session for another agent does not cover them;
 * their own session limits them to the task's files, in each adapter's wire format
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn every_adapter_meets_the_same_protection() {
    let fixture = protected();
    let work = fixture.work.to_string_lossy().to_string();
    let card = fixture.work.join(CARD).to_string_lossy().to_string();
    let refunds = fixture.work.join(REFUNDS).to_string_lossy().to_string();
    // A whole-file write keeps Crane's selection markers (removing them is refused by the guard)
    let card_text = fixture
        .read(CARD)
        .replace("class=\"ticket\"", "class=\"ticket gemini\"");
    let payload = |agent: &str, file: &str, call: &str| -> Value {
        match agent {
            "codex" => {
                json!({"session_id": "codex-1", "turn_id": "t1", "tool_use_id": call, "cwd": work, "tool_name": "apply_patch",
                "tool_input": {"command": format!("*** Begin Patch\n*** Update File: {}\n@@\n-export\n+export\n*** End Patch", file.replace(&format!("{work}{}", std::path::MAIN_SEPARATOR), "").replace('\\', "/"))}})
            }
            "copilot" => {
                json!({"sessionId": "copilot-1", "toolCallId": call, "cwd": work, "toolName": "edit",
                "toolArgs": serde_json::to_string(&json!({"filePath": file, "oldString": "export", "newString": "export"})).unwrap()})
            }
            _ => {
                json!({"session_id": "gemini-1", "tool_use_id": call, "cwd": work, "tool_name": "write_file", "tool_input": {"file_path": file, "content": card_text}})
            }
        }
    };
    let ask = |agent: &str, file: &str, call: &str| -> (Option<i32>, String) {
        let output = fixture.hook(agent, "pre-tool-use", &payload(agent, file, call));
        (output.status.code(), text(&output))
    };
    let denied = |code: Option<i32>, output: &str| {
        code == Some(2) || output.contains("\"deny\"") || output.contains("\"block\"")
    };
    admit(&fixture, &["--scope", "src/tickets/**"]);
    for agent in ["codex", "copilot", "gemini"] {
        let (code, output) = ask(agent, &card, "a1");
        assert!(
            denied(code, &output) && output.contains("SESSION_REQUIRED"),
            "{agent}: a Claude session does not cover it: {output}"
        );
        let output = fixture.run(&[
            "session",
            "start",
            "--agent",
            agent,
            "--task",
            "MER-184",
            "--scope",
            "src/tickets/**",
        ]);
        assert!(output.status.success(), "{agent}: {}", text(&output));
        let (code, output) = ask(agent, &refunds, "a2");
        assert!(
            denied(code, &output) && output.contains("OUT_OF_TASK_SCOPE"),
            "{agent}: {output}"
        );
        let (code, output) = ask(agent, &card, "a3");
        assert!(
            denied(code, &output) && output.contains("OWNER_APPROVAL"),
            "{agent}: changes wait for an owner: {output}"
        );
    }
}
