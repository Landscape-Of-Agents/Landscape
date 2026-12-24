// The governed agent network through the real binary, on the MER-184 merchant fixture with its
// ticket UI (tests/fixtures/anchors/merchant + tests/fixtures/network/ui). The broker runs as its own
// process ('crane network broker') and every agent is a separate 'crane' process authenticated by
// its node credential: an editor changes the ticket UI, asks a disconnected reviewer to inspect the
// exact patch, the broker restarts, the reviewer reconnects and sees the request once, requests one
// revision, the editor resubmits, the reviewer passes it with evidence, and the tester runs the
// approved suite after the gate opens. Around that journey: delivery semantics (duplicates, lost
// acknowledgements, stale leases, quorum votes, expiry, delayed results, crash after an effect),
// security (cross-tenant, unsafe attachments, forged senders, self-escalation, prohibited tool
// calls, delegation beyond scope, revoking a parent while a child is queued), graph execution (loop
// budget exhaustion, fleet leases, cancelling with partial work), and migration and rollback.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{git, text, Fixture};
use serde_json::{json, Value};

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

/** Run crane, expect success, and return the envelope's data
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

/** Run crane, expect a refusal, and return its reason code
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

/** The merchant app with its ticket UI, committed, initialized, and checkpointed
 * Input
    - None
 * Output
    - Fixture
*/
fn merchant() -> Fixture {
    let fixture = Fixture::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    copy_tree(&root.join("tests/fixtures/anchors/merchant"), &fixture.work);
    copy_tree(&root.join("tests/fixtures/network/ui"), &fixture.work);
    fixture.commit("merchant app with the ticket UI");
    fixture.ok(&["repo", "--https", fixture.remote_url().as_str()]);
    fixture.ok(&["init"]);
    fixture.ok(&["checkpoint", "baseline"]);
    // The ticket UI belongs to the TicketEscalation flow (its context is what a reviewer fetches)
    fixture.write(
        ".crane/governance.yaml",
        &fs::read_to_string(root.join("tests/fixtures/network/governance.yaml")).unwrap(),
    );
    fixture.commit("the TicketEscalation flow");
    fixture.ok(&["governance", "sign"]);
    fixture
}

/** Activate the review preset and issue the three credentials
 * Input
    - fixture: &Fixture - repository
    - revisions: &str - bound of the revision loop
 * Output
    - String the active policy version
*/
fn activate(fixture: &Fixture, revisions: &str) -> String {
    data(
        fixture,
        &[
            "network",
            "init",
            "--preset",
            "review",
            "--task",
            "MER-184",
            "--tenant",
            "demo",
            "--suite",
            "crane test .",
            "--write",
            "src/**",
            "--revisions",
            revisions,
        ],
    );
    let version = data(fixture, &["network", "diff"])["policy_version"]
        .as_str()
        .unwrap()
        .to_string();
    data(
        fixture,
        &[
            "network",
            "approve",
            "--confirm",
            &version,
            "--reason",
            "MER-184 review workflow",
        ],
    );
    for node in ["editor", "reviewer", "tester"] {
        data(fixture, &["agent", "credential", node]);
    }
    version
}

/** A broker running in its own process; stopped when dropped
 * Fields
    - child: Child - the process
    - url: String - its address
*/
struct Broker {
    child: Child,
    url: String,
}

impl Broker {
    /** Start a broker for the fixture on a free port
     * Input
        - fixture: &Fixture - repository
     * Output
        - Broker
    */
    fn start(fixture: &Fixture) -> Self {
        Self::start_with(fixture, &[])
    }

