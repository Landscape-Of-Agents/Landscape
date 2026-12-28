// Flows as a knowledge base, through the real binary: a person traces a flow from a starting point
// into a draft, retraces and rewinds it, and approves it (the flow is added to governance.yaml and
// the trace signed into .crane/flows.json); knowledge is added (priority, context, people, models);
// an agent asks through its hooks with 'crane-request' (answered, never run, never a denial),
// proposes a test that a person approves, starts watchers up to the signed limit, and a tampered
// knowledge file fails verification.

mod common;

use common::{text, Fixture};
use serde_json::{json, Value};

/** Run a flow command with --format json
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

/** Ask Crane through the agent's hook, as Claude Code would run a Bash command
 * Input
    - fixture: &Fixture - repository
    - call: &str - tool_use_id
    - command: &str - the shell command
 * Output
    - (Option<i32>, String) the hook's exit code (2: the command is stopped) and its answer
*/
fn ask(fixture: &Fixture, call: &str, command: &str) -> (Option<i32>, String) {
    let output = fixture.hook(
        "claude",
        "pre-tool-use",
        &json!({"session_id": "f1", "tool_use_id": call, "cwd": fixture.work.to_string_lossy(), "tool_name": "Bash", "tool_input": {"command": command}}),
    );
    (output.status.code(), text(&output))
}

