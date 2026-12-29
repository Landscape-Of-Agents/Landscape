// Unit tests of PR verification: the verdict table, webhook verification and event mapping,
// scheduling (idempotency, reruns, supersession, closure), late results, shared heads, the Checks
// API publisher (annotation batches, resumption after a partial write, rate limits, lost
// permission), rendering of hostile text, attestations, imported test evidence, and the App JWT.
// The GitHub API here is a recording fake (FakeGitHub) that lives only in this test module; no test
// talks to a live GitHub, and no credential is used (the RSA key is a test-only fixture).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use super::evaluate::{
    decide, read_test_evidence, Settings, TEST_EVIDENCE_DOMAIN, TEST_EVIDENCE_SCHEMA,
};
use super::github::client::{Response, Transport};
use super::github::publish::{self, Authorize, Place, Target};
use super::github::worker::Worker;
use super::github::{self as app, Config, Repository};
use super::ledger::{Job, Ledger, Publication, Scheduled, Trigger};
use super::model::{Change, Control, Finding, Report, Subject, CHECK_NAME, SCHEMA};
use super::{attest, render};
use crate::trust::crypto::{canonical_json, SigningIdentity};

const BASE: &str = "1ad4000000000000000000000000000000000001";
const HEAD1: &str = "f2b9000000000000000000000000000000000001";
const HEAD2: &str = "f2b9000000000000000000000000000000000002";
const RELEASE: &str = "7e1e000000000000000000000000000000000001";

/** A rejected test evidence case: file name, how it is changed, the expected error code */
type Case = (&'static str, Box<dyn Fn(&mut Value)>, &'static str);

/** A control
 * Input
    - id: &str - control ID
    - required: bool - mandatory
    - state: &str - state
 * Output
    - Control
*/
fn control(id: &str, required: bool, state: &str) -> Control {
    Control {
        id: id.into(),
        title: id.into(),
        required,
        applicability: if state == "not_applicable" {
            "not_applicable"
        } else {
            "applicable"
        }
        .into(),
        state: state.into(),
        result: state.into(),
        ..Control::default()
    }
}

/** A report with the given control states, decided
 * Input
    - states: &[(&str, bool, &str)] - (control, required, state)
    - findings: Vec<Finding> - findings
    - settings: &Settings - settings
 * Output
    - Report
*/
fn report(states: &[(&str, bool, &str)], findings: Vec<Finding>, settings: &Settings) -> Report {
    let mut report = Report {
        schema: SCHEMA.into(),
        check: CHECK_NAME.into(),
        subject: Subject {
            repository_id: "repo".into(),
            target_base: BASE.into(),
            comparison_base: BASE.into(),
            head: HEAD1.into(),
            evaluated: HEAD1.into(),
            applies_to: "pr_diff".into(),
            policy_version: "pv_1:abcd".into(),
            attempt: 1,
            ..Subject::default()
        },
        controls: states
            .iter()
            .map(|(id, required, state)| control(id, *required, state))
            .collect(),
        findings,
        changes: vec![Change {
            path: "src/a.js".into(),
            status: "modified".into(),
            kind: "text".into(),
            examined: true,
            ..Change::default()
        }],
        ..Report::default()
    };
    decide(&mut report, settings, Some("support-platform"));
    report.id = report.content_id();
    report
}

/** A mandatory violation finding at a line
 * Input
    - control: &str - control
    - path: &str - file
    - line: u32 - line
 * Output
    - Finding
*/
fn violation(control: &str, path: &str, line: u32) -> Finding {
    Finding {
        id: super::model::finding_id(control, "X", None, Some(path), Some(line)),
        control: control.into(),
        code: "PROTECTED_CHANGED".into(),
        mandatory: true,
        kind: "violation".into(),
        message: "protected selection changed".into(),
        remedy: "Restore it".into(),
        path: Some(path.into()),
        line: Some(line),
        origin: "ci".into(),
        ..Finding::default()
    }
}

