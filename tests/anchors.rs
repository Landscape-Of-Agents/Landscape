// Semantic anchors through the real binary, on the MER-184 merchant-support fixture
// (tests/fixtures/anchors/merchant, TypeScript with Express routes and PostgreSQL): a person
// attaches meaning to a method, a reviewer signs it, and a second session gets the same meaning
// from the CLI and from its hook; bindings of each entity kind; identity across formatting, copies,
// moves, behavior changes, and deletion; policy approved separately with the inherited protection
// winning; low-privilege redaction; persistence, unsaved-buffer previews, worktrees, concurrent
// refreshes, and the budget.

mod common;

use std::fs;
use std::path::Path;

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

/** A ready fixture holding the merchant app, committed and checkpointed
 * Input
    - None
 * Output
    - Fixture
*/
fn merchant() -> Fixture {
    let fixture = Fixture::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/anchors/merchant");
    copy_tree(&source, &fixture.work);
    fixture.commit("merchant app");
    fixture.ok(&["repo", "--https", fixture.remote_url().as_str()]);
    fixture.ok(&["init"]);
    fixture.ok(&["checkpoint", "baseline"]);
    fixture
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

/** Ask the hook as an agent would before a tool call
 * Input
    - fixture: &Fixture - repository
    - session: &str - session id
    - call: &str - tool call id
    - tool: &str - tool name
    - input: Value - tool input
 * Output
    - (Option<i32>, String)
*/
fn hook(
    fixture: &Fixture,
    session: &str,
    call: &str,
    tool: &str,
    input: Value,
) -> (Option<i32>, String) {
    let output = fixture.hook(
        "claude",
        "pre-tool-use",
        &json!({"session_id": session, "tool_use_id": call, "cwd": fixture.work.to_string_lossy(), "tool_name": tool, "tool_input": input}),
    );
    (output.status.code(), text(&output))
}

/** The values of the facts of one kind in a lookup
 * Input
    - data: &Value - lookup object
    - kind: &str - fact kind
 * Output
    - Vec<String>
*/
fn facts(data: &Value, kind: &str) -> Vec<String> {
    data["facts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|fact| fact["kind"] == kind)
        .filter_map(|fact| fact["value"].as_str().map(str::to_string))
        .collect()
}

const SERVICE: &str = "src/escalation/EscalationService.ts";
const MEANING: &str = "Use createdAt for the SLA clock. Updating a ticket must never restart it.";

/** Draft and approve the MER-184 anchor on EscalationService.canEscalate
 * Input
    - fixture: &Fixture - repository
    - carry: &str - carry rules
 * Output
    - None (panics on failure)
*/
fn eligibility(fixture: &Fixture, carry: &str) {
    fixture.ok(&[
        "anchor",
        "add",
        "--at",
        &format!("{SERVICE}:8"),
        "--title",
        "Eligibility",
        "--meaning",
        MEANING,
        "--owner",
        "Merchant Support",
        "--flow",
        "TicketEscalation",
        "--test",
        "eligibility_uses_creation_time",
        "--carry",
        carry,
    ]);
    fixture.ok(&[
        "anchor",
        "review",
        "a-1",
        "approve",
        "--reason",
        "matches the SLA rule",
    ]);
}

/** A person drafts meaning without touching the source, a reviewer approves it, and a second
 * session gets the same meaning from the CLI, from 'crane-request', and injected by its hook
 * (once per session); agents can suggest but never approve
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn meaning_is_drafted_reviewed_and_shared_with_agents() {
    let fixture = merchant();
    let before = fixture.read(SERVICE);

    // The smallest entity is chosen, with the wider ones as a breadcrumb; nothing is saved
    let (code, dry) = envelope(
        &fixture,
        &[
            "anchor",
            "add",
            "--at",
            &format!("{SERVICE}:9"),
            "--meaning",
            MEANING,
            "--dry-run",
        ],
    );
    assert_eq!(code, Some(0), "{dry}");
    let crumbs = dry["data"]["breadcrumb"].as_array().unwrap();
    assert_eq!(crumbs[0]["qualified"], "EscalationService.canEscalate");
    assert_eq!(crumbs[0]["chosen"], true);
    assert_eq!(crumbs[1]["kind"], "class");
    assert_eq!(dry["data"]["saved"], false);
    assert_eq!(
        dry["data"]["draft"]["intent"]["title"], "Can escalate",
        "the title is inferred"
    );
    assert!(dry["data"]["agentscript"]
        .as_str()
        .unwrap()
        .contains("on method \"EscalationService.canEscalate\""));
    assert!(
        !fixture.work.join(".crane/drafts/anchors").exists()
            || fs::read_dir(fixture.work.join(".crane/drafts/anchors"))
                .unwrap()
                .next()
                .is_none()
    );

    // Agents cannot draft or review; a person drafts, and the source stays clean
    let agent_add = fixture.as_agent(&[
        "anchor",
        "add",
        "--at",
        &format!("{SERVICE}:9"),
        "--meaning",
        MEANING,
    ]);
    assert!(!agent_add.status.success());
    fixture.ok(&[
        "anchor",
        "add",
        "--at",
        &format!("{SERVICE}:8"),
        "--title",
        "Eligibility",
        "--meaning",
        MEANING,
        "--owner",
        "Merchant Support",
        "--flow",
        "TicketEscalation",
        "--test",
        "eligibility_uses_creation_time",
    ]);
    assert_eq!(
        fixture.read(SERVICE),
        before,
        "guidance never writes into the source file"
    );
    let (_, pending) = envelope(&fixture, &["anchor", "list", "--status", "pending"]);
    assert_eq!(pending["data"]["rows"][0]["anchor_id"], "a-1", "{pending}");
    let (_, preview) = envelope(&fixture, &["context", "--at", &format!("{SERVICE}:9")]);
    assert_eq!(preview["data"]["review"], "PENDING");
    assert_eq!(preview["data"]["meaning_origin"], "authored, not reviewed");
    let agent_review =
        fixture.as_agent(&["anchor", "review", "a-1", "approve", "--reason", "self"]);
    assert!(!agent_review.status.success(), "an agent never approves");
    fixture.ok(&[
        "anchor",
        "review",
        "a-1",
        "approve",
        "--reason",
        "matches the SLA rule",
    ]);

    // The command output fixture: the compact card, revision normalized
    let shown = fixture.run(&["anchor", "show", "a-1", "--task", "MER-184"]);
    assert_eq!(shown.status.code(), Some(0), "{}", text(&shown));
    let card = String::from_utf8_lossy(&shown.stdout).replace("\r\n", "\n");
    let revision = git(&fixture.work, &["rev-parse", "HEAD"]);
    let card = card.replace(
        &format!("Current at {}…", &revision[..4]),
        "Current at REVI…",
    );
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/anchors/show-a1.txt");
    if std::env::var_os("CRANE_UPDATE_FIXTURES").is_some() {
        fs::write(&golden, &card).unwrap();
    }
    assert_eq!(
        card,
        fs::read_to_string(&golden).unwrap().replace("\r\n", "\n"),
        "the card matches {}",
        golden.display()
    );

    // The lookup JSON: identity, review, meaning, facts with evidence, scope, access
    let (code, lookup) = envelope(
        &fixture,
        &[
            "context",
            "--at",
            &format!("{SERVICE}:9"),
            "--task",
            "MER-184",
            "--agent",
        ],
    );
    assert_eq!(code, Some(0), "{lookup}");
    let data = &lookup["data"];
    assert_eq!(data["contract"], "crane-anchor/v1");
    assert_eq!(data["anchor_id"], "a-1");
    assert_eq!(data["version"], 1);
    assert_eq!(data["binding"], "RESOLVED");
    assert_eq!(data["review"], "CURRENT");
    assert_eq!(data["meaning"], MEANING);
    assert_eq!(data["owner"], "Merchant Support");
    assert_eq!(data["scope"]["flow_id"], "TicketEscalation");
    assert_eq!(data["scope"]["task_id"], "MER-184");
    assert_eq!(data["access"]["read"], true);
    assert_eq!(data["access"]["edit"], true);
    assert_eq!(data["attestation"]["state"], "VALID");
    assert_eq!(
        facts(data, "reads"),
        ["policy.sla.minutes", "ticket.createdAt", "ticket.status"]
    );
    let evidence = data["facts"][0]["evidence_ref"].as_str().unwrap();
    assert!(data["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|span| span["ref"] == evidence));
    assert_eq!(data["tests"][0]["name"], "eligibility_uses_creation_time");
    assert_eq!(data["tests"][0]["resolution"], "RESOLVED");
    assert!(data["budget"]["used"].as_u64().unwrap() <= 300);
    assert_eq!(data["subject"]["anchor_id"], "a-1");
    // Text and JSON describe the same result
    assert!(card.contains(data["text"].as_str().unwrap().lines().next().unwrap()));

    // A second session: 'crane-request' answers with the meaning; nothing runs
    let (code, answered) = hook(
        &fixture,
        "s2",
        "c1",
        "Bash",
        json!({"command": "crane-request anchor a-1"}),
    );
    assert_eq!(code, Some(2));
    assert!(
        answered.contains(MEANING) && answered.contains("Merchant Support"),
        "{answered}"
    );
    // A name used in two modules is never guessed
    let (_, ambiguous) = hook(
        &fixture,
        "s2",
        "c2",
        "Bash",
        json!({"command": "crane-request anchor EscalationService.canEscalate"}),
    );
    assert!(ambiguous.contains("ambiguous"), "{ambiguous}");

    // A third session reads the file: the hook injects the meaning once, then refers to it
    let file = fixture.work.join(SERVICE).to_string_lossy().to_string();
    let (code, first) = hook(&fixture, "s3", "r1", "Read", json!({"file_path": file}));
    assert_eq!(code, Some(0), "{first}");
    assert!(
        first.contains("Crane anchors") && first.contains(MEANING),
        "{first}"
    );
    let (_, second) = hook(&fixture, "s3", "r2", "Read", json!({"file_path": file}));
    assert!(
        second.contains("a-1 unchanged since it was delivered") && !second.contains(MEANING),
        "{second}"
    );

    // An agent suggests; the suggestion is unreviewed and the agent cannot approve it
    let (_, suggested) = hook(
        &fixture,
        "s2",
        "c3",
        "Bash",
        json!({"command": "crane-request anchor suggest a-1 --meaning 'Weekends do not pause the SLA clock.'"}),
    );
    assert!(suggested.contains("unreviewed"), "{suggested}");
    let (_, shown) = envelope(&fixture, &["anchor", "show", "a-1"]);
    assert_eq!(
        shown["data"]["meaning"], MEANING,
        "a suggestion changes nothing until reviewed"
    );
    assert!(!fixture
        .as_agent(&["anchor", "review", "a-1", "approve", "--reason", "mine"])
        .status
        .success());
    fixture.ok(&[
        "anchor",
        "review",
        "a-1",
        "reject",
        "--reason",
        "weekends are covered elsewhere",
    ]);
}

/** Functions, classes, nested object fields, routes, and SQL (embedded and in .sql files) bind
 * with their own identity; dynamic SQL is partial; shadowed names and the same method name in two
 * modules stay apart; literals are withheld
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn bindings_follow_identity_not_names() {
    let fixture = merchant();
    let dry = |at: &str, extra: &[&str]| {
        let mut args = vec!["anchor", "add", "--at", at, "--meaning", "x", "--dry-run"];
        args.extend(extra);
        let (code, value) = envelope(&fixture, &args);
        assert_eq!(code, Some(0), "{value}");
        value
    };
    let class = dry(&format!("{SERVICE}:8"), &["--scope", "class"]);
    assert_eq!(class["data"]["draft"]["binding"]["kind"], "class");
    assert_eq!(
        class["data"]["draft"]["binding"]["qualified"],
        "EscalationService"
    );

    let field = dry("src/escalation/policy.ts:3", &[]);
    assert_eq!(
        field["data"]["draft"]["binding"]["qualified"],
        "policy.sla.minutes"
    );
    assert!(
        // A request ID, digest or timestamp can contain those digits by chance.
        !field
            .to_string()
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|token| token == "240"),
        "literal values are withheld: {field}"
    );

    let route = dry("src/http/routes.ts:9", &[]);
    let binding = &route["data"]["draft"]["binding"];
    assert_eq!(binding["kind"], "endpoint");
    assert_eq!(binding["route"]["verb"], "POST");
    assert_eq!(binding["route"]["route"], "/tickets/{id}/escalate");
    assert_eq!(binding["route"]["framework"], "express");

    let embedded = dry("src/http/routes.ts:10", &[]);
    assert_eq!(
        embedded["data"]["draft"]["binding"]["sql"]["parameters"],
        json!(["$1"])
    );
    assert_eq!(
        embedded["data"]["draft"]["binding"]["sql"]["tables"],
        json!(["tickets"])
    );

    let file_query = dry("db/tickets.sql:2", &[]);
    let sql = &file_query["data"]["draft"]["binding"]["sql"];
    assert_eq!(sql["operation"], "SELECT");
    assert_eq!(sql["tables"], json!(["tickets", "escalation_policy"]));
    assert!(
        !file_query.to_string().contains("'closed'"),
        "SQL literals are withheld"
    );

    let dynamic = dry("src/http/routes.ts:16", &[]);
    let sql = &dynamic["data"]["draft"]["binding"]["sql"];
    assert_eq!(sql["dynamic"], true);
    assert!(sql["uncertainty"].as_str().is_some());
    let (_, partial) = envelope(&fixture, &["context", "--at", "src/http/routes.ts:16"]);
    assert!(
        partial["data"]["facts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|fact| fact["resolution"] == "PARTIAL"),
        "{partial}"
    );

    // The same method name in another module is a different entity
    let other = dry("src/billing/RefundService.ts:2", &[]);
    assert_eq!(
        other["data"]["draft"]["binding"]["qualified"],
        "EscalationService.canEscalate"
    );
    assert_ne!(
        other["data"]["draft"]["binding"]["module"],
        class["data"]["draft"]["binding"]["module"]
    );
    let ambiguous = fixture.run(&["context", "--at", "EscalationService.canEscalate"]);
    assert!(
        !ambiguous.status.success() && text(&ambiguous).contains("ambiguous"),
        "{}",
        text(&ambiguous)
    );
    let (code, qualified) = envelope(
        &fixture,
        &[
            "context",
            "--at",
            "src/billing/RefundService.ts:EscalationService.canEscalate",
        ],
    );
    assert_eq!(code, Some(0), "{qualified}");
    assert_eq!(facts(&qualified["data"], "reads"), ["refund.amount"]);

    // A shadowing parameter's reads are not the outer parameter's
    let shadowed = dry("src/billing/RefundService.ts:19", &[]);
    let reads = shadowed["data"]["draft"]["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|fact| fact["kind"] == "reads")
        .map(|fact| fact["value"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(reads, ["refund.status"]);
}

/** Formatting and inserted imports keep the review; a copy does not steal the identity; a move
 * keeps it (current only where the reviewer allowed moves); a behavior change makes the review
 * stale, an approval of a stale draft is refused, and a deletion leaves it unresolved
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn identity_survives_verified_changes_and_goes_stale_on_behavior() {
    let fixture = merchant();
    eligibility(&fixture, "format,line_shift,file_move");
    fixture.ok(&[
        "anchor",
        "add",
        "--at",
        &format!("{SERVICE}:17"),
        "--meaning",
        "Escalation happens only through canEscalate.",
    ]);
    fixture.ok(&["anchor", "review", "a-2", "approve", "--reason", "ok"]);
    let state = |fixture: &Fixture, id: &str| {
        let (code, value) = envelope(fixture, &["anchor", "show", id]);
        (code, value["data"].clone())
    };

    // Imports inserted and the code reformatted (quotes, semicolons, indentation)
    let source = fixture.read(SERVICE);
    let reformatted = format!(
        "import {{ strict }} from \"assert\";\n{}",
        source
            .replace("\"closed\"", "'closed'")
            .replace("return false;", "return false")
            .replace("    const age", "      const age")
    );
    fixture.write(SERVICE, &reformatted);
    let (code, data) = state(&fixture, "a-1");
    assert_eq!(
        (code, &data["binding"], &data["review"]),
        (Some(0), &json!("RESOLVED"), &json!("CURRENT")),
        "{data}"
    );

    // A copy elsewhere does not take the identity
    fixture.write("src/escalation/Copy.ts", &reformatted);
    let (_, data) = state(&fixture, "a-1");
    assert_eq!(data["entity"]["path"], SERVICE);
    assert!(
        data["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason["code"] == "COPY_EXISTS"),
        "{data}"
    );
    fs::remove_file(fixture.work.join("src/escalation/Copy.ts")).unwrap();

    // A move: the identity survives; a-1 allowed moves, a-2 did not
    fs::create_dir_all(fixture.work.join("src/escalation/core")).unwrap();
    let moved = "src/escalation/core/EscalationService.ts";
    fixture.write(
        moved,
        &reformatted
            .replace("\"./types\"", "\"../types\"")
            .replace("\"./policy\"", "\"../policy\""),
    );
    fs::remove_file(fixture.work.join(SERVICE)).unwrap();
    let (code, data) = state(&fixture, "a-1");
    assert_eq!(
        (code, &data["binding"], &data["review"]),
        (Some(0), &json!("RELOCATED"), &json!("CURRENT")),
        "{data}"
    );
    assert_eq!(data["entity"]["path"], moved);
    assert!(data["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason["code"] == "VERIFIED_MOVE"));
    let (code, data) = state(&fixture, "a-2");
    assert_eq!(
        (code, &data["binding"], &data["review"]),
        (Some(5), &json!("RELOCATED"), &json!("STALE")),
        "{data}"
    );
    assert!(data["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason["code"] == "MOVE_NOT_CARRIED"));

    // The owner records the move (a rebind is a reviewed version, with its diff)
    let (code, rebind) = envelope(
        &fixture,
        &[
            "anchor",
            "rebind",
            "a-1",
            "--to",
            &format!("{moved}:10"),
            "--reason",
            "moved into core",
        ],
    );
    assert_eq!(code, Some(4), "{rebind}");
    assert_eq!(rebind["reason_codes"], json!(["REBIND_NEEDS_REVIEW"]));
    fixture.ok(&[
        "anchor",
        "review",
        "a-1",
        "approve",
        "--reason",
        "verified move",
    ]);
    let (code, data) = state(&fixture, "a-1");
    assert_eq!(
        (code, &data["binding"], &data["version"]),
        (Some(0), &json!("RESOLVED"), &json!(2)),
        "{data}"
    );

    // A later behavior change makes the review visibly stale, with what changed
    let changed = fixture
        .read(moved)
        .replace("now - ticket.createdAt", "now - ticket.updatedAt");
    fixture.write(moved, &changed);
    let (code, data) = state(&fixture, "a-1");
    assert_eq!(
        (code, &data["review"]),
        (Some(5), &json!("STALE")),
        "{data}"
    );
    assert!(data["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason["code"] == "BODY_CHANGED"));
    assert_eq!(
        data["changed_since_review"]["removed"][0]["value"],
        "ticket.createdAt"
    );
    let card = text(&fixture.run(&["anchor", "show", "a-1"]));
    assert!(card.contains("Stale (BODY_CHANGED)"), "{card}");

    // A draft made now, then the code changes again: approving it is refused
    fixture.ok(&[
        "anchor",
        "add",
        "--id",
        "a-1",
        "--at",
        &format!("{moved}:10"),
        "--meaning",
        "Uses updatedAt now.",
    ]);
    fixture.write(
        moved,
        &fixture
            .read(moved)
            .replace("\"closed\"", "\"done\"")
            .replace("'closed'", "'done'"),
    );
    let (code, refused) = envelope(
        &fixture,
        &["anchor", "review", "a-1", "approve", "--reason", "ok"],
    );
    assert_eq!(code, Some(3), "{refused}");
    assert_eq!(refused["reason_codes"], json!(["STALE_DRAFT"]));

    // A deletion leaves the anchor unresolved; it is never reassigned to a same-named method
    let without = fixture.read(moved);
    let start = without.find("  canEscalate(").unwrap();
    let end = without[start..].find("\n  }\n").unwrap() + start + 5;
    fixture.write(moved, &format!("{}{}", &without[..start], &without[end..]));
    let (code, data) = state(&fixture, "a-1");
    assert_eq!(
        (code, &data["binding"]),
        (Some(5), &json!("UNRESOLVED")),
        "{data}"
    );
    assert!(
        data["entity"].is_null() || data["entity"]["path"] != "src/billing/RefundService.ts",
        "{data}"
    );
}

/** Policy is approved apart from meaning; a target cannot remove an inherited protection, which
 * wins in the lookup, in approve-policy, and in the agent's hook (with a minimal reason and an
 * allowed next action); removing the protection takes effect at once
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn inherited_protection_wins_and_revocation_is_immediate() {
    let fixture = merchant();
    // A legacy selection over the whole class
    let protect = fixture.ok(&[
        "protect",
        SERVICE,
        "start-line",
        "4",
        "end-line",
        "22",
        "name",
        "escalation",
        "context",
        "Frozen for the audit",
    ]);
    let selection = common::selection_id(&protect);
    let (code, legacy) = envelope(
        &fixture,
        &["context", "--at", &format!("{SERVICE}:12"), "--agent"],
    );
    assert_eq!(legacy["data"]["binding"], "NONE", "{legacy}");
    assert_eq!(code, Some(0));
    assert_eq!(
        legacy["data"]["restrictions"][0]["rule_id"],
        format!("selection:{selection}"),
        "a legacy selection still applies"
    );
    assert_eq!(legacy["data"]["access"]["edit"], false);

    fixture.ok(&[
        "anchor",
        "add",
        "--at",
        &format!("{SERVICE}:9"),
        "--meaning",
        MEANING,
        "--owner",
        "Merchant Support",
        "--mode",
        "target",
    ]);
    let (_, approved) = envelope(
        &fixture,
        &[
            "anchor",
            "review",
            "a-1",
            "approve",
            "--reason",
            "meaning is right",
        ],
    );
    assert_eq!(approved["data"]["policy_pending"], true, "{approved}");
    let (_, shown) = envelope(&fixture, &["anchor", "show", "a-1", "--agent"]);
    assert_eq!(shown["data"]["policy"]["state"], "PENDING_APPROVAL");
    assert_eq!(
        shown["data"]["access"]["edit"], false,
        "approving meaning never widens edit access"
    );
    assert_eq!(
        shown["data"]["conflicts"][0]["code"],
        "INHERITED_PROTECTION_WINS"
    );
    let (code, refused) = envelope(
        &fixture,
        &[
            "anchor",
            "review",
            "a-1",
            "approve-policy",
            "--reason",
            "go",
        ],
    );
    assert_eq!(code, Some(3), "{refused}");
    assert_eq!(
        refused["reason_codes"],
        json!(["INHERITED_PROTECTION_WINS"])
    );

    // The agent's edit is denied with the anchor, the rule, and what it may do next
    let file = fixture.work.join(SERVICE).to_string_lossy().to_string();
    let (code, denied) = hook(
        &fixture,
        "d1",
        "e1",
        "Edit",
        json!({"file_path": file, "old_string": "now - ticket.createdAt", "new_string": "now - ticket.updatedAt"}),
    );
    assert_eq!(code, Some(2), "{denied}");
    assert!(
        denied.contains("a-1")
            && denied.contains("crane-request anchor a-1")
            && denied.contains(&selection),
        "{denied}"
    );
    assert!(
        !denied.contains(MEANING),
        "a denied call gets the reason, not the context"
    );

    // Revoking the protection takes effect on the next lookup; then the target can be approved
    fixture.ok(&[
        "selection",
        "remove",
        &selection,
        "--reason",
        "audit finished",
    ]);
    let (_, shown) = envelope(&fixture, &["anchor", "show", "a-1", "--agent"]);
    assert_eq!(shown["data"]["access"]["edit"], true, "{shown}");
    assert!(shown["data"]["conflicts"].as_array().unwrap().is_empty());
    let (code, active) = envelope(
        &fixture,
        &[
            "anchor",
            "review",
            "a-1",
            "approve-policy",
            "--reason",
            "go",
        ],
    );
    assert_eq!(code, Some(0), "{active}");
    let (_, shown) = envelope(&fixture, &["anchor", "show", "a-1"]);
    assert_eq!(shown["data"]["policy"]["state"], "ACTIVE");
    assert!(shown["data"]["obligation"]
        .as_str()
        .unwrap()
        .contains("requires this code to change"));
}

/** A low-privilege session (observe mode) sees no table names, statement shapes, literals, or test
 * descriptions; its restrictions survive the tightest budget
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn low_privilege_sessions_see_no_hidden_details() {
    let fixture = merchant();
    eligibility(&fixture, "format,line_shift");
    fixture.ok(&[
        "anchor",
        "add",
        "--at",
        "db/tickets.sql:2",
        "--meaning",
        "Overdue means past the SLA from creation.",
    ]);
    fixture.ok(&["anchor", "review", "a-2", "approve", "--reason", "ok"]);

    let (_, low) = envelope(
        &fixture,
        &["anchor", "show", "a-2", "--agent", "--mode", "observe"],
    );
    let data = &low["data"];
    let rendered = data.to_string();
    assert!(!rendered.contains("escalation_policy"), "{rendered}");
    assert!(facts(data, "table").is_empty());
    assert!(data["hidden_facts"].as_u64().unwrap() > 0);
    assert_eq!(data["entity"]["signature"], "(hidden for this session)");
    assert_eq!(data["access"]["edit"], false);
    let (_, full) = envelope(&fixture, &["anchor", "show", "a-2"]);
    assert!(
        full["data"].to_string().contains("escalation_policy"),
        "a person with access sees the tables"
    );

    let (_, low) = envelope(
        &fixture,
        &["anchor", "show", "a-1", "--agent", "--mode", "observe"],
    );
    assert!(
        low["data"]["tests"][0]["name"].is_null(),
        "{}",
        low["data"]["tests"]
    );
    assert!(!low["data"]["text"]
        .as_str()
        .unwrap()
        .contains("eligibility_uses_creation_time"));

    // The tightest budget cuts text but keeps the restriction, and says it was cut
    let (_, tight) = envelope(
        &fixture,
        &[
            "anchor", "show", "a-1", "--agent", "--mode", "observe", "--budget", "40",
        ],
    );
    let budget = &tight["data"]["budget"];
    assert_eq!(budget["truncated"], true, "{budget}");
    assert!(budget["method"].as_str().unwrap().contains("estimate"));
    assert!(
        tight["data"]["text"]
            .as_str()
            .unwrap()
            .contains("Restricted"),
        "{}",
        tight["data"]["text"]
    );
}

/** The signed store round-trips and a tampered one is caught; an unsaved buffer is a preview that
 * cannot be signed; another worktree sees its own code; concurrent refreshes agree
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn persistence_previews_worktrees_and_concurrent_refresh() {
    let fixture = merchant();
    eligibility(&fixture, "format,line_shift");

    // Persistence round trip: the store is signed with its attestation
    let store = fixture.crane_json("anchors.json");
    assert_eq!(store["format"], "crane-anchors/v1");
    let version = &store["anchors"]["a-1"]["versions"][0];
    assert_eq!(version["intent"]["meaning"], MEANING);
    assert!(version["attestation"]["signature"]
        .as_str()
        .is_some_and(|signature| !signature.is_empty()));
    let (_, shown) = envelope(&fixture, &["anchor", "show", "a-1"]);
    assert_eq!(shown["data"]["attestation"]["state"], "VALID");

    // An unsaved buffer is a preview: shown, never signed
    let buffer = fixture.root.path().join("buffer.ts");
    fs::write(
        &buffer,
        fixture
            .read(SERVICE)
            .replace("now - ticket.createdAt", "now - ticket.updatedAt"),
    )
    .unwrap();
    let (_, preview) = envelope(
        &fixture,
        &[
            "context",
            "--at",
            &format!("{SERVICE}:9"),
            "--buffer",
            &buffer.to_string_lossy(),
        ],
    );
    assert_eq!(preview["data"]["freshness"], "PREVIEW", "{preview}");
    assert_eq!(preview["data"]["review"], "STALE");
    assert_eq!(preview["data"]["subject"]["preview"], true);
    fixture.ok(&[
        "anchor",
        "add",
        "--id",
        "a-1",
        "--at",
        &format!("{SERVICE}:9"),
        "--meaning",
        "Uses updatedAt.",
        "--buffer",
        &buffer.to_string_lossy(),
    ]);
    let (code, refused) = envelope(
        &fixture,
        &["anchor", "review", "a-1", "approve", "--reason", "ok"],
    );
    assert_eq!(code, Some(3), "{refused}");
    assert_eq!(refused["reason_codes"], json!(["PREVIEW_NOT_SIGNABLE"]));
    fixture.ok(&[
        "anchor",
        "review",
        "a-1",
        "reject",
        "--reason",
        "preview only",
    ]);
    let (_, saved) = envelope(&fixture, &["anchor", "show", "a-1"]);
    assert_eq!(
        saved["data"]["review"], "CURRENT",
        "the saved file is unchanged"
    );

    // Concurrent refreshes of the shared cache agree, and lookups after them are correct
    let children = (0..4)
        .map(|_| {
            fixture
                .command(&["anchor", "refresh", "--format", "json"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect::<Vec<_>>();
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", text(&output));
    }
    let (_, after) = envelope(&fixture, &["anchor", "show", "a-1"]);
    assert_eq!(after["data"]["review"], "CURRENT");

    // Another worktree with changed code sees STALE there, while this one stays CURRENT
    fixture.commit("anchors");
    let other = fixture.root.path().join("other");
    git(
        &fixture.work,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            other.to_str().unwrap(),
        ],
    );
    let changed = fs::read_to_string(other.join(SERVICE))
        .unwrap()
        .replace("now - ticket.createdAt", "now - ticket.updatedAt");
    fs::write(other.join(SERVICE), changed).unwrap();
    let in_other = fixture
        .command(&["anchor", "show", "a-1", "--format", "json"])
        .current_dir(&other)
        .output()
        .unwrap();
    let in_other: Value =
        serde_json::from_slice(&in_other.stdout).unwrap_or_else(|_| panic!("{}", text(&in_other)));
    assert_eq!(in_other["data"]["review"], "STALE", "{in_other}");
    let (_, here) = envelope(&fixture, &["anchor", "show", "a-1"]);
    assert_eq!(here["data"]["review"], "CURRENT");

    // Tampering with the signed store is caught
    let path = fixture.work.join(".crane/anchors.json");
    let tampered = fs::read_to_string(&path)
        .unwrap()
        .replace("never restart it", "always restart it");
    fs::write(&path, tampered).unwrap();
    let output = fixture.run(&["anchor", "show", "a-1"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("INTEGRITY_FAILED") && !text(&output).contains("always restart"),
        "{}",
        text(&output)
    );
    let (_, hooked) = hook(
        &fixture,
        "t1",
        "r1",
        "Read",
        json!({"file_path": fixture.work.join(SERVICE).to_string_lossy()}),
    );
    assert!(
        !hooked.contains("always restart"),
        "a tampered meaning never reaches an agent: {hooked}"
    );
}