#[test]
fn signed_pdf_reading_reaches_the_agent() {
    let converter = std::env::var_os("CRANE_PDFTOTEXT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                r"C:\Program Files\Git\mingw64\bin\pdftotext.exe".into()
            } else {
                "/usr/bin/pdftotext".into()
            }
        });
    if !converter.is_file() {
        return;
    }
    let f = Fixture::ready();
    f.write(".crane/governance.yaml","version: 1\nflows:\n  - id: checkout\n    entry_points: ['app/payments.py:charge']\n    context_packs: [notes]\ncontext_packs:\n  - id: notes\n    content: ['Keep fees stable.']\n");
    f.ok(&["governance", "sign"]);
    let content = "BT /F1 12 Tf 50 700 Td (Reuse the order key.) Tj ET";
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = String::from("0000000000 65535 f \n");
    for (index,obj) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &format!("<< /Length {} >>\nstream\n{content}\nendstream",content.len())
    ].iter().enumerate(){
        offsets.push_str(&format!("{:010} 00000 n \n",pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{obj}\nendobj\n",index+1));
    }
    pdf.push_str(&format!(
        "xref\n0 6\n{offsets}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        pdf.len()
    ));
    f.write("payments.pdf", &pdf);
    f.ok(&[
        "flow",
        "context",
        "add",
        "checkout",
        "--kind",
        "file",
        "--file",
        "payments.pdf",
        "--title",
        "Retry policy",
        "--required",
        "--extract",
    ]);
    let (_, body) = ask(&f, "reader", "crane-request flow checkout");
    assert!(body.contains("Reuse the order key."), "{body}");
}

#[test]
fn required_context_is_session_bound_and_audited() {
    let f = Fixture::ready();
    f.write(".crane/governance.yaml","version: 1\nflows:\n  - id: checkout\n    entry_points: ['app/payments.py:charge']\n    include: ['docs/**']\n    context_packs: [notes]\ncontext_packs:\n  - id: notes\n    content: ['Keep fees stable.']\n");
    f.write("policy.md", "Never charge twice.");
    f.ok(&["governance", "sign"]);
    f.ok(&[
        "flow",
        "context",
        "add",
        "checkout",
        "--kind",
        "file",
        "--file",
        "policy.md",
        "--title",
        "Policy",
        "--required",
        "--extract",
    ]);
    f.fails(&[
        "flow",
        "context",
        "add",
        "checkout",
        "--kind",
        "link",
        "--value",
        "http://example.org",
        "--title",
        "Rule",
        "--required",
        "--excerpt",
        "Bad",
    ]);
    let edit = |session: &str, id: &str| {
        text(&f.hook("claude","pre-tool-use",&json!({"session_id":session,"tool_use_id":id,"cwd":f.work.to_string_lossy(),"tool_name":"Write","tool_input":{"file_path":f.work.join("docs/guide.md"),"content":"update"}})))
    };
    let start = edit("f1", "first");
    assert!(
        start.contains("Read the signed flow context first"),
        "{start}"
    );
    let (_, body) = ask(&f, "get", "crane-request flow checkout");
    assert!(body.contains("Never charge twice."), "{body}");
    assert!(!edit("f1", "next").contains("Read the signed flow context first"));
    assert!(edit("f2", "another").contains("Read the signed flow context first"));
    f.ok(&[
        "flow",
        "context",
        "add",
        "checkout",
        "--kind",
        "link",
        "--value",
        "https://example.org",
        "--title",
        "Rule",
        "--required",
        "--excerpt",
        "Keep the order key",
    ]);
    assert!(edit("f1", "changed").contains("Read the signed flow context first"));
    let (_, body) = ask(&f, "again", "crane-request flow checkout");
    assert!(body.contains("Keep the order key"), "{body}");
    f.ok(&["flow", "context", "remove", "checkout", "policy"]);
    let (_, report) = envelope(&f, &["flow", "report"]);
    assert!(report.to_string().contains("context.remove"), "{report}");
}

/** A flow goes from a traced draft to signed knowledge, and agents work with it only through drafts,
 * proposals, and read-only watchers
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn flows_are_traced_approved_and_shared_with_agents() {
    let fixture = Fixture::ready();
    fixture.write(
        "app/pay.py",
        "def submit(order):\n    audit(order)\n    return charge(order)\n\ndef charge(order):\n    return send(order)\n",
    );
    fixture.write("app/net.py", "def send(order):\n    return order\n");
    fixture.write("app/log.py", "def audit(order):\n    return None\n");
    fixture.write("tests/test_pay.py", "def test_charge():\n    assert True\n");
    fixture.write(".crane/governance.yaml", "version: 1\n# Payments are critical\nzones:\n  - id: payments\n    description: Payment logic\n    selectors:\n      paths: [\"app/**\"]\n");
    fixture.commit("payment code");
    fixture.ok(&["governance", "sign"]);

    // Trace from a starting point into a draft; nothing is signed yet
    let (code, traced) = envelope(
        &fixture,
        &[
            "flow",
            "trace",
            "--from",
            "app/pay.py:submit",
            "--flow",
            "checkout",
            "--description",
            "Pay for an order",
        ],
    );
    assert_eq!(code, Some(0), "{traced}");
    assert_eq!(
        traced["data"]["revision"]["graph"]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        4,
        "{traced}"
    );
    assert!(fixture
        .work
        .join(".crane/drafts/flows/checkout.json")
        .is_file());
    assert!(
        !fixture.work.join(".crane/flows.json").exists(),
        "a draft signs nothing"
    );

    // The code changes: retrace adds a revision; rewind goes back without deleting it
    fixture.write(
        "app/net.py",
        "def send(order):\n    return retry(order)\n\ndef retry(order):\n    return order\n",
    );
    let (_, retraced) = envelope(
        &fixture,
        &[
            "flow",
            "retrace",
            "checkout",
            "--reason",
            "send retries now",
        ],
    );
    assert_eq!(retraced["data"]["revision"]["revision"], 2, "{retraced}");
    assert_eq!(
        retraced["data"]["diff"]["added_nodes"],
        json!(["app/net.py:retry"])
    );
    let (code, _) = envelope(&fixture, &["flow", "rewind", "checkout", "--to", "1"]);
    assert_eq!(code, Some(0));
    let (_, shown) = envelope(&fixture, &["flow", "draft", "checkout"]);
    assert_eq!(shown["data"]["draft"]["current"], 1);
    assert_eq!(
        shown["data"]["draft"]["revisions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    envelope(&fixture, &["flow", "rewind", "checkout", "--to", "2"]);

    // Approving adds the flow to governance.yaml (comments kept) and signs the trace
    let (code, approved) = envelope(
        &fixture,
        &[
            "flow",
            "approve",
            "checkout",
            "--reason",
            "reviewed the call graph",
        ],
    );
    assert_eq!(code, Some(0), "{approved}");
    assert_eq!(approved["data"]["added"], true);
    let governance = fixture.read(".crane/governance.yaml");
    assert!(
        governance.contains("# Payments are critical") && governance.contains("app/pay.py:submit"),
        "{governance}"
    );
    assert!(!fixture
        .work
        .join(".crane/drafts/flows/checkout.json")
        .exists());
    assert!(
        fixture.ok(&["validate"]).contains("PASS"),
        "the signed state verifies"
    );

    // Knowledge: priority, context, a person, the organization's models
    for args in [
        vec![
            "flow",
            "models",
            "add",
            "--provider",
            "claude",
            "--model",
            "claude-opus-5-5",
            "--tag",
            "strong",
        ],
        vec!["flow", "priority", "checkout", "P0"],
        vec![
            "flow",
            "context",
            "add",
            "checkout",
            "--kind",
            "latency",
            "--title",
            "Charge budget",
            "--value",
            "250",
            "--threshold",
            "300",
        ],
        vec![
            "flow",
            "context",
            "add",
            "checkout",
            "--kind",
            "query",
            "--title",
            "Failed charges",
            "--value",
            "select * from charges where status = 'failed'",
        ],
        vec![
            "flow", "person", "add", "checkout", "--name", "Ana", "--role", "owner", "--github",
            "ana", "--jira", "PAY-12",
        ],
    ] {
        let (code, answer) = envelope(&fixture, &args);
        assert_eq!(code, Some(0), "{args:?}: {answer}");
    }
    let (_, routed) = envelope(&fixture, &["flow", "models", "route", "checkout"]);
    assert_eq!(
        routed["data"]["model"]["model"], "claude-opus-5-5",
        "{routed}"
    );
    assert!(fixture
        .fails(&[
            "flow",
            "context",
            "add",
            "checkout",
            "--kind",
            "note",
            "--title",
            "Key",
            "--value",
            "AKIAABCDEFGHIJKLMNOP"
        ])
        .contains("secret"));

    // The agent asks through its hook: answered, never run, not a denial or a bypass
    let (code, reason) = ask(&fixture, "c1", "crane-request flow checkout");
    assert_eq!(code, Some(2), "the command is stopped: {reason}");
    assert!(
        reason.contains("Crane answered")
            && reason.contains("Priority P0")
            && reason.contains("Charge budget")
            && reason.contains("Ana"),
        "{reason}"
    );
    let (_, refused) = ask(&fixture, "c2", "crane-request flow checkout; rm -rf app");
    assert!(refused.contains("one command"), "{refused}");
    let (_, unknown) = ask(&fixture, "c3", "crane-request flow nothing");
    assert!(unknown.contains("not a flow"), "{unknown}");

    // The agent proposes a test; a person approves it and marks it required
    let (_, proposed) = ask(&fixture, "c4", "crane-request test --flow checkout --file tests/test_pay.py --name 'charges once' --description 'A paid order is charged exactly once' --assumptions 'the gateway answers; amounts are in cents' --mock 'order 42 for 1000 cents'");
    assert!(proposed.contains("waits for a person"), "{proposed}");
    let (_, waiting) = envelope(&fixture, &["flow", "proposals"]);
    let id = waiting["data"]["proposals"][0]["proposal_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, decided) = envelope(
        &fixture,
        &["flow", "proposals", "approve", &id, "--required"],
    );
    assert_eq!(code, Some(0), "{decided}");
    let (_, knowledge) = envelope(&fixture, &["flow", "show", "checkout"]);
    let tests = &knowledge["data"]["knowledge"]["tests"];
    assert_eq!(tests[0]["required"], true, "{knowledge}");
    assert_eq!(tests[0]["assumptions"].as_array().unwrap().len(), 2);

    // Subagents have no type; an agent creates one per flow (a --type it still passes is ignored),
    // and it waits for a person
    let (_, first) = ask(
        &fixture,
        "c5",
        "crane-request watch --flow checkout --purpose 'watch the charge path'",
    );
    assert!(first.contains("waits for a person's approval"), "{first}");
    let (_, second) = ask(
        &fixture,
        "c6",
        "crane-request watch --flow checkout --type incident --purpose second",
    );
    assert!(second.contains("created by an agent"), "{second}");
    let (_, listed) = envelope(&fixture, &["flow", "subagent", "list", "--all"]);
    let monitor = listed["data"]["watchers"][0].clone();
    assert_eq!(monitor["status"], "PENDING_APPROVAL", "{listed}");
    assert_eq!(monitor["inherited"]["mode"], "read_only");
    assert_eq!(
        monitor["config"]["targets"],
        json!(["flow:checkout"]),
        "{listed}"
    );
    assert!(monitor.get("subtype").is_none(), "{listed}");
    let monitor_id = monitor["watcher_id"].as_str().unwrap().to_string();
    let (code, approved) = envelope(&fixture, &["flow", "subagent", "approve", &monitor_id]);
    assert_eq!(code, Some(0), "{approved}");
    assert_eq!(approved["data"]["watcher"]["status"], "ACTIVE");
    // Approved, it starts its model ladder on the strongest tagged model
    assert_eq!(
        approved["data"]["watcher"]["model"]["level"], "strong",
        "{approved}"
    );
    assert_eq!(
        approved["data"]["watcher"]["model"]["model"], "claude-opus-5-5",
        "{approved}"
    );
    // Subagents have no type any more; a person's may not ask for more than its targets allow
    let typed = fixture.run(&[
        "flow",
        "subagent",
        "add",
        "checkout",
        "--type",
        "incident",
        "--purpose",
        "rca",
    ]);
    assert!(
        text(&typed).contains("no type any more"),
        "{}",
        text(&typed)
    );
    let greedy = fixture.run(&[
        "flow",
        "subagent",
        "add",
        "checkout",
        "--purpose",
        "rca",
        "--config",
        "{\"ceiling\":\"autonomous\",\"targets\":[\"flow:checkout\",\"zone:elsewhere\"],\"models\":[\"ghost\"]}",
    ]);
    assert!(!greedy.status.success());
    for expected in [
        "the lowest ceiling of its flows and zones",
        "zone:elsewhere' is not a flow or zone",
        "model 'ghost' is not in the organization's list",
        "raise their autonomy ceilings",
    ] {
        assert!(
            text(&greedy).contains(expected),
            "{expected}: {}",
            text(&greedy)
        );
    }
    let (code, responder) = envelope(
        &fixture,
        &[
            "flow",
            "subagent",
            "add",
            "checkout",
            "--purpose",
            "rca",
            "--config",
            "{\"branch\":\"incident/checkout\",\"parameters\":{\"jira_issue\":\"PAY-1\"},\"quiet_days\":3}",
        ],
    );
    assert_eq!(code, Some(0), "{responder}");
    let responder_id = responder["data"]["watcher"]["watcher_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, _) = envelope(&fixture, &["flow", "subagent", "approve", &responder_id]);
    assert_eq!(code, Some(0));
    let (_, watchers) = envelope(&fixture, &["flow", "watch", "list"]);
    assert_eq!(
        watchers["data"]["watchers"].as_array().unwrap().len(),
        2,
        "{watchers}"
    );
    // It travels: it also works on the payments zone (after approval), then leaves the flow
    let (code, travel) = envelope(
        &fixture,
        &[
            "flow",
            "subagent",
            "travel",
            &responder_id,
            "--to",
            "zone:payments",
        ],
    );
    assert_eq!(code, Some(0), "{travel}");
    assert_eq!(
        travel["data"]["watcher"]["pending"]["kind"], "travel",
        "{travel}"
    );
    assert_eq!(
        travel["data"]["watcher"]["config"]["targets"],
        json!(["flow:checkout"]),
        "nothing changes before approval"
    );
    envelope(&fixture, &["flow", "subagent", "approve", &responder_id]);
    let (_, moved) = envelope(
        &fixture,
        &[
            "flow",
            "subagent",
            "travel",
            &responder_id,
            "--from",
            "flow:checkout",
        ],
    );
    assert_eq!(
        moved["data"]["watcher"]["pending"]["config"]["targets"],
        json!(["zone:payments"]),
        "{moved}"
    );
    let (_, rejected) = envelope(&fixture, &["flow", "subagent", "reject", &responder_id]);
    assert_eq!(
        rejected["data"]["watcher"]["config"]["targets"],
        json!(["flow:checkout", "zone:payments"]),
        "a rejected travel keeps where it was: {rejected}"
    );
    let unknown = fixture.run(&[
        "flow",
        "subagent",
        "travel",
        &responder_id,
        "--to",
        "zone:nowhere",
    ]);
    assert!(
        text(&unknown).contains("zone:nowhere"),
        "{}",
        text(&unknown)
    );
    let (_, on_checkout) = envelope(
        &fixture,
        &["flow", "subagent", "list", "--flow", "checkout"],
    );
    assert_eq!(
        on_checkout["data"]["watchers"].as_array().unwrap().len(),
        2,
        "{on_checkout}"
    );
    // A model's one tag changes; untagged, it is no longer chosen
    let (code, tagged) = envelope(
        &fixture,
        &["flow", "models", "tag", "claude-opus-5-5", "light"],
    );
    assert_eq!(code, Some(0), "{tagged}");
    let (_, models) = envelope(&fixture, &["flow", "models"]);
    assert_eq!(models["data"]["models"][0]["tag"], "light", "{models}");
    assert!(
        fixture
            .run(&[
                "flow",
                "models",
                "add",
                "--provider",
                "x",
                "--model",
                "y",
                "--tier",
                "fast"
            ])
            .status
            .code()
            != Some(0)
    );
    // A person triggers one by hand, reaching beyond the flow for that run only
    let (code, ran) = envelope(
        &fixture,
        &[
            "flow",
            "subagent",
            "trigger",
            &responder_id,
            "--reason",
            "drill",
            "--beyond",
            "zone:ledger",
        ],
    );
    assert_eq!(code, Some(0), "{ran}");
    assert_eq!(ran["data"]["run"]["beyond"][0], "zone:ledger");
    // Test scenarios come from the flow's knowledge, and a reviewed set is saved with the repository
    let (code, drafted) = envelope(&fixture, &["flow", "scenarios", "generate", "checkout"]);
    assert_eq!(code, Some(0), "{drafted}");
    let mut drafts = drafted["data"]["scenarios"].as_array().unwrap().clone();
    assert!(
        drafts.iter().any(|scenario| scenario["type"] == "smoke"),
        "{drafted}"
    );
    drafts[0]["accepted"] = json!(true);
    fixture.write("reviewed.json", &json!({"scenarios": drafts}).to_string());
    let reviewed = fixture
        .work
        .join("reviewed.json")
        .to_string_lossy()
        .to_string();
    let (code, saved) = envelope(
        &fixture,
        &["flow", "scenarios", "save", "checkout", "--file", &reviewed],
    );
    assert_eq!(code, Some(0), "{saved}");
    assert!(fixture
        .work
        .join(".crane/scenarios/checkout.json")
        .is_file());
    // Only a person raises the limit
    let (code, _) = envelope(&fixture, &["flow", "limit", "--session", "3"]);
    assert_eq!(code, Some(0));

    // The approved trace drifts after the code changed: a watcher raises one incident
    fixture.write(
        "app/log.py",
        "def audit(order):\n    return store(order)\n\ndef store(order):\n    return None\n",
    );
    // (a background sync a command started may run the watchers first; either raises it once)
    envelope(&fixture, &["flow", "watch", "run"]);
    let (_, again) = envelope(&fixture, &["flow", "watch", "run"]);
    assert!(
        again["data"]["incidents"].as_array().unwrap().is_empty(),
        "an incident is raised once while it fires"
    );
    let (_, raised) = envelope(&fixture, &["flow", "incidents"]);
    let drift = raised["data"]["incidents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|incident| incident["code"] == "TRACE_DRIFT")
        .count();
    assert_eq!(drift, 1, "{raised}");
    // The parent session hears about it with its next tool call
    let output = fixture.hook(
        "claude",
        "pre-tool-use",
        &json!({"session_id": "f1", "tool_use_id": "c8", "cwd": fixture.work.to_string_lossy(), "tool_name": "Read", "tool_input": {"file_path": fixture.work.join("app/pay.py").to_string_lossy()}}),
    );
    assert!(
        text(&output).contains("TRACE_DRIFT")
            || text(&output).contains("call graph of checkout changed"),
        "{}",
        text(&output)
    );

    // Agents still may not run Crane itself
    assert!(!fixture.as_agent(&["flow", "list"]).status.success());
    // A changed knowledge file fails verification
    let path = fixture.work.join(".crane/flows.json");
    let tampered = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\"P0\"", "\"P3\"");
    std::fs::write(&path, tampered).unwrap();
    assert!(text(&fixture.run(&["validate"])).contains("flows.json"));
}

/** Run crane with JSON output, with its temporary folder inside the fixture (where the test
 * worktrees are made)
 * Input
    - fixture: &Fixture - repository
    - args: &[&str] - arguments after "crane"
 * Output
    - (Option<i32>, Value, String) exit code, the JSON envelope (Null when none), and all output
*/
fn in_temp(fixture: &Fixture, args: &[&str]) -> (Option<i32>, Value, String) {
    let temp = fixture.root.path().join("tmp");
    std::fs::create_dir_all(&temp).unwrap();
    let mut full = args.to_vec();
    full.extend(["--format", "json"]);
    let output = fixture
        .command(&full)
        .env("TMPDIR", &temp)
        .env("TEMP", &temp)
        .env("TMP", &temp)
        .output()
        .expect("crane runs");
    let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    (output.status.code(), value, text(&output))
}

/** A shell line that writes a file, as a fake agent would
 * Input
    - path: &str - file (with / separators)
    - line: &str - its one line of content (no quotes or shell characters)
 * Output
    - String
*/
fn writes(path: &str, line: &str) -> String {
    if cfg!(windows) {
        format!("echo {line}> {}", path.replace('/', "\\"))
    } else {
        format!("printf '%s\\n' '{line}' > {path}")
    }
}

/** Accepted scenarios become test code written by an agent in a separate worktree, committed on a
 * new branch and pushed; an agent that changes more than test files gets nothing committed
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn accepted_scenarios_are_written_as_tests_on_a_branch() {
    let fixture = Fixture::ready();
    fixture.write(
        "app/pay.py",
        "def submit(order):\n    return charge(order)\n\ndef charge(order):\n    return order\n",
    );
    fixture.write("tests/test_pay.py", "def test_charge():\n    assert True\n");
    fixture.write(".crane/governance.yaml", "version: 1\nzones:\n  - id: payments\n    description: Payment logic\n    selectors:\n      paths: [\"app/**\"]\n");
    fixture.commit("payment code");
    fixture.ok(&["governance", "sign"]);
    fixture.ok(&[
        "flow",
        "trace",
        "--from",
        "app/pay.py:submit",
        "--flow",
        "checkout",
    ]);
    fixture.ok(&["flow", "approve", "checkout", "--reason", "reviewed"]);

    // Accept the smoke test and save; Crane state not yet committed stops the run
    let (_, drafted) = envelope(&fixture, &["flow", "scenarios", "generate", "checkout"]);
    let mut drafts = drafted["data"]["scenarios"].as_array().unwrap().clone();
    let smoke = drafts
        .iter()
        .position(|scenario| scenario["type"] == "smoke")
        .expect("a smoke scenario");
    drafts[smoke]["accepted"] = json!(true);
    let id = drafts[smoke]["id"].as_str().unwrap().to_string();
    fixture.write("reviewed.json", &json!({"scenarios": drafts}).to_string());
    let reviewed = fixture
        .work
        .join("reviewed.json")
        .to_string_lossy()
        .to_string();
    fixture.ok(&["flow", "scenarios", "save", "checkout", "--file", &reviewed]);
    std::fs::remove_file(fixture.work.join("reviewed.json")).unwrap();
    let agent = writes(
        "tests/test_checkout_smoke.py",
        &format!("# crane-scenario: {id}"),
    );
    let run = [
        "flow",
        "scenarios",
        "implement",
        "checkout",
        "--command",
        agent.as_str(),
    ];
    let (code, _, said) = in_temp(&fixture, &run);
    assert_ne!(code, Some(0), "{said}");
    assert!(said.contains("commit the Crane changes first"), "{said}");

    // Committed but not pushed: the pull request would carry the commit, so it stops too
    git_commit(&fixture, ".crane", "crane state");
    let (code, _, said) = in_temp(&fixture, &run);
    assert_ne!(code, Some(0), "{said}");
    assert!(said.contains("push them first"), "{said}");
    common::git(&fixture.work, &["push", "-q", "origin", "main"]);

    // The agent writes a test file; Crane commits it on a new branch and pushes it. No GitHub
    // integration is connected, so no pull request is claimed
    let (code, done, said) = in_temp(&fixture, &run);
    assert_eq!(code, Some(0), "{said}");
    let data = &done["data"];
    assert_eq!(
        data["files"],
        json!(["tests/test_checkout_smoke.py"]),
        "{done}"
    );
    assert_eq!(data["written"], json!([id]), "{done}");
    assert_eq!(data["status"], "PUSHED", "{done}");
    assert!(data["pull_request"].is_null(), "{done}");
    let branch = data["branch"].as_str().unwrap().to_string();
    assert!(branch.starts_with("crane/tests/checkout-"), "{branch}");
    let remote = common::git(&fixture.remote, &["ls-tree", "-r", "--name-only", &branch]);
    assert!(remote.contains("tests/test_checkout_smoke.py"), "{remote}");
    assert!(
        remote.contains(".crane/scenarios/checkout.json"),
        "{remote}"
    );
    // The person's checkout is untouched, except the scenarios file that records the run
    assert!(!fixture.work.join("tests/test_checkout_smoke.py").exists());
    assert_eq!(
        common::git(&fixture.work, &["branch", "--show-current"]),
        "main"
    );
    let saved: Value =
        serde_json::from_str(&fixture.read(".crane/scenarios/checkout.json")).unwrap();
    let recorded = saved["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|scenario| scenario["id"] == id.as_str())
        .unwrap();
    assert_eq!(
        recorded["implementation"]["branch"],
        branch.as_str(),
        "{saved}"
    );
    assert_eq!(recorded["implementation"]["status"], "PUSHED");
    assert_eq!(
        common::git(&fixture.work, &["worktree", "list"])
            .lines()
            .count(),
        1
    );

    // Written once: the same scenario is not written again
    let (code, _, said) = in_temp(&fixture, &run);
    assert_ne!(code, Some(0), "{said}");
    assert!(
        said.contains("no accepted scenario that is not written yet"),
        "{said}"
    );

    // An agent that changes source code gets nothing committed; the worktree is kept to look at
    let mut drafts = saved["scenarios"].as_array().unwrap().clone();
    let mocked = drafts
        .iter()
        .position(|scenario| scenario["type"] == "mocked")
        .expect("a mocked scenario");
    drafts[mocked]["accepted"] = json!(true);
    fixture.write("reviewed.json", &json!({"scenarios": drafts}).to_string());
    fixture.ok(&["flow", "scenarios", "save", "checkout", "--file", &reviewed]);
    std::fs::remove_file(fixture.work.join("reviewed.json")).unwrap();
    let greedy = writes("app/pay.py", "x = 1");
    let (code, _, said) = in_temp(
        &fixture,
        &[
            "flow",
            "scenarios",
            "implement",
            "checkout",
            "--command",
            &greedy,
        ],
    );
    assert_ne!(code, Some(0), "{said}");
    assert!(said.contains("app/pay.py is not a test file"), "{said}");
    assert!(said.contains("The worktree is kept"), "{said}");
    let worktrees = common::git(&fixture.work, &["worktree", "list", "--porcelain"]);
    assert_eq!(worktrees.matches("worktree ").count(), 2, "{worktrees}");
    let saved = fixture.read(".crane/scenarios/checkout.json");
    assert_eq!(saved.matches("\"implementation\"").count(), 1, "{saved}");
}

/** Commit one path of the fixture's checkout
 * Input
    - fixture: &Fixture - repository
    - path: &str - path
    - message: &str - commit message
 * Output
    - None
*/
fn git_commit(fixture: &Fixture, path: &str, message: &str) {
    common::git(&fixture.work, &["add", "--", path]);
    common::git(&fixture.work, &["commit", "-q", "-m", message]);
}