/** Every condition of the verdict table maps to its verdict and gate; unresolved never passes */
#[test]
fn verdicts_follow_the_table() {
    let settings = Settings::default();
    let verified = report(
        &[
            ("protected_code", true, "passed"),
            ("impact", false, "advisory"),
        ],
        vec![],
        &settings,
    );
    assert_eq!(
        (verified.verdict.as_str(), verified.gate.outcome.as_str()),
        ("VERIFIED", "success")
    );
    assert!(!verified.gate.enforced && verified.gate.reason.contains("report only"));
    let blocked = report(
        &[
            ("protected_code", true, "failed"),
            ("flow_contracts", true, "incomplete"),
        ],
        vec![violation("protected_code", "src/a.js", 3)],
        &settings,
    );
    assert_eq!(
        (blocked.verdict.as_str(), blocked.gate.outcome.as_str()),
        ("CHANGES_REQUIRED", "failure")
    );
    assert!(
        blocked.headline.contains("protected code in src/a.js")
            && blocked.action.contains("support-platform")
    );
    let incomplete = report(
        &[
            ("protected_code", true, "passed"),
            ("required_tests", true, "incomplete"),
        ],
        vec![],
        &settings,
    );
    assert_eq!(
        (
            incomplete.verdict.as_str(),
            incomplete.gate.outcome.as_str()
        ),
        ("INCOMPLETE", "failure")
    );
    let review = report(&[("governance_changes", true, "review")], vec![], &settings);
    assert_eq!(
        review.gate.outcome, "failure",
        "a policy change in the candidate cannot approve itself"
    );
    let excepted = report(&[("flow_contracts", true, "excepted")], vec![], &settings);
    assert_eq!(
        (excepted.verdict.as_str(), excepted.gate.outcome.as_str()),
        ("EXCEPTION_APPLIED", "success")
    );
    let none = report(
        &[
            ("protected_code", true, "not_applicable"),
            ("baseline", true, "passed"),
        ],
        vec![],
        &settings,
    );
    assert_eq!(
        (none.verdict.as_str(), none.gate.outcome.as_str()),
        ("NO_APPLICABLE_CONTROLS", "success")
    );
    let strict = Settings {
        no_applicable_passes: false,
        ..Settings::default()
    };
    let blocked_none = report(
        &[
            ("protected_code", true, "not_applicable"),
            ("baseline", true, "passed"),
        ],
        vec![],
        &strict,
    );
    assert_eq!(blocked_none.gate.outcome, "failure");
    let optional = report(
        &[
            ("protected_code", true, "passed"),
            ("agent_activity", false, "failed"),
        ],
        vec![],
        &settings,
    );
    assert_eq!(
        optional.verdict, "VERIFIED",
        "an optional control never decides"
    );
    for item in [&verified, &blocked, &incomplete, &excepted, &none] {
        assert!(
            matches!(item.gate.outcome.as_str(), "success" | "failure"),
            "never neutral or skipped"
        );
    }
    let enforced = report(
        &[("protected_code", true, "passed")],
        vec![],
        &Settings {
            enforced: true,
            ..Settings::default()
        },
    );
    assert!(enforced.gate.enforced && !enforced.gate.reason.contains("report only"));
}

/** Two pull requests sharing a head with different target bases are different subjects; the
 * delivery and attempt are not part of the key */
#[test]
fn subjects_bind_the_target_base() {
    let one = Subject {
        repository_id: "r".into(),
        pull_request: Some(1),
        target_base: BASE.into(),
        head: HEAD2.into(),
        evaluated: HEAD2.into(),
        applies_to: "pr_diff".into(),
        ..Subject::default()
    };
    let two = Subject {
        pull_request: Some(2),
        target_base: RELEASE.into(),
        ..one.clone()
    };
    assert_ne!(one.key(), two.key());
    let redelivered = Subject {
        event_id: Some("other".into()),
        attempt: 7,
        ..one.clone()
    };
    assert_eq!(one.key(), redelivered.key());
}

/** The test App configuration
 * Input
    - path: &str - local clone
 * Output
    - Config
*/
fn config(path: &str) -> Config {
    Config {
        app_id: 1001,
        api_url: "https://api.example.test".into(),
        web_url: "https://github.com".into(),
        repositories: vec![Repository {
            full_name: "acme/merchant".into(),
            github_id: 4242,
            installation: 77,
            path: path.into(),
            mode: "report-only".into(),
            active: true,
            ..Repository::default()
        }],
        ..Config::default()
    }
}

/** Sign a body as GitHub does
 * Input
    - secret: &[u8] - webhook secret
    - body: &[u8] - body
 * Output
    - String
*/
fn sign(secret: &[u8], body: &[u8]) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    format!(
        "sha256={}",
        crate::trust::crypto::hex(ring::hmac::sign(&key, body).as_ref())
    )
}

/** Deliver an event to the handler
 * Input
    - config, ledger - App state
    - event: &str - event name
    - delivery: &str - delivery ID
    - payload: Value - payload (repository and installation are added)
 * Output
    - app::Handled
*/
fn deliver(
    config: &Config,
    ledger: &Ledger,
    event: &str,
    delivery: &str,
    mut payload: Value,
) -> app::Handled {
    if payload.get("repository").is_none() {
        payload["repository"] = json!({"id": 4242, "full_name": "acme/merchant"});
    }
    payload["installation"] = json!({"id": 77});
    let body = serde_json::to_vec(&payload).unwrap();
    let secret = b"test-secret";
    let headers = vec![
        ("x-github-event".to_string(), event.to_string()),
        ("X-GitHub-Delivery".to_string(), delivery.to_string()),
        ("X-Hub-Signature-256".to_string(), sign(secret, &body)),
    ];
    app::handle(config, ledger, secret, &headers, &body)
}

/** A pull request payload
 * Input
    - action: &str - action
    - number: u64 - number
    - base_ref, base, head: &str - target branch, base and head commits
 * Output
    - Value
*/
fn pull(action: &str, number: u64, base_ref: &str, base: &str, head: &str) -> Value {
    json!({"action": action, "number": number, "pull_request": {"number": number, "base": {"ref": base_ref, "sha": base}, "head": {"sha": head}}})
}

