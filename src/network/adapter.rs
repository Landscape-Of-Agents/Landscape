// Provider adapters: how a node starts its coding agent, with which model, and how the agent's own
// CLI reports what a session used. Crane calls no model: an adapter only builds the command line
// of the provider's headless CLI and reads the usage that CLI prints. The signed topology says which
// provider a node runs (its hooks and capabilities depend on it); the model is an unsigned setting in
// .crane/network-adapters.json, so switching models needs no new policy, while switching providers is
// a draft change an admin approves.
//
//   claude   claude -p PROMPT --output-format json [--model M]   usage: usage.* and total_cost_usd
//   codex    codex exec --json [-m M] PROMPT                      usage: turn.completed events
//   gemini   gemini -p PROMPT --output-format json [-m M]         usage: stats.models.*.tokens
//   copilot  copilot -p PROMPT [--model M]                        usage: not reported
//   local    the program given to 'crane agent wrap'              usage: 'crane message usage'
//
// Only the claude form has been run against its CLI's documented output; the others follow their
// providers' documentation and are labeled unverified until a live check passes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{Node, Topology};
use crate::governance::workspace::Workspace;

/** The unsigned per-node adapter settings in .crane/ */
pub(crate) const ADAPTERS_FILE: &str = "network-adapters.json";

/** Format of the adapter settings */
pub(crate) const ADAPTERS_FORMAT: &str = "crane-network-adapters/v1";

/** Most switches kept per node */
const MAX_SWITCHES: usize = 20;

/** One change of a node's model
 * Fields
    - at: u64 - Unix milliseconds
    - by: String - who switched it
    - from: Option<String> - the model before
    - to: Option<String> - the model after (None: the CLI's default)
    - reason: String - why
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Switch {
    pub(crate) at: u64,
    pub(crate) by: String,
    pub(crate) from: Option<String>,
    pub(crate) to: Option<String>,
    pub(crate) reason: String,
}

/** What a node's adapter starts
 * Fields
    - model: Option<String> - model passed to the provider's CLI (None: its default)
    - args: Vec<String> - extra arguments for the CLI
    - instructions: Option<String> - extra instructions added to the node's prompt
    - switches: Vec<Switch> - the latest model changes
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct NodeAdapter {
    pub(crate) model: Option<String>,
    pub(crate) args: Vec<String>,
    pub(crate) instructions: Option<String>,
    pub(crate) switches: Vec<Switch>,
}

/** The adapter settings of a repository
 * Fields
    - format: String - ADAPTERS_FORMAT
    - nodes: BTreeMap<String, NodeAdapter> - per node
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub(crate) format: String,
    pub(crate) nodes: BTreeMap<String, NodeAdapter>,
}

/** Read the adapter settings (empty when there are none)
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<Settings, String> - an error only when the file exists and does not parse
*/
pub(crate) fn load(workspace: &Workspace) -> Result<Settings, String> {
    match std::fs::read_to_string(workspace.file(ADAPTERS_FILE)) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| {
            format!("ADAPTERS_INVALID: .crane/{ADAPTERS_FILE} does not parse: {error}")
        }),
        Err(_) => Ok(Settings {
            format: ADAPTERS_FORMAT.into(),
            nodes: BTreeMap::new(),
        }),
    }
}

/** Write the adapter settings
 * Input
    - workspace: &Workspace - repository
    - settings: &Settings - settings
 * Output
    - Result<(), String>
*/
pub(crate) fn save(workspace: &Workspace, settings: &Settings) -> Result<(), String> {
    let mut settings = settings.clone();
    settings.format = ADAPTERS_FORMAT.into();
    let text = serde_json::to_string_pretty(&settings).map_err(|error| error.to_string())? + "\n";
    crate::platform::files::write_atomic(&workspace.file(ADAPTERS_FILE), text.as_bytes())
}

/** Record a model switch for a node
 * Input
    - settings: &mut Settings - settings
    - node: &str - node
    - model: Option<String> - the new model (None: the CLI's default)
    - by: &str - who
    - reason: &str - why
    - now: u64 - Unix milliseconds
 * Output
    - Option<String> - the model before
*/
pub(crate) fn switch(
    settings: &mut Settings,
    node: &str,
    model: Option<String>,
    by: &str,
    reason: &str,
    now: u64,
) -> Option<String> {
    let entry = settings.nodes.entry(node.to_string()).or_default();
    let before = entry.model.clone();
    entry.model = model.clone();
    entry.switches.push(Switch {
        at: now,
        by: by.into(),
        from: before.clone(),
        to: model,
        reason: reason.into(),
    });
    if entry.switches.len() > MAX_SWITCHES {
        let extra = entry.switches.len() - MAX_SWITCHES;
        entry.switches.drain(..extra);
    }
    before
}

