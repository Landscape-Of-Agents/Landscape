// The registered test adapter. Only adapters registered here run (there is no free-form command):
// "node" runs 'node --test --test-reporter=tap PATH' in an isolated copy of the evaluated revision
// (a detached Git worktree, or a copy of the working tree's files), with a cleared environment, no
// standard input, and a time limit. The suite may record trace events to CRANE_TRACE_FILE, which
// points outside the copy; those events are the only trace the merge gate accepts. A test that is
// skipped, missing, or cut off by the time limit is never a pass.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::platform::git;

/** Longest a suite may run */
const TIME_LIMIT: Duration = Duration::from_secs(180);

/** Environment variables passed to the suite (everything else is cleared) */
const PASSED_ENV: &[&str] = &[
    "PATH",
    "SYSTEMROOT",
    "SystemRoot",
    "WINDIR",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "LANG",
    "APPDATA",
    "LOCALAPPDATA",
];

/** The result of one test
 * Variants
    - Passed - it ran and passed
    - Failed - it ran and failed
    - Skipped - it was skipped or marked to do
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TestStatus {
    Passed,
    Failed,
    Skipped,
}

/** The run of a suite
 * Fields
    - adapter: String - the adapter that ran it
    - ran: bool - the suite ran to completion
    - error: String - why it did not ("" when it did)
    - tests: BTreeMap<String, TestStatus> - results by test name
    - trace: String - the events the suite recorded (JSON Lines)
    - millis: u64 - how long it took
*/
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct Run {
    pub(crate) adapter: String,
    pub(crate) ran: bool,
    pub(crate) error: String,
    pub(crate) tests: BTreeMap<String, TestStatus>,
    #[serde(skip)]
    pub(crate) trace: String,
    pub(crate) millis: u64,
}

/** Parse TAP output into test results (subtests included; the first result of a name wins)
 * Input
    - text: &str - TAP
 * Output
    - BTreeMap<String, TestStatus>
*/
pub(crate) fn parse_tap(text: &str) -> BTreeMap<String, TestStatus> {
    let mut tests = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        let (failed, rest) = if let Some(rest) = line.strip_prefix("not ok ") {
            (true, rest)
        } else if let Some(rest) = line.strip_prefix("ok ") {
            (false, rest)
        } else {
            continue;
        };
        let Some((_, description)) = rest.split_once(" - ") else {
            continue;
        };
        let (name, directive) = match description.split_once(" # ") {
            Some((name, directive)) => (name, directive.to_ascii_uppercase()),
            None => (description, String::new()),
        };
        let name = name.trim().trim_matches('\'').replace("\\#", "#");
        let status = if directive.starts_with("SKIP") || directive.starts_with("TODO") {
            TestStatus::Skipped
        } else if failed {
            TestStatus::Failed
        } else {
            TestStatus::Passed
        };
        tests.entry(name).or_insert(status);
    }
    tests
}

