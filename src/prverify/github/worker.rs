// The durable job handler. For each queued job it marks the attempt in progress and publishes that
// promptly, fetches the pull request and target base into the repository's local clone (trusted
// snapshots from the platform's refs, never a checkout of candidate code), evaluates in a separate
// process with every publication secret removed from its environment and candidate code disabled,
// stores the report with its attestation, and then, under the record's lock, re-reads the record:
// only the current attempt of an open record is published; an older one is kept in the history as
// superseded and its check run (on an older head) is finished as cancelled. A head shared by
// several open pull requests shows the least favorable of their verdicts, and stays in progress
// until every one of them has its own result. Failed publications stay pending with their next
// retry time (rate limits, transient errors) or are reported to administrators (lost permission).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::client::Transport;
use super::publish::{self, Authorize, Place, Target};
use super::{Config, Handled, Repository};
use crate::prverify::attest;
use crate::prverify::evaluate::{decide, Settings};
use crate::prverify::ledger::{
    Attempt, Job, Ledger, Publication, Scheduled, Trigger, DEADLINE_SECONDS,
};
use crate::prverify::model::{finding_id, Control, Coverage, Finding, Report, CHECK_NAME, SCHEMA};
use crate::prverify::render::Links;

/** A shared head's combined result: the conclusion, a note when the head is shared, and the other
 * records' completed attempts */
type Combined = (String, Option<String>, Vec<(String, Attempt)>);

/** How long one evaluation may run */
const EVALUATION_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/** The worker
 * Fields
    - config: &Config - App configuration
    - ledger: &Ledger - durable state
    - target: Target - where reports go
    - crane: PathBuf - the trusted Crane binary that evaluates
    - state: PathBuf - state directory (evidence drop folders live below it)
*/
pub(crate) struct Worker<'a> {
    pub(crate) config: &'a Config,
    pub(crate) ledger: &'a Ledger,
    pub(crate) target: Target<'a>,
    pub(crate) crane: PathBuf,
    pub(crate) state: PathBuf,
}

/** A report that says the evaluation could not be completed (never a pass)
 * Input
    - trigger: &Trigger - what was to be evaluated
    - attempt: u32 - attempt
    - code: &str - reason code
    - message: &str - why
    - remedy: &str - what to do
    - settings: &Settings - trusted settings
 * Output
    - Report - INCOMPLETE, gate failure
*/
pub(crate) fn incomplete(
    trigger: &Trigger,
    attempt: u32,
    code: &str,
    message: &str,
    remedy: &str,
    settings: &Settings,
) -> Report {
    let mut subject = trigger.subject();
    subject.attempt = attempt;
    subject.event_id = Some(trigger.event_id.clone());
    subject.comparison_base = trigger.target_base.clone();
    subject.policy_version = "unverified".into();
    subject.verifier_version = crate::prverify::model::VERIFIER_VERSION.into();
    let id = finding_id("baseline", code, None, None, None);
    let mut report = Report {
        schema: SCHEMA.into(),
        check: CHECK_NAME.into(),
        subject,
        controls: vec![Control {
            id: "baseline".into(),
            title: "Trusted baseline".into(),
            required: true,
            applicability: "applicable".into(),
            method: "trusted snapshots".into(),
            state: "incomplete".into(),
            result: "Unavailable".into(),
            evidence: code.into(),
            findings: vec![id.clone()],
            reasons: vec![message.into()],
        }],
        findings: vec![Finding {
            id,
            control: "baseline".into(),
            code: code.into(),
            mandatory: true,
            kind: "gap".into(),
            message: message.into(),
            remedy: remedy.into(),
            origin: "ci".into(),
            ..Finding::default()
        }],
        unique_findings: 1,
        coverage: Coverage {
            history: "incomplete".into(),
            notes: vec!["nothing was evaluated".into()],
            ..Coverage::default()
        },
        limitations: vec!["the evaluation did not complete; no control was evaluated".into()],
        evaluated_at: crate::platform::now_unix(),
        ..Report::default()
    };
    decide(&mut report, settings, None);
    report.reproduce = format!(
        "crane verify --pr --base {} --head {} --format json",
        trigger.target_base, trigger.head
    );
    report.id = report.content_id();
    report
}

/** Run git in a clone with an optional installation token (passed through the environment, never
 * on the command line)
 * Input
    - root: &Path - clone
    - args: &[&str] - arguments
    - token: Option<&str> - installation token
 * Output
    - Result<String, String>
*/
fn git(root: &Path, args: &[&str], token: Option<&str>) -> Result<String, String> {
    let mut command = std::process::Command::new("git");
    command
        .current_dir(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(token) = token {
        use base64::Engine;
        let basic =
            base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
        command
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("AUTHORIZATION: basic {basic}"),
            );
    }
    let output = crate::platform::process::run(
        crate::platform::process::hidden(&mut command),
        Duration::from_secs(300),
    )?;
    if output.success {
        Ok(output.stdout.trim().to_string())
    } else {
        Err(crate::telemetry::redact::strip_url_credentials(
            output.stderr.trim(),
        ))
    }
}