/** The webhook verifies the raw body's signature, the tenant, the delivery and the action */
#[test]
fn webhooks_are_verified_and_mapped() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::open(dir.path()).unwrap();
    let config = config(".");
    let body = serde_json::to_vec(&pull("opened", 1, "main", BASE, HEAD1)).unwrap();
    let forged = app::handle(
        &config,
        &ledger,
        b"test-secret",
        &[
            ("X-GitHub-Event".into(), "pull_request".into()),
            ("X-GitHub-Delivery".into(), "d-0".into()),
            ("X-Hub-Signature-256".into(), sign(b"other", &body)),
        ],
        &body,
    );
    assert_eq!(forged.status, 401);
    let unsigned = app::handle(
        &config,
        &ledger,
        b"test-secret",
        &[
            ("X-GitHub-Event".into(), "pull_request".into()),
            ("X-GitHub-Delivery".into(), "d-0".into()),
        ],
        &body,
    );
    assert_eq!(unsigned.status, 401);
    let opened = deliver(
        &config,
        &ledger,
        "pull_request",
        "d-1",
        pull("opened", 1, "main", BASE, HEAD1),
    );
    assert_eq!(
        (
            opened.status,
            opened.triggers.len(),
            opened.triggers[0].kind.as_str()
        ),
        (202, 1, "open")
    );
    let again = deliver(
        &config,
        &ledger,
        "pull_request",
        "d-1",
        pull("opened", 1, "main", BASE, HEAD1),
    );
    assert!(again.message.starts_with("DUPLICATE_DELIVERY") && again.triggers.is_empty());
    let mut other = pull("opened", 1, "main", BASE, HEAD1);
    other["repository"] = json!({"id": 9, "full_name": "acme/merchant"});
    assert!(
        deliver(&config, &ledger, "pull_request", "d-2", other)
            .message
            .starts_with("NOT_ENABLED"),
        "the name alone never selects a tenant"
    );
    let mut renamed = pull("opened", 1, "main", BASE, HEAD1);
    renamed["repository"] = json!({"id": 4242, "full_name": "acme/elsewhere"});
    assert!(deliver(&config, &ledger, "pull_request", "d-3", renamed)
        .message
        .starts_with("REPOSITORY_MISMATCH"));
    assert!(deliver(
        &config,
        &ledger,
        "pull_request",
        "d-4",
        pull("labeled", 1, "main", BASE, HEAD1)
    )
    .triggers
    .is_empty());
    assert!(
        deliver(
            &config,
            &ledger,
            "pull_request",
            "d-5",
            pull("edited", 1, "main", BASE, HEAD1)
        )
        .triggers
        .is_empty(),
        "a title edit changes nothing verified"
    );
    let mut retarget = pull("edited", 1, "release", RELEASE, HEAD1);
    retarget["changes"] = json!({"base": {"ref": {"from": "main"}}});
    assert_eq!(
        deliver(&config, &ledger, "pull_request", "d-6", retarget).triggers[0].kind,
        "retarget"
    );
    assert_eq!(
        deliver(
            &config,
            &ledger,
            "pull_request",
            "d-7",
            pull("closed", 1, "main", BASE, HEAD1)
        )
        .triggers[0]
            .kind,
        "close"
    );
    assert_eq!(
        deliver(
            &config,
            &ledger,
            "pull_request",
            "d-8",
            pull("ready_for_review", 1, "main", BASE, HEAD1)
        )
        .triggers[0]
            .kind,
        "ready"
    );
    let group = deliver(
        &config,
        &ledger,
        "merge_group",
        "d-9",
        json!({"action": "checks_requested", "merge_group": {"head_sha": HEAD2, "base_sha": BASE, "base_ref": "refs/heads/main"}}),
    );
    assert_eq!(
        (
            group.triggers[0].kind.as_str(),
            group.triggers[0].merge_group.as_deref(),
            group.triggers[0].base_ref.as_str()
        ),
        ("merge_group", Some(HEAD2), "main")
    );
    let rerun = deliver(
        &config,
        &ledger,
        "check_run",
        "d-10",
        json!({"action": "rerequested", "check_run": {"name": CHECK_NAME, "head_sha": HEAD1, "pull_requests": [{"number": 1, "base": {"ref": "main", "sha": BASE}, "head": {"sha": HEAD1}}]}}),
    );
    assert_eq!(rerun.triggers[0].kind, "rerun");
    let foreign = deliver(
        &config,
        &ledger,
        "check_run",
        "d-11",
        json!({"action": "rerequested", "check_run": {"name": "Other / Check", "head_sha": HEAD1, "pull_requests": []}}),
    );
    assert!(foreign.triggers.is_empty());
    assert!(deliver(
        &config,
        &ledger,
        "issues",
        "d-12",
        json!({"action": "opened"})
    )
    .message
    .starts_with("UNSUPPORTED_EVENT"));
    let malformed = deliver(
        &config,
        &ledger,
        "pull_request",
        "d-13",
        json!({"action": "opened", "number": 1, "pull_request": {"number": 1, "base": {"ref": "main", "sha": "not-a-sha"}, "head": {"sha": HEAD1}}}),
    );
    assert!(malformed.triggers.is_empty(), "commits must be full IDs");
}

/** A trigger for pull request 1
 * Input
    - kind: &str - kind
    - head: &str - head commit
 * Output
    - Trigger
*/
fn trigger(kind: &str, number: u64, base_ref: &str, base: &str, head: &str) -> Trigger {
    Trigger {
        kind: kind.into(),
        repository: "acme/merchant".into(),
        repository_id: "repo".into(),
        installation: 77,
        number: Some(number),
        base_ref: base_ref.into(),
        target_base: base.into(),
        head: head.into(),
        merge_group: None,
        event_id: format!("{kind}-{head}"),
    }
}

/** The idempotency key deduplicates, reruns add attempts, newer subjects supersede older ones, and
 * closure cancels queued work */
