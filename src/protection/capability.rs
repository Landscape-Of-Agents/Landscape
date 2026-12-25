// What each agent adapter can do for session protection, and what this machine has installed. The
// table is fixed by what Crane's adapters implement (src/hooks/adapter) against each provider's
// hook contract; "tested" says how it was exercised: captured payload fixtures through the real
// hook runtime, or a live run of the provider. The installed version and whether Crane's hooks
// are registered are read from this machine each time.

use std::process::{Command, Stdio};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use crate::hooks::adapter::AgentKind;

/** One adapter's protection capabilities
 * Fields
    - agent: &'static str - adapter
    - pre_blocking: &'static str - how an operation is stopped before it runs
    - post_events: &'static str - what is seen after it ran
    - cancellation: &'static str - what stopping a session does to a running tool
    - context: &'static str - how guidance reaches the agent
    - approval: &'static str - how REQUIRE_APPROVAL is answered under a protected session
    - limitations: &'static str - what the adapter cannot do
    - tested: &'static str - fixture (captured payloads through the real hook runtime) or live
    - command: &'static str - the provider's executable
*/
#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct Capability {
    pub(crate) agent: &'static str,
    pub(crate) pre_blocking: &'static str,
    pub(crate) post_events: &'static str,
    pub(crate) cancellation: &'static str,
    pub(crate) context: &'static str,
    pub(crate) approval: &'static str,
    pub(crate) limitations: &'static str,
    pub(crate) tested: &'static str,
    pub(crate) command: &'static str,
}

/** The capability table of every adapter
 * Input
    - None
 * Output
    - Vec<Capability>
*/
pub(crate) fn table() -> Vec<Capability> {
    let owner = "denied with the operation ID; an owner runs 'crane session approve OP'";
    vec![
        Capability {
            agent: "claude", command: "claude",
            pre_blocking: "PreToolUse exit 2 / permissionDecision deny (every tool, including MCP)",
            post_events: "PostToolUse (success only); Stop, SessionEnd",
            cancellation: "none mid-tool; the next PreToolUse is denied after revocation",
            context: "additionalContext and systemMessage",
            approval: owner,
            limitations: "a tool that fails reports no PostToolUse, so its outcome stays UNKNOWN until reconciled; hooks removed from settings stop all coverage (the session then shows as not observed)",
            tested: "fixture; live (Haiku, 2026-12-24, earlier feature)",
        },
        Capability {
            agent: "codex", command: "codex",
            pre_blocking: "PreToolUse and PermissionRequest blocking (shell, apply_patch)",
            post_events: "PostToolUse; Stop, SessionEnd",
            cancellation: "none mid-tool; the next call is denied",
            context: "hookSpecificOutput additionalContext",
            approval: owner,
            limitations: "file edits arrive as apply_patch text; tools outside the hook contract are not seen",
            tested: "fixture",
        },
        Capability {
            agent: "copilot", command: "copilot",
            pre_blocking: "preToolUse permissionDecision deny",
            post_events: "postToolUse and postToolUseFailure; agentStop, sessionEnd",
            cancellation: "none mid-tool; the next call is denied",
            context: "progress messages",
            approval: owner,
            limitations: "no per-call tool ID in every payload (Crane derives one); hooks are repository-level files the agent could see",
            tested: "fixture",
        },
        Capability {
            agent: "gemini", command: "gemini",
            pre_blocking: "BeforeTool decision deny",
            post_events: "AfterTool; SessionEnd",
            cancellation: "none mid-tool; the next call is denied",
            context: "systemMessage",
            approval: owner,
            limitations: "no failure flag on AfterTool, so a failed tool's outcome is UNKNOWN",
            tested: "fixture",
        },
        Capability {
            agent: "generic", command: "",
            pre_blocking: "the neutral action JSON on stdin, exit 2 to block",
            post_events: "post-tool-use when the host sends it",
            cancellation: "the host's own",
            context: "stdout",
            approval: owner,
            limitations: "only as good as the host that calls it",
            tested: "fixture",
        },
    ]
}

/** The installed version of a provider's CLI (a short timeout; None when it is not installed)
 * Input
    - command: &str - executable
 * Output
    - Option<String>
*/
fn version(command: &str) -> Option<String> {
    if command.is_empty() {
        return None;
    }
    let mut process = if cfg!(windows) {
        let mut process = Command::new("cmd");
        process.args(["/C", command, "--version"]);
        process
    } else {
        let mut process = Command::new(command);
        process.arg("--version");
        process
    };
    process.stdin(Stdio::null());
    let output = crate::platform::process::run(
        crate::platform::process::hidden(&mut process),
        Duration::from_secs(8),
    )
    .ok()?;
    if !output.success {
        return None;
    }
    let text = output
        .stdout
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    (!text.is_empty()).then_some(text)
}

/** The capability table with what this machine has: the provider's version and whether Crane's
 * hooks are registered for it
 * Input
    - probe_versions: bool - run each provider's --version (slow when many are missing)
 * Output
    - Vec<Value>
*/
pub(crate) fn installed(probe_versions: bool) -> Vec<Value> {
    table()
        .into_iter()
        .map(|capability| {
            let kind = AgentKind::parse(capability.agent).ok();
            let hooks = kind.and_then(|kind| crate::hooks::install::validate(kind).ok());
            let registered = hooks.as_ref().is_some_and(|report| report["valid"] == true);
            json!({
                "capability": capability,
                "version": if probe_versions { version(capability.command) } else { None },
                "hooks_registered": registered,
                "hooks_file": hooks.as_ref().and_then(|report| report["file"].as_str().map(str::to_string)),
            })
        })
        .collect()
}
