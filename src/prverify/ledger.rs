// The durable ledger of PR verification (platform-free): deliveries already seen, one record per
// pull request (or merge group) with its current subject and every attempt, a durable job queue,
// stored reports with their attestations, and publications still to be made. Files only, written
// atomically, under one directory (CRANE_HOME/apps/github by default), so a restart loses nothing:
//
//   deliveries/ID           one empty file per webhook delivery; a redelivery finds it and stops
//   prs/KEY.json            the pull request's current subject, attempts, and open/closed state
//   prs/KEY.lock            held while an attempt is scheduled or published (stale after 2 min)
//   jobs/queue/*.json       jobs waiting; a worker claims one by renaming it into jobs/claimed/
//   reports/ID.json         a report and its attestation ({report, attestation})
//   heads/REPO-SHA.json     the subjects sharing one head commit (shared statuses)
//
// Scheduling rules: the subject key (repository, PR, target base, head, evaluated commit) is the
// idempotency key; a second trigger for an evaluated subject is a duplicate unless it is an
// explicit rerun, which adds an attempt. A newer subject makes every older attempt superseded.
// Before publishing, a worker re-reads the record under the lock and publishes only when its
// attempt is still the current one, so a late result can never overwrite a newer verdict.

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::platform::files::write_atomic;
use crate::platform::{io_error, now_unix};

/** Seconds after which a lock is considered abandoned */
const LOCK_STALE_SECONDS: u64 = 120;

/** Seconds after which a claimed job is considered abandoned and queued again */
pub(crate) const CLAIM_STALE_SECONDS: u64 = 15 * 60;

/** How long an evaluation may stay in progress before it is finished as timed out */
pub(crate) const DEADLINE_SECONDS: u64 = 20 * 60;

/** Publication of one attempt (mutable; never part of the attestation)
 * Fields
    - state: String - queued, in_progress, published, failed, artifact_only, superseded, cancelled
    - check_run_id: Option<u64> - platform check run
    - annotations_sent: usize - annotations already appended (a retry resumes after them)
    - tries: u32 - publication tries
    - next_try_at: u64 - Unix seconds of the next retry (rate limits, transient failures)
    - last_error: Option<String> - why the last try failed
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Publication {
    pub(crate) state: String,
    pub(crate) check_run_id: Option<u64>,
    pub(crate) annotations_sent: usize,
    pub(crate) tries: u32,
    pub(crate) next_try_at: u64,
    pub(crate) last_error: Option<String>,
}

/** One evaluation attempt
 * Fields
    - subject_key: String - the subject it evaluates
    - attempt: u32 - attempt number for the subject
    - event_id: String - delivery (or "reconcile", "backfill", "rerun:...")
    - reason: String - what triggered it
    - head: String - head commit
    - target_base: String - target base commit
    - merge_group: Option<String> - merge-group commit
    - state: String - queued, in_progress, completed, superseded, cancelled, timed_out
    - report_id: Option<String> - its report
    - verdict: Option<String> - its verdict
    - gate: Option<String> - its gate outcome
    - publication: Publication - publication state
    - created_at: u64 - Unix seconds
    - finished_at: Option<u64> - Unix seconds
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub(crate) subject_key: String,
    pub(crate) attempt: u32,
    pub(crate) event_id: String,
    pub(crate) reason: String,
    pub(crate) head: String,
    pub(crate) target_base: String,
    pub(crate) merge_group: Option<String>,
    pub(crate) state: String,
    pub(crate) report_id: Option<String>,
    pub(crate) verdict: Option<String>,
    pub(crate) gate: Option<String>,
    pub(crate) publication: Publication,
    pub(crate) created_at: u64,
    pub(crate) finished_at: Option<u64>,
}

/** The record of one pull request or merge group
 * Fields
    - key: String - "OWNER/NAME#N" or "OWNER/NAME@mg:SHA"
    - repository: String - "OWNER/NAME"
    - installation: u64 - installation ID
    - number: Option<u64> - pull request number
    - base_ref: String - target branch
    - open: bool - still open (closed and destroyed records are not evaluated)
    - current: Option<String> - current subject key
    - generation: u64 - increases with every new current subject
    - attempts: Vec<Attempt> - every attempt, oldest first (the auditable history)
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) key: String,
    pub(crate) repository: String,
    pub(crate) installation: u64,
    pub(crate) number: Option<u64>,
    pub(crate) base_ref: String,
    pub(crate) open: bool,
    pub(crate) current: Option<String>,
    pub(crate) generation: u64,
    pub(crate) attempts: Vec<Attempt>,
}

impl Record {
    /** The attempt currently visible (the newest attempt of the current subject)
     * Input
        - None (uses self)
     * Output
        - Option<&Attempt>
    */
    pub(crate) fn visible(&self) -> Option<&Attempt> {
        let current = self.current.as_ref()?;
        self.attempts
            .iter()
            .rev()
            .find(|attempt| &attempt.subject_key == current)
    }
}