#[test]
fn scheduling_is_idempotent_and_supersedes() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::open(dir.path()).unwrap();
    // Simulate a clock behind the last enqueue so every job needs a tie-breaker.
    let last = crate::platform::now_millis() + 60_000;
    std::fs::write(dir.path().join("jobs/last-order"), last.to_string()).unwrap();
    let Scheduled::Queued(first) = ledger
        .schedule(&trigger("open", 1, "main", BASE, HEAD1))
        .unwrap()
    else {
        panic!("queued")
    };
    assert_eq!(first.attempt, 1);
    assert!(matches!(
        ledger
            .schedule(&trigger("ready", 1, "main", BASE, HEAD1))
            .unwrap(),
        Scheduled::Duplicate(_)
    ));
    let Scheduled::Queued(rerun) = ledger
        .schedule(&trigger("rerun", 1, "main", BASE, HEAD1))
        .unwrap()
    else {
        panic!("rerun")
    };
    assert_eq!(
        (rerun.attempt, rerun.subject_key.clone()),
        (2, first.subject_key.clone())
    );
    let Scheduled::Queued(pushed) = ledger
        .schedule(&trigger("synchronize", 1, "main", BASE, HEAD2))
        .unwrap()
    else {
        panic!("push")
    };
    let record = ledger.record("acme/merchant#1").unwrap().unwrap();
    assert_eq!(
        (record.generation, record.current.as_deref()),
        (2, Some(pushed.subject_key.as_str()))
    );
    assert!(record
        .attempts
        .iter()
        .filter(|attempt| attempt.subject_key == first.subject_key)
        .all(|attempt| attempt.state == "superseded"));
    let Scheduled::Queued(moved) = ledger
        .schedule(&trigger("base_moved", 1, "main", RELEASE, HEAD2))
        .unwrap()
    else {
        panic!("base moved")
    };
    assert_ne!(
        moved.subject_key, pushed.subject_key,
        "base movement is a new subject"
    );
    let Scheduled::Closed(cancelled) = ledger
        .schedule(&trigger("close", 1, "main", RELEASE, HEAD2))
        .unwrap()
    else {
        panic!("closed")
    };
    assert_eq!(cancelled.len(), 1);
    assert!(matches!(
        ledger
            .schedule(&trigger("synchronize", 1, "main", RELEASE, HEAD1))
            .unwrap(),
        Scheduled::Ignored(_)
    ));
    assert!(matches!(
        ledger
            .schedule(&trigger("reopen", 1, "main", RELEASE, HEAD1))
            .unwrap(),
        Scheduled::Queued(_)
    ));
    // The durable queue: claimed in order; an abandoned claim comes back
    let staging = dir.path().join("jobs/queue/.job.json.crane-tmp-1");
    std::fs::write(&staging, b"{").unwrap();
    let (claimed, job) = ledger.claim().unwrap().unwrap();
    assert!(staging.exists());
    assert_eq!(job.id, first.id);
    assert!(claimed.ends_with(format!("{:020}-{}.json", last + 1, first.id)));
    ledger.done(&claimed);
    assert_eq!(ledger.claim().unwrap().unwrap().1.id, rerun.id);
}

/** The fake GitHub: check runs by ID with their annotations, scripted failures, and every request
 * Fields
    - runs: RefCell<BTreeMap<u64, Value>> - check runs
    - requests: RefCell<Vec<(String, String, Value)>> - method, path, body
    - failures: RefCell<Vec<Option<Response>>> - scripted PATCH outcomes in order (None lets the request through)
    - page_size: usize - runs per listing page
*/
#[derive(Default)]
struct FakeGitHub {
    runs: RefCell<BTreeMap<u64, Value>>,
    requests: RefCell<Vec<(String, String, Value)>>,
    failures: RefCell<Vec<Option<Response>>>,
    page_size: usize,
}

