// Change impact analysis through the real binary, on the MER-184 merchant fixture: the two demo
// patches against golden summaries (staged, range, and an isolated candidate patch), a hypothetical
// symbol query, explain, agreement between the text, JSON, Markdown (PR report), agent, and upload
// serializations, hidden code for an agent and in the upload, a newer analysis superseding an older
// one, a repository without Crane, and unknown revisions (the operator's read-only patterns are
// unit-tested in src/trust/agent_commands.rs). Warm and cold latency are measured and printed
// (they are not asserted: machines differ).

mod common;

use std::fs;
use std::path::Path;
use std::time::Instant;

use common::{git, text, Fixture};
use serde_json::{json, Value};

/** The eligibility service the clock patch changes */
const SERVICE: &str = "src/escalation/EscalationService.ts";
/** The ticket card the label patch changes */
const CARD: &str = "src/ui/TicketCard.tsx";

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
            fs::write(
                &target,
                fs::read_to_string(entry.path())
                    .unwrap()
                    .replace("\r\n", "\n"),
            )
            .unwrap();
        }
    }
}

/** A fixture file's path
 * Input
    - name: &str - path under tests/fixtures/impact
 * Output
    - std::path::PathBuf
*/
fn fixture_file(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/impact")
        .join(name)
}

/** The merchant app committed in a fresh clone, without 'crane init' (impact needs none)
 * Input
    - None
 * Output
    - Fixture
*/
fn merchant() -> Fixture {
    let fixture = Fixture::new();
    copy_tree(&fixture_file("merchant"), &fixture.work);
    fixture.commit("merchant app");
    fixture
}

/** Apply a demo patch to the working tree
 * Input
    - fixture: &Fixture - repository
    - name: &str - sla-clock or ui-label
 * Output
    - None (panics on failure)
*/
fn apply(fixture: &Fixture, name: &str) {
    git(
        &fixture.work,
        &[
            "apply",
            fixture_file(&format!("patches/{name}.patch"))
                .to_str()
                .unwrap(),
        ],
    );
}

/** The golden summary lines of a demo patch
 * Input
    - name: &str - sla-clock or ui-label
 * Output
    - Vec<String>
*/
fn golden(name: &str) -> Vec<String> {
    fs::read_to_string(fixture_file(&format!("golden/{name}.txt")))
        .unwrap()
        .replace("\r\n", "\n")
        .lines()
        .map(String::from)
        .collect()
}

/** The summary lines of the text view, evidence ids removed
 * Input
    - output: &str - 'crane impact' text output
 * Output
    - Vec<String>
*/
fn summary_lines(output: &str) -> Vec<String> {
    let labels = [
        "Changed",
        "Upstream",
        "Downstream",
        "Risk",
        "Gap",
        "Verify",
        "Subject",
    ];
    output
        .lines()
        .filter(|line| {
            labels
                .iter()
                .any(|label| line.starts_with(&format!("{label} ")))
        })
        .map(|line| line.split("  [ev-").next().unwrap().trim_end().to_string())
        .collect()
}

/** The summary of a JSON report as label-padded lines
 * Input
    - report: &Value - report
 * Output
    - Vec<String>
*/
fn report_lines(report: &Value) -> Vec<String> {
    report["summary"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| {
            format!(
                "{:<11} {}",
                line["label"].as_str().unwrap(),
                line["text"].as_str().unwrap()
            )
        })
        .collect()
}

/** Run 'crane impact ... --format json' and return its data (the report)
 * Input
    - fixture: &Fixture - repository
    - args: &[&str] - options after 'impact'
 * Output
    - (Value envelope, Value report)
*/
fn json_report(fixture: &Fixture, args: &[&str]) -> (Value, Value) {
    let mut all = vec!["impact"];
    all.extend(args);
    all.extend(["--format", "json"]);
    let (ok, envelope) = fixture.json(&all);
    assert!(ok, "{envelope:#}");
    let report = envelope["data"].clone();
    (envelope, report)
}