/** A trigger, translated from a platform event
 * Fields
    - kind: String - open, synchronize, reopen, ready, retarget, rerun, base_moved, backfill,
      reconcile, merge_group, close, destroy
    - repository: String - "OWNER/NAME"
    - repository_id: String - Crane's repository identity
    - installation: u64 - installation ID
    - number: Option<u64> - pull request number (None for a merge group)
    - base_ref: String - target branch
    - target_base: String - target base commit
    - head: String - head commit
    - merge_group: Option<String> - merge-group commit
    - event_id: String - delivery ID
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Trigger {
    pub(crate) kind: String,
    pub(crate) repository: String,
    pub(crate) repository_id: String,
    pub(crate) installation: u64,
    pub(crate) number: Option<u64>,
    pub(crate) base_ref: String,
    pub(crate) target_base: String,
    pub(crate) head: String,
    pub(crate) merge_group: Option<String>,
    pub(crate) event_id: String,
}

impl Trigger {
    /** The record key
     * Input
        - None (uses self)
     * Output
        - String
    */
    pub(crate) fn record_key(&self) -> String {
        match (&self.merge_group, self.number) {
            (Some(group), _) => format!("{}@mg:{group}", self.repository),
            (None, Some(number)) => format!("{}#{number}", self.repository),
            (None, None) => format!("{}@{}", self.repository, self.head),
        }
    }

    /** The subject this trigger asks to evaluate
     * Input
        - None (uses self)
     * Output
        - super::model::Subject - with the identity fields set
    */
    pub(crate) fn subject(&self) -> super::model::Subject {
        super::model::Subject {
            repository_id: self.repository_id.clone(),
            repository: Some(self.repository.clone()),
            installation: Some(self.installation),
            pull_request: self.number,
            target_base: self.target_base.clone(),
            head: self.head.clone(),
            evaluated: self
                .merge_group
                .clone()
                .unwrap_or_else(|| self.head.clone()),
            applies_to: if self.merge_group.is_some() {
                "merge_candidate"
            } else {
                "pr_diff"
            }
            .into(),
            ..super::model::Subject::default()
        }
    }
}

/** A queued job
 * Fields
    - id: String - "job_" and a digest of subject and attempt
    - record: String - record key
    - subject_key: String - subject
    - attempt: u32 - attempt number
    - trigger: Trigger - what to evaluate
    - enqueued_at: u64 - Unix seconds
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Job {
    pub(crate) id: String,
    pub(crate) record: String,
    pub(crate) subject_key: String,
    pub(crate) attempt: u32,
    pub(crate) trigger: Trigger,
    pub(crate) enqueued_at: u64,
}

/** What scheduling decided
 * Variants
    - Queued(Box<Job>) - a new attempt was queued
    - Duplicate(String) - the subject is already evaluated or queued (why)
    - Closed(Vec<Attempt>) - the record was closed; these attempts were cancelled
    - Ignored(String) - nothing to do (why)
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Scheduled {
    Queued(Box<Job>),
    Duplicate(String),
    Closed(Vec<Attempt>),
    Ignored(String),
}

/** The ledger directory
 * Fields
    - root: PathBuf - directory
*/
#[derive(Debug, Clone)]
pub(crate) struct Ledger {
    pub(crate) root: PathBuf,
}

/** A held lock; removed when dropped
 * Fields
    - path: PathBuf - lock file
*/
pub(crate) struct Lock {
    path: PathBuf,
}

