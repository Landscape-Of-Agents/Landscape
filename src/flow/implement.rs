// Writing a flow's accepted test scenarios as test code, and raising it as a pull request.
//
// Crane calls no model. A person starts this (Landscape's Tests tab, or 'crane flow scenarios
// implement'), and Crane runs the coding agent the person chose (Claude Code, Codex, or a command
// they give) without a window:
//
//   1. the accepted scenarios not yet written are chosen; agent-action scenarios are left out,
//      because Crane's own rules check them ('crane brick test --call'), not code;
//   2. a linked worktree is made outside the repository, on a new branch from HEAD, so the
//      person's checkout is never touched; the agent's hooks are checked there (installed when
//      missing), so Crane governs every edit the agent makes, as in any session;
//   3. the agent gets the task on standard input: the flow, its context, and the scenarios;
//   4. what the agent changed is checked: only test files may be added or changed (nothing
//      deleted, no source, configuration, or Crane metadata); anything else stops the run and
//      keeps the worktree for the person to look at;
//   5. Crane commits the test files with the updated scenarios file, pushes the branch, and opens
//      the pull request through this machine's GitHub integration; the scenarios in the person's
//      checkout record the branch, files, and pull request.
//
// Every step that cannot be done says so: a run never reports a pull request it did not open.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use super::model::FlowBook;
use super::scenarios::{self, Implementation, Scenario};
use crate::governance::workspace::Workspace;
use crate::platform::git;
use crate::platform::process;

/** The agents that can write tests: claude and codex run with a built-in command; copilot and
 * gemini need the person's own (--command) */
pub(crate) const AGENTS: &[&str] = &["claude", "codex", "copilot", "gemini"];

/** The default time an agent may take */
pub(crate) const DEFAULT_TIMEOUT_MINUTES: u64 = 30;

/** Most characters of the agent's own summary kept in the report and the pull request */
const SUMMARY_CHARS: usize = 4000;

/** The marker that ties a test to its scenario; the agent is asked to put it beside each test */
const MARKER: &str = "crane-scenario:";

/** How a run is done
 * Fields
    - agent: String - the agent profile (one of AGENTS); its hooks govern the run
    - command: Option<String> - the command line that runs the agent (the task on standard
      input); None uses the profile's built-in one
    - base: Option<String> - the branch the pull request merges into (default: the current one)
    - ids: Vec<String> - the scenarios to write (empty: every accepted one not yet written)
    - push: bool - push the branch
    - pull_request: bool - open the pull request (needs push)
    - timeout: Duration - the most time the agent may take
    - model: Option<String> - the model the agent uses (a subagent's ladder hands it over): passed
      as --model to the built-in commands, and as CRANE_AGENT_MODEL to the person's own
*/
#[derive(Debug, Clone)]
pub(crate) struct Options {
    pub(crate) agent: String,
    pub(crate) command: Option<String>,
    pub(crate) base: Option<String>,
    pub(crate) ids: Vec<String>,
    pub(crate) push: bool,
    pub(crate) pull_request: bool,
    pub(crate) timeout: Duration,
    pub(crate) model: Option<String>,
}

/** A scenario left out of a run, and why
 * Fields
    - id: String - scenario
    - title: String - its title
    - reason: String - why it was left out
*/
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(crate) struct Skipped {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) reason: String,
}