/** The files in an evidence drop folder for a commit
 * Input
    - dir: &Path - folder
 * Output
    - Vec<PathBuf> - JSON files, sorted
*/
fn dropped(dir: &Path) -> Vec<PathBuf> {
    let mut files = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

impl Worker<'_> {
    /** Links for a repository's reports
     * Input
        - record_key: &str - record (for the evidence link)
     * Output
        - Links
    */
    fn links(&self, record_key: &str) -> Links {
        Links {
            web: self.config.web_url.clone(),
            evidence_url: self.config.evidence_url.as_ref().map(|root| {
                format!(
                    "{}/#/engineering/verification?record={}",
                    root.trim_end_matches('/'),
                    record_key.replace(['#', '@', ':', '/'], "-")
                )
            }),
        }
    }

    /** The installation token, when publishing to GitHub
     * Input
        - installation: u64 - installation
     * Output
        - Option<String>
    */
    fn token(&self, installation: u64) -> Option<String> {
        match &self.target {
            Target::GitHub { transport, auth } => auth
                .authorization(*transport, installation)
                .ok()
                .map(|header| header.trim_start_matches("token ").to_string()),
            Target::Artifact { .. } => None,
        }
    }

    /** Schedule what a delivery asked for
     * Input
        - handled: &Handled - the webhook's decision
     * Output
        - Vec<String> - one line per trigger
    */
    pub(crate) fn schedule(&self, handled: &Handled) -> Vec<String> {
        let mut lines = Vec::new();
        for trigger in &handled.triggers {
            lines.push(match self.ledger.schedule(trigger) {
                Ok(Scheduled::Queued(job)) => format!("queued {} attempt {} ({})", job.record, job.attempt, trigger.kind),
                Ok(Scheduled::Duplicate(why)) => format!("duplicate: {why}"),
                Ok(Scheduled::Closed(cancelled)) => {
                    // Records that shared its head no longer need its result: republish their own
                    let mut again = 0;
                    if let Ok(Some(record)) = self.ledger.record(&trigger.record_key()) {
                        if let Some(visible) = record.attempts.last() {
                            let commit = visible.merge_group.clone().unwrap_or_else(|| visible.head.clone());
                            for (other, attempt) in self.ledger.sharing(&record.repository, &commit) {
                                if let Some(attempt) = attempt.filter(|attempt| attempt.state == "completed") {
                                    again += 1;
                                    let _ = self.ledger.update(&other.key, &attempt.subject_key, attempt.attempt, |record, index| {
                                        record.attempts[index].publication.state = "queued".into();
                                        record.attempts[index].publication.next_try_at = 0;
                                    });
                                }
                            }
                        }
                    }
                    format!("closed {}; {} attempt(s) cancelled; {again} pull request(s) sharing its head to republish", trigger.record_key(), cancelled.len())
                }
                Ok(Scheduled::Ignored(why)) => format!("ignored: {why}"),
                Err(error) => format!("error: {error}"),
            });
        }
        for name in &handled.lost {
            let _ = crate::platform::files::append_line(
                &self.state.join("access-lost.jsonl"),
                &json!({"repository": name, "at": crate::platform::now_unix()}).to_string(),
            );
            lines.push(format!(
                "access lost: {name} (reported to administrators by 'crane app status')"
            ));
        }
        lines
    }

    /** Process one queued job
     * Input
        - None
     * Output
        - Result<Option<String>, String> - a line describing what happened; None when idle
    */
    pub(crate) fn run_once(&self) -> Result<Option<String>, String> {
        let Some((claimed, job)) = self.ledger.claim()? else {
            return Ok(None);
        };
        let line = self.process(&job);
        self.ledger.done(&claimed);
        Ok(Some(line))
    }

    /** Process every queued job
     * Input
        - limit: usize - most jobs
     * Output
        - Vec<String> - lines
    */
    pub(crate) fn drain(&self, limit: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for _ in 0..limit {
            match self.run_once() {
                Ok(Some(line)) => lines.push(line),
                Ok(None) => break,
                Err(error) => {
                    lines.push(format!("error: {error}"));
                    break;
                }
            }
        }
        lines
    }

    /** The evaluation phase alone: claim queued jobs, evaluate them and store their reports, without
     * publishing (a worker that holds no publication secret); the publish phase finishes them
     * Input
        - limit: usize - most jobs
     * Output
        - Vec<String> - lines
    */
    pub(crate) fn evaluate_phase(&self, limit: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let _ = std::fs::create_dir_all(self.ledger.root.join("evaluated"));
        for _ in 0..limit {
            let Ok(Some((claimed, job))) = self.ledger.claim() else {
                break;
            };
            let still = self
                .ledger
                .record(&job.record)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.open
                        && record.current.as_deref() == Some(&job.subject_key)
                        && record.attempts.iter().any(|attempt| {
                            attempt.subject_key == job.subject_key
                                && attempt.attempt == job.attempt
                                && attempt.state == "queued"
                        })
                });
            if !still {
                lines.push(format!(
                    "skipped {} attempt {}: superseded or cancelled before it started",
                    job.record, job.attempt
                ));
                self.ledger.done(&claimed);
                continue;
            }
            let _ = self.ledger.update(
                &job.record,
                &job.subject_key,
                job.attempt,
                |record, index| record.attempts[index].state = "in_progress".into(),
            );
            let Some(repo) = self
                .config
                .repositories
                .iter()
                .find(|repo| {
                    repo.full_name == job.trigger.repository
                        && repo.installation == job.trigger.installation
                })
                .cloned()
            else {
                self.ledger.done(&claimed);
                continue;
            };
            let report = self.evaluate(&repo, &job);
            let attestation = crate::trust::installation_key()
                .map(|identity| attest::attest(&report, &identity))
                .unwrap_or(Value::Null);
            let stored = self
                .ledger
                .store_report(&job.subject_key, job.attempt, &report, &attestation)
                .and_then(|_| {
                    crate::platform::files::write_atomic(
                        &self
                            .ledger
                            .root
                            .join("evaluated")
                            .join(claimed.file_name().unwrap_or_default()),
                        serde_json::to_string(&job).unwrap_or_default().as_bytes(),
                    )
                });
            self.ledger.done(&claimed);
            lines.push(match stored {
                Ok(()) => format!(
                    "evaluated {} attempt {}: {} (not yet published)",
                    job.record, job.attempt, report.verdict
                ),
                Err(error) => format!("error: {error}"),
            });
        }
        lines
    }

    /** The publish phase: finish every evaluated job (a late one is kept in history, unpublished)
     * Input
        - None
     * Output
        - Vec<String> - lines
    */
    pub(crate) fn publish_phase(&self) -> Vec<String> {
        let mut files = std::fs::read_dir(self.ledger.root.join("evaluated"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        files.sort();
        let mut lines = Vec::new();
        for file in files {
            let Some(job) = std::fs::read(&file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Job>(&bytes).ok())
            else {
                continue;
            };
            let Some(report) = self
                .ledger
                .report(&job.subject_key, job.attempt)
                .and_then(|bundle| serde_json::from_value::<Report>(bundle["report"].clone()).ok())
            else {
                lines.push(format!("error: the stored report of {} attempt {} is missing; it will be evaluated again", job.record, job.attempt));
                continue;
            };
            let trigger = &job.trigger;
            let place = Place {
                repository: trigger.repository.clone(),
                installation: trigger.installation,
                head: trigger
                    .merge_group
                    .clone()
                    .unwrap_or_else(|| trigger.head.clone()),
                external_id: format!("{}:{}", job.subject_key, job.attempt),
            };
            lines.push(self.finish(&job, &place, &report));
            let _ = std::fs::remove_file(&file);
        }
        lines
    }

    /** Evaluate one job and publish it if it is still current
     * Input
        - job: &Job - job
     * Output
        - String - what happened
    */
    fn process(&self, job: &Job) -> String {
        let trigger = &job.trigger;
        let place = Place {
            repository: trigger.repository.clone(),
            installation: trigger.installation,
            head: trigger
                .merge_group
                .clone()
                .unwrap_or_else(|| trigger.head.clone()),
            external_id: format!("{}:{}", job.subject_key, job.attempt),
        };
        // Still wanted?
        let still = self
            .ledger
            .record(&job.record)
            .ok()
            .flatten()
            .is_some_and(|record| {
                record.open
                    && record.current.as_deref() == Some(&job.subject_key)
                    && record.attempts.iter().any(|attempt| {
                        attempt.subject_key == job.subject_key
                            && attempt.attempt == job.attempt
                            && attempt.state == "queued"
                    })
            });
        if !still {
            return format!(
                "skipped {} attempt {}: superseded or cancelled before it started",
                job.record, job.attempt
            );
        }
        // In progress, published promptly
        let mut publication = Publication::default();
        let began = publish::begin(&self.target, &place, &mut publication);
        let _ = self.ledger.update(
            &job.record,
            &job.subject_key,
            job.attempt,
            |record, index| {
                record.attempts[index].state = "in_progress".into();
                record.attempts[index].publication = publication.clone();
                if let Err(error) = &began {
                    record.attempts[index].publication.state = "failed".into();
                    record.attempts[index].publication.last_error = Some(error.clone());
                }
            },
        );
        let Some(repo) = self
            .config
            .repositories
            .iter()
            .find(|repo| {
                repo.full_name == trigger.repository && repo.installation == trigger.installation
            })
            .cloned()
        else {
            return format!(
                "skipped {}: the repository is no longer enabled",
                job.record
            );
        };
        let report = self.evaluate(&repo, job);
        let attestation = crate::trust::installation_key()
            .map(|identity| attest::attest(&report, &identity))
            .unwrap_or(Value::Null);
        if let Err(error) =
            self.ledger
                .store_report(&job.subject_key, job.attempt, &report, &attestation)
        {
            return format!(
                "error: could not store the report of {}: {error}",
                job.record
            );
        }
        self.finish(job, &place, &report)
    }

    /** Fetch the snapshots and evaluate in a separate process without publication secrets
     * Input
        - repo: &Repository - enabled repository
        - job: &Job - job
     * Output
        - Report - never a pass when something could not be evaluated
    */
    fn evaluate(&self, repo: &Repository, job: &Job) -> Report {
        let trigger = &job.trigger;
        let settings = repo.settings();
        let root = PathBuf::from(&repo.path);
        let token = self.token(trigger.installation);
        let mut refspecs = vec![format!(
            "+refs/heads/{0}:refs/crane/base/{0}",
            trigger.base_ref
        )];
        match (trigger.number, &trigger.merge_group) {
            (_, Some(_)) => {
                refspecs.push("+refs/heads/gh-readonly-queue/*:refs/crane/queue/*".into())
            }
            (Some(number), None) => {
                refspecs.push(format!("+refs/pull/{number}/head:refs/crane/pull/{number}"))
            }
            _ => {}
        }
        let mut args = vec!["fetch", "--no-tags", "--quiet", "origin"];
        args.extend(refspecs.iter().map(String::as_str));
        let fetched = git(&root, &args, token.as_deref());
        if git(&root, &["rev-parse", "--is-shallow-repository"], None)
            .is_ok_and(|text| text == "true")
        {
            let _ = git(
                &root,
                &["fetch", "--no-tags", "--quiet", "--deepen=1000", "origin"],
                token.as_deref(),
            );
        }
        let candidate = trigger
            .merge_group
            .clone()
            .unwrap_or_else(|| trigger.head.clone());
        for commit in [&trigger.target_base, &candidate] {
            if git(
                &root,
                &["cat-file", "-e", &format!("{commit}^{{commit}}")],
                None,
            )
            .is_err()
            {
                return incomplete(trigger, job.attempt, "SNAPSHOT_UNAVAILABLE", &format!("commit {commit} could not be fetched{}", fetched.as_ref().err().map(|error| format!(" ({error})")).unwrap_or_default()),
                    "Check the installation's access to the repository and that the commit still exists, then rerun", &settings);
            }
        }
        let settings_file = self
            .state
            .join("tmp")
            .join(format!("{}-{}.settings.json", job.subject_key, job.attempt));
        let _ = std::fs::create_dir_all(self.state.join("tmp"));
        let written = crate::platform::files::write_atomic(&settings_file, json!({"no_applicable_passes": settings.no_applicable_passes, "require_agent_evidence": settings.require_agent_evidence,
            "test_evidence_keys": settings.test_evidence_keys, "max_evidence_age": settings.max_evidence_age, "enforced": settings.enforced, "source": settings.source}).to_string().as_bytes());
        if let Err(error) = written {
            return incomplete(
                trigger,
                job.attempt,
                "WORKER_ERROR",
                &error,
                "Fix the worker's state directory, then rerun",
                &settings,
            );
        }
        let mut command = std::process::Command::new(&self.crane);
        command.current_dir(&root).args([
            "verify",
            "--pr",
            "--base",
            &trigger.target_base,
            "--head",
            &trigger.head,
            "--no-candidate-code",
            "--format",
            "json",
        ]);
        command.args([
            "--settings",
            &settings_file.to_string_lossy(),
            "--repository",
            &trigger.repository,
            "--installation",
            &trigger.installation.to_string(),
            "--event-id",
            &trigger.event_id,
            "--attempt",
            &job.attempt.to_string(),
        ]);
        if let Some(number) = trigger.number {
            command.args(["--pull-request", &number.to_string()]);
        }
        if let Some(group) = &trigger.merge_group {
            command.args(["--merge-group", group]);
        }
        for (option, folder) in [
            ("--evidence", "evidence"),
            ("--test-evidence", "test-evidence"),
        ] {
            let files = dropped(&self.state.join(folder).join(&trigger.head))
                .iter()
                .map(|file| file.to_string_lossy().to_string())
                .collect::<Vec<_>>();
            if !files.is_empty() {
                command.args([option, &files.join(",")]);
            }
        }
        for variable in super::SECRET_VARIABLES {
            command.env_remove(variable);
        }
        command
            .env("CRANE_TRUSTED_PUBLIC_KEYS", repo.trusted_keys.join(","))
            .env("CRANE_INGEST_URL", "off")
            .env("CRANE_OPERATOR_URL", "off")
            .env("CRANE_ALERTS_DRY_RUN", "1");
        for marker in [
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
            "CODEX_SANDBOX",
            "GEMINI_SESSION_ID",
            "CRANE_AGENT",
        ] {
            command.env_remove(marker);
        }
        let output = crate::platform::process::run(
            crate::platform::process::hidden(&mut command),
            EVALUATION_TIMEOUT,
        );
        let _ = std::fs::remove_file(&settings_file);
        match output {
            Ok(output) if !output.timed_out && matches!(output.code, Some(0 | 3 | 5)) => {
                match serde_json::from_str::<Report>(&output.stdout) {
                    Ok(report) => report,
                    Err(error) => incomplete(
                        trigger,
                        job.attempt,
                        "VERIFIER_OUTPUT_INVALID",
                        &format!("the verifier's report could not be read ({error})"),
                        "Check the verifier build, then rerun",
                        &settings,
                    ),
                }
            }
            Ok(output) => incomplete(
                trigger,
                job.attempt,
                "VERIFIER_FAILED",
                &format!(
                    "the verifier {}: {}",
                    if output.timed_out {
                        "timed out".to_string()
                    } else {
                        format!("exited with {:?}", output.code)
                    },
                    output.stderr.lines().last().unwrap_or("")
                ),
                "Check the verifier, then rerun",
                &settings,
            ),
            Err(error) => incomplete(
                trigger,
                job.attempt,
                "VERIFIER_TIMEOUT",
                &format!("the verifier did not finish ({error})"),
                "Rerun the check; if it keeps timing out, reduce what the change touches",
                &settings,
            ),
        }
    }

    /** The combined conclusion of every open record sharing the published commit
     * Input
        - repository: &str - "OWNER/NAME"
        - commit: &str - head or merge-group commit
        - own_key: &str - this record
        - own_gate: &str - this report's gate outcome
     * Output
        - Option<Combined> - conclusion, a note when shared,
          and the other records' completed attempts; None while another one is still pending
    */
    fn combined(
        &self,
        repository: &str,
        commit: &str,
        own_key: &str,
        own_gate: &str,
    ) -> Option<Combined> {
        let others = self
            .ledger
            .sharing(repository, commit)
            .into_iter()
            .filter(|(record, _)| record.key != own_key)
            .collect::<Vec<_>>();
        if others.is_empty() {
            return Some((own_gate.to_string(), None, Vec::new()));
        }
        if others.iter().any(|(_, visible)| {
            visible
                .as_ref()
                .is_none_or(|attempt| attempt.state != "completed")
        }) {
            return None;
        }
        let failing = own_gate != "success"
            || others.iter().any(|(_, visible)| {
                visible
                    .as_ref()
                    .is_some_and(|attempt| attempt.gate.as_deref() != Some("success"))
            });
        let names = others
            .iter()
            .map(|(record, _)| format!("{} (into {})", record.key, record.base_ref))
            .collect::<Vec<_>>()
            .join(", ");
        let note = format!("This head is shared with {names}. The check shows the least favorable result among them; each pull request's own report is in its history.");
        Some((
            if failing { "failure" } else { "success" }.into(),
            Some(note),
            others
                .into_iter()
                .filter_map(|(record, visible)| visible.map(|attempt| (record.key, attempt)))
                .collect(),
        ))
    }

    /** Record the result and publish it if the attempt is still current
     * Input
        - job: &Job - job
        - place: &Place - where it is published
        - report: &Report - its report
     * Output
        - String - what happened
    */
    pub(crate) fn finish(&self, job: &Job, place: &Place, report: &Report) -> String {
        let Ok(_lock) = self.ledger.lock(&job.record) else {
            return format!("deferred {}: the record is locked", job.record);
        };
        let Ok(Some(mut record)) = self.ledger.record(&job.record) else {
            return format!("error: {} disappeared", job.record);
        };
        let Some(index) = record.attempts.iter().position(|attempt| {
            attempt.subject_key == job.subject_key && attempt.attempt == job.attempt
        }) else {
            return format!("error: unknown attempt of {}", job.record);
        };
        let current = record.open
            && record.current.as_deref() == Some(&job.subject_key)
            && record.attempts[index].state == "in_progress";
        {
            let attempt = &mut record.attempts[index];
            attempt.report_id = Some(report.id.clone());
            attempt.verdict = Some(report.verdict.clone());
            attempt.gate = Some(report.gate.outcome.clone());
            attempt.finished_at = Some(crate::platform::now_unix());
        }
        if !current {
            // A late result: kept in the history, never published over a newer verdict
            let newer_head = record.visible().map(|visible| {
                visible
                    .merge_group
                    .clone()
                    .unwrap_or_else(|| visible.head.clone())
            });
            let mut publication = record.attempts[index].publication.clone();
            if newer_head.as_deref() != Some(place.head.as_str()) {
                let _ = publish::cancel(&self.target, place, &mut publication, "A newer revision or a closed pull request superseded this evaluation; its result is kept in the history.");
            }
            publication.state = "superseded".into();
            let attempt = &mut record.attempts[index];
            if attempt.state == "in_progress" {
                attempt.state = "superseded".into();
            }
            attempt.publication = publication;
            let _ = self.ledger.save(&record);
            return format!(
                "superseded {} attempt {}: {} kept in history, not published",
                job.record, job.attempt, report.verdict
            );
        }
        record.attempts[index].state = "completed".into();
        let _ = self.ledger.save(&record);
        let mut publication = record.attempts[index].publication.clone();
        let line = self.publish_current(&job.record, place, report, &mut publication);
        let _ = self
            .ledger
            .update_locked(&job.record, &job.subject_key, job.attempt, |attempt| {
                attempt.publication = publication.clone()
            });
        format!(
            "{} attempt {}: {} · gate {} · {line}",
            job.record, job.attempt, report.verdict, report.gate.outcome
        )
    }

    /** Publish the current report of a record (shared heads combined)
     * Input
        - key: &str - record
        - place: &Place - where
        - report: &Report - report
        - publication: &mut Publication - its publication
     * Output
        - String - what happened
    */
    pub(crate) fn publish_current(
        &self,
        key: &str,
        place: &Place,
        report: &Report,
        publication: &mut Publication,
    ) -> String {
        let Some((conclusion, note, others)) =
            self.combined(&place.repository, &place.head, key, &report.gate.outcome)
        else {
            publication.state = "in_progress".into();
            publication.last_error = Some(
                "WAITING_SHARED_HEAD: another pull request with this head has no result yet".into(),
            );
            return "kept in progress: a pull request sharing this head is not evaluated yet"
                .into();
        };
        let links = self.links(key);
        let mut sink = |_: &Publication| {};
        let result = publish::complete(
            &self.target,
            place,
            report,
            &links,
            note.as_deref(),
            &conclusion,
            publication,
            &mut sink,
        );
        // The other records sharing the head show the same combined result
        for (other_key, attempt) in others {
            if let Some(bundle) = self.ledger.report(&attempt.subject_key, attempt.attempt) {
                if let Ok(other) = serde_json::from_value::<Report>(bundle["report"].clone()) {
                    let other_place = Place {
                        external_id: format!("{}:{}", attempt.subject_key, attempt.attempt),
                        ..place.clone()
                    };
                    let mut other_publication = attempt.publication.clone();
                    let _ = publish::complete(
                        &self.target,
                        &other_place,
                        &other,
                        &self.links(&other_key),
                        note.as_deref(),
                        &conclusion,
                        &mut other_publication,
                        &mut sink,
                    );
                    let _ = self.ledger.update(
                        &other_key,
                        &attempt.subject_key,
                        attempt.attempt,
                        |record, index| {
                            record.attempts[index].publication = other_publication.clone()
                        },
                    );
                }
            }
        }
        match result {
            Ok(()) => format!("{} ({conclusion})", publication.state),
            Err(error) => {
                publication.state = "failed".into();
                publication.next_try_at = error
                    .strip_prefix("RATE_LIMITED:")
                    .and_then(|at| at.parse().ok())
                    .unwrap_or_else(|| {
                        crate::platform::now_unix() + 60 * u64::from(publication.tries.min(30))
                    });
                publication.last_error = Some(error.clone());
                format!("publication failed ({error}); kept for retry")
            }
        }
    }

    /** Retry the publications that failed or never finished
     * Input
        - None
     * Output
        - Vec<String> - lines
    */
    pub(crate) fn retry(&self) -> Vec<String> {
        let now = crate::platform::now_unix();
        let mut lines = Vec::new();
        for record in self
            .ledger
            .records()
            .into_iter()
            .filter(|record| record.open)
        {
            let Some(visible) = record.visible().cloned() else {
                continue;
            };
            if visible.state != "completed"
                || !matches!(
                    visible.publication.state.as_str(),
                    "failed" | "queued" | "in_progress"
                )
                || visible.publication.next_try_at > now
            {
                continue;
            }
            let Some(bundle) = self.ledger.report(&visible.subject_key, visible.attempt) else {
                continue;
            };
            let Ok(report) = serde_json::from_value::<Report>(bundle["report"].clone()) else {
                continue;
            };
            let place = Place {
                repository: record.repository.clone(),
                installation: record.installation,
                head: visible
                    .merge_group
                    .clone()
                    .unwrap_or_else(|| visible.head.clone()),
                external_id: format!("{}:{}", visible.subject_key, visible.attempt),
            };
            let mut publication = visible.publication.clone();
            let line = self.publish_current(&record.key, &place, &report, &mut publication);
            let _ = self.ledger.update(
                &record.key,
                &visible.subject_key,
                visible.attempt,
                |record, index| record.attempts[index].publication = publication.clone(),
            );
            lines.push(format!("retried {}: {line}", record.key));
        }
        lines
    }

    /** Finish attempts that passed their deadline as timed out (never left pending forever)
     * Input
        - None
     * Output
        - Vec<String> - lines
    */
    pub(crate) fn sweep(&self) -> Vec<String> {
        let now = crate::platform::now_unix();
        let mut lines = Vec::new();
        for record in self.ledger.records() {
            for attempt in record.attempts.iter().filter(|attempt| {
                matches!(attempt.state.as_str(), "queued" | "in_progress")
                    && now.saturating_sub(attempt.created_at) > DEADLINE_SECONDS
            }) {
                let trigger = Trigger {
                    repository: record.repository.clone(),
                    installation: record.installation,
                    number: record.number,
                    base_ref: record.base_ref.clone(),
                    target_base: attempt.target_base.clone(),
                    head: attempt.head.clone(),
                    merge_group: attempt.merge_group.clone(),
                    event_id: attempt.event_id.clone(),
                    kind: "timeout".into(),
                    ..Trigger::default()
                };
                let settings = self
                    .config
                    .repositories
                    .iter()
                    .find(|repo| repo.full_name == record.repository)
                    .map(Repository::settings)
                    .unwrap_or_default();
                let report = incomplete(
                    &trigger,
                    attempt.attempt,
                    "EVALUATION_TIMED_OUT",
                    "the evaluation did not finish before its deadline",
                    "Rerun the check",
                    &settings,
                );
                let place = Place {
                    repository: record.repository.clone(),
                    installation: record.installation,
                    head: attempt
                        .merge_group
                        .clone()
                        .unwrap_or_else(|| attempt.head.clone()),
                    external_id: format!("{}:{}", attempt.subject_key, attempt.attempt),
                };
                let mut publication = attempt.publication.clone();
                let mut sink = |_: &Publication| {};
                let _ = publish::complete(
                    &self.target,
                    &place,
                    &report,
                    &self.links(&record.key),
                    None,
                    "timed_out",
                    &mut publication,
                    &mut sink,
                );
                let _ = self.ledger.update(
                    &record.key,
                    &attempt.subject_key,
                    attempt.attempt,
                    |record, index| {
                        record.attempts[index].state = "timed_out".into();
                        record.attempts[index].finished_at = Some(now);
                        record.attempts[index].publication = publication.clone();
                    },
                );
                lines.push(format!(
                    "timed out {} attempt {}",
                    record.key, attempt.attempt
                ));
            }
        }
        lines
    }
}

impl Ledger {
    /** Update one attempt when its record's lock is already held by the caller's scope ended
     * Input
        - key, subject_key, attempt - which attempt
        - change: impl FnOnce(&mut Attempt) - the change
     * Output
        - Result<(), String>
    */
    pub(crate) fn update_locked(
        &self,
        key: &str,
        subject_key: &str,
        attempt: u32,
        change: impl FnOnce(&mut Attempt),
    ) -> Result<(), String> {
        let mut record = self
            .record(key)?
            .ok_or_else(|| format!("unknown record {key}"))?;
        if let Some(item) = record
            .attempts
            .iter_mut()
            .find(|item| item.subject_key == subject_key && item.attempt == attempt)
        {
            change(item);
        }
        self.save(&record)
    }
}

/** List the open pull requests of an enabled repository and schedule any not yet evaluated
 * (installation backfill, and periodic reconciliation of missed deliveries); records the API no
 * longer lists as open are closed
 * Input
    - transport: &dyn Transport - API
    - auth: &dyn Authorize - installation tokens
    - ledger: &Ledger - state
    - repo: &Repository - repository
    - kind: &str - backfill or reconcile
 * Output
    - Result<Vec<String>, String> - lines
*/
pub(crate) fn reconcile(
    transport: &dyn Transport,
    auth: &dyn Authorize,
    ledger: &Ledger,
    repo: &Repository,
    kind: &str,
) -> Result<Vec<String>, String> {
    let authorization = auth.authorization(transport, repo.installation)?;
    let mut path = Some(format!(
        "/repos/{}/pulls?state=open&per_page=100",
        repo.full_name
    ));
    let mut open = Vec::new();
    let mut pages = 0;
    while let Some(current) = path.take() {
        pages += 1;
        let response = transport.send("GET", &current, &authorization, None)?;
        if response.status != 200 {
            return Err(super::client::failure(
                &response,
                "listing open pull requests",
            ));
        }
        open.extend(response.body.as_array().cloned().unwrap_or_default());
        if pages < 50 {
            path = response.next;
        }
    }
    let repository_id = super::repository_identity(repo);
    let mut lines = Vec::new();
    let mut numbers = Vec::new();
    for pull in &open {
        let (Some(number), Some(base_ref), Some(base), Some(head)) = (
            pull["number"].as_u64(),
            pull["base"]["ref"].as_str(),
            pull["base"]["sha"].as_str(),
            pull["head"]["sha"].as_str(),
        ) else {
            continue;
        };
        numbers.push(number);
        let trigger = Trigger {
            kind: kind.into(),
            repository: repo.full_name.clone(),
            repository_id: repository_id.clone(),
            installation: repo.installation,
            number: Some(number),
            base_ref: base_ref.into(),
            target_base: base.into(),
            head: head.into(),
            merge_group: None,
            event_id: format!("{kind}:{}", crate::platform::now_unix()),
        };
        lines.push(match ledger.schedule(&trigger)? {
            Scheduled::Queued(job) => format!("queued {} ({kind})", job.record),
            Scheduled::Duplicate(_) => format!("up to date: {}#{number}", repo.full_name),
            Scheduled::Closed(_) | Scheduled::Ignored(_) => {
                format!("skipped {}#{number}", repo.full_name)
            }
        });
    }
    for record in ledger.records().into_iter().filter(|record| {
        record.open
            && record.repository == repo.full_name
            && record
                .number
                .is_some_and(|number| !numbers.contains(&number))
    }) {
        let trigger = Trigger {
            kind: "close".into(),
            repository: record.repository.clone(),
            installation: record.installation,
            number: record.number,
            event_id: format!("{kind}:closed"),
            ..Trigger::default()
        };
        ledger.schedule(&trigger)?;
        lines.push(format!("closed {} (no longer open)", record.key));
    }
    Ok(lines)
}

/** Check whether a repository ruleset requires this check from this App on a branch
 * Input
    - transport: &dyn Transport - API
    - auth: &dyn Authorize - installation tokens
    - repo: &Repository - repository
    - app_id: u64 - App ID
    - branch: &str - branch
 * Output
    - Result<(bool, String), String> - required, and what was found
*/
pub(crate) fn ruleset_check(
    transport: &dyn Transport,
    auth: &dyn Authorize,
    repo: &Repository,
    app_id: u64,
    branch: &str,
) -> Result<(bool, String), String> {
    let authorization = auth.authorization(transport, repo.installation)?;
    let response = transport.send(
        "GET",
        &format!("/repos/{}/rules/branches/{branch}", repo.full_name),
        &authorization,
        None,
    )?;
    if response.status != 200 {
        return Err(super::client::failure(
            &response,
            "reading the branch rules",
        ));
    }
    for rule in response
        .body
        .as_array()
        .into_iter()
        .flatten()
        .filter(|rule| rule["type"] == "required_status_checks")
    {
        for check in rule["parameters"]["required_status_checks"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if check["context"] == CHECK_NAME {
                let source = check["integration_id"].as_u64();
                return Ok(match source {
                    Some(id) if id == app_id => (true, format!("required by a ruleset on {branch}, expected from App {app_id}")),
                    Some(id) => (false, format!("required on {branch}, but expected from integration {id}, not this App")),
                    None => (false, format!("required on {branch} from any source; set the expected source to App {app_id} so another app cannot satisfy it")),
                });
            }
        }
    }
    Ok((
        false,
        format!("no active ruleset on {branch} requires '{CHECK_NAME}'"),
    ))
}