impl Drop for Lock {
    /** Release the lock
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/** A file name for a key: unsafe characters replaced, with a digest suffix so different keys never
 * share a file
 * Input
    - key: &str - key
 * Output
    - String
*/
fn file_name(key: &str) -> String {
    let safe = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect::<String>();
    format!(
        "{safe}-{}",
        &crate::trust::crypto::digest("crane.prverify.file", &[key.as_bytes()])[..12]
    )
}

impl Ledger {
    /** Open (and create) a ledger directory
     * Input
        - root: &Path - directory
     * Output
        - Result<Ledger, String>
    */
    pub(crate) fn open(root: &Path) -> Result<Self, String> {
        for directory in [
            "deliveries",
            "prs",
            "jobs/queue",
            "jobs/claimed",
            "jobs/done",
            "reports",
            "heads",
        ] {
            fs::create_dir_all(root.join(directory)).map_err(io_error)?;
        }
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    /** Record a delivery; false when it was seen before (a redelivery)
     * Input
        - delivery: &str - delivery ID
     * Output
        - Result<bool, String>
    */
    pub(crate) fn claim_delivery(&self, delivery: &str) -> Result<bool, String> {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.root.join("deliveries").join(file_name(delivery)))
        {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(io_error(error)),
        }
    }

    /** Take a record's lock, waiting up to a few seconds; an abandoned lock is broken
     * Input
        - key: &str - record key
     * Output
        - Result<Lock, String> - Error LOCK_BUSY when another worker holds it
    */
    pub(crate) fn lock(&self, key: &str) -> Result<Lock, String> {
        let path = self
            .root
            .join("prs")
            .join(format!("{}.lock", file_name(key)));
        for _ in 0..100 {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Lock { path }),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    let age = fs::metadata(&path)
                        .ok()
                        .and_then(|meta| meta.modified().ok())
                        .and_then(|time| time.elapsed().ok())
                        .map_or(0, |elapsed| elapsed.as_secs());
                    if age > LOCK_STALE_SECONDS {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(error) => return Err(io_error(error)),
            }
        }
        Err(format!(
            "LOCK_BUSY: {key} is being updated by another worker"
        ))
    }