/** One provider's adapter
 * Fields
    - provider: &'static str - provider
    - program: &'static str - its CLI
    - form: &'static str - the command line it builds, for people
    - usage: &'static str - how the CLI reports usage
    - verified: bool - the command line and usage parsing were checked against the real CLI
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Adapter {
    pub(crate) provider: &'static str,
    pub(crate) program: &'static str,
    pub(crate) form: &'static str,
    pub(crate) usage: &'static str,
    pub(crate) verified: bool,
}

/** Every adapter, in PROVIDERS order
 * Input
    - None
 * Output
    - Vec<Adapter>
*/
pub(crate) fn adapters() -> Vec<Adapter> {
    vec![
        Adapter {
            provider: "claude",
            program: "claude",
            form: "claude -p PROMPT --output-format json [--model MODEL]",
            usage: "usage tokens and total_cost_usd in its JSON result",
            verified: false,
        },
        Adapter {
            provider: "codex",
            program: "codex",
            form: "codex exec --json [-m MODEL] PROMPT",
            usage: "token usage of turn.completed events",
            verified: false,
        },
        Adapter {
            provider: "copilot",
            program: "copilot",
            form: "copilot -p PROMPT [--model MODEL]",
            usage: "not reported (unknown)",
            verified: false,
        },
        Adapter {
            provider: "gemini",
            program: "gemini",
            form: "gemini -p PROMPT --output-format json [-m MODEL]",
            usage: "stats.models.*.tokens in its JSON result",
            verified: false,
        },
        Adapter {
            provider: "local",
            program: "",
            form: "the program given to 'crane agent wrap NODE -- PROGRAM'",
            usage: "what the program reports with 'crane message usage'",
            verified: true,
        },
    ]
}

/** The prompt a node's agent starts with: who it is, what it may do, and how it talks to the
 * network (its hooks enforce all of it whatever the prompt says)
 * Input
    - node: &Node - node
    - topology: &Topology - topology
    - instructions: Option<&str> - extra instructions from the adapter settings
 * Output
    - String
*/
pub(crate) fn prompt(node: &Node, topology: &Topology, instructions: Option<&str>) -> String {
    let sends = topology
        .edges
        .iter()
        .filter(|edge| edge.from == node.id)
        .map(|edge| {
            format!(
                "{} to {}",
                edge.kinds
                    .iter()
                    .map(|kind| kind.name())
                    .collect::<Vec<_>>()
                    .join("/"),
                edge.to
            )
        })
        .collect::<Vec<_>>();
    let mut text = format!(
        "You are the '{}' node ({}) of a governed agent network in this repository. Use only shell commands that start with 'crane-request' to talk to the network; a hook answers them, and its answer (even when shown as a denied command) is the result. Start with 'crane-request inbox'. Accept a request with 'crane-request accept ID' before working on it, read what it carries with 'crane-request artifact REF', and answer it with 'crane-request reply ID --kind KIND ... --lease N'. You may perform: {}. You may send: {}. Your write scopes: {}. When your inbox is empty, stop.",
        node.id,
        node.role,
        node.operations.join(", "),
        if sends.is_empty() { "nothing".into() } else { sends.join("; ") },
        if node.write_scopes.is_empty() { "none (read-only)".into() } else { node.write_scopes.join(", ") },
    );
    if let Some(extra) = instructions.filter(|extra| !extra.trim().is_empty()) {
        text.push(' ');
        text.push_str(extra.trim());
    }
    text
}