/** What a run did
 * Fields
    - flow: String - flow
    - agent: String - agent profile
    - branch: String - the branch the tests are on
    - base: String - the branch the pull request merges into
    - commit: String - the commit
    - files: Vec<String> - the test files written
    - written: Vec<String> - the scenarios the tests cover
    - skipped: Vec<Skipped> - the scenarios left out, and why
    - status: String - OPENED or EXISTS (a pull request), PUSHED, or COMMITTED
    - pull_request: Option<String> - the pull request's link
    - detail: String - what the last step said (why no pull request, when there is none)
    - summary: String - the agent's own closing summary (redacted, shortened)
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Report {
    pub(crate) flow: String,
    pub(crate) agent: String,
    pub(crate) branch: String,
    pub(crate) base: String,
    pub(crate) commit: String,
    pub(crate) files: Vec<String>,
    pub(crate) written: Vec<String>,
    pub(crate) skipped: Vec<Skipped>,
    pub(crate) status: String,
    pub(crate) pull_request: Option<String>,
    pub(crate) detail: String,
    pub(crate) summary: String,
}

/** The scenarios a run writes, and those it leaves out. Without ids, scenarios not accepted or
 * already written are passed over silently (there is nothing to say about them); with ids, every
 * one asked for that is left out says why
 * Input
    - all: &[Scenario] - the flow's saved scenarios
    - ids: &[String] - the scenarios asked for (empty: every accepted one not yet written)
 * Output
    - (Vec<Scenario>, Vec<Skipped>)
*/
pub(crate) fn choose(all: &[Scenario], ids: &[String]) -> (Vec<Scenario>, Vec<Skipped>) {
    let mut chosen = Vec::new();
    let mut skipped = Vec::new();
    for scenario in all {
        let asked = ids.contains(&scenario.id);
        if !ids.is_empty() && !asked {
            continue;
        }
        let (reason, quiet) = if !scenario.accepted {
            ("not accepted yet", true)
        } else if scenario.implementation.is_some() {
            ("already written", true)
        } else if scenario.request.method == "AGENT_ACTION" {
            (
                "Crane's own rules check it ('crane brick test --call'), not test code",
                false,
            )
        } else {
            chosen.push(scenario.clone());
            continue;
        };
        if asked || !quiet {
            skipped.push(Skipped {
                id: scenario.id.clone(),
                title: scenario.title.clone(),
                reason: reason.into(),
            });
        }
    }
    for id in ids {
        if !all.iter().any(|scenario| scenario.id == *id) {
            skipped.push(Skipped {
                id: id.clone(),
                title: String::new(),
                reason: "no saved scenario has this id".into(),
            });
        }
    }
    (chosen, skipped)
}

/** Whether a repository path is a test file an agent may add or change: a file under a test
 * directory, or one named as a test by a common convention; never Crane metadata or agent
 * settings
 * Input
    - path: &str - path relative to the repository, with / separators
 * Output
    - bool
*/
pub(crate) fn is_test_path(path: &str) -> bool {
    let path = path.trim_start_matches("./");
    let lower = path.to_ascii_lowercase();
    let parts = lower.split('/').collect::<Vec<_>>();
    let Some((name, folders)) = parts.split_last() else {
        return false;
    };
    if name.is_empty() || parts.iter().any(|part| *part == ".." || part.is_empty()) {
        return false;
    }
    const NEVER: &[&str] = &[
        ".crane",
        ".git",
        ".claude",
        ".codex",
        ".gemini",
        ".github",
        ".vscode",
        "node_modules",
    ];
    if folders.first().is_some_and(|first| NEVER.contains(first)) {
        return false;
    }
    const FOLDERS: &[&str] = &[
        "test",
        "tests",
        "__tests__",
        "__snapshots__",
        "__mocks__",
        "spec",
        "specs",
        "testing",
        "testdata",
        "test_data",
    ];
    if folders.iter().any(|folder| FOLDERS.contains(folder)) {
        return true;
    }
    let original = path.rsplit('/').next().unwrap_or_default();
    let (stem, extension) = original.rsplit_once('.').unwrap_or((original, ""));
    let stem_lower = stem.to_ascii_lowercase();
    let script = matches!(
        extension,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts"
    );
    *name == "conftest.py"
        || (extension == "py" && (stem_lower.starts_with("test_") || stem_lower.ends_with("_test")))
        || (extension == "go" && stem_lower.ends_with("_test"))
        || (extension == "rs" && stem_lower.ends_with("_test"))
        || (extension == "rb" && (stem_lower.ends_with("_spec") || stem_lower.ends_with("_test")))
        || (script && (stem_lower.ends_with(".test") || stem_lower.ends_with(".spec")))
        || (matches!(extension, "java" | "kt" | "cs" | "scala" | "swift")
            && (stem.ends_with("Test") || stem.ends_with("Tests") || stem.ends_with("Spec")))
}

/** One changed path in a worktree, from 'git status --porcelain=v1 -z'
 * Fields
    - path: String - the path
    - deleted: bool - Git reports it deleted (or renamed away)
*/
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Change {
    pub(crate) path: String,
    pub(crate) deleted: bool,
}

/** Read 'git status --porcelain=v1 -z --untracked-files=all' output
 * Input
    - bytes: &[u8] - the output
 * Output
    - BTreeSet<Change>
*/
pub(crate) fn parse_status(bytes: &[u8]) -> BTreeSet<Change> {
    let text = String::from_utf8_lossy(bytes);
    let mut entries = text.split('\0');
    let mut changes = BTreeSet::new();
    while let Some(entry) = entries.next() {
        if entry.len() < 4 {
            continue;
        }
        let (code, path) = entry.split_at(3);
        let code = code.as_bytes();
        let renamed = code[0] == b'R' || code[0] == b'C';
        changes.insert(Change {
            path: path.to_string(),
            deleted: code[0] == b'D' || code[1] == b'D',
        });
        if renamed {
            // The source of a rename follows; it no longer exists
            if let Some(from) = entries.next() {
                if code[0] == b'R' {
                    changes.insert(Change {
                        path: from.to_string(),
                        deleted: true,
                    });
                }
            }
        }
    }
    changes
}