impl Transport for FakeGitHub {
    /** Answer like the Checks API
     * Input
        - method, path, authorization, body - the request
     * Output
        - Result<Response, String>
    */
    fn send(
        &self,
        method: &str,
        path: &str,
        authorization: &str,
        body: Option<&Value>,
    ) -> Result<Response, String> {
        assert_eq!(
            authorization, "token test",
            "every request is authorized as the installation"
        );
        self.requests.borrow_mut().push((
            method.into(),
            path.into(),
            body.cloned().unwrap_or(Value::Null),
        ));
        if method == "PATCH" {
            let scripted = {
                let mut failures = self.failures.borrow_mut();
                (!failures.is_empty()).then(|| failures.remove(0)).flatten()
            };
            if let Some(failure) = scripted {
                return Ok(failure);
            }
        }
        let mut runs = self.runs.borrow_mut();
        match method {
            "POST" => {
                let id = runs.len() as u64 + 1;
                let body = body.unwrap();
                runs.insert(id, json!({"id": id, "head_sha": body["head_sha"], "external_id": body["external_id"], "status": body["status"], "annotations": [], "output": {"annotations_count": 0}}));
                Ok(Response {
                    status: 201,
                    body: json!({"id": id}),
                    ..Response::default()
                })
            }
            "PATCH" => {
                let id = path.rsplit('/').next().unwrap().parse::<u64>().unwrap();
                let run = runs.get_mut(&id).unwrap();
                let body = body.unwrap();
                for key in ["status", "conclusion"] {
                    if body.get(key).is_some() {
                        run[key] = body[key].clone();
                    }
                }
                run["title"] = body["output"]["title"].clone();
                let added = body["output"]["annotations"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                assert!(added.len() <= 50, "at most 50 annotations per request");
                run["annotations"].as_array_mut().unwrap().extend(added);
                run["output"]["annotations_count"] =
                    json!(run["annotations"].as_array().unwrap().len());
                Ok(Response {
                    status: 200,
                    body: run.clone(),
                    ..Response::default()
                })
            }
            _ => {
                let page = path
                    .split("&page=")
                    .nth(1)
                    .and_then(|page| page.parse::<usize>().ok())
                    .unwrap_or(1);
                let size = if self.page_size == 0 {
                    100
                } else {
                    self.page_size
                };
                let all = runs.values().cloned().collect::<Vec<_>>();
                let chunk = all
                    .iter()
                    .skip((page - 1) * size)
                    .take(size)
                    .cloned()
                    .collect::<Vec<_>>();
                let next = (all.len() > page * size)
                    .then(|| format!("{}&page={}", path.split("&page=").next().unwrap(), page + 1));
                Ok(Response {
                    status: 200,
                    body: json!({"check_runs": chunk}),
                    next,
                    ..Response::default()
                })
            }
        }
    }
}

/** A fixed installation token */
struct TestAuth;

impl Authorize for TestAuth {
    /** Always "token test"
     * Input
        - transport, installation - unused
     * Output
        - Result<String, String>
    */
    fn authorization(
        &self,
        _transport: &dyn Transport,
        _installation: u64,
    ) -> Result<String, String> {
        Ok("token test".into())
    }
}

/** A report with many line findings (one per line of src/a.js)
 * Input
    - count: usize - findings
 * Output
    - Report
*/
fn annotated(count: usize) -> Report {
    let findings = (1..=count as u32)
        .map(|line| violation("protected_code", "src/a.js", line))
        .collect();
    report(
        &[("protected_code", true, "failed")],
        findings,
        &Settings::default(),
    )
}

/** Annotations go in batches of 50; when the process stops after a partial write, a publisher
 * restarted with no local state finds its run by external ID and resumes from the run's own count,
 * so nothing is appended twice */
#[test]
fn publication_batches_and_resumes() {
    let fake = FakeGitHub::default();
    let target = Target::GitHub {
        transport: &fake,
        auth: &TestAuth,
    };
    let place = Place {
        repository: "acme/merchant".into(),
        installation: 77,
        head: HEAD1.into(),
        external_id: "sub_1:1".into(),
    };
    let report = annotated(120);
    let mut publication = Publication::default();
    publish::begin(&target, &place, &mut publication).unwrap();
    // The first batch (with the conclusion) is written; the second request fails
    fake.failures.borrow_mut().extend([
        None,
        Some(Response {
            status: 502,
            ..Response::default()
        }),
    ]);
    let mut saved = Vec::new();
    let error = publish::complete(
        &target,
        &place,
        &report,
        &render::Links::default(),
        None,
        "failure",
        &mut publication,
        &mut |publication: &Publication| saved.push(publication.annotations_sent),
    )
    .unwrap_err();
    assert!(error.starts_with("TRANSIENT"), "{error}");
    assert_eq!(
        saved.first(),
        Some(&50),
        "the publication is saved after every batch"
    );
    assert_eq!(
        fake.runs.borrow()[&1]["annotations"]
            .as_array()
            .unwrap()
            .len(),
        50
    );
    // Restart: the local publication is lost entirely
    let before = fake.requests.borrow().len();
    let mut restarted = Publication::default();
    publish::complete(
        &target,
        &place,
        &report,
        &render::Links::default(),
        None,
        "failure",
        &mut restarted,
        &mut |_: &Publication| {},
    )
    .unwrap();
    let runs = fake.runs.borrow();
    assert_eq!(
        runs.len(),
        1,
        "the restarted publisher found its run instead of creating another"
    );
    assert_eq!(
        runs[&1]["annotations"].as_array().unwrap().len(),
        120,
        "no annotation was appended twice"
    );
    assert_eq!(runs[&1]["conclusion"], "failure");
    assert_eq!(
        (restarted.state.as_str(), restarted.annotations_sent),
        ("published", 120)
    );
    let patches = fake.requests.borrow()[before..]
        .iter()
        .filter(|(method, _, _)| method == "PATCH")
        .count();
    assert_eq!(patches, 2, "the remaining 70 annotations take two requests");
}

/** A run created before a restart is found again across listing pages */
#[test]
fn an_existing_run_is_found_across_pages() {
    let fake = FakeGitHub {
        page_size: 2,
        ..FakeGitHub::default()
    };
    for index in 0..5 {
        fake.runs.borrow_mut().insert(index + 1, json!({"id": index + 1, "external_id": format!("other:{index}"), "output": {"annotations_count": 0}}));
    }
    fake.runs.borrow_mut().get_mut(&5).unwrap()["external_id"] = json!("sub_1:1");
    let target = Target::GitHub {
        transport: &fake,
        auth: &TestAuth,
    };
    let place = Place {
        repository: "acme/merchant".into(),
        installation: 77,
        head: HEAD1.into(),
        external_id: "sub_1:1".into(),
    };
    let mut publication = Publication::default();
    publish::begin(&target, &place, &mut publication).unwrap();
    assert_eq!(publication.check_run_id, Some(5));
    assert!(!fake
        .requests
        .borrow()
        .iter()
        .any(|(method, _, _)| method == "POST"));
}

/** Rate limits defer the publication to the reset time; lost access is reported, never retried
 * blindly */
#[test]
fn rate_limits_and_lost_access_are_handled() {
    let limited = Response {
        status: 403,
        remaining: Some(0),
        reset: Some(4_000_000_000),
        body: json!({"message": "API rate limit exceeded"}),
        ..Response::default()
    };
    assert_eq!(
        super::github::client::failure(&limited, "x"),
        "RATE_LIMITED:4000000000"
    );
    let retry = Response {
        status: 429,
        retry_after: Some(30),
        ..Response::default()
    };
    assert!(super::github::client::failure(&retry, "x").starts_with("RATE_LIMITED:"));
    let gone = Response {
        status: 404,
        body: json!({"message": "Not Found"}),
        ..Response::default()
    };
    assert!(super::github::client::failure(&gone, "x").starts_with("PERMISSION_LOST"));
    // Through the worker: the publication keeps its retry time and error
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
    let config = config(".");
    let fake = FakeGitHub::default();
    fake.failures.borrow_mut().push(Some(limited));
    let worker = Worker {
        config: &config,
        ledger: &ledger,
        target: Target::GitHub {
            transport: &fake,
            auth: &TestAuth,
        },
        crane: PathBuf::from("crane"),
        state: dir.path().to_path_buf(),
    };
    let place = Place {
        repository: "acme/merchant".into(),
        installation: 77,
        head: HEAD1.into(),
        external_id: "sub_1:1".into(),
    };
    let mut publication = Publication::default();
    let line = worker.publish_current("acme/merchant#1", &place, &annotated(1), &mut publication);
    assert!(
        line.contains("publication failed (RATE_LIMITED:4000000000)"),
        "{line}"
    );
    assert_eq!(
        (publication.state.as_str(), publication.next_try_at),
        ("failed", 4_000_000_000)
    );
}

/** Schedule, claim and mark a job in progress, as a worker that started evaluating
 * Input
    - ledger: &Ledger - ledger
    - trigger: &Trigger - trigger
 * Output
    - Job
*/
fn started(ledger: &Ledger, trigger: &Trigger) -> Job {
    let Scheduled::Queued(job) = ledger.schedule(trigger).unwrap() else {
        panic!("queued")
    };
    ledger
        .update(
            &job.record,
            &job.subject_key,
            job.attempt,
            |record, index| record.attempts[index].state = "in_progress".into(),
        )
        .unwrap();
    *job
}

/** A result that arrives after a newer revision was pushed is kept in history and never published
 * over the newer verdict; the newer one is published */
#[test]
fn a_late_result_cannot_approve_a_newer_revision() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
    let config = config(".");
    let fake = FakeGitHub::default();
    let worker = Worker {
        config: &config,
        ledger: &ledger,
        target: Target::GitHub {
            transport: &fake,
            auth: &TestAuth,
        },
        crane: PathBuf::from("crane"),
        state: dir.path().to_path_buf(),
    };
    let old = started(&ledger, &trigger("open", 1, "main", BASE, HEAD1));
    let new = started(&ledger, &trigger("synchronize", 1, "main", BASE, HEAD2));
    let favorable = report(
        &[("protected_code", true, "passed")],
        vec![],
        &Settings::default(),
    );
    let place = |job: &Job, head: &str| Place {
        repository: "acme/merchant".into(),
        installation: 77,
        head: head.into(),
        external_id: format!("{}:{}", job.subject_key, job.attempt),
    };
    let line = worker.finish(&old, &place(&old, HEAD1), &favorable);
    assert!(line.starts_with("superseded"), "{line}");
    assert!(
        fake.runs
            .borrow()
            .values()
            .all(|run| run["head_sha"] != HEAD2),
        "nothing was published on the newer head"
    );
    let blocking = annotated(2);
    let line = worker.finish(&new, &place(&new, HEAD2), &blocking);
    assert!(
        line.contains("CHANGES_REQUIRED") && line.contains("published"),
        "{line}"
    );
    let record = ledger.record("acme/merchant#1").unwrap().unwrap();
    assert_eq!(
        record.visible().unwrap().verdict.as_deref(),
        Some("CHANGES_REQUIRED")
    );
    assert_eq!(record.attempts[0].state, "superseded");
    assert_eq!(
        record.attempts[0].verdict.as_deref(),
        Some("VERIFIED"),
        "the late result stays in the history"
    );
    let published = fake
        .runs
        .borrow()
        .values()
        .filter(|run| run["head_sha"] == HEAD2)
        .count();
    assert_eq!(published, 1, "one visible result for the current subject");
}