    /** Start a broker with extra arguments (TLS, another listen address)
     * Input
        - fixture: &Fixture - repository
        - extra: &[&str] - arguments after the defaults (a later --listen wins)
     * Output
        - Broker
    */
    #[allow(clippy::zombie_processes)] // the returned Broker owns the child; stop and Drop kill and wait
    fn start_with(fixture: &Fixture, extra: &[&str]) -> Self {
        let port_file = fixture
            .root
            .path()
            .join(format!("broker-{}.url", std::process::id()));
        let _ = fs::remove_file(&port_file);
        let mut child = fixture
            .command(
                &[
                    "network",
                    "broker",
                    "--listen",
                    "127.0.0.1:0",
                    "--port-file",
                    port_file.to_str().unwrap(),
                ]
                .iter()
                .chain(extra)
                .copied()
                .collect::<Vec<_>>(),
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the broker starts");
        let started = Instant::now();
        loop {
            if let Ok(url) = fs::read_to_string(&port_file) {
                if !url.trim().is_empty() {
                    return Self {
                        child,
                        url: url.trim().to_string(),
                    };
                }
            }
            if started.elapsed() > Duration::from_secs(20) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the broker did not start");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /** Stop the broker process (a crash: nothing is flushed beyond what was already persisted)
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Broker {
    /** Stop the process
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/** Arguments with the broker's URL appended
 * Input
    - args: &[&'a str] - arguments
    - broker: &'a str - URL
 * Output
    - Vec<&'a str>
*/
fn via<'a>(args: &[&'a str], broker: &'a str) -> Vec<&'a str> {
    let mut full = args.to_vec();
    full.extend(["--broker", broker]);
    full
}

/** Write a change to the ticket UI, commit it, and save its patch
 * Input
    - fixture: &Fixture - repository
    - label: &str - what the change shows
    - name: &str - patch file name
 * Output
    - (String, PathBuf) the revision and the patch file
*/
fn change_ui(fixture: &Fixture, label: &str, name: &str) -> (String, PathBuf) {
    let path = "src/ui/TicketCard.tsx";
    let content = fixture.read(path).replace(
        "<button disabled={!eligible}>",
        &format!("<p className=\"sla\">{label}</p>\n      <button disabled={{!eligible}}>"),
    );
    fixture.write(path, &content);
    let patch = git(&fixture.work, &["diff", "--", path]);
    fixture.commit(label);
    let revision = git(&fixture.work, &["rev-parse", "--short", "HEAD"]);
    let file = fixture.root.path().join(name);
    fs::write(&file, patch + "\n").unwrap();
    (revision, file)
}

/** Ask the hook as the agent bound to a node would before a tool call
 * Input
    - fixture: &Fixture - repository
    - node: &str - bound node
    - session: &str - session id
    - tool: &str - tool name
    - input: Value - tool input
 * Output
    - String combined output
*/
fn node_hook(fixture: &Fixture, node: &str, session: &str, tool: &str, input: Value) -> String {
    use std::io::Write;
    let payload = json!({"session_id": session, "tool_use_id": format!("{session}-{tool}"), "cwd": fixture.work.to_string_lossy(), "tool_name": tool, "tool_input": input});
    let mut child = fixture
        .command(&[
            "agent",
            "hook",
            "--event",
            "pre-tool-use",
            "--profile",
            "claude",
        ])
        .env("CLAUDECODE", "1")
        .env("CRANE_NETWORK_NODE", node)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    text(&child.wait_with_output().unwrap())
}

/** The MER-184 journey across separate processes: disconnect, broker restart, reconnect, one
 * revision, resubmission, gate, approved suite, and the operator's view of the whole handoff
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn review_workflow_runs_across_processes_and_survives_a_broker_restart() {
    let fixture = merchant();
    // Not enabled yet: every surface behaves as before
    assert_eq!(
        data(&fixture, &["network", "show"])["enabled"],
        json!(false)
    );
    let policy = activate(&fixture, "2");
    let agents = data(&fixture, &["agent", "list"]);
    assert_eq!(agents["agents"].as_array().unwrap().len(), 3);
    assert!(agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["presence"] == json!("unknown")));

    let broker = Broker::start(&fixture);
    let url = broker.url.clone();
    // The editor changes the merchant ticket UI and asks the (never connected) reviewer to inspect
    let (revision_1, patch_1) = change_ui(
        &fixture,
        "SLA clock starts when the ticket is created",
        "patch-1.diff",
    );
    let sent = data(
        &fixture,
        &via(
            &[
                "message",
                "send",
                "--as",
                "editor",
                "--to",
                "reviewer",
                "--kind",
                "inspection.request",
                "--revision",
                &revision_1,
                "--patch",
                patch_1.to_str().unwrap(),
                "--question",
                "Does the UI preserve the escalation eligibility rule?",
                "--thread",
                "review-7",
                "--key",
                "run-91:reviewer:patch-1",
            ],
            &url,
        ),
    );
    assert_eq!(sent["state"], json!("WAITING_FOR_AGENT"), "{sent:#}");
    let request_1 = sent["message"]["message_id"].as_str().unwrap().to_string();
    let run = sent["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(sent["message"]["policy_version"], json!(policy));
    assert_eq!(sent["message"]["from"], json!("editor"));
    let digest_1 = sent["message"]["subject"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    // A duplicate send (the same key, a lost answer) returns the stored message and spends no hop
    let again = data(
        &fixture,
        &via(
            &[
                "message",
                "send",
                "--as",
                "editor",
                "--to",
                "reviewer",
                "--kind",
                "inspection.request",
                "--revision",
                &revision_1,
                "--patch",
                patch_1.to_str().unwrap(),
                "--question",
                "Does the UI preserve the escalation eligibility rule?",
                "--thread",
                "review-7",
                "--key",
                "run-91:reviewer:patch-1",
            ],
            &url,
        ),
    );
    assert_eq!(again["duplicate"], json!(true));
    // The tester is held by the gate until the reviewer passes the current revision
    assert_eq!(
        refusal(
            &fixture,
            &via(
                &[
                    "message",
                    "send",
                    "--as",
                    "editor",
                    "--to",
                    "tester",
                    "--kind",
                    "work.request",
                    "--run",
                    &run,
                    "--revision",
                    &revision_1,
                    "--summary",
                    "run the suite"
                ],
                &url
            )
        ),
        "DEPENDENCY_NOT_READY"
    );

    // The broker crashes and restarts; the persisted request is still there, once
    broker.stop();
    let broker = Broker::start(&fixture);
    let url = broker.url.clone();
    let inbox = data(&fixture, &via(&["inbox", "--as", "reviewer"], &url));
    assert_eq!(inbox["delivered"].as_array().unwrap().len(), 1, "{inbox:#}");
    assert_eq!(inbox["open"].as_array().unwrap().len(), 1);
    let again = data(&fixture, &via(&["inbox", "--as", "reviewer"], &url));
    assert_eq!(
        again["delivered"].as_array().unwrap().len(),
        0,
        "no redelivery before the backoff"
    );
    assert_eq!(
        again["open"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["message_id"] == json!(request_1))
            .count(),
        1
    );
    data(
        &fixture,
        &via(&["message", "ack", &request_1, "--as", "reviewer"], &url),
    );
    let lease = data(
        &fixture,
        &via(&["message", "accept", &request_1, "--as", "reviewer"], &url),
    )["lease"]["generation"]
        .to_string();
    // The reviewer may read the exact patch …
    let artifact = data(
        &fixture,
        &via(
            &["message", "artifact", "patch-1", "--as", "reviewer"],
            &url,
        ),
    );
    assert!(artifact["content"]
        .as_str()
        .unwrap()
        .contains("SLA clock starts"));
    // … but its hooks refuse an edit of the checkout, whatever the messages said
    let edit = node_hook(
        &fixture,
        "reviewer",
        "rev-session",
        "Edit",
        json!({"file_path": fixture.work.join("src/ui/TicketCard.tsx").to_string_lossy(), "old_string": "Escalate", "new_string": "Escalate now"}),
    );
    assert!(edit.contains("may read but not edit"), "{edit}");
    let read = node_hook(
        &fixture,
        "reviewer",
        "rev-session",
        "Read",
        json!({"file_path": fixture.work.join("src/ui/TicketCard.tsx").to_string_lossy()}),
    );
    assert!(
        !read.contains("may read but not edit") && !read.contains("NETWORK_"),
        "{read}"
    );
    // A result without the reviewed digest is rejected with a correction
    assert_eq!(
        refusal(
            &fixture,
            &via(
                &[
                    "message",
                    "reply",
                    &request_1,
                    "--as",
                    "reviewer",
                    "--kind",
                    "inspection.result",
                    "--verdict",
                    "changes_requested",
                    "--finding",
                    "The label claims creation time but shows no clock",
                    "--lease",
                    &lease
                ],
                &url
            )
        ),
        "RESULT_DIGEST_MISSING"
    );
    let returned = data(
        &fixture,
        &via(
            &[
                "message",
                "reply",
                &request_1,
                "--as",
                "reviewer",
                "--kind",
                "inspection.result",
                "--verdict",
                "changes_requested",
                "--digest",
                &digest_1,
                "--finding",
                "Show the SLA deadline computed from createdAt",
                "--lease",
                &lease,
            ],
            &url,
        ),
    );
    assert_eq!(returned["verdict"], json!("changes_requested"));

    // The editor gets the finding; resubmitting the same patch is no progress
    let editor_inbox = data(&fixture, &via(&["inbox", "--as", "editor"], &url));
    assert!(editor_inbox["open"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["payload"]["verdict"] == json!("changes_requested")));
    assert_eq!(
        refusal(
            &fixture,
            &via(
                &[
                    "message",
                    "send",
                    "--as",
                    "editor",
                    "--to",
                    "reviewer",
                    "--kind",
                    "inspection.request",
                    "--run",
                    &run,
                    "--thread",
                    "review-7",
                    "--revision",
                    &revision_1,
                    "--patch",
                    patch_1.to_str().unwrap(),
                    "--key",
                    "run-91:reviewer:patch-1b"
                ],
                &url
            )
        ),
        "LOOP_NO_PROGRESS"
    );
    let (revision_2, patch_2) = change_ui(
        &fixture,
        "SLA deadline = createdAt + policy minutes",
        "patch-2.diff",
    );
    let resent = data(
        &fixture,
        &via(
            &[
                "message",
                "send",
                "--as",
                "editor",
                "--to",
                "reviewer",
                "--kind",
                "inspection.request",
                "--run",
                &run,
                "--thread",
                "review-7",
                "--causation",
                returned["message_id"].as_str().unwrap(),
                "--revision",
                &revision_2,
                "--patch",
                patch_2.to_str().unwrap(),
                "--question",
                "Does the UI preserve the escalation eligibility rule?",
                "--key",
                "run-91:reviewer:patch-2",
            ],
            &url,
        ),
    );
    let request_2 = resent["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let digest_2 = resent["message"]["subject"]["digest"]
        .as_str()
        .unwrap()
        .to_string();

    // The reviewer passes revision 2, but only with the Flow context actually fetched
    data(&fixture, &via(&["inbox", "--as", "reviewer"], &url));
    let lease = data(
        &fixture,
        &via(&["message", "accept", &request_2, "--as", "reviewer"], &url),
    )["lease"]["generation"]
        .to_string();
    data(
        &fixture,
        &via(
            &["message", "artifact", "patch-2", "--as", "reviewer"],
            &url,
        ),
    );
    assert_eq!(
        refusal(
            &fixture,
            &via(
                &[
                    "message",
                    "reply",
                    &request_2,
                    "--as",
                    "reviewer",
                    "--kind",
                    "inspection.result",
                    "--verdict",
                    "pass",
                    "--digest",
                    &digest_2,
                    "--evidence",
                    "flow_context",
                    "--lease",
                    &lease
                ],
                &url
            )
        ),
        "RESULT_EVIDENCE_MISSING"
    );
    data(
        &fixture,
        &via(
            &["message", "context", &request_2, "--as", "reviewer"],
            &url,
        ),
    );
    let passed = data(
        &fixture,
        &via(
            &[
                "message",
                "reply",
                &request_2,
                "--as",
                "reviewer",
                "--kind",
                "inspection.result",
                "--verdict",
                "pass",
                "--digest",
                &digest_2,
                "--evidence",
                "flow_context",
                "--lease",
                &lease,
            ],
            &url,
        ),
    );
    assert_eq!(passed["assessment"], json!("COMPLIANT"));

    // The gate opens: the editor hands the approved revision to the tester
    let work = data(
        &fixture,
        &via(
            &[
                "message",
                "send",
                "--as",
                "editor",
                "--to",
                "tester",
                "--kind",
                "work.request",
                "--run",
                &run,
                "--thread",
                "review-7",
                "--revision",
                &revision_2,
                "--artifact",
                "patch-2",
                "--summary",
                "Run the approved suite on the reviewed revision",
            ],
            &url,
        ),
    );
    let work_id = work["message"]["message_id"].as_str().unwrap().to_string();
    let tester_inbox = data(&fixture, &via(&["inbox", "--as", "tester"], &url));
    let kinds = tester_inbox["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["kind"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(
        kinds.contains(&"dependency.ready".to_string())
            && kinds.contains(&"work.request".to_string()),
        "{kinds:?}"
    );
    let lease = data(
        &fixture,
        &via(&["message", "accept", &work_id, "--as", "tester"], &url),
    )["lease"]["generation"]
        .to_string();
    data(
        &fixture,
        &via(
            &[
                "message", "effect", &work_id, "begin", "suite", "--as", "tester", "--lease",
                &lease,
            ],
            &url,
        ),
    );
    let suite = fixture.run(&["test", "."]);
    let exit = suite.status.code().unwrap_or(-1).to_string();
    data(
        &fixture,
        &via(
            &[
                "message",
                "effect",
                &work_id,
                "done",
                "suite",
                "--as",
                "tester",
                "--lease",
                &lease,
                "--evidence",
                &format!("exit {exit}"),
            ],
            &url,
        ),
    );
    assert_eq!(exit, "0", "the approved suite passes: {}", text(&suite));
    let completed = data(
        &fixture,
        &via(
            &[
                "message",
                "reply",
                &work_id,
                "--as",
                "tester",
                "--kind",
                "completion",
                "--command",
                "crane test .",
                "--exit-code",
                &exit,
                "--evidence",
                "suite",
                "--lease",
                &lease,
            ],
            &url,
        ),
    );
    assert_eq!(completed["verdict"], json!("pass"));

    // The operator sees the complete handoff, and why the reviewer could read but not edit
    let inspect = data(&fixture, &["run", "inspect", &run]);
    assert_eq!(inspect["run"]["state"], json!("COMPLETED"));
    let handoff = inspect["handoff"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            format!(
                "{}>{}:{}",
                step["from"].as_str().unwrap(),
                step["to"].as_str().unwrap(),
                step["kind"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(handoff[0], "editor>reviewer:inspection.request");
    assert!(
        handoff.contains(&"reviewer>editor:inspection.result".to_string())
            && handoff.contains(&"tester>editor:completion".to_string()),
        "{handoff:?}"
    );
    let decisions = inspect["decisions"].as_array().unwrap();
    assert!(decisions
        .iter()
        .any(|decision| decision["node"] == json!("reviewer")
            && decision["operation"] == json!("artifact.read")
            && decision["decision"] == json!("ALLOW")));
    assert!(
        decisions
            .iter()
            .any(|decision| decision["node"] == json!("reviewer")
                && decision["operation"] == json!("tool.write")
                && decision["decision"] == json!("DENY")
                && decision["reasons"][0] == json!("NETWORK_ROLE_READ_ONLY")),
        "{decisions:#?}"
    );
    assert_eq!(inspect["chain"]["ok"], json!(true));
    assert_eq!(inspect["loops"][0]["used"], json!(1));
    // The text view and the JSON describe the same result
    let text_view = fixture.ok(&["run", "inspect", &run]);
    for step in inspect["handoff"].as_array().unwrap() {
        assert!(
            text_view.contains(step["message_id"].as_str().unwrap()),
            "{text_view}"
        );
    }
    assert!(text_view.contains("NETWORK_ROLE_READ_ONLY"));
    let status = data(&fixture, &["network", "show"]);
    assert_eq!(status["policy_version"], json!(policy));
    drop(broker);
}

/** Delivery semantics: lost acknowledgement, stale lease, expiry, a delayed result for an obsolete
 * revision, reused keys, and a crash after an external effect that is reconciled before any retry
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn delivery_is_at_least_once_and_every_odd_outcome_is_explained() {
    let fixture = merchant();
    activate(&fixture, "2");
    let (revision_1, patch_1) = change_ui(&fixture, "first", "p1.diff");
    let sent = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            &revision_1,
            "--patch",
            patch_1.to_str().unwrap(),
            "--key",
            "k1",
        ],
    );
    let request = sent["message"]["message_id"].as_str().unwrap().to_string();
    let run = sent["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    // A reused key with different content is refused
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "send",
                "--as",
                "editor",
                "--to",
                "reviewer",
                "--kind",
                "inspection.request",
                "--revision",
                &revision_1,
                "--patch",
                patch_1.to_str().unwrap(),
                "--question",
                "other",
                "--key",
                "k1"
            ]
        ),
        "IDEMPOTENCY_CONFLICT"
    );
    // Lost acknowledgement: delivered, not acknowledged, delivered again after the backoff
    let first = data(&fixture, &["inbox", "--as", "reviewer"]);
    assert_eq!(first["delivered"].as_array().unwrap().len(), 1);
    std::thread::sleep(Duration::from_millis(2200));
    let second = data(&fixture, &["inbox", "--as", "reviewer"]);
    assert_eq!(
        second["delivered"][0]["redelivery"],
        json!(true),
        "{second:#}"
    );
    assert_eq!(
        second["open"].as_array().unwrap().len(),
        1,
        "still one actionable item"
    );
    // Stale lease: a new credential fences off the lease taken under the old one
    let lease = data(
        &fixture,
        &["message", "accept", &request, "--as", "reviewer"],
    )["lease"]["generation"]
        .to_string();
    data(
        &fixture,
        &[
            "message",
            "effect",
            &request,
            "begin",
            "comment-on-pr",
            "--as",
            "reviewer",
            "--lease",
            &lease,
        ],
    );
    data(&fixture, &["agent", "credential", "reviewer"]);
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "reply",
                &request,
                "--as",
                "reviewer",
                "--kind",
                "inspection.result",
                "--verdict",
                "fail",
                "--lease",
                &lease
            ]
        ),
        "STALE_LEASE"
    );
    // Crash after an external effect: the outcome is unknown, so it is reconciled before any retry
    let accepted = data(
        &fixture,
        &["message", "accept", &request, "--as", "reviewer"],
    );
    assert_eq!(accepted["reconcile"], json!(["comment-on-pr"]));
    let lease = accepted["lease"]["generation"].to_string();
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "effect",
                &request,
                "begin",
                "comment-on-pr",
                "--as",
                "reviewer",
                "--lease",
                &lease
            ]
        ),
        "RECONCILE_REQUIRED"
    );
    data(
        &fixture,
        &[
            "message",
            "effect",
            &request,
            "reconcile",
            "comment-on-pr",
            "--as",
            "reviewer",
            "--lease",
            &lease,
            "--happened",
            "yes",
        ],
    );
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "effect",
                &request,
                "begin",
                "comment-on-pr",
                "--as",
                "reviewer",
                "--lease",
                &lease
            ]
        ),
        "ALREADY_DONE"
    );
    // A delayed result for an obsolete revision stays visible as superseded and opens no gate
    data(
        &fixture,
        &["message", "artifact", "patch-1", "--as", "reviewer"],
    );
    data(
        &fixture,
        &["message", "context", &request, "--as", "reviewer"],
    );
    let (revision_2, patch_2) = change_ui(&fixture, "second", "p2.diff");
    data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--run",
            &run,
            "--revision",
            &revision_2,
            "--patch",
            patch_2.to_str().unwrap(),
            "--key",
            "k2",
        ],
    );
    let digest = sent["message"]["subject"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, late) = envelope(
        &fixture,
        &[
            "message",
            "reply",
            &request,
            "--as",
            "reviewer",
            "--kind",
            "inspection.result",
            "--verdict",
            "pass",
            "--digest",
            &digest,
            "--evidence",
            "flow_context",
            "--lease",
            &lease,
        ],
    );
    assert_eq!(code, Some(3), "{late:#}");
    assert_eq!(
        late["reason_codes"][0],
        json!("RESULT_SUPERSEDED"),
        "{late:#}"
    );
    let inspect = data(&fixture, &["run", "inspect", &run]);
    assert_eq!(inspect["gates"][0]["satisfied"], json!(false));
    assert!(inspect["handoff"]
        .as_array()
        .unwrap()
        .iter()
        .any(|step| step["message_id"] == json!(request) && step["state"] == json!("SUPERSEDED")));
    // Expiry: a message nobody handles before its lifetime ends is dead-lettered with a reason
    data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "context",
            "--run",
            &run,
            "--summary",
            "background",
            "--ttl",
            "1",
            "--key",
            "k3",
        ],
    );
    std::thread::sleep(Duration::from_millis(1500));
    let dead = data(&fixture, &["network", "dead-letters"]);
    assert!(
        dead["dead_letters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["reason"] == json!("TTL_EXPIRED")),
        "{dead:#}"
    );
}

/** Security: identity from credentials, tenant scope, unsafe content, self-escalation, prohibited
 * tool calls, delegation beyond scope, and revoking a parent while its child's work is queued
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn forged_unsafe_and_escalating_requests_are_refused() {
    let fixture = merchant();
    activate(&fixture, "2");
    let (revision, patch) = change_ui(&fixture, "first", "p.diff");
    let send = |extra: &[&str]| {
        let mut args = vec![
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            revision.as_str(),
            "--patch",
            patch.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        refusal(&fixture, &args)
    };
    assert_eq!(send(&["--tenant", "acme", "--key", "x1"]), "CROSS_TENANT");
    let mut args = vec![
        "message",
        "send",
        "--as",
        "editor",
        "--to",
        "acme/merchant/reviewer",
        "--kind",
        "inspection.request",
        "--revision",
        revision.as_str(),
        "--patch",
        patch.to_str().unwrap(),
        "--key",
        "x2",
    ];
    assert_eq!(refusal(&fixture, &args), "CROSS_TENANT");
    let secret = fixture.root.path().join("secret.diff");
    fs::write(&secret, "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n").unwrap();
    args = vec![
        "message",
        "send",
        "--as",
        "editor",
        "--to",
        "reviewer",
        "--kind",
        "inspection.request",
        "--revision",
        revision.as_str(),
        "--patch",
        secret.to_str().unwrap(),
        "--key",
        "x3",
    ];
    assert_eq!(refusal(&fixture, &args), "UNSAFE_ATTACHMENT");
    assert_eq!(
        send(&[
            "--payload",
            "{\"transcript\": \"everything\"}",
            "--key",
            "x4"
        ]),
        "FORBIDDEN_FIELD"
    );
    // A forged sender: the reviewer's credential sending "as the editor" is still the reviewer
    let forged = refusal(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "reviewer",
            "--from",
            "editor",
            "--to",
            "tester",
            "--kind",
            "work.request",
            "--revision",
            &revision,
            "--key",
            "x5",
        ],
    );
    assert_eq!(forged, "OPERATION_NOT_ALLOWED");
    // Self-escalation: a node's credential cannot run administrative controls
    let output = fixture.as_agent(&["agent", "pause", "reviewer", "--reason", "mine now"]);
    assert!(
        !output.status.success() && text(&output).contains("cannot be executed by an AI agent")
    );
    let output = fixture.as_agent(&[
        "network",
        "approve",
        "--confirm",
        "net-x",
        "--reason",
        "self",
    ]);
    assert!(!output.status.success());
    // A prohibited tool call: the tester may run only its approved commands
    let bash = node_hook(
        &fixture,
        "tester",
        "tester-session",
        "Bash",
        json!({"command": "rm -rf src"}),
    );
    assert!(
        bash.contains("may run only its approved commands"),
        "{bash}"
    );
    let allowed = node_hook(
        &fixture,
        "tester",
        "tester-session",
        "Bash",
        json!({"command": "crane test ."}),
    );
    assert!(
        !allowed.contains("may run only its approved commands"),
        "{allowed}"
    );
    // Without a binding the hooks behave exactly as before
    let unbound = fixture.hook("claude", "pre-tool-use", &json!({"session_id": "plain", "tool_use_id": "p1", "cwd": fixture.work.to_string_lossy(), "tool_name": "Read", "tool_input": {"file_path": fixture.work.join("src/ui/TicketCard.tsx").to_string_lossy()}}));
    assert!(!text(&unbound).contains("NETWORK_"));

    // Delegation: a helper delegated by the editor gets a subset; a grant beyond it is refused, and
    // revoking the editor cancels the helper's queued work and revokes the helper
    let mut topology: Value = serde_json::from_str(&fixture.read(".crane/network.json")).unwrap();
    let mut topology = topology["topology"].take();
    let mut helper = topology["nodes"][0].clone();
    helper["id"] = json!("helper");
    helper["role"] = json!("helper");
    helper["parent"] = json!("editor");
    helper["operations"] = json!(["artifact.read", "work.accept", "work.report"]);
    helper["write_scopes"] = json!([]);
    helper["subscribes"] = json!(["work.request"]);
    topology["nodes"][0]["delegation_ceiling"] =
        json!(["artifact.read", "work.accept", "work.report"]);
    topology["nodes"].as_array_mut().unwrap().push(helper);
    topology["edges"].as_array_mut().unwrap().push(json!({"id": "e-help", "from": "editor", "to": "helper", "intent": "Delegate reading", "kinds": ["work.request"]}));
    fixture.write(
        ".crane/drafts/network.json",
        &serde_json::to_string_pretty(&topology).unwrap(),
    );
    let version = data(&fixture, &["network", "diff"])["policy_version"]
        .as_str()
        .unwrap()
        .to_string();
    data(
        &fixture,
        &[
            "network",
            "approve",
            "--confirm",
            &version,
            "--reason",
            "add a delegated helper",
        ],
    );
    data(&fixture, &["agent", "credential", "helper"]);
    let beyond = refusal(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "helper",
            "--kind",
            "work.request",
            "--revision",
            &revision,
            "--payload",
            "{\"grant\": {\"operations\": [\"checkout.write\"]}}",
            "--key",
            "d1",
        ],
    );
    assert_eq!(beyond, "RECIPIENT_NOT_AUTHORIZED");
    let queued = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "helper",
            "--kind",
            "work.request",
            "--revision",
            &revision,
            "--payload",
            "{\"grant\": {\"operations\": [\"artifact.read\"]}}",
            "--key",
            "d2",
        ],
    );
    let queued_id = queued["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, scope) = envelope(
        &fixture,
        &[
            "agent",
            "revoke",
            "editor",
            "--reason",
            "compromised session",
        ],
    );
    assert_eq!(
        code,
        Some(4),
        "revocation scope is confirmed first: {scope:#}"
    );
    assert_eq!(scope["data"]["scope"]["nodes"], json!(["editor", "helper"]));
    data(
        &fixture,
        &[
            "agent",
            "revoke",
            "editor",
            "--reason",
            "compromised session",
            "--yes",
        ],
    );
    assert_eq!(
        refusal(&fixture, &["inbox", "--as", "helper"]),
        "UNAUTHENTICATED"
    );
    let inbox = data(&fixture, &["inbox", "helper", "--all"]);
    let item = inbox["open"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["message_id"] == json!(queued_id))
        .cloned()
        .unwrap();
    assert_eq!(item["state"], json!("CANCELLED"));
    assert!(item["reason"]
        .as_str()
        .unwrap()
        .starts_with("PARENT_REVOKED"));
    // A heartbeat never reactivates a revoked node; a new credential needs an explicit reinstatement
    assert_eq!(
        refusal(&fixture, &["message", "heartbeat", "--as", "editor"]),
        "UNAUTHENTICATED"
    );
    assert_eq!(
        refusal(&fixture, &["agent", "credential", "editor"]),
        "REVOKED_FINAL"
    );
    data(&fixture, &["agent", "credential", "editor", "--reinstate"]);
}

/** Graph execution: a bounded loop stops at its budget, a fleet request is leased by one member, a
 * quorum counts distinct nodes (a duplicate vote once), and cancelling keeps completed evidence
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn loops_fleets_quorums_and_cancellation_follow_the_graph() {
    let fixture = merchant();
    activate(&fixture, "1");
    let (revision_1, patch_1) = change_ui(&fixture, "first", "p1.diff");
    let sent = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            &revision_1,
            "--patch",
            patch_1.to_str().unwrap(),
            "--key",
            "l1",
        ],
    );
    let run = sent["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let review = |request: &str, digest: &str, verdict: &str| -> (Option<i32>, Value) {
        data(&fixture, &["inbox", "--as", "reviewer"]);
        let lease = data(
            &fixture,
            &["message", "accept", request, "--as", "reviewer"],
        )["lease"]["generation"]
            .to_string();
        let reference = data(&fixture, &["inbox", "reviewer", "--all"])["open"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["message_id"] == json!(request))
            .unwrap()["subject"]["artifact_ref"]
            .as_str()
            .unwrap()
            .to_string();
        data(
            &fixture,
            &["message", "artifact", &reference, "--as", "reviewer"],
        );
        envelope(
            &fixture,
            &[
                "message",
                "reply",
                request,
                "--as",
                "reviewer",
                "--kind",
                "inspection.result",
                "--verdict",
                verdict,
                "--digest",
                digest,
                "--finding",
                "needs work",
                "--lease",
                &lease,
            ],
        )
    };
    let digest_1 = sent["message"]["subject"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, _) = review(
        sent["message"]["message_id"].as_str().unwrap(),
        &digest_1,
        "changes_requested",
    );
    assert_eq!(code, Some(0));
    let (revision_2, patch_2) = change_ui(&fixture, "second", "p2.diff");
    let resent = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--run",
            &run,
            "--revision",
            &revision_2,
            "--patch",
            patch_2.to_str().unwrap(),
            "--key",
            "l2",
        ],
    );
    let (code, stopped) = review(
        resent["message"]["message_id"].as_str().unwrap(),
        resent["message"]["subject"]["digest"].as_str().unwrap(),
        "changes_requested",
    );
    assert_ne!(code, Some(0));
    assert_eq!(stopped["reason_codes"][0], json!("LOOP_BUDGET_EXHAUSTED"));
    let inspect = data(&fixture, &["run", "inspect", &run]);
    assert_eq!(inspect["run"]["state"], json!("BUDGET_EXHAUSTED"));
    assert_eq!(
        inspect["run"]["evidence"].as_array().unwrap().len(),
        1,
        "the completed review is kept"
    );

    // A fleet of reviewers with a quorum of two distinct passes in front of the tester
    let mut topology: Value = serde_json::from_str(&fixture.read(".crane/network.json")).unwrap();
    let mut topology = topology["topology"].take();
    let reviewer = topology["nodes"][1].clone();
    let mut nodes = vec![topology["nodes"][0].clone(), topology["nodes"][2].clone()];
    for id in ["rev-a", "rev-b"] {
        let mut member = reviewer.clone();
        member["id"] = json!(id);
        member["result_evidence"] = json!([]);
        nodes.push(member);
    }
    topology["nodes"] = json!(nodes);
    topology["fleets"] = json!([{"id": "reviewers", "members": ["rev-a", "rev-b"]}]);
    topology["edges"] = json!([
        {"id": "e-fleet", "from": "editor", "to": "fleet:reviewers", "intent": "Any reviewer takes it", "kinds": ["inspection.request"]},
        {"id": "e-a", "from": "editor", "to": "rev-a", "intent": "Ask rev-a", "kinds": ["inspection.request"]},
        {"id": "e-b", "from": "editor", "to": "rev-b", "intent": "Ask rev-b", "kinds": ["inspection.request"]},
        {"id": "e-ra", "from": "rev-a", "to": "editor", "intent": "Finding", "kinds": ["inspection.result"], "bound": {"max_iterations": 3, "counts_verdict": "changes_requested", "progress": "new_revision", "deadline_seconds": 3600, "exit": "stop_run"}},
        {"id": "e-rb", "from": "rev-b", "to": "editor", "intent": "Finding", "kinds": ["inspection.result"], "bound": {"max_iterations": 3, "counts_verdict": "changes_requested", "progress": "new_revision", "deadline_seconds": 3600, "exit": "stop_run"}},
        {"id": "e-test", "from": "editor", "to": "tester", "intent": "Test", "kinds": ["work.request"]},
        {"id": "e-report", "from": "tester", "to": "editor", "intent": "Report", "kinds": ["completion", "failure"], "bound": {"max_iterations": 2, "counts_verdict": "fail", "progress": "new_revision", "deadline_seconds": 3600, "exit": "stop_run"}}
    ]);
    topology["joins"] = json!([{"id": "j-quorum", "node": "tester", "mode": "quorum", "from": ["fleet:reviewers"], "quorum": 2, "verdict": "pass"}]);
    fixture.write(
        ".crane/drafts/network.json",
        &serde_json::to_string_pretty(&topology).unwrap(),
    );
    let version = data(&fixture, &["network", "diff"])["policy_version"]
        .as_str()
        .unwrap()
        .to_string();
    data(
        &fixture,
        &[
            "network",
            "approve",
            "--confirm",
            &version,
            "--reason",
            "reviewer fleet with a quorum",
        ],
    );
    for node in ["rev-a", "rev-b"] {
        data(&fixture, &["agent", "credential", node]);
    }
    let (revision_3, patch_3) = change_ui(&fixture, "third", "p3.diff");
    let fleet = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "fleet:reviewers",
            "--kind",
            "inspection.request",
            "--revision",
            &revision_3,
            "--patch",
            patch_3.to_str().unwrap(),
            "--key",
            "f1",
        ],
    );
    let fleet_id = fleet["message"]["message_id"].as_str().unwrap().to_string();
    let fleet_run = fleet["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let digest_3 = fleet["message"]["subject"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let patch_ref = fleet["message"]["subject"]["artifact_ref"]
        .as_str()
        .unwrap()
        .to_string();
    data(&fixture, &["inbox", "--as", "rev-a"]);
    data(&fixture, &["inbox", "--as", "rev-b"]);
    let lease_a = data(&fixture, &["message", "accept", &fleet_id, "--as", "rev-a"])["lease"]
        ["generation"]
        .to_string();
    assert_eq!(
        refusal(&fixture, &["message", "accept", &fleet_id, "--as", "rev-b"]),
        "LEASE_HELD"
    );
    data(
        &fixture,
        &["message", "artifact", &patch_ref, "--as", "rev-a"],
    );
    data(
        &fixture,
        &[
            "message",
            "reply",
            &fleet_id,
            "--as",
            "rev-a",
            "--kind",
            "inspection.result",
            "--verdict",
            "pass",
            "--digest",
            &digest_3,
            "--lease",
            &lease_a,
        ],
    );
    // rev-a votes again on a second request for the same revision: counted once
    let second = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "rev-a",
            "--kind",
            "inspection.request",
            "--run",
            &fleet_run,
            "--revision",
            &revision_3,
            "--artifact",
            &patch_ref,
            "--key",
            "f2",
        ],
    );
    let second_id = second["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    data(&fixture, &["inbox", "--as", "rev-a"]);
    let lease = data(
        &fixture,
        &["message", "accept", &second_id, "--as", "rev-a"],
    )["lease"]["generation"]
        .to_string();
    data(
        &fixture,
        &["message", "artifact", &patch_ref, "--as", "rev-a"],
    );
    data(
        &fixture,
        &[
            "message",
            "reply",
            &second_id,
            "--as",
            "rev-a",
            "--kind",
            "inspection.result",
            "--verdict",
            "pass",
            "--digest",
            &digest_3,
            "--lease",
            &lease,
        ],
    );
    let gate = data(&fixture, &["run", "inspect", &fleet_run])["gates"][0].clone();
    assert_eq!(gate["counted"], json!(["rev-a"]));
    assert_eq!(gate["duplicates"], json!(["rev-a"]));
    assert_eq!(gate["satisfied"], json!(false));
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "send",
                "--as",
                "editor",
                "--to",
                "tester",
                "--kind",
                "work.request",
                "--run",
                &fleet_run,
                "--revision",
                &revision_3,
                "--key",
                "f3"
            ]
        ),
        "DEPENDENCY_NOT_READY"
    );
    // Cancelling the run keeps the completed reviews and cancels what is open
    let open = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "rev-b",
            "--kind",
            "inspection.request",
            "--run",
            &fleet_run,
            "--revision",
            &revision_3,
            "--artifact",
            &patch_ref,
            "--key",
            "f4",
        ],
    );
    let cancelled = data(
        &fixture,
        &[
            "run",
            "cancel",
            &fleet_run,
            "--reason",
            "operator stops the fleet",
        ],
    );
    assert_eq!(cancelled["state"], json!("CANCELLED"));
    assert_eq!(cancelled["evidence_kept"], json!(2));
    // The open request and rev-a's two undelivered results are cancelled; the evidence stays
    let ids = cancelled["cancelled"].as_array().unwrap();
    assert!(ids.contains(&open["message"]["message_id"]), "{cancelled}");
    assert_eq!(ids.len(), 3, "{cancelled}");
}

/** The operator controls: pause shows apart from a stale heartbeat, a paused run holds dispatch,
 * and a draining node finishes but takes nothing new
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn pause_drain_and_presence_are_reported_apart() {
    let fixture = merchant();
    activate(&fixture, "2");
    data(&fixture, &["message", "heartbeat", "--as", "reviewer"]);
    data(
        &fixture,
        &["agent", "pause", "tester", "--reason", "maintenance"],
    );
    let agents = data(&fixture, &["agent", "list"]);
    let row = |id: &str| {
        agents["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == json!(id))
            .cloned()
            .unwrap()
    };
    assert_eq!(row("reviewer")["presence"], json!("idle"));
    assert_eq!(row("tester")["operator"], json!("paused"));
    assert_eq!(row("tester")["stale_heartbeat"], json!(false));
    let (revision, patch) = change_ui(&fixture, "first", "p.diff");
    let sent = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            &revision,
            "--patch",
            patch.to_str().unwrap(),
            "--key",
            "c1",
        ],
    );
    assert_eq!(
        sent["state"],
        json!("QUEUED"),
        "an idle, connected reviewer gets it queued, not waiting"
    );
    let run = sent["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    data(
        &fixture,
        &["run", "pause", &run, "--reason", "look at the loop"],
    );
    assert_eq!(
        data(&fixture, &["inbox", "--as", "reviewer"])["delivered"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "a paused run dispatches nothing"
    );
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "send",
                "--as",
                "editor",
                "--to",
                "reviewer",
                "--kind",
                "context",
                "--run",
                &run,
                "--summary",
                "x",
                "--key",
                "c2"
            ]
        ),
        "RUN_PAUSED"
    );
    data(&fixture, &["run", "resume", &run, "--reason", "continue"]);
    data(
        &fixture,
        &[
            "agent",
            "drain",
            "reviewer",
            "--reason",
            "rotate the session",
        ],
    );
    assert_eq!(
        data(&fixture, &["inbox", "--as", "reviewer"])["delivered"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "a draining node takes no new requests"
    );
    data(
        &fixture,
        &[
            "agent",
            "reroute",
            "reviewer",
            "--to",
            "reviewer",
            "--reason",
            "noop check",
        ],
    );
    data(
        &fixture,
        &["agent", "resume", "reviewer", "--reason", "back"],
    );
    assert_eq!(
        data(&fixture, &["inbox", "--as", "reviewer"])["delivered"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/** Migration and rollback: activation adds only the network digest to the manifest, tampering is
 * refused everywhere, and disabling returns the repository to its earlier behavior
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn activation_migrates_forward_and_disable_rolls_back() {
    let fixture = merchant();
    let before: Value = serde_json::from_str(&fixture.read(".crane/registry.json")).unwrap();
    let manifest = before["manifest"].clone();
    assert!(
        manifest.get("network_digest").is_none(),
        "manifests without a network carry no field"
    );
    // The draft alone changes nothing that is signed
    data(
        &fixture,
        &[
            "network",
            "init",
            "--preset",
            "review",
            "--task",
            "MER-184",
            "--suite",
            "crane test .",
        ],
    );
    assert_eq!(
        serde_json::from_str::<Value>(&fixture.read(".crane/registry.json")).unwrap()["manifest"],
        manifest
    );
    // Only an admin approval with the exact version shown activates it
    assert_eq!(
        refusal(
            &fixture,
            &[
                "network",
                "approve",
                "--confirm",
                "net-000000000000",
                "--reason",
                "wrong version"
            ]
        ),
        "CONFIRMATION_MISMATCH"
    );
    let version = data(&fixture, &["network", "diff"])["policy_version"]
        .as_str()
        .unwrap()
        .to_string();
    data(
        &fixture,
        &[
            "network",
            "approve",
            "--confirm",
            &version,
            "--reason",
            "enable",
        ],
    );
    let after: Value = serde_json::from_str(&fixture.read(".crane/registry.json")).unwrap();
    for field in [
        "records_digest",
        "checkpoints_digest",
        "config_digest",
        "context_digest",
        "repository_id",
    ] {
        assert_eq!(
            after["manifest"][field], manifest[field],
            "{field} is unchanged"
        );
    }
    assert!(after["manifest"]["network_digest"]
        .as_str()
        .is_some_and(|digest| !digest.is_empty()));
    fixture.ok(&["validate"]);
    // Tampering with the signed topology closes the network
    let original = fixture.read(".crane/network.json");
    fixture.write(
        ".crane/network.json",
        &original.replace("\"max_hops\": 24", "\"max_hops\": 999"),
    );
    assert!(fixture.fails(&["validate"]).contains("network"));
    assert_eq!(refusal(&fixture, &["agent", "list"]), "INTEGRITY_FAILED");
    fixture.write(".crane/network.json", &original);
    // Rollback: disable removes the topology through a signed change
    data(&fixture, &["network", "disable", "--reason", "rollback"]);
    assert!(!fixture.work.join(".crane/network.json").exists());
    let rolled: Value = serde_json::from_str(&fixture.read(".crane/registry.json")).unwrap();
    assert!(rolled["manifest"].get("network_digest").is_none());
    fixture.ok(&["validate"]);
    assert_eq!(
        data(&fixture, &["network", "show"])["enabled"],
        json!(false)
    );
}

/** A worker on another machine: a second clone with its own trust directory reaches the broker over
 * TLS with a credential the admin handed over, and nothing works in the clear off loopback
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_worker_on_another_machine_reaches_the_broker_over_tls() {
    let fixture = merchant();
    activate(&fixture, "2");
    let tls = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/network/tls");
    // Off loopback, the broker refuses to start without TLS
    let open = fixture.fails(&["network", "broker", "--listen", "0.0.0.0:0"]);
    assert!(open.contains("REMOTE_REQUIRES_TLS"), "{open}");
    let broker = Broker::start_with(
        &fixture,
        &[
            "--tls-cert",
            tls.join("broker.pem").to_str().unwrap(),
            "--tls-key",
            tls.join("broker.key").to_str().unwrap(),
        ],
    );
    assert!(
        broker.url.starts_with("https://127.0.0.1:"),
        "{}",
        broker.url
    );
    let url = broker.url.replace("127.0.0.1", "localhost");
    // The signed topology reaches the other machine through Git; the reviewer's credential through
    // the admin (a file handed over, never printed)
    fixture.commit("activate the review workflow");
    git(&fixture.work, &["push", "-q", "origin", "main"]);
    let handed = fixture.root.path().join("reviewer.token");
    data(
        &fixture,
        &[
            "agent",
            "credential",
            "reviewer",
            "--out",
            handed.to_str().unwrap(),
        ],
    );
    let other = fixture.root.path().join("machine-b");
    git(
        fixture.root.path(),
        &[
            "-c",
            "core.autocrlf=false",
            "clone",
            "-q",
            &fixture.remote_url(),
            other.to_str().unwrap(),
        ],
    );
    let other_home = fixture.root.path().join("machine-b-trust");
    fs::create_dir_all(&other_home).unwrap();
    let on_b = |args: &[&str], ca: bool| -> (Option<i32>, Value) {
        let mut command = fixture.command(&[args, &["--format", "json"]].concat());
        command
            .current_dir(&other)
            .env("CRANE_HOME", &other_home)
            .env("CRANE_NETWORK_TOKEN_FILE", &handed);
        if ca {
            command.env("CRANE_NETWORK_CA", tls.join("ca.pem"));
        } else {
            command.env_remove("CRANE_NETWORK_CA");
        }
        let output = command.output().unwrap();
        let value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| json!({"stderr": String::from_utf8_lossy(&output.stderr)}));
        (output.status.code(), value)
    };
    // The editor sends from the broker's machine, over the same TLS endpoint
    let (revision, patch) = change_ui(&fixture, "remote review", "remote.diff");
    let sent = {
        let mut command = fixture.command(&[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            &revision,
            "--patch",
            patch.to_str().unwrap(),
            "--key",
            "r1",
            "--broker",
            &url,
            "--format",
            "json",
        ]);
        command.env("CRANE_NETWORK_CA", tls.join("ca.pem"));
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", text(&output));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["data"].clone()
    };
    let request = sent["message"]["message_id"].as_str().unwrap().to_string();
    let digest = sent["message"]["subject"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = sent["message"]["subject"]["artifact_ref"]
        .as_str()
        .unwrap()
        .to_string();
    // Without trusting the broker's CA, machine B cannot connect at all
    let (code, refused) = on_b(&["inbox", "--as", "reviewer", "--broker", &url], false);
    assert_ne!(code, Some(0));
    assert!(
        refused.to_string().contains("cannot be reached"),
        "{refused}"
    );
    // With it, B works the request: inbox, lease, the exact patch, Flow context, and a finding
    let (code, inbox) = on_b(&["inbox", "--as", "reviewer", "--broker", &url], true);
    assert_eq!(code, Some(0), "{inbox}");
    assert!(
        inbox["summary"]
            .as_str()
            .unwrap()
            .contains(&format!("via broker {url}")),
        "{inbox}"
    );
    assert_eq!(inbox["data"]["open"][0]["message_id"], json!(request));
    let (_, accepted) = on_b(
        &[
            "message", "accept", &request, "--as", "reviewer", "--broker", &url,
        ],
        true,
    );
    let lease = accepted["data"]["lease"]["generation"].to_string();
    let (_, artifact) = on_b(
        &[
            "message", "artifact", &reference, "--as", "reviewer", "--broker", &url,
        ],
        true,
    );
    assert!(
        artifact["data"]["content"]
            .as_str()
            .unwrap()
            .contains("remote review"),
        "{artifact}"
    );
    let (_, context) = on_b(
        &[
            "message", "context", &request, "--as", "reviewer", "--broker", &url,
        ],
        true,
    );
    assert_eq!(
        context["data"]["flows"],
        json!(["TicketEscalation"]),
        "{context}"
    );
    let (code, returned) = on_b(
        &[
            "message",
            "reply",
            &request,
            "--as",
            "reviewer",
            "--kind",
            "inspection.result",
            "--verdict",
            "pass",
            "--digest",
            &digest,
            "--evidence",
            "flow_context",
            "--lease",
            &lease,
            "--broker",
            &url,
        ],
        true,
    );
    assert_eq!(code, Some(0), "{returned}");
    // B's own trust directory holds no broker store: everything happened on the broker's machine
    let inspect = data(
        &fixture,
        &[
            "run",
            "inspect",
            sent["message"]["correlation_id"].as_str().unwrap(),
        ],
    );
    assert_eq!(inspect["gates"][0]["satisfied"], json!(true), "{inspect:#}");
    assert!(!walk(&other_home)
        .iter()
        .any(|path| path.ends_with("broker.json")));
    drop(broker);
}

/** Every file under a directory
 * Input
    - directory: &Path - directory
 * Output
    - Vec<PathBuf>
*/
fn walk(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/** Flow context is evidence only when a Flow covers the patch: the fetch names the flows and the
 * uncovered files, and a pass citing empty Flow context is refused
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_pass_needs_flow_context_that_covers_the_patch() {
    let fixture = merchant();
    activate(&fixture, "2");
    // A covered patch: the context names the flow and carries its context pack
    let (revision, patch) = change_ui(&fixture, "covered", "covered.diff");
    let sent = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            &revision,
            "--patch",
            patch.to_str().unwrap(),
            "--key",
            "c1",
        ],
    );
    let request = sent["message"]["message_id"].as_str().unwrap().to_string();
    data(&fixture, &["inbox", "--as", "reviewer"]);
    data(
        &fixture,
        &["message", "accept", &request, "--as", "reviewer"],
    );
    let context = data(
        &fixture,
        &["message", "context", &request, "--as", "reviewer"],
    );
    assert_eq!(context["flows"], json!(["TicketEscalation"]), "{context:#}");
    assert_eq!(context["uncovered"], json!([]));
    assert!(
        context["text"]
            .as_str()
            .unwrap()
            .contains("never computes eligibility itself"),
        "{context:#}"
    );
    // A patch no Flow covers: the fetch says so, and a pass cannot cite it
    let path = "src/billing/RefundService.ts";
    let content = fixture.read(path);
    fixture.write(
        path,
        &format!("{content}\n// refunds are reviewed by finance\n"),
    );
    let diff = git(&fixture.work, &["diff", "--", path]);
    fixture.commit("billing note");
    let revision = git(&fixture.work, &["rev-parse", "--short", "HEAD"]);
    let file = fixture.root.path().join("billing.diff");
    fs::write(&file, diff + "\n").unwrap();
    let sent = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            &revision,
            "--patch",
            file.to_str().unwrap(),
            "--key",
            "c2",
        ],
    );
    let request = sent["message"]["message_id"].as_str().unwrap().to_string();
    let digest = sent["message"]["subject"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = sent["message"]["subject"]["artifact_ref"]
        .as_str()
        .unwrap()
        .to_string();
    data(&fixture, &["inbox", "--as", "reviewer"]);
    let lease = data(
        &fixture,
        &["message", "accept", &request, "--as", "reviewer"],
    )["lease"]["generation"]
        .to_string();
    data(
        &fixture,
        &["message", "artifact", &reference, "--as", "reviewer"],
    );
    let context = data(
        &fixture,
        &["message", "context", &request, "--as", "reviewer"],
    );
    assert_eq!(context["flows"], json!([]));
    assert_eq!(context["uncovered"], json!([path]));
    assert_eq!(context["receipt"], json!("flow_context:none"));
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "reply",
                &request,
                "--as",
                "reviewer",
                "--kind",
                "inspection.result",
                "--verdict",
                "pass",
                "--digest",
                &digest,
                "--evidence",
                "flow_context",
                "--lease",
                &lease
            ]
        ),
        "FLOW_CONTEXT_EMPTY"
    );
    // The reviewer can still ask for changes, which needs no Flow context
    let returned = data(
        &fixture,
        &[
            "message",
            "reply",
            &request,
            "--as",
            "reviewer",
            "--kind",
            "inspection.result",
            "--verdict",
            "changes_requested",
            "--digest",
            &digest,
            "--finding",
            "cover the billing code with a Flow first",
            "--lease",
            &lease,
        ],
    );
    assert_eq!(returned["verdict"], json!("changes_requested"));
}

/** A wrapper in wake mode keeps a node connected and starts its program only when work waits: the
 * request is QUEUED (not WAITING_FOR_AGENT), the program is started once with no manual call, it
 * receives the request, and a paused node is not woken
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_wake_wrapper_starts_the_agent_when_work_is_queued() {
    let fixture = merchant();
    activate(&fixture, "2");
    let row = |id: &str| {
        data(&fixture, &["agent", "list"])["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == json!(id))
            .cloned()
            .unwrap()
    };
    let out = fixture.root.path().join("woken.json");
    let crane = env!("CARGO_BIN_EXE_crane");
    let wrap = |max: &str| {
        fixture
            .command(&[
                "agent",
                "wrap",
                "reviewer",
                "--wake",
                "--poll",
                "1",
                "--cooldown",
                "0",
                "--max-wakes",
                max,
                "--",
                crane,
                "inbox",
                "--as",
                "reviewer",
                "--json",
            ])
            .stdout(fs::File::create(&out).unwrap())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the wrapper starts")
    };
    let wait_for = |what: &str, check: &dyn Fn() -> bool| {
        let started = Instant::now();
        while !check() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    // Paused: the wrapper connects but never starts the program
    data(
        &fixture,
        &["agent", "pause", "reviewer", "--reason", "hold"],
    );
    let mut paused = wrap("1");
    wait_for("the wrapper to connect", &|| {
        row("reviewer")["wakeable"] == json!(true)
    });
    let (revision, patch) = change_ui(&fixture, "woken", "w.diff");
    let sent = data(
        &fixture,
        &[
            "message",
            "send",
            "--as",
            "editor",
            "--to",
            "reviewer",
            "--kind",
            "inspection.request",
            "--revision",
            &revision,
            "--patch",
            patch.to_str().unwrap(),
            "--key",
            "w1",
        ],
    );
    assert_eq!(
        sent["state"],
        json!("QUEUED"),
        "a connected wake wrapper means the request is queued, not waiting: {sent:#}"
    );
    let request = sent["message"]["message_id"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        paused.try_wait().unwrap().is_none(),
        "a paused node is not woken"
    );
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        "",
        "the program did not start while paused"
    );
    assert_eq!(row("reviewer")["pending"], json!(1));
    let _ = paused.kill();
    let _ = paused.wait();
    // Enabled: the wrapper starts the program once, which receives the request, then stops
    data(&fixture, &["agent", "resume", "reviewer", "--reason", "go"]);
    let mut child = wrap("1");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the wake wrapper did not finish");
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
    assert!(status.success(), "{stderr}");
    assert!(
        stderr.contains("starting") && stderr.contains("wake 1"),
        "{stderr}"
    );
    let woken: Value = serde_json::from_str(&fs::read_to_string(&out).unwrap()).unwrap();
    assert!(
        woken.to_string().contains(&request),
        "the woken program received the request: {woken:#}"
    );
    assert_eq!(
        row("reviewer")["pending"],
        json!(0),
        "nothing waits after the wake"
    );
    assert_eq!(
        row("reviewer")["wakeable"],
        json!(false),
        "the wrapper disconnected when it stopped"
    );
}

/** The network commands as an agent: read-only views only while the operator switch allows them,
 * and the agent's own tools through 'crane-request' answered by the hook
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn agents_use_typed_tools_through_their_hooks() {
    let fixture = merchant();
    activate(&fixture, "2");
    let (revision, patch) = change_ui(&fixture, "first", "p.diff");
    fs::copy(&patch, fixture.work.join("p.diff")).unwrap();
    let sent = node_hook(
        &fixture,
        "editor",
        "editor-session",
        "Bash",
        json!({"command": format!("crane-request send --to reviewer --kind inspection.request --revision {revision} --patch p.diff --question \"Is eligibility preserved?\"")}),
    );
    assert!(
        sent.contains("Sent m-1 inspection.request editor -> reviewer"),
        "{sent}"
    );
    let inbox = node_hook(
        &fixture,
        "reviewer",
        "reviewer-session",
        "Bash",
        json!({"command": "crane-request inbox"}),
    );
    assert!(
        inbox.contains("m-1 inspection.request editor -> reviewer"),
        "{inbox}"
    );
    let refused = node_hook(
        &fixture,
        "reviewer",
        "reviewer-session",
        "Bash",
        json!({"command": "crane-request send --to tester --kind work.request --revision x"}),
    );
    assert!(refused.contains("OPERATION_NOT_ALLOWED"), "{refused}");
    let unbound = fixture.hook("claude", "pre-tool-use", &json!({"session_id": "plain", "tool_use_id": "u1", "cwd": fixture.work.to_string_lossy(), "tool_name": "Bash", "tool_input": {"command": "crane-request inbox"}}));
    assert!(
        text(&unbound).contains("not bound to an agent network node"),
        "{}",
        text(&unbound)
    );
}

/** Draft a shape, approve it, and issue every node's credential
 * Input
    - fixture: &Fixture - repository
    - shape: &str - pipeline, ring or fanout
    - nodes: &str - comma-separated node ids
    - extra: &[&str] - more 'crane network init' options
    - edit: &dyn Fn(&Fixture) - draft edits before approval
 * Output
    - String the active policy version
*/
fn activate_shape(
    fixture: &Fixture,
    shape: &str,
    nodes: &str,
    extra: &[&str],
    edit: &dyn Fn(&Fixture),
) -> String {
    let mut init = vec![
        "network", "init", "--preset", shape, "--nodes", nodes, "--task", "MER-200",
    ];
    init.extend_from_slice(extra);
    data(fixture, &init);
    edit(fixture);
    let version = data(fixture, &["network", "diff"])["policy_version"]
        .as_str()
        .unwrap()
        .to_string();
    data(
        fixture,
        &[
            "network",
            "approve",
            "--confirm",
            &version,
            "--reason",
            "shape test",
        ],
    );
    for node in nodes.split(',') {
        data(fixture, &["agent", "credential", node]);
    }
    version
}

/** Read a node's inbox and accept one message
 * Input
    - fixture: &Fixture - repository
    - id: &str - message id
    - node: &str - node
 * Output
    - String the lease generation
*/
fn take(fixture: &Fixture, id: &str, node: &str) -> String {
    data(fixture, &["inbox", "--as", node]);
    data(fixture, &["message", "accept", id, "--as", node])["lease"]["generation"].to_string()
}

/** Send a work request and return its message id
 * Input
    - fixture: &Fixture - repository
    - from: &str - sender
    - to: &str - recipient
    - run: Option<&str> - the run it belongs to (None starts one)
 * Output
    - (Option<i32>, Value) the exit code and the envelope
*/
fn hand(fixture: &Fixture, from: &str, to: &str, run: Option<&str>) -> (Option<i32>, Value) {
    // Each hand-off is a new send, not a retry of the last one (sends are deduplicated by key)
    static SENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let key = format!(
        "hand-{}",
        SENT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    );
    let revision = git(&fixture.work, &["rev-parse", "HEAD"]);
    let mut args = vec![
        "message",
        "send",
        "--as",
        from,
        "--to",
        to,
        "--kind",
        "work.request",
        "--revision",
        revision.trim(),
        "--summary",
        "next step",
        "--task",
        "MER-200",
        "--key",
        &key,
    ];
    if let Some(run) = run {
        args.extend(["--run", run]);
    }
    envelope(fixture, &args)
}

#[test]
fn a_person_holds_releases_and_drops_messages_on_an_edge() {
    let fixture = merchant();
    // The draft is built piece by piece: a pipeline whose hand-off to the checker waits for a person
    activate_shape(&fixture, "pipeline", "plan,build,check", &[], &|fixture| {
        let edited = data(
            fixture,
            &[
                "network",
                "edge",
                "set",
                "e-build-check",
                "--delivery",
                "hold",
            ],
        );
        assert_eq!(edited["valid"], json!(true), "{edited:#}");
    });
    let (code, first) = hand(&fixture, "plan", "build", None);
    assert_eq!(code, Some(0), "{first:#}");
    let run = first["data"]["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let m1 = first["data"]["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    take(&fixture, &m1, "build");

    // An edge declared 'hold' keeps what it carries until a person lets it go
    let (code, held) = hand(&fixture, "build", "check", Some(&run));
    assert_eq!(code, Some(0), "{held:#}");
    assert_eq!(held["data"]["state"], json!("HELD"), "{held:#}");
    let m2 = held["data"]["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let listed = data(&fixture, &["message", "held"]);
    assert!(listed.to_string().contains(&m2), "{listed:#}");
    assert!(
        data(&fixture, &["inbox", "--as", "check"])["open"]
            .as_array()
            .unwrap()
            .is_empty(),
        "the checker does not see a held message"
    );
    let live = data(&fixture, &["run", "live", &run]);
    assert_eq!(live["runs"][0]["at"], json!(["build"]), "{live:#}");
    assert_eq!(live["runs"][0]["active"][0]["node"], json!("build"));
    assert!(live["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|edge| edge["id"] == json!("e-build-check") && edge["in_flight"] == json!(1)));
    assert_eq!(
        refusal(&fixture, &["message", "release", &m2]),
        "REASON_REQUIRED"
    );
    let released = data(
        &fixture,
        &["message", "release", &m2, "--reason", "checked the build"],
    );
    assert!(
        matches!(
            released["state"].as_str(),
            Some("QUEUED" | "WAITING_FOR_AGENT")
        ),
        "{released:#}"
    );
    assert_eq!(
        data(&fixture, &["inbox", "--as", "check"])["open"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let explained = data(&fixture, &["message", "explain", &m2]);
    assert!(
        explained.to_string().contains("delivery.release"),
        "the release is a recorded decision: {explained:#}"
    );

    // An operator pauses an edge: new messages on it wait, and releasing the edge lets them go
    data(
        &fixture,
        &[
            "network",
            "edge",
            "hold",
            "e-plan-build",
            "--reason",
            "pause intake",
        ],
    );
    let (_, paused) = hand(&fixture, "plan", "build", Some(&run));
    assert_eq!(paused["data"]["state"], json!("HELD"), "{paused:#}");
    let m3 = paused["data"]["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(data(&fixture, &["network", "edges"])
        .to_string()
        .contains("pause intake"));
    data(
        &fixture,
        &[
            "network",
            "edge",
            "release",
            "e-plan-build",
            "--reason",
            "intake open",
        ],
    );
    let after = data(&fixture, &["message", "explain", &m3]);
    assert_ne!(after["message"]["state"], json!("HELD"), "{after:#}");

    // A person can hold a queued message and drop it; a redirect must still follow an edge
    data(
        &fixture,
        &["message", "hold", &m3, "--reason", "wrong input"],
    );
    assert_eq!(
        refusal(
            &fixture,
            &[
                "message",
                "redirect",
                &m3,
                "--to",
                "check",
                "--reason",
                "skip build"
            ]
        ),
        "REDIRECT_NOT_PERMITTED",
        "plan has no edge to check"
    );
    let dropped = data(
        &fixture,
        &["message", "drop", &m3, "--reason", "wrong input"],
    );
    assert_eq!(dropped["state"], json!("CANCELLED"), "{dropped:#}");
}

#[test]
fn a_ring_stops_when_its_laps_run_out_and_a_fanout_completes_at_its_collector() {
    let fixture = merchant();
    activate_shape(&fixture, "ring", "a,b", &["--laps", "1"], &|_| ());
    let (_, first) = hand(&fixture, "a", "b", None);
    let run = first["data"]["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, lap) = hand(&fixture, "b", "a", Some(&run));
    assert_eq!(code, Some(0), "one lap is allowed: {lap:#}");
    hand(&fixture, "a", "b", Some(&run));
    let (code, over) = hand(&fixture, "b", "a", Some(&run));
    assert_ne!(code, Some(0), "{over:#}");
    assert_eq!(
        over["reason_codes"][0],
        json!("LOOP_BUDGET_EXHAUSTED"),
        "{over:#}"
    );
    let runs = data(&fixture, &["run", "list"]);
    assert_eq!(
        runs["runs"][0]["state"],
        json!("BUDGET_EXHAUSTED"),
        "{runs:#}"
    );

    let fixture = merchant();
    activate_shape(&fixture, "fanout", "lead,w1,w2,collect", &[], &|_| ());
    let (_, first) = hand(&fixture, "lead", "w1", None);
    let run = first["data"]["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let m1 = first["data"]["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, early) = hand(&fixture, "lead", "collect", Some(&run));
    assert_ne!(code, Some(0));
    assert_eq!(
        early["reason_codes"][0],
        json!("DEPENDENCY_NOT_READY"),
        "the collector waits for both workers: {early:#}"
    );
    let (_, second) = hand(&fixture, "lead", "w2", Some(&run));
    let m2 = second["data"]["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    for (id, node) in [(&m1, "w1"), (&m2, "w2")] {
        let lease = take(&fixture, id, node);
        data(
            &fixture,
            &[
                "message",
                "reply",
                id,
                "--as",
                node,
                "--kind",
                "completion",
                "--verdict",
                "pass",
                "--lease",
                &lease,
            ],
        );
        let state = data(&fixture, &["run", "inspect", &run])["run"]["state"].clone();
        assert_eq!(
            state,
            json!("RUNNING"),
            "a worker's pass does not finish a fan-out"
        );
    }
    let (code, collect) = hand(&fixture, "lead", "collect", Some(&run));
    assert_eq!(code, Some(0), "{collect:#}");
    let m3 = collect["data"]["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let lease = take(&fixture, &m3, "collect");
    data(
        &fixture,
        &[
            "message",
            "reply",
            &m3,
            "--as",
            "collect",
            "--kind",
            "completion",
            "--verdict",
            "pass",
            "--lease",
            &lease,
        ],
    );
    assert_eq!(
        data(&fixture, &["run", "inspect", &run])["run"]["state"],
        json!("COMPLETED")
    );
}

#[test]
fn models_switch_per_node_usage_is_recorded_and_a_model_is_recommended() {
    let fixture = merchant();
    activate_shape(&fixture, "ring", "a,b", &["--provider", "claude"], &|_| ());
    for (model, tag) in [
        ("claude-opus-5-5", "strong"),
        ("claude-sonnet-5-5", "frontier"),
        ("claude-haiku-5-5", "light"),
    ] {
        data(
            &fixture,
            &[
                "flow",
                "models",
                "add",
                "--provider",
                "claude",
                "--model",
                model,
                "--tag",
                tag,
            ],
        );
    }
    assert_eq!(
        data(&fixture, &["agent", "recommend", "a"])["recommendations"][0]["action"],
        json!("wait_for_first_run")
    );
    assert_eq!(
        refusal(
            &fixture,
            &["agent", "switch", "a", "--model", "gpt-x", "--reason", "try"]
        ),
        "MODEL_NOT_AVAILABLE"
    );
    data(
        &fixture,
        &[
            "agent",
            "switch",
            "a",
            "--model",
            "claude-opus-5-5",
            "--reason",
            "first run on the strongest",
        ],
    );
    let adapters = data(&fixture, &["agent", "adapters"]);
    assert_eq!(
        adapters["nodes"][0]["model"],
        json!("claude-opus-5-5"),
        "{adapters:#}"
    );
    // The adapter starts the provider's own CLI with the node's model ('--print' shows it, runs nothing)
    let printed = data(&fixture, &["agent", "run", "a", "--print"]);
    assert!(
        printed.to_string().contains("--model") && printed.to_string().contains("claude-opus-5-5"),
        "{printed:#}"
    );
    // A first run that passes, with the session's tokens as the CLI would report them
    let (_, first) = hand(&fixture, "b", "a", None);
    let run = first["data"]["message"]["correlation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = first["data"]["message"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();
    let lease = take(&fixture, &id, "a");
    data(
        &fixture,
        &[
            "message",
            "usage",
            "--as",
            "a",
            "--model",
            "claude-opus-5-5",
            "--input-tokens",
            "40000",
            "--output-tokens",
            "5000",
            "--duration-ms",
            "90000",
        ],
    );
    data(
        &fixture,
        &[
            "message",
            "reply",
            &id,
            "--as",
            "a",
            "--kind",
            "completion",
            "--verdict",
            "pass",
            "--lease",
            &lease,
        ],
    );
    assert_eq!(
        data(&fixture, &["run", "inspect", &run])["run"]["state"],
        json!("COMPLETED")
    );
    let usage = data(&fixture, &["agent", "usage", "a"]);
    assert!(usage.to_string().contains("40000"), "{usage:#}");
    let advice = data(&fixture, &["agent", "recommend", "a"])["recommendations"][0].clone();
    assert_eq!(advice["action"], json!("step_down"), "{advice:#}");
    assert_eq!(advice["recommended"]["model"], json!("claude-sonnet-5-5"));
    assert_eq!(advice["confidence"], json!("low"));
    assert!(advice["apply"]
        .as_str()
        .unwrap()
        .starts_with("crane agent switch a --model claude-sonnet-5-5"));
    // A recommendation changes nothing by itself
    assert_eq!(
        data(&fixture, &["agent", "adapters"])["nodes"][0]["model"],
        json!("claude-opus-5-5")
    );
}