/** Check what an agent changed: only test files added or changed
 * Input
    - before: &BTreeSet<Change> - the worktree's changes before the agent ran (Crane's own setup)
    - after: &BTreeSet<Change> - its changes after
 * Output
    - Result<Vec<String>, Vec<String>> - the test files, or each change that is not allowed
*/
pub(crate) fn check_changes(
    before: &BTreeSet<Change>,
    after: &BTreeSet<Change>,
) -> Result<Vec<String>, Vec<String>> {
    let mut files = Vec::new();
    let mut refused = Vec::new();
    for change in after.difference(before) {
        if change.deleted {
            refused.push(format!("{} was deleted", change.path));
        } else if !is_test_path(&change.path) {
            refused.push(format!("{} is not a test file", change.path));
        } else {
            files.push(change.path.clone());
        }
    }
    if refused.is_empty() {
        Ok(files)
    } else {
        Err(refused)
    }
}

/** The task an agent is given on standard input
 * Input
    - flow: &crate::governance::zones::Flow - the declared flow
    - knowledge: &super::model::FlowKnowledge - what the repository knows about it
    - chosen: &[Scenario] - the scenarios to write
 * Output
    - String
*/
pub(crate) fn task(
    flow: &crate::governance::zones::Flow,
    knowledge: &super::model::FlowKnowledge,
    chosen: &[Scenario],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Write automated tests for the flow '{}' of this repository, one for each test scenario below. A person reviewed and accepted these scenarios in Landscape.\n\n",
        flow.id
    ));
    out.push_str("## The flow\n\n");
    if !flow.description.is_empty() {
        out.push_str(&format!("{}\n\n", flow.description));
    }
    if !flow.entry_points.is_empty() {
        out.push_str(&format!(
            "Starting points (file:function): {}\n",
            flow.entry_points.join(", ")
        ));
    }
    if !flow.stages.is_empty() {
        out.push_str(&format!(
            "Zones it runs through, in order: {}\n",
            flow.stages
                .iter()
                .map(|stage| stage.id.as_str())
                .collect::<Vec<_>>()
                .join(" → ")
        ));
    }
    if !knowledge.context.is_empty() {
        out.push_str("\nWhat the team recorded about it:\n");
        for item in knowledge.context.iter().take(30) {
            let value = item.value.chars().take(300).collect::<String>();
            out.push_str(&format!("- {}: {}\n", item.title, value));
        }
    }
    if !knowledge.tests.is_empty() {
        out.push_str("\nTests it already has (follow their framework and style):\n");
        for test in knowledge.tests.iter().take(20) {
            out.push_str(&format!("- {} ({})\n", test.path, test.name));
        }
    }
    out.push_str("\n## The scenarios\n\n");
    for scenario in chosen {
        let mut shown = json!({
            "id": scenario.id, "type": scenario.kind, "title": scenario.title,
            "description": scenario.description, "request": scenario.request,
            "expect": scenario.expect,
        });
        if !scenario.mocks.is_empty() {
            shown["mocks"] = json!(scenario.mocks);
        }
        out.push_str(&format!(
            "```json\n{}\n```\n\n",
            serde_json::to_string_pretty(&shown).unwrap_or_default()
        ));
    }
    out.push_str(&format!(
        "## How to write them

- First find how this repository tests code: its test framework, folders, file names, and helpers. Write the new tests the same way.
- Write one test (or a small group) per scenario. Use the request's method, address or function, parameters, and body as the inputs; replace the listed mocks with test doubles; turn the expectation and each assertion into assertions.
- Put a comment `{MARKER} <id>` (for example `{MARKER} {}`) on the line before each test, so each test can be traced to its scenario.
- Only create or change test files: files in test folders, or files named as tests (test_*.py, *_test.go, *.test.ts, *Test.java, ...). Do not change source code, configuration, dependencies, lock files, or anything under .crane. Crane refuses the whole run if anything else changes.
- When a value is not known (a real address, an account, a record), use an obvious placeholder with a TODO comment. Never put credentials or secrets in a test.
- If a scenario cannot be tested without changing source code, skip it and say why.
- Run the new tests when the repository's test command works here, and fix the test code until they pass, or say why they cannot pass yet.
- Do not commit, push, or create branches: Crane does that after checking your changes.

End with a short summary: for each scenario id, the file and test name you wrote, or why you skipped it.
",
        chosen.first().map(|scenario| scenario.id.as_str()).unwrap_or("sc_…")
    ));
    out
}