/** A head shared by two pull requests into different branches shows the least favorable result,
 * and stays in progress until both have their own */
#[test]
fn a_shared_head_never_reuses_a_favorable_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
    let config = config(".");
    let fake = FakeGitHub::default();
    let worker = Worker {
        config: &config,
        ledger: &ledger,
        target: Target::GitHub {
            transport: &fake,
            auth: &TestAuth,
        },
        crane: PathBuf::from("crane"),
        state: dir.path().to_path_buf(),
    };
    let main = started(&ledger, &trigger("open", 1, "main", BASE, HEAD2));
    let release = started(&ledger, &trigger("open", 2, "release", RELEASE, HEAD2));
    let place = |job: &Job| Place {
        repository: "acme/merchant".into(),
        installation: 77,
        head: HEAD2.into(),
        external_id: format!("{}:{}", job.subject_key, job.attempt),
    };
    let good = report(
        &[("protected_code", true, "passed")],
        vec![],
        &Settings::default(),
    );
    ledger
        .store_report(&main.subject_key, main.attempt, &good, &Value::Null)
        .unwrap();
    let line = worker.finish(&main, &place(&main), &good);
    assert!(line.contains("kept in progress"), "{line}");
    assert!(
        fake.runs
            .borrow()
            .values()
            .all(|run| run["conclusion"].is_null()),
        "no success while the other pull request is unverified"
    );
    let bad = annotated(1);
    ledger
        .store_report(&release.subject_key, release.attempt, &bad, &Value::Null)
        .unwrap();
    let line = worker.finish(&release, &place(&release), &bad);
    assert!(line.contains("(failure)"), "{line}");
    let runs = fake.runs.borrow();
    let completed = runs
        .values()
        .filter(|run| run["conclusion"] == "failure")
        .count();
    assert_eq!(
        completed, 2,
        "both runs on the shared head show the least favorable result"
    );
    assert!(runs.values().all(|run| run["title"]
        .as_str()
        .unwrap_or("")
        .starts_with("Shared head")));
}