/** A fresh temporary directory
 * Input
    - label: &str - prefix
 * Output
    - Result<PathBuf, String>
*/
fn temporary(label: &str) -> Result<PathBuf, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let path = std::env::temp_dir().join(format!("crane-{label}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&path)
        .map_err(|error| format!("could not create {}: {error}", path.display()))?;
    Ok(path)
}

/** An isolated copy of the evaluated code, removed when dropped
 * Fields
    - root: PathBuf - repository the worktree belongs to
    - path: PathBuf - the copy
    - worktree: bool - a Git worktree (removed with git) rather than a plain copy
*/
struct Copy {
    root: PathBuf,
    path: PathBuf,
    worktree: bool,
}

impl Drop for Copy {
    /** Remove the copy
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn drop(&mut self) {
        if self.worktree {
            let path = self.path.to_string_lossy().into_owned();
            let _ = git::git_in(&self.root, &["worktree", "remove", "--force", &path]);
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/** Make an isolated copy: a detached worktree of a revision, or a copy of the working tree's files
 * Input
    - root: &Path - repository
    - revision: Option<&str> - the commit, or None for the working tree
 * Output
    - Result<Copy, String>
*/
fn isolate(root: &Path, revision: Option<&str>) -> Result<Copy, String> {
    let path = temporary("contract-run")?;
    match revision {
        Some(revision) => {
            let target = path.join("tree");
            let text = target.to_string_lossy().into_owned();
            git::git_in(
                root,
                &["worktree", "add", "--detach", "--quiet", &text, revision],
            )?;
            Ok(Copy {
                root: root.to_path_buf(),
                path: target,
                worktree: true,
            })
        }
        None => {
            let target = path.join("tree");
            for file in git::list_files(root)? {
                if file.starts_with(".git/") {
                    continue;
                }
                let destination = target.join(&file);
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                std::fs::copy(root.join(&file), &destination)
                    .map_err(|error| format!("could not copy {file}: {error}"))?;
            }
            std::fs::create_dir_all(&target).map_err(|error| error.to_string())?;
            Ok(Copy {
                root: root.to_path_buf(),
                path: target,
                worktree: false,
            })
        }
    }
}

/** Run a registered adapter's suite in isolation
 * Input
    - root: &Path - repository
    - revision: Option<&str> - the commit, or None for the working tree
    - adapter: &str - "node"
    - path: &str - the test path inside the repository
 * Output
    - Run (never an error: a suite that cannot run says why in error)
*/
pub(crate) fn run(root: &Path, revision: Option<&str>, adapter: &str, path: &str) -> Run {
    let mut result = Run {
        adapter: adapter.into(),
        ..Run::default()
    };
    if adapter != "node" {
        result.error = format!("ADAPTER_UNKNOWN: '{adapter}' is not a registered adapter");
        return result;
    }
    if path.contains("..") || Path::new(path).is_absolute() {
        result.error = format!("PATH_OUTSIDE_REPOSITORY: {path}");
        return result;
    }
    let started = Instant::now();
    let copy = match isolate(root, revision) {
        Ok(copy) => copy,
        Err(error) => {
            result.error = format!("ISOLATION_FAILED: {error}");
            return result;
        }
    };
    let trace_dir = match temporary("contract-trace") {
        Ok(directory) => directory,
        Err(error) => {
            result.error = format!("ISOLATION_FAILED: {error}");
            return result;
        }
    };
    let trace_file = trace_dir.join("events.jsonl");
    let mut command = Command::new("node");
    command
        .args(["--test", "--test-reporter=tap", path])
        .current_dir(&copy.path)
        .env_clear()
        .env("CRANE_TRACE_FILE", &trace_file)
        .env("NODE_ENV", "test")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in PASSED_ENV {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            result.error = format!(
                "ADAPTER_UNAVAILABLE: node could not start ({error}); install Node.js 20 or later"
            );
            let _ = std::fs::remove_dir_all(&trace_dir);
            return result;
        }
    };
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(stdout) = stdout.as_mut() {
            let _ = stdout.read_to_string(&mut text);
        }
        text
    });
    let mut stderr = child.stderr.take();
    let error_reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.read_to_string(&mut text);
        }
        text
    });
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > TIME_LIMIT => {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(error) => {
                result.error = format!("ADAPTER_FAILED: {error}");
                break;
            }
        }
    }
    let output = reader.join().unwrap_or_default();
    let errors = error_reader.join().unwrap_or_default();
    result.tests = parse_tap(&output);
    result.trace = std::fs::read_to_string(&trace_file).unwrap_or_default();
    result.millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let _ = std::fs::remove_dir_all(&trace_dir);
    drop(copy);
    if timed_out {
        result.error = format!(
            "TIME_LIMIT: the suite ran longer than {} s and was stopped",
            TIME_LIMIT.as_secs()
        );
    } else if result.error.is_empty() && result.tests.is_empty() {
        let first = errors
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("no TAP output");
        result.error = format!("NO_RESULTS: the suite reported no tests ({first})");
    } else if result.error.is_empty() {
        result.ran = true;
    }
    result
}