/** Whether a model id is safe to put on a command line: letters, digits, and . _ : / -
 * Input
    - model: &str - model id
 * Output
    - bool
*/
pub(crate) fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 100
        && model
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._:/-".contains(character))
}

/** The command line that runs an agent profile with its task on standard input, using a model
 * when one is handed over (the built-in commands take it as --model; the person's own command
 * reads CRANE_AGENT_MODEL)
 * Input
    - agent: &str - profile
    - command: Option<&str> - the person's own command line
    - model: Option<&str> - the model to use
 * Output
    - Result<String, String>
*/
pub(crate) fn command_line(
    agent: &str,
    command: Option<&str>,
    model: Option<&str>,
) -> Result<String, String> {
    if !AGENTS.contains(&agent) {
        return Err(format!(
            "unknown agent '{agent}'; use {}",
            AGENTS.join(", ")
        ));
    }
    if let Some(model) = model.filter(|model| !valid_model(model)) {
        return Err(format!(
            "model '{model}' is not a model id (letters, digits, and . _ : / -)"
        ));
    }
    if let Some(line) = command.map(str::trim).filter(|line| !line.is_empty()) {
        return Ok(line.to_string());
    }
    let with_model = model
        .map(|model| format!(" --model {model}"))
        .unwrap_or_default();
    match agent {
        "claude" => Ok(format!("claude -p{with_model} --permission-mode acceptEdits --allowedTools Read,Edit,Write,Glob,Grep,Bash")),
        "codex" => Ok(format!("codex exec{with_model} --full-auto -")),
        other => Err(format!(
            "give the command that runs {other} without a window, reading its task from standard input (--command)"
        )),
    }
}

/** The scenario ids marked in the written test files, by file
 * Input
    - root: &Path - the worktree
    - files: &[String] - the test files
    - ids: &[String] - the scenarios of the run
 * Output
    - BTreeMap<String, Vec<String>> - scenario id to the files that mark it
*/
fn marked(root: &Path, files: &[String], ids: &[String]) -> BTreeMap<String, Vec<String>> {
    let mut found = BTreeMap::<String, Vec<String>>::new();
    for file in files {
        let text = std::fs::read_to_string(root.join(file)).unwrap_or_default();
        for id in ids {
            if text.contains(id.as_str()) {
                found.entry(id.clone()).or_default().push(file.clone());
            }
        }
    }
    found
}

/** The last characters of a text, on a character boundary
 * Input
    - text: &str - text
    - most: usize - most characters
 * Output
    - String
*/
fn tail(text: &str, most: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(most)).collect()
}

/** A linked worktree on a new branch, removed when dropped unless kept (its branch is deleted
 * too unless a commit was made on it)
 * Fields
    - root: PathBuf - the repository the worktree belongs to
    - path: PathBuf - the worktree
    - branch: String - its branch
    - keep: bool - leave it for the person to look at
    - committed: bool - a commit was made on the branch (the branch stays)
*/
struct Worktree {
    root: PathBuf,
    path: PathBuf,
    branch: String,
    keep: bool,
    committed: bool,
}