/** Hostile text cannot inject links, mentions or markup; deleted and binary files get no
 * annotation; the summary stays within the platform's limit */
#[test]
fn rendering_escapes_and_bounds() {
    let mut hostile = violation("protected_code", "src/a.js", 1);
    hostile.message =
        "<img src=x onerror=alert(1)> [click](https://evil.example) @acme/admins \u{1b}[31m `code`"
            .into();
    let mut deleted = violation("protected_code", "src/gone.js", 2);
    deleted.id = "f_deleted".into();
    let mut report = report(
        &[("protected_code", true, "failed")],
        vec![hostile, deleted],
        &Settings::default(),
    );
    report.changes.push(Change {
        path: "src/gone.js".into(),
        status: "deleted".into(),
        kind: "text".into(),
        ..Change::default()
    });
    report.subject.repository = Some("acme/merchant".into());
    report.subject.pull_request = Some(1);
    let markdown = render::markdown(
        &report,
        &render::Links {
            web: "https://github.com".into(),
            evidence_url: None,
        },
    );
    assert!(!markdown.contains("<img") && markdown.contains("&lt;img"));
    assert!(
        !markdown.contains("](https://evil.example)")
            && !markdown.contains("@acme/admins")
            && !markdown.contains('\u{1b}')
    );
    assert!(markdown.contains("[Inspect diff](https://github.com/acme/merchant/pull/1/files)"));
    assert!(markdown.contains("[View failing path](https://github.com/acme/merchant/blob/"));
    let annotations = render::annotations(&report);
    assert_eq!(
        annotations.len(),
        1,
        "the deleted file's finding stays in the summary"
    );
    let mut huge = annotated(1);
    huge.findings = (0..3000)
        .map(|index| Finding {
            message: "x".repeat(300),
            ..violation("protected_code", "src/a.js", index + 1)
        })
        .collect();
    assert!(
        render::markdown(&huge, &render::Links::default())
            .chars()
            .count()
            <= render::MAX_SUMMARY
    );
    let mut evil = report.clone();
    evil.subject.repository = Some("acme/merchant/../../x".into());
    assert!(
        !render::markdown(
            &evil,
            &render::Links {
                web: "https://github.com".into(),
                evidence_url: Some("javascript:alert(1)".into())
            }
        )
        .contains("]("),
        "unsafe repositories and URLs give no link"
    );
    let text = render::text(&report);
    assert!(
        text.contains("CHANGES REQUIRED")
            && text.contains(&report.headline)
            && markdown.contains(&render::escape(&report.headline)),
        "text and Markdown say the same"
    );
}

/** An attestation verifies offline against trusted keys and catches any change */
#[test]
fn attestations_bind_the_report() {
    let identity = SigningIdentity::generate().unwrap();
    let report = annotated(1);
    let attestation = attest::attest(&report, &identity);
    let trusted = vec![identity.public_hex()];
    assert!(attest::verify(&report, &attestation, &trusted).is_ok());
    assert!(attest::verify(
        &report,
        &attestation,
        &[SigningIdentity::generate().unwrap().public_hex()]
    )
    .unwrap_err()
    .starts_with("ATTESTATION_UNTRUSTED"));
    let mut altered = report.clone();
    altered.verdict = "VERIFIED".into();
    assert!(attest::verify(&altered, &attestation, &trusted)
        .unwrap_err()
        .starts_with("REPORT_ALTERED"));
    let mut reworded = report.clone();
    reworded.findings[0].message = "nothing to see".into();
    assert!(attest::verify(&reworded, &attestation, &trusted).is_err());
    let mut forged = attestation.clone();
    forged["verdict"] = json!("VERIFIED");
    assert!(attest::verify(&report, &forged, &trusted)
        .unwrap_err()
        .starts_with("ATTESTATION_SIGNATURE_INVALID"));
}

/** Imported test evidence is accepted only from a trusted runner, for this repository, revision and
 * policy, while fresh, with an intact signature */