    /** Read a record
     * Input
        - key: &str - record key
     * Output
        - Result<Option<Record>, String>
    */
    pub(crate) fn record(&self, key: &str) -> Result<Option<Record>, String> {
        match fs::read(
            self.root
                .join("prs")
                .join(format!("{}.json", file_name(key))),
        ) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| format!("record {key}: {error}")),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(error)),
        }
    }

    /** Write a record (hold its lock)
     * Input
        - record: &Record - record
     * Output
        - Result<(), String>
    */
    pub(crate) fn save(&self, record: &Record) -> Result<(), String> {
        let text = serde_json::to_string_pretty(record).map_err(|error| error.to_string())?;
        write_atomic(
            &self
                .root
                .join("prs")
                .join(format!("{}.json", file_name(&record.key))),
            text.as_bytes(),
        )
    }

    /** Every record
     * Input
        - None
     * Output
        - Vec<Record> - sorted by key
    */
    pub(crate) fn records(&self) -> Vec<Record> {
        let mut found = fs::read_dir(self.root.join("prs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
            })
            .filter_map(|entry| fs::read(entry.path()).ok())
            .filter_map(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
            .collect::<Vec<_>>();
        found.sort_by(|a, b| a.key.cmp(&b.key));
        found
    }

    /** Schedule an evaluation (or close a record) for a trigger
     * Input
        - trigger: &Trigger - what happened
     * Output
        - Result<Scheduled, String>
    */
    pub(crate) fn schedule(&self, trigger: &Trigger) -> Result<Scheduled, String> {
        let key = trigger.record_key();
        let _lock = self.lock(&key)?;
        let mut record = self.record(&key)?.unwrap_or_else(|| Record {
            key: key.clone(),
            repository: trigger.repository.clone(),
            installation: trigger.installation,
            number: trigger.number,
            base_ref: trigger.base_ref.clone(),
            open: true,
            ..Record::default()
        });
        let now = now_unix();
        if matches!(trigger.kind.as_str(), "close" | "destroy") {
            record.open = false;
            let mut cancelled = Vec::new();
            for attempt in record
                .attempts
                .iter_mut()
                .filter(|attempt| matches!(attempt.state.as_str(), "queued" | "in_progress"))
            {
                attempt.state = "cancelled".into();
                attempt.finished_at = Some(now);
                cancelled.push(attempt.clone());
            }
            self.save(&record)?;
            return Ok(Scheduled::Closed(cancelled));
        }
        if trigger.kind == "reopen" {
            record.open = true;
        }
        if !record.open {
            return Ok(Scheduled::Ignored(format!("{key} is closed")));
        }
        let subject_key = trigger.subject().key();
        let previous = record
            .attempts
            .iter()
            .filter(|attempt| attempt.subject_key == subject_key)
            .map(|attempt| attempt.attempt)
            .max();
        let active = record.attempts.iter().any(|attempt| {
            attempt.subject_key == subject_key
                && matches!(
                    attempt.state.as_str(),
                    "queued" | "in_progress" | "completed"
                )
        });
        let rerun = trigger.kind == "rerun";
        if active && !rerun && record.current.as_deref() == Some(&subject_key) {
            return Ok(Scheduled::Duplicate(format!(
                "{subject_key} is already evaluated or queued"
            )));
        }
        // A new current subject (or a rerun of the current one): older attempts are superseded
        for attempt in record.attempts.iter_mut() {
            if matches!(
                attempt.state.as_str(),
                "queued" | "in_progress" | "completed"
            ) && (attempt.subject_key != subject_key || rerun)
            {
                if attempt.state != "completed" {
                    attempt.finished_at = Some(now);
                }
                attempt.state = "superseded".into();
            }
        }
        if record.current.as_deref() != Some(&subject_key) {
            record.generation += 1;
        }
        record.current = Some(subject_key.clone());
        record.base_ref = trigger.base_ref.clone();
        let attempt = previous.map_or(1, |number| number + 1);
        record.attempts.push(Attempt {
            subject_key: subject_key.clone(),
            attempt,
            event_id: trigger.event_id.clone(),
            reason: trigger.kind.clone(),
            head: trigger.head.clone(),
            target_base: trigger.target_base.clone(),
            merge_group: trigger.merge_group.clone(),
            state: "queued".into(),
            publication: Publication {
                state: "queued".into(),
                ..Publication::default()
            },
            created_at: now,
            ..Attempt::default()
        });
        self.save(&record)?;
        self.share_head(trigger, &subject_key)?;
        let job = Job {
            id: format!(
                "job_{}",
                &crate::trust::crypto::digest(
                    "crane.prverify.job",
                    &[subject_key.as_bytes(), attempt.to_string().as_bytes()]
                )[..20]
            ),
            record: key,
            subject_key,
            attempt,
            trigger: trigger.clone(),
            enqueued_at: now,
        };
        let text = serde_json::to_string_pretty(&job).map_err(|error| error.to_string())?;
        // claim() sorts filenames. Serialize publication across PRs and advance
        // the prefix even when the clock repeats or moves backwards.
        let _queue = self.lock("queue-order")?;
        let counter = self.root.join("jobs/last-order");
        let now = crate::platform::now_millis();
        let order = match fs::read_to_string(&counter) {
            Ok(value) => now.max(
                value
                    .parse::<u64>()
                    .ok()
                    .and_then(|last| last.checked_add(1))
                    .ok_or("invalid queue order")?,
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => now,
            Err(error) => return Err(io_error(error)),
        };
        write_atomic(&counter, order.to_string().as_bytes())?;
        let name = format!("{order:020}-{}.json", job.id);
        write_atomic(&self.root.join("jobs/queue").join(name), text.as_bytes())?;
        Ok(Scheduled::Queued(Box::new(job)))
    }

    /** Note that a subject uses a head commit (for shared-head decisions)
     * Input
        - trigger: &Trigger - trigger
        - subject_key: &str - subject
     * Output
        - Result<(), String>
    */
    fn share_head(&self, trigger: &Trigger, subject_key: &str) -> Result<(), String> {
        let commit = trigger
            .merge_group
            .clone()
            .unwrap_or_else(|| trigger.head.clone());
        let path = self.root.join("heads").join(format!(
            "{}.json",
            file_name(&format!("{}-{commit}", trigger.repository))
        ));
        let mut value: Value = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| serde_json::json!({}));
        value[trigger.record_key()] = serde_json::json!(subject_key);
        write_atomic(&path, value.to_string().as_bytes())
    }

    /** The current visible attempts of every open record that shares a head commit
     * Input
        - repository: &str - "OWNER/NAME"
        - commit: &str - head (or merge-group) commit
     * Output
        - Vec<(Record, Option<Attempt>)> - each open record whose current subject uses the commit
    */
    pub(crate) fn sharing(&self, repository: &str, commit: &str) -> Vec<(Record, Option<Attempt>)> {
        let path = self.root.join("heads").join(format!(
            "{}.json",
            file_name(&format!("{repository}-{commit}"))
        ));
        let value: Value = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        value
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, subject)| {
                let record = self.record(key).ok().flatten()?;
                (record.open
                    && record.current.as_ref() == subject.as_str().map(str::to_string).as_ref())
                .then(|| {
                    let visible = record.visible().cloned();
                    (record, visible)
                })
            })
            .collect()
    }

    /** Claim the oldest queued job (claims abandoned longer than CLAIM_STALE_SECONDS are queued
     * again first)
     * Input
        - None
     * Output
        - Result<Option<(PathBuf, Job)>, String> - the claimed file and job
    */
    pub(crate) fn claim(&self) -> Result<Option<(PathBuf, Job)>, String> {
        for entry in fs::read_dir(self.root.join("jobs/claimed"))
            .map_err(io_error)?
            .flatten()
        {
            let age = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.elapsed().ok())
                .map_or(0, |elapsed| elapsed.as_secs());
            if age > CLAIM_STALE_SECONDS {
                let _ = fs::rename(
                    entry.path(),
                    self.root.join("jobs/queue").join(entry.file_name()),
                );
            }
        }
        let mut queued = fs::read_dir(self.root.join("jobs/queue"))
            .map_err(io_error)?
            .flatten()
            .map(|entry| entry.path())
            // Atomic writes stage a temporary file before publishing the job.
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect::<Vec<_>>();
        queued.sort();
        for path in queued {
            let claimed = self
                .root
                .join("jobs/claimed")
                .join(path.file_name().unwrap_or_default());
            if fs::rename(&path, &claimed).is_err() {
                continue;
            }
            let job = fs::read(&claimed)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Job>(&bytes).ok());
            match job {
                Some(job) => return Ok(Some((claimed, job))),
                None => {
                    let _ = fs::rename(
                        &claimed,
                        self.root
                            .join("jobs/done")
                            .join(path.file_name().unwrap_or_default()),
                    );
                }
            }
        }
        Ok(None)
    }

    /** Move a claimed job to done
     * Input
        - claimed: &Path - claimed file
     * Output
        - None
    */
    pub(crate) fn done(&self, claimed: &Path) {
        let _ = fs::rename(
            claimed,
            self.root
                .join("jobs/done")
                .join(claimed.file_name().unwrap_or_default()),
        );
    }

    /** Number of queued jobs
     * Input
        - None
     * Output
        - usize
    */
    pub(crate) fn queued(&self) -> usize {
        fs::read_dir(self.root.join("jobs/queue"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }

    /** Update one attempt of a record under its lock
     * Input
        - key: &str - record key
        - subject_key: &str - subject
        - attempt: u32 - attempt number
        - change: impl FnOnce(&mut Record, usize) -> R - given the record and the attempt's index
     * Output
        - Result<R, String> - Error when the attempt is unknown
    */
    pub(crate) fn update<R>(
        &self,
        key: &str,
        subject_key: &str,
        attempt: u32,
        change: impl FnOnce(&mut Record, usize) -> R,
    ) -> Result<R, String> {
        let _lock = self.lock(key)?;
        let mut record = self
            .record(key)?
            .ok_or_else(|| format!("unknown record {key}"))?;
        let index = record
            .attempts
            .iter()
            .position(|item| item.subject_key == subject_key && item.attempt == attempt)
            .ok_or_else(|| format!("unknown attempt {subject_key}#{attempt}"))?;
        let result = change(&mut record, index);
        self.save(&record)?;
        Ok(result)
    }

    /** Store a report and its attestation under the attempt that produced it
     * Input
        - subject_key: &str - the scheduled subject
        - attempt: u32 - attempt
        - report: &super::model::Report - report
        - attestation: &Value - attestation
     * Output
        - Result<PathBuf, String> - the stored file
    */
    pub(crate) fn store_report(
        &self,
        subject_key: &str,
        attempt: u32,
        report: &super::model::Report,
        attestation: &Value,
    ) -> Result<PathBuf, String> {
        let path = self
            .root
            .join("reports")
            .join(format!("{subject_key}-{attempt}.json"));
        let text = serde_json::to_string_pretty(
            &serde_json::json!({"report": report, "attestation": attestation}),
        )
        .map_err(|error| error.to_string())?;
        write_atomic(&path, text.as_bytes())?;
        Ok(path)
    }

    /** Read a stored report bundle
     * Input
        - subject_key: &str - subject
        - attempt: u32 - attempt
     * Output
        - Option<Value> - {report, attestation}
    */
    pub(crate) fn report(&self, subject_key: &str, attempt: u32) -> Option<Value> {
        fs::read(
            self.root
                .join("reports")
                .join(format!("{subject_key}-{attempt}.json")),
        )
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    }
}