/** Ask through the agent's hook, as Claude Code would run a Bash command
 * Input
    - fixture: &Fixture - repository
    - call: &str - tool call id
    - command: &str - the command
 * Output
    - String the hook's answer
*/
fn ask(fixture: &Fixture, call: &str, command: &str) -> String {
    let output = fixture.hook(
        "claude",
        "pre-tool-use",
        &json!({"session_id": "impact-1", "tool_use_id": call, "cwd": fixture.work.to_string_lossy(), "tool_name": "Bash", "tool_input": {"command": command}}),
    );
    text(&output)
}

/** The staged clock change prints the golden five lines with evidence, its JSON is the same
 * report, and nothing in the repository changed
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_staged_clock_change_matches_the_golden_summary() {
    let fixture = merchant();
    apply(&fixture, "sla-clock");
    git(&fixture.work, &["add", "-A"]);
    let started = Instant::now();
    let output = fixture.ok(&["impact", "--staged"]);
    let cold = started.elapsed();
    assert_eq!(summary_lines(&output), golden("sla-clock"), "{output}");
    assert!(output.contains("staged"), "the state is shown: {output}");
    assert!(output.contains("coverage complete"), "{output}");
    assert!(!output.contains("SUPERSEDED"), "{output}");
    assert!(
        output
            .lines()
            .any(|line| line.starts_with("Changed") && line.contains("[ev-")),
        "every statement links its evidence: {output}"
    );
    let started = Instant::now();
    let (envelope, report) = json_report(&fixture, &["--staged"]);
    let warm = started.elapsed();
    println!(
        "impact latency on the merchant fixture: cold {} ms, warm (cached) {} ms",
        cold.as_millis(),
        warm.as_millis()
    );
    assert_eq!(envelope["status"], "ok");
    assert_eq!(report["schema"], "crane-impact/v1");
    assert_eq!(report["subject"]["kind"], "staged");
    assert_eq!(report["base"]["kind"], "commit");
    assert_eq!(report["candidate"]["kind"], "index");
    assert_eq!(report_lines(&report), golden("sla-clock"));
    assert_eq!(
        report["cache"], "hit",
        "the second run reuses the cached analysis"
    );
    assert!(report["tests"]
        .as_array()
        .unwrap()
        .iter()
        .all(|test| test["state"] == "suggested"));
    // Read-only: the index and working tree are as the test left them
    assert_eq!(
        git(&fixture.work, &["status", "--porcelain"]),
        format!("M  {SERVICE}")
    );
}

/** A committed range in JSON, and the UI change's golden summary
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_range_compares_two_commits() {
    let fixture = merchant();
    apply(&fixture, "ui-label");
    fixture.commit("relabel the button");
    let (envelope, report) = json_report(
        &fixture,
        &["--base", "HEAD~1", "--head", "HEAD", "--no-cache"],
    );
    assert_eq!(report_lines(&report), golden("ui-label"));
    assert_eq!(report["base"]["reference"], "HEAD~1");
    assert_eq!(report["candidate"]["kind"], "commit");
    assert_ne!(report["base"]["revision"], report["candidate"]["revision"]);
    assert_eq!(envelope["refs"]["report"], report["id"]);
    let unknown = fixture.run(&["impact", "--base", "nope", "--head", "HEAD"]);
    assert_eq!(unknown.status.code(), Some(5), "{}", text(&unknown));
    assert!(
        text(&unknown).contains("REVISION_NOT_FOUND"),
        "{}",
        text(&unknown)
    );
}

/** A candidate patch is evaluated in an isolated workspace: the checkout and its worktree list
 * stay untouched; a patch that does not apply is unresolved
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_candidate_patch_is_evaluated_in_isolation() {
    let fixture = merchant();
    let before = fixture.read(SERVICE);
    let patch = fixture_file("patches/sla-clock.patch");
    let (_, report) = json_report(
        &fixture,
        &["--patch", patch.to_str().unwrap(), "--no-cache"],
    );
    assert_eq!(report_lines(&report), golden("sla-clock"));
    assert_eq!(report["subject"]["kind"], "patch");
    assert_eq!(report["candidate"]["kind"], "patch");
    assert_eq!(fixture.read(SERVICE), before);
    assert_eq!(git(&fixture.work, &["status", "--porcelain"]), "");
    assert_eq!(
        git(&fixture.work, &["worktree", "list"]).lines().count(),
        1,
        "the scratch worktree is removed"
    );
    fixture.write(
        "bad.patch",
        "diff --git a/none.ts b/none.ts\n--- a/none.ts\n+++ b/none.ts\n@@ -1 +1 @@\n-a\n+b\n",
    );
    let refused = fixture.run(&["impact", "--patch", "bad.patch"]);
    assert_eq!(refused.status.code(), Some(5), "{}", text(&refused));
    assert!(
        text(&refused).contains("PATCH_DOES_NOT_APPLY"),
        "{}",
        text(&refused)
    );
    assert_eq!(git(&fixture.work, &["worktree", "list"]).lines().count(), 1);
}

/** A symbol query without a change is labeled hypothetical, and 'explain' gives the evidence of a
 * finding from the latest report
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_symbol_query_is_hypothetical_and_explainable() {
    let fixture = merchant();
    let (envelope, report) =
        json_report(&fixture, &["--at", &format!("{SERVICE}:8"), "--no-cache"]);
    assert!(
        envelope["reason_codes"]
            .as_array()
            .unwrap()
            .contains(&json!("HYPOTHETICAL")),
        "{envelope:#}"
    );
    assert_eq!(report["subject"]["hypothetical"], true);
    assert_eq!(report["summary"][0]["label"], "Subject");
    let finding = report["upstream"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["entity"] == "TicketController.escalate")
        .unwrap();
    let id = finding["id"].as_str().unwrap();
    let explained = fixture.ok(&["impact", "explain", id]);
    assert!(
        explained.contains("TicketController.escalate"),
        "{explained}"
    );
    assert!(
        explained.contains("src/http/TicketController.ts"),
        "{explained}"
    );
    let (_, data) = fixture.json(&["impact", "explain", id, "--format", "json"]);
    assert_eq!(data["data"]["entry"]["id"], id);
    assert!(!data["data"]["evidence"].as_array().unwrap().is_empty());
    let unknown = fixture.run(&["impact", "explain", "f-nothing"]);
    assert_eq!(unknown.status.code(), Some(5));
    let nowhere = fixture.run(&["impact", "--at", &format!("{SERVICE}:999")]);
    assert_eq!(nowhere.status.code(), Some(5), "{}", text(&nowhere));
    assert!(
        text(&nowhere).contains("NO_ENTITY_AT"),
        "{}",
        text(&nowhere)
    );
}

/** The text view, the JSON report, the Markdown (PR) report, the agent's hook answer, and the
 * upload carry the same five lines
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn every_serialization_agrees() {
    let fixture = merchant();
    fixture.ok(&["repo", "--https", fixture.remote_url().as_str()]);
    fixture.ok(&["init"]);
    fixture.ok(&["checkpoint", "baseline"]);
    fixture.commit("crane");
    apply(&fixture, "sla-clock");
    git(&fixture.work, &["add", "-A"]);
    let text_view = summary_lines(&fixture.ok(&[
        "impact",
        "--staged",
        "--markdown",
        "impact.md",
        "--report",
        "impact.json",
    ]));
    let report: Value = serde_json::from_str(&fixture.read("impact.json")).unwrap();
    let markdown = fixture.read("impact.md");
    let markdown_lines = markdown
        .lines()
        .filter_map(|line| line.strip_prefix("| **"))
        .map(|line| {
            let (label, rest) = line.split_once("** | ").unwrap();
            let text = rest.trim_end_matches(" |").split(" <sub>").next().unwrap();
            format!("{label:<11} {text}")
        })
        .collect::<Vec<_>>();
    let agent = ask(&fixture, "a1", "crane-request impact --staged");
    let agent_lines = summary_lines(&agent);
    let (_, upload) = fixture.json(&["flow", "report", "--format", "json"]);
    let uploaded = upload["data"]["impact"]["reports"]
        .as_array()
        .map(|reports| {
            reports
                .iter()
                .find(|candidate| candidate["id"] == report["id"])
                .cloned()
        })
        .unwrap_or_default();
    assert_eq!(text_view, report_lines(&report));
    assert_eq!(markdown_lines, text_view, "{markdown}");
    assert_eq!(agent_lines, text_view, "{agent}");
    assert!(agent.contains("read-only"), "{agent}");
    let uploaded =
        uploaded.unwrap_or_else(|| panic!("the person's report is in the upload: {upload:#}"));
    assert_eq!(report_lines(&uploaded), text_view);
    assert_eq!(
        uploaded["subject"]["worktree"], "",
        "the machine's path is not uploaded"
    );
    assert!(markdown.contains("none has run"), "{markdown}");
}

/** Hidden code: an agent's report omits a Restricted zone from lines, counts, findings, evidence,
 * and JSON; a person's upload redacts it too; the person's own view keeps it
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn hidden_code_is_absent_for_agents_and_uploads() {
    let fixture = merchant();
    fixture.ok(&["repo", "--https", fixture.remote_url().as_str()]);
    fixture.ok(&["init"]);
    fixture.write(".crane/governance.yaml", "version: 1\nzones:\n  - id: jobs\n    description: Background jobs\n    selectors:\n      paths: [\"src/jobs/**\"]\n    criticality: restricted\n    autonomy_ceiling: observe\n");
    fixture.ok(&["governance", "sign"]);
    fixture.ok(&["checkpoint", "baseline"]);
    fixture.commit("crane");
    apply(&fixture, "sla-clock");
    git(&fixture.work, &["add", "-A"]);
    let (_, person) = json_report(&fixture, &["--staged", "--no-cache"]);
    assert!(
        serde_json::to_string(&person)
            .unwrap()
            .contains("EscalationWorker"),
        "a person sees the job"
    );
    let (_, agent) = json_report(&fixture, &["--staged", "--agent", "--no-cache"]);
    let agent_json = serde_json::to_string(&agent).unwrap();
    assert!(
        !agent_json.contains("EscalationWorker") && !agent_json.contains("src/jobs/"),
        "{agent_json}"
    );
    assert!(
        agent["subject"]["viewer"]
            .as_str()
            .unwrap()
            .starts_with("agent"),
        "{}",
        agent["subject"]["viewer"]
    );
    assert_eq!(
        agent["totals"]["upstream"].as_u64().unwrap() as usize,
        agent["upstream"].as_array().unwrap().len()
    );
    let hook = ask(&fixture, "a2", "crane-request impact --staged");
    assert!(!hook.contains("EscalationWorker"), "{hook}");
    let (_, upload) = fixture.json(&["flow", "report", "--format", "json"]);
    let uploaded = serde_json::to_string(&upload["data"]["impact"]).unwrap();
    assert!(uploaded.contains("canEscalate"), "{uploaded}");
    assert!(
        !uploaded.contains("EscalationWorker") && !uploaded.contains("src/jobs/"),
        "{uploaded}"
    );
}

/** A newer analysis supersedes an older one: an older request finishing later never replaces it
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_newer_analysis_supersedes_an_older_one() {
    let fixture = merchant();
    apply(&fixture, "sla-clock");
    let (newer_envelope, newer) = json_report(&fixture, &["--request-time", "2000", "--no-cache"]);
    assert!(!newer_envelope["reason_codes"]
        .as_array()
        .unwrap()
        .contains(&json!("SUPERSEDED")));
    let (older_envelope, _) = json_report(&fixture, &["--request-time", "1000", "--no-cache"]);
    assert!(
        older_envelope["reason_codes"]
            .as_array()
            .unwrap()
            .contains(&json!("SUPERSEDED")),
        "{older_envelope:#}"
    );
    let (_, explained) = fixture.json(&[
        "impact",
        "explain",
        newer["changed"][0]["id"].as_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        explained["data"]["report"], newer["id"],
        "the latest report is still the newer one"
    );
}

/** Without Crane set up, analysis works offline and leaves no '.crane'; the no-change case says so
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_repository_without_crane_is_unaffected() {
    let fixture = merchant();
    let clean = fixture.ok(&["impact", "--no-cache"]);
    assert!(
        clean.contains("No analyzed entity changed") || clean.contains("nothing to analyze"),
        "{clean}"
    );
    fixture.write(
        CARD,
        &fixture.read(CARD).replace("      <span", "        <span"),
    );
    let formatted = fixture.ok(&["impact", "--no-cache"]);
    assert!(
        formatted.contains("No semantic change detected in analyzed code"),
        "{formatted}"
    );
    assert!(!formatted.contains("Risk"), "{formatted}");
    assert!(!fixture.work.join(".crane").exists());
}