#[test]
fn test_evidence_is_validated() {
    let runner = SigningIdentity::generate().unwrap();
    let subject = Subject {
        repository_id: "repo".into(),
        head: HEAD1.into(),
        policy_version: "pv_1:abcd".into(),
        ..Subject::default()
    };
    let settings = Settings {
        test_evidence_keys: vec![runner.public_hex()],
        ..Settings::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, change: &dyn Fn(&mut Value), resign: bool| -> PathBuf {
        let mut value = json!({"schema": TEST_EVIDENCE_SCHEMA, "repository_id": "repo", "head": HEAD1, "tree": "tree1", "policy_version": "pv_1:abcd",
            "results": [{"rule": "ESC-08", "method": "test", "outcome": "SATISFIED"}], "issued_at": crate::platform::now_unix(), "issuer": runner.public_hex()});
        change(&mut value);
        let mut signed = value.clone();
        if let Some(object) = signed.as_object_mut() {
            object.remove("signature");
        }
        if resign || value.get("signature").is_none() {
            value["signature"] =
                json!(runner.sign(TEST_EVIDENCE_DOMAIN, canonical_json(&signed).as_bytes()));
        }
        let path = dir.path().join(name);
        std::fs::write(&path, value.to_string()).unwrap();
        path
    };
    let (_, results) = read_test_evidence(
        &write("ok.json", &|_| {}, true),
        &subject,
        "tree1",
        &settings,
    )
    .unwrap();
    assert_eq!(
        results[&("ESC-08".to_string(), "test".to_string())]["outcome"],
        "SATISFIED"
    );
    let cases: Vec<Case> = vec![
        (
            "head.json",
            Box::new(|value: &mut Value| value["head"] = json!(HEAD2)),
            "TEST_EVIDENCE_WRONG_REVISION",
        ),
        (
            "repo.json",
            Box::new(|value: &mut Value| value["repository_id"] = json!("other")),
            "TEST_EVIDENCE_WRONG_SCOPE",
        ),
        (
            "policy.json",
            Box::new(|value: &mut Value| value["policy_version"] = json!("pv_2:ffff")),
            "TEST_EVIDENCE_POLICY_MISMATCH",
        ),
        (
            "stale.json",
            Box::new(|value: &mut Value| value["issued_at"] = json!(1)),
            "TEST_EVIDENCE_STALE",
        ),
        (
            "issuer.json",
            Box::new(|value: &mut Value| value["issuer"] = json!("ab".repeat(32))),
            "TEST_EVIDENCE_UNTRUSTED_ISSUER",
        ),
    ];
    for (name, change, code) in cases {
        let error = read_test_evidence(&write(name, &*change, true), &subject, "tree1", &settings)
            .unwrap_err();
        assert!(error.starts_with(code), "{name}: {error}");
    }
    let tampered = write("tampered.json", &|_| {}, true);
    let text = std::fs::read_to_string(&tampered)
        .unwrap()
        .replace("SATISFIED", "VIOLATION");
    std::fs::write(&tampered, text).unwrap();
    assert!(read_test_evidence(&tampered, &subject, "tree1", &settings)
        .unwrap_err()
        .starts_with("TEST_EVIDENCE_SIGNATURE_INVALID"));
}

/** The App JWT is RS256 over the App ID, signed with the App's key (a test-only key here) */
#[test]
fn the_app_jwt_is_rs256() {
    use base64::Engine;
    let b64 = include_str!("../../tests/fixtures/prverify/test-only-rsa-2048.der.b64").trim();
    let pem = format!("-----BEGIN RSA PRIVATE KEY-----\n{b64}\n-----END RSA PRIVATE KEY-----\n");
    let jwt = super::github::client::app_jwt(1001, &pem).unwrap();
    let parts = jwt.split('.').collect::<Vec<_>>();
    assert_eq!(parts.len(), 3);
    let decode = |part: &str| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(part)
            .unwrap()
    };
    let claims: Value = serde_json::from_slice(&decode(parts[1])).unwrap();
    assert_eq!(claims["iss"], "1001");
    assert!(claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap() <= 600);
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap();
    let pair = ring::signature::RsaKeyPair::from_der(&der).unwrap();
    let public = ring::signature::UnparsedPublicKey::new(
        &ring::signature::RSA_PKCS1_2048_8192_SHA256,
        ring::signature::KeyPair::public_key(&pair)
            .as_ref()
            .to_vec(),
    );
    public
        .verify(
            format!("{}.{}", parts[0], parts[1]).as_bytes(),
            &decode(parts[2]),
        )
        .expect("the signature verifies with the App's public key");
    assert!(super::github::client::app_jwt(1001, "not a key").is_err());
}

/** The GitHub App manifest asks for the least privilege the integration needs */
#[test]
fn the_manifest_is_least_privilege() {
    let manifest = app::manifest("https://verify.example.test");
    let permissions = manifest["default_permissions"].as_object().unwrap();
    assert_eq!(permissions["checks"], "write");
    assert!(
        permissions
            .iter()
            .filter(|(name, _)| name.as_str() != "checks")
            .all(|(_, level)| level == "read"),
        "only checks are written"
    );
    assert!(
        !permissions.contains_key("issues") && !permissions.contains_key("administration"),
        "no comment or branch-protection access"
    );
    assert_eq!(
        manifest["hook_attributes"]["url"],
        "https://verify.example.test/github/webhook"
    );
}