impl Drop for Worktree {
    /** Remove the worktree, and its branch when nothing was committed
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let path = self.path.to_string_lossy().into_owned();
        let _ = git::git_in(&self.root, &["worktree", "remove", "--force", &path]);
        let _ = std::fs::remove_dir_all(&self.path);
        let _ = git::git_in(&self.root, &["worktree", "prune"]);
        if !self.committed {
            let _ = git::git_in(&self.root, &["branch", "-D", &self.branch]);
        }
    }
}

/** Run a Crane command in a directory
 * Input
    - directory: &Path - working directory
    - args: &[&str] - arguments
 * Output
    - Result<process::Output, String>
*/
fn crane_in(directory: &Path, args: &[&str]) -> Result<process::Output, String> {
    let program = std::env::current_exe().map_err(crate::platform::io_error)?;
    process::run(
        std::process::Command::new(program)
            .args(args)
            .current_dir(directory),
        Duration::from_secs(120),
    )
}

/** Changes in a worktree
 * Input
    - path: &Path - worktree
 * Output
    - Result<BTreeSet<Change>, String>
*/
fn status(path: &Path) -> Result<BTreeSet<Change>, String> {
    git::git_bytes(
        Some(path),
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .map(|bytes| parse_status(&bytes))
}

/** A branch name for a run that no branch has yet: crane/tests/FLOW-SECONDS, then -2, -3, ... when
 * a run in the same second (or a kept run's branch) already has it
 * Input
    - root: &Path - the repository
    - flow: &str - flow
    - stamp: u64 - Unix seconds
 * Output
    - String
*/
fn free_branch(root: &Path, flow: &str, stamp: u64) -> String {
    let taken = |name: &str| {
        git::git_in(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ],
        )
        .is_ok()
    };
    let mut branch = format!("crane/tests/{flow}-{stamp}");
    let mut attempt = 1;
    while taken(&branch) {
        attempt += 1;
        branch = format!("crane/tests/{flow}-{stamp}-{attempt}");
    }
    branch
}

/** Write a flow's accepted scenarios as test code with an agent, commit them on a new branch, and
 * raise the pull request
 * Input
    - workspace: &Workspace - repository (the person's checkout)
    - book: &FlowBook - flow knowledge
    - flow: &str - flow
    - options: &Options - how
    - progress: &dyn Fn(&str) - told each step
 * Output
    - Result<Report, String>
    - Error when nothing can be written, a precondition fails, the agent fails, or it changed
      more than test files (then the worktree is kept and named)
*/
pub(crate) fn implement(
    workspace: &Workspace,
    book: &FlowBook,
    flow: &str,
    options: &Options,
    progress: &dyn Fn(&str),
) -> Result<Report, String> {
    let line = command_line(
        &options.agent,
        options.command.as_deref(),
        options.model.as_deref(),
    )?;
    let governance = crate::governance::zones::load(workspace)?;
    let declared = governance
        .flows
        .iter()
        .find(|candidate| candidate.id == flow)
        .ok_or_else(|| format!("{flow} is not a flow of .crane/governance.yaml"))?;
    let knowledge = book.flows.get(flow).cloned().unwrap_or_default();
    let saved = scenarios::load(workspace, flow)?.ok_or_else(|| {
        format!("{flow} has no saved scenarios; review, accept, and save them first")
    })?;
    let (chosen, skipped) = choose(&saved.scenarios, &options.ids);
    if chosen.is_empty() {
        return Err(if skipped.is_empty() {
            format!("{flow} has no accepted scenario that is not written yet")
        } else {
            format!(
                "no scenario of {flow} can be written: {}",
                skipped
                    .iter()
                    .map(|skip| format!("{} ({})", skip.id, skip.reason))
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        });
    }

    // The worktree starts from HEAD, so the signed Crane state there must be what is committed,
    // and a pull request must not carry unpushed commits of the person's branch
    let root = &workspace.root;
    let crane_changes = git::git_bytes(
        Some(root),
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            ".crane",
        ],
    )
    .map(|bytes| parse_status(&bytes))?;
    let unsaved = crane_changes
        .iter()
        .filter(|change| !change.path.starts_with(".crane/scenarios/"))
        .map(|change| change.path.clone())
        .collect::<Vec<_>>();
    if !unsaved.is_empty() {
        return Err(format!(
            "commit the Crane changes first, so the agent works under the same signed state: {}",
            unsaved.join(", ")
        ));
    }
    let current = git::branch(root);
    let base = options.base.clone().unwrap_or_else(|| current.clone());
    if base == "DETACHED" {
        return Err(
            "HEAD is not on a branch; check out the branch the tests are for, or pass --base"
                .into(),
        );
    }
    if options.push {
        let remote = format!("origin/{base}");
        git::git_in(root, &["rev-parse", "--verify", "--quiet", &remote]).map_err(|_| {
            format!("{remote} is not known here; push {base} first, or pass --base")
        })?;
        git::git_in(root, &["merge-base", "--is-ancestor", "HEAD", &remote]).map_err(|_| {
            format!("HEAD has commits that {remote} does not; push them first, so the pull request holds only the tests")
        })?;
    }

    // A worktree outside the repository: the person's checkout is never touched, and Crane in it
    // never mistakes the checkout above for its root
    let branch = free_branch(root, flow, crate::platform::now_unix());
    let path = std::env::temp_dir().join("crane-tests").join(format!(
        "{}-{}",
        &workspace.repository_id[..8],
        branch.trim_start_matches("crane/tests/")
    ));
    if git::canonical_lenient(&path).starts_with(git::canonical_lenient(root)) {
        return Err("the temporary folder is inside the repository; set TMPDIR (or TEMP) to a folder outside it".into());
    }
    std::fs::create_dir_all(path.parent().unwrap_or(&path)).map_err(crate::platform::io_error)?;
    progress(&format!("Making branch {branch} in a separate worktree"));
    let path_text = path.to_string_lossy().into_owned();
    git::git_in(
        root,
        &["worktree", "add", "-q", "-b", &branch, &path_text, "HEAD"],
    )?;
    let mut worktree = Worktree {
        root: root.clone(),
        path: path.clone(),
        branch: branch.clone(),
        keep: false,
        committed: false,
    };

    // The agent's hooks must be there, so Crane governs what it does
    progress(&format!("Checking the {} hooks", options.agent));
    let hooks = ["agent", "hooks", "--profile", options.agent.as_str()];
    if !crane_in(&path, &hooks)?.success {
        let installed = crane_in(&path, &["agent", "install", "--profile", &options.agent])?;
        if !installed.success || !crane_in(&path, &hooks)?.success {
            return Err(format!(
                "the {} hooks could not be set up in the worktree, so the agent would run ungoverned: {}",
                options.agent,
                (installed.stderr + &installed.stdout).trim()
            ));
        }
    }
    let before = status(&path)?;

    // The agent writes the tests
    progress(&format!(
        "Writing {} test(s) with {} (this can take several minutes)",
        chosen.len(),
        options.agent
    ));
    let mut command = process::shell(&line);
    command.current_dir(&path);
    if let Some(model) = &options.model {
        command.env("CRANE_AGENT_MODEL", model);
    }
    let ran = process::run_with_input(
        &mut command,
        Some(task(declared, &knowledge, &chosen).into_bytes()),
        options.timeout,
    )?;
    let said = crate::telemetry::redact::redact(&format!("{}\n{}", ran.stdout, ran.stderr))
        .0
        .trim()
        .to_string();
    if ran.timed_out {
        return Err(format!(
            "{} did not finish within {} minutes; nothing was committed",
            options.agent,
            options.timeout.as_secs() / 60
        ));
    }
    if !ran.success {
        return Err(format!(
            "{} failed (exit {}); nothing was committed: {}",
            options.agent,
            ran.code.map_or("none".into(), |code| code.to_string()),
            tail(&said, 1200)
        ));
    }

    // Only test files may have changed
    progress("Checking that only test files changed");
    let files = match check_changes(&before, &status(&path)?) {
        Ok(files) => files,
        Err(refused) => {
            worktree.keep = true;
            return Err(format!(
                "{} changed more than test files, so nothing was committed: {}. The worktree is kept at {} on {branch}; look at it, then remove it with 'git worktree remove --force {}' and 'git branch -D {branch}'",
                options.agent,
                refused.join("; "),
                path.display(),
                path.display()
            ));
        }
    };
    if files.is_empty() {
        return Err(format!(
            "{} wrote no test files; nothing was committed: {}",
            options.agent,
            tail(&said, 1200)
        ));
    }

    // Which scenarios the tests cover: those marked in them, else (no marks at all) every one
    let ids = chosen
        .iter()
        .map(|scenario| scenario.id.clone())
        .collect::<Vec<_>>();
    let mut covered = marked(&path, &files, &ids);
    let mut skipped = skipped;
    if covered.is_empty() {
        covered = ids.iter().map(|id| (id.clone(), files.clone())).collect();
    } else {
        for scenario in &chosen {
            if !covered.contains_key(&scenario.id) {
                skipped.push(Skipped {
                    id: scenario.id.clone(),
                    title: scenario.title.clone(),
                    reason: format!("{} wrote no test marked with it", options.agent),
                });
            }
        }
    }

    // Commit the tests with the scenarios file that records them
    progress("Committing the tests");
    let by = crate::platform::actor();
    let at = crate::platform::now_millis();
    let record = |status: &str, commit: &str, link: Option<String>, id: &str| Implementation {
        agent: options.agent.clone(),
        branch: branch.clone(),
        commit: commit.into(),
        files: covered.get(id).cloned().unwrap_or_default(),
        pull_request: link,
        status: status.into(),
        by: by.clone(),
        at,
    };
    let mut recorded = saved.scenarios.clone();
    for scenario in recorded
        .iter_mut()
        .filter(|scenario| covered.contains_key(&scenario.id))
    {
        scenario.implementation = Some(record("COMMITTED", "", None, &scenario.id));
    }
    let in_tree = Workspace {
        root: path.clone(),
        crane: path.join(".crane"),
        ..workspace.clone()
    };
    scenarios::save(&in_tree, flow, recorded.clone())?;
    let scenario_file = format!(".crane/scenarios/{flow}.json");
    let mut add = vec!["add", "--"];
    add.extend(files.iter().map(String::as_str));
    add.push(&scenario_file);
    git::git_in(&path, &add)?;
    let titles = chosen
        .iter()
        .filter(|scenario| covered.contains_key(&scenario.id))
        .map(|scenario| format!("- {} {}", scenario.id, scenario.title))
        .collect::<Vec<_>>();
    let message = format!(
        "test({flow}): add tests for {} accepted scenario(s)\n\nWritten by {} from {scenario_file}:\n{}\n",
        titles.len(),
        options.agent,
        titles.join("\n")
    );
    if let Err(error) = git::git_in(&path, &["commit", "-q", "-m", &message]) {
        worktree.keep = true;
        return Err(format!(
            "the commit failed: {error}. The worktree is kept at {}",
            path.display()
        ));
    }
    worktree.committed = true;
    let commit = git::head(&path)?;

    // Push, and open the pull request
    let mut status_now = "COMMITTED".to_string();
    let mut link = None;
    let mut detail = format!("committed {commit} on {branch}; push it and open the pull request");
    if options.push {
        progress(&format!("Pushing {branch}"));
        match git::git_in(&path, &["push", "-q", "-u", "origin", &branch]) {
            Err(error) => {
                detail = format!("the push failed: {error}; {branch} is committed locally")
            }
            Ok(_) => {
                status_now = "PUSHED".into();
                detail = format!("pushed {branch}; open the pull request into {base}");
                if options.pull_request {
                    progress("Opening the pull request");
                    let body = format!(
                        "Tests for flow `{flow}`, written by {} from the test scenarios a person accepted in Landscape (`{scenario_file}`).\n\n{}\n\nFiles:\n{}\n\n{}Review the tests before merging: Crane checked that only test files changed; it did not check what they assert.\n\n<details><summary>The agent's summary</summary>\n\n{}\n\n</details>\n",
                        options.agent,
                        titles.join("\n"),
                        files.iter().map(|file| format!("- `{file}`")).collect::<Vec<_>>().join("\n"),
                        if skipped.is_empty() { String::new() } else { format!("Left out:\n{}\n\n", skipped.iter().map(|skip| format!("- {} {} ({})", skip.id, skip.title, skip.reason)).collect::<Vec<_>>().join("\n")) },
                        tail(&said, SUMMARY_CHARS)
                    );
                    let opened = super::actions::create_pull_request(
                        workspace,
                        &branch,
                        &base,
                        &format!(
                            "test({flow}): tests for {} accepted scenario(s)",
                            titles.len()
                        ),
                        &body,
                    );
                    detail = opened.detail;
                    if opened.link.is_some() {
                        status_now = opened.result.into();
                        link = opened.link;
                    } else {
                        detail =
                            format!("pushed {branch}, but no pull request was opened: {detail}");
                    }
                }
            }
        }
    }

    // The person's checkout records what was written
    for scenario in recorded
        .iter_mut()
        .filter(|scenario| covered.contains_key(&scenario.id))
    {
        scenario.implementation = Some(record(&status_now, &commit, link.clone(), &scenario.id));
    }
    scenarios::save(workspace, flow, recorded)?;
    Ok(Report {
        flow: flow.into(),
        agent: options.agent.clone(),
        branch,
        base,
        commit,
        files,
        written: covered.keys().cloned().collect(),
        skipped,
        status: status_now,
        pull_request: link,
        detail,
        summary: tail(&said, SUMMARY_CHARS),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /** Build a scenario for the tests
     * Input
        - id: &str - id
        - accepted: bool - accepted
        - method: &str - request method
     * Output
        - Scenario
    */
    fn sample(id: &str, accepted: bool, method: &str) -> Scenario {
        Scenario {
            id: id.into(),
            kind: "smoke".into(),
            title: format!("title {id}"),
            accepted,
            request: scenarios::Request {
                method: method.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /** Check that test files are told apart from source, settings, and Crane metadata
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn test_paths_are_recognized() {
        for path in [
            "tests/test_pay.py",
            "app/tests/helpers.py",
            "src/test/java/com/acme/PayTest.java",
            "web/__tests__/app.js",
            "web/app.test.ts",
            "web/app.spec.tsx",
            "pkg/pay/pay_test.go",
            "app/test_pay.py",
            "app/pay_test.py",
            "conftest.py",
            "spec/models/order_spec.rb",
            "tests/flows.rs",
        ] {
            assert!(is_test_path(path), "{path} is a test file");
        }
        for path in [
            "app/pay.py",
            "src/lib.rs",
            "package.json",
            ".crane/scenarios/checkout.json",
            ".claude/settings.json",
            ".github/workflows/test.yml",
            "web/app.ts",
            "tests/../app/pay.py",
            "src/Testing.java",
        ] {
            assert!(!is_test_path(path), "{path} is not a test file");
        }
    }

    /** Check that git status output is read with renames and deletions
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn status_is_parsed() {
        let parsed = parse_status(
            b"?? tests/test_a.py\0 M app/pay.py\0R  tests/new.py\0app/old.py\0 D tests/gone.py\0",
        );
        let deleted = |path: &str| {
            parsed
                .iter()
                .find(|change| change.path == path)
                .map(|change| change.deleted)
        };
        assert_eq!(deleted("tests/test_a.py"), Some(false));
        assert_eq!(deleted("app/pay.py"), Some(false));
        assert_eq!(deleted("tests/new.py"), Some(false));
        assert_eq!(deleted("app/old.py"), Some(true));
        assert_eq!(deleted("tests/gone.py"), Some(true));
    }

    /** Check that only new test-file changes pass, and Crane's own setup is not counted
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn only_test_changes_pass() {
        let before = parse_status(b"?? .claude/settings.json\0");
        let good =
            parse_status(b"?? .claude/settings.json\0?? tests/test_a.py\0 M tests/conftest.py\0");
        assert_eq!(
            check_changes(&before, &good),
            Ok(vec![
                "tests/conftest.py".to_string(),
                "tests/test_a.py".to_string()
            ])
        );
        let bad = parse_status(b"?? tests/test_a.py\0 M app/pay.py\0 D tests/old_test.py\0");
        let refused = check_changes(&before, &bad).unwrap_err();
        assert_eq!(refused.len(), 2, "{refused:?}");
        assert!(refused.iter().any(|line| line.contains("app/pay.py")));
        assert!(refused.iter().any(|line| line.contains("deleted")));
    }

    /** Check which scenarios a run writes and which it leaves out
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn accepted_unwritten_code_scenarios_are_chosen() {
        let mut written = sample("sc_done", true, "CALL");
        written.implementation = Some(Implementation::default());
        let all = vec![
            sample("sc_a", true, "CALL"),
            sample("sc_b", false, "CALL"),
            sample("sc_c", true, "AGENT_ACTION"),
            written,
        ];
        let (chosen, skipped) = choose(&all, &[]);
        assert_eq!(
            chosen.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["sc_a"]
        );
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert_eq!(skipped[0].id, "sc_c");

        let asked = [
            "sc_b".to_string(),
            "sc_done".to_string(),
            "sc_x".to_string(),
        ];
        let (chosen, skipped) = choose(&all, &asked);
        assert!(chosen.is_empty());
        assert_eq!(
            skipped
                .iter()
                .map(|s| s.reason.as_str())
                .collect::<Vec<_>>(),
            [
                "not accepted yet",
                "already written",
                "no saved scenario has this id"
            ]
        );
    }

    /** Check that a run never reuses a branch: a run in the same second as another (or after a
     * kept run) gets the next free name (CI found two runs in one second colliding)
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn branch_names_are_never_reused() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let git = |args: &[&str]| git::git_in(root, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ]);
        assert_eq!(free_branch(root, "checkout", 5), "crane/tests/checkout-5");
        git(&["branch", "crane/tests/checkout-5"]);
        assert_eq!(free_branch(root, "checkout", 5), "crane/tests/checkout-5-2");
        git(&["branch", "crane/tests/checkout-5-2"]);
        assert_eq!(free_branch(root, "checkout", 5), "crane/tests/checkout-5-3");
        assert_eq!(free_branch(root, "checkout", 6), "crane/tests/checkout-6");
    }

    /** Check the agents' command lines
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn agents_have_command_lines() {
        assert!(command_line("claude", None, None)
            .unwrap()
            .starts_with("claude -p --permission-mode"));
        assert!(command_line("codex", None, None)
            .unwrap()
            .starts_with("codex exec --full-auto"));
        assert!(command_line("gemini", None, None).is_err());
        assert_eq!(
            command_line("gemini", Some(" my-agent "), None).unwrap(),
            "my-agent"
        );
        assert!(command_line("other", Some("x"), None).is_err());
        // A model a subagent's ladder hands over goes on the built-in command lines
        assert!(command_line("claude", None, Some("claude-opus-5-5"))
            .unwrap()
            .starts_with("claude -p --model claude-opus-5-5 "));
        assert!(command_line("codex", None, Some("gpt-5"))
            .unwrap()
            .starts_with("codex exec --model gpt-5 "));
        assert!(command_line("claude", None, Some("x; rm -rf /")).is_err());
    }
}