/** The command line that starts a node's agent through its provider's CLI
 * Input
    - provider: &str - provider
    - model: Option<&str> - model (None: the CLI's default)
    - prompt: &str - the starting prompt
    - extra: &[String] - extra arguments
 * Output
    - Result<Vec<String>, String> - an error for local nodes, which run a program a person gives
*/
pub(crate) fn command(
    provider: &str,
    model: Option<&str>,
    prompt: &str,
    extra: &[String],
) -> Result<Vec<String>, String> {
    let mut line = match provider {
        "claude" => {
            let mut line = vec![
                "claude".to_string(),
                "-p".into(),
                prompt.into(),
                "--output-format".into(),
                "json".into(),
            ];
            if let Some(model) = model {
                line.extend(["--model".into(), model.into()]);
            }
            line
        }
        "codex" => {
            let mut line = vec!["codex".to_string(), "exec".into(), "--json".into()];
            if let Some(model) = model {
                line.extend(["-m".into(), model.into()]);
            }
            line.push(prompt.into());
            line
        }
        "gemini" => {
            let mut line = vec![
                "gemini".to_string(),
                "-p".into(),
                prompt.into(),
                "--output-format".into(),
                "json".into(),
            ];
            if let Some(model) = model {
                line.extend(["-m".into(), model.into()]);
            }
            line
        }
        "copilot" => {
            let mut line = vec!["copilot".to_string(), "-p".into(), prompt.into()];
            if let Some(model) = model {
                line.extend(["--model".into(), model.into()]);
            }
            line
        }
        "local" => {
            return Err(
                "a local node runs the program you give it: crane agent wrap NODE -- PROGRAM"
                    .into(),
            )
        }
        other => return Err(format!("no adapter for provider '{other}'")),
    };
    line.extend(extra.iter().cloned());
    Ok(line)
}

/** What one session used, as its CLI reported it
 * Fields
    - input_tokens: Option<u64> - input tokens (cache reads and writes included)
    - output_tokens: Option<u64> - output tokens
    - cost_usd: Option<f64> - cost the CLI reported
    - source: String - which report it came from, or none
*/
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Usage {
    pub(crate) input_tokens: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) cost_usd: Option<f64>,
    pub(crate) source: String,
}

/** Sum the numbers found at keys of JSON objects
 * Input
    - value: &Value - object
    - keys: &[&str] - keys to add up
 * Output
    - Option<u64> - None when none of the keys is a number
*/
fn sum(value: &Value, keys: &[&str]) -> Option<u64> {
    let numbers = keys
        .iter()
        .filter_map(|key| value[*key].as_u64())
        .collect::<Vec<_>>();
    (!numbers.is_empty()).then(|| numbers.iter().sum())
}

/** Read the usage a provider's CLI printed; what it does not report stays unknown
 * Input
    - provider: &str - provider
    - output: &str - the CLI's standard output
 * Output
    - Usage
*/
pub(crate) fn usage(provider: &str, output: &str) -> Usage {
    let none = Usage {
        source: "none".into(),
        ..Usage::default()
    };
    match provider {
        "claude" => {
            // The JSON result is the last JSON object the CLI printed
            let Some(result) = output
                .lines()
                .rev()
                .find_map(|line| {
                    serde_json::from_str::<Value>(line.trim())
                        .ok()
                        .filter(Value::is_object)
                })
                .or_else(|| serde_json::from_str::<Value>(output.trim()).ok())
            else {
                return none;
            };
            let tokens = &result["usage"];
            Usage {
                input_tokens: sum(
                    tokens,
                    &[
                        "input_tokens",
                        "cache_creation_input_tokens",
                        "cache_read_input_tokens",
                    ],
                ),
                output_tokens: sum(tokens, &["output_tokens"]),
                cost_usd: result["total_cost_usd"].as_f64(),
                source: "claude-json".into(),
            }
        }
        "codex" => {
            let mut input = None::<u64>;
            let mut output_tokens = None::<u64>;
            for event in output
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            {
                if event["type"] == "turn.completed" {
                    let tokens = &event["usage"];
                    if let Some(value) = sum(tokens, &["input_tokens"]) {
                        input = Some(input.unwrap_or(0) + value);
                    }
                    if let Some(value) = sum(tokens, &["output_tokens"]) {
                        output_tokens = Some(output_tokens.unwrap_or(0) + value);
                    }
                }
            }
            if input.is_none() && output_tokens.is_none() {
                return none;
            }
            Usage {
                input_tokens: input,
                output_tokens,
                cost_usd: None,
                source: "codex-jsonl".into(),
            }
        }
        "gemini" => {
            let Some(result) = serde_json::from_str::<Value>(output.trim())
                .ok()
                .or_else(|| {
                    output.lines().rev().find_map(|line| {
                        serde_json::from_str::<Value>(line.trim())
                            .ok()
                            .filter(Value::is_object)
                    })
                })
            else {
                return none;
            };
            let Some(models) = result["stats"]["models"].as_object() else {
                return none;
            };
            let input = models
                .values()
                .filter_map(|model| model["tokens"]["prompt"].as_u64())
                .sum::<u64>();
            let output_tokens = models
                .values()
                .filter_map(|model| model["tokens"]["candidates"].as_u64())
                .sum::<u64>();
            Usage {
                input_tokens: Some(input),
                output_tokens: Some(output_tokens),
                cost_usd: None,
                source: "gemini-json".into(),
            }
        }
        _ => none,
    }
}
