// crane flow contract: author, check, sign, and enforce flow contracts. Drafts carry no authority;
// 'approve' signs a draft through the existing trust path after the approver confirms the policy
// version 'diff' shows; 'simulate' tries a draft or the signed contracts against the current code
// without deciding anything; 'verify' is the gate (with --base, the base revision's signed policy
// applies to the head revision, so a policy change in the candidate cannot approve itself);
// 'explain' shows the last result and says when it is stale. Text and JSON come from one Response.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::cli::args::Args;
use crate::cli::protocol::{finish, parse, Response, Status};
use crate::contract::evaluate::{self, Applied, Options, Report, Snapshot};
use crate::contract::model::{
    Assertion, Call, Contract, Diagnostic, Method, Outcome, Rule, Severity, Stage, Tests,
};
use crate::contract::store::{self, Exception, Pinned, Store, Version};
use crate::contract::{self, structural, syntax};
use crate::governance::state::{self, State, CONTRACTS_CHANGED, CONTRACTS_FILE};
use crate::governance::workspace::Workspace;
use crate::platform::{actor, now_unix};

/** The usage of 'crane flow contract' */
pub(crate) const USAGE: &str = "usage:
  crane flow contract templates | list | status | show NAME [--version N | --draft] | history NAME
  crane flow contract symbols [--scope GLOB] [--contract NAME]   (functions a rule can name)
  crane flow contract add --file PATH | --text AGENTSCRIPT        (saves a draft; no authority)
  crane flow contract compose --json SPEC                          (the sentence builder: SPEC -> AgentScript)
  crane flow contract fmt --file PATH [--write] | validate [NAME] [--file PATH | --text TEXT | --active]
  crane flow contract diff NAME | approve NAME --confirm POLICY_VERSION --reason TEXT
  crane flow contract simulate [NAME] [--draft] [--tests] [--trace FILE] [--revision REV]
  crane flow contract verify [NAME] [--stage pre-edit|post-edit|merge|runtime] [--base REF] [--head REF]
        [--tests | --no-tests] [--report FILE]
  crane flow contract explain [RULE] [--request-review --revision REV]
  crane flow contract except NAME RULE --scope GLOB --revision REV --until YYYY-MM-DD|7d --reason TEXT
  crane flow contract exceptions | exception revoke ID --reason TEXT
  crane flow contract signoff NAME --revision REV --reason TEXT
  crane flow contract rollback NAME --to N --reason TEXT | retire NAME --reason TEXT
  crane flow contract disable --reason TEXT   (removes the signed store once nothing is active)";

/** File of the last verification result inside the repository's runtime directory */
const LAST: &str = "contracts-last.json";

/** Run 'crane flow contract'
 * Input
    - args: &[String] - arguments after "contract"
 * Output
    - Result<(), String>
*/
pub(crate) fn contract(args: &[String]) -> Result<(), String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let rest = |count: usize| args.get(count..).unwrap_or_default();
    match words.as_slice() {
        ["templates", ..] => templates(rest(1)),
        ["list", ..] => list(rest(1)),
        ["status", ..] => status(rest(1)),
        ["show", ..] => show(rest(1)),
        ["history", ..] => history(rest(1)),
        ["symbols", ..] => symbols(rest(1)),
        ["add", ..] => add(rest(1)),
        ["compose", ..] => compose(rest(1)),
        ["fmt", ..] => fmt(rest(1)),
        ["validate", ..] => validate(rest(1)),
        ["diff", ..] => diff(rest(1)),
        ["approve", ..] => approve(rest(1)),
        ["simulate", ..] | ["try", ..] => simulate(rest(1)),
        ["verify", ..] => verify(rest(1)),
        ["explain", ..] => explain(rest(1)),
        ["except", ..] => except(rest(1)),
        ["exceptions", ..] => exceptions(rest(1)),
        ["exception", "revoke", ..] => revoke(rest(2)),
        ["signoff", ..] => signoff(rest(1)),
        ["rollback", ..] => rollback(rest(1)),
        ["retire", ..] => retire(rest(1)),
        ["disable", ..] => disable(rest(1)),
        _ => Err(USAGE.into()),
    }
}

/** The repository and its signed state
 * Input
    - None
 * Output
    - Result<(Workspace, State), String>
*/
fn open() -> Result<(Workspace, State), String> {
    let workspace = Workspace::locate()?;
    let state = State::load(&workspace)?;
    Ok((workspace, state))
}

/** The signed store, only when the manifest that covers it verifies on this machine
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
 * Output
    - Result<Store, String> - Error "STORE_UNVERIFIED: ..." when it does not verify
*/
fn verified_store(workspace: &Workspace, state: &State) -> Result<Store, String> {
    if state.contracts.is_none() {
        return Store::from_value(None);
    }
    let trust = workspace.trust()?;
    let blocking = state::integrity(workspace, state, &trust)
        .into_iter()
        .filter(|finding| {
            finding.code == CONTRACTS_CHANGED
                || matches!(
                    finding.code.as_str(),
                    "manifest_tampered"
                        | "manifest_signature_invalid"
                        | "untrusted_signer"
                        | "no_trusted_key"
                        | "registry_missing"
                        | "registry_wrong_repository"
                        | "trust_unavailable"
                )
        })
        .map(|finding| finding.message)
        .collect::<Vec<_>>();
    if !blocking.is_empty() {
        return Err(format!(
            "STORE_UNVERIFIED: the signed contracts do not verify: {}",
            blocking.join("; ")
        ));
    }
    Store::of(state)
}

/** Print a refusal for an error that carries a reason code ("CODE: message"), or pass it on
 * Input
    - args: &Args - parsed arguments
    - command: &str - "contract.verb"
    - error: String - error
    - next: &str - what to do
 * Output
    - Result<(), String>
*/
fn refused(args: &Args, command: &str, error: String, next: &str) -> Result<(), String> {
    let Some((code, message)) = error.split_once(": ").filter(|(code, _)| {
        !code.is_empty()
            && code
                .chars()
                .all(|character| character.is_ascii_uppercase() || character == '_')
    }) else {
        return Err(error);
    };
    let status = if code == "STORE_UNVERIFIED" {
        Status::Unresolved
    } else {
        Status::Denied
    };
    let response = Response::new(command, status, message.to_string())
        .reasons([code.to_string()])
        .data(json!({"code": code, "message": message, "next": next}));
    let lines = if next.is_empty() {
        Vec::new()
    } else {
        vec![format!("Next: {next}")]
    };
    finish(args, response, &lines)
}

/** Human lines for diagnostics
 * Input
    - path: &str - file shown
    - diagnostics: &[Diagnostic] - findings
 * Output
    - Vec<String>
*/
fn diagnostic_lines(path: &str, diagnostics: &[Diagnostic]) -> Vec<String> {
    diagnostics
        .iter()
        .map(|diagnostic| {
            format!(
                "{path}:{}:{} {} {}: {} (fix: {})",
                diagnostic.line,
                diagnostic.column,
                diagnostic.severity,
                diagnostic.code,
                diagnostic.message,
                diagnostic.hint
            )
        })
        .collect()
}

/** The number of error diagnostics
 * Input
    - diagnostics: &[Diagnostic] - findings
 * Output
    - usize
*/
fn errors(diagnostics: &[Diagnostic]) -> usize {
    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == "error")
        .count()
}

/** 'templates': the authoring templates and the fields each one asks for
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn templates(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let list = json!([
        {"template": "required_check", "label": "Required check", "sentence": "Before {operation}, {check}({keys}) must return {expect} for the same subject", "fields": ["id", "title", "check", "args", "expect", "severity", "evidence", "remediation"], "evidence": ["static", "trace"]},
        {"template": "forbidden_path", "label": "Forbidden path", "sentence": "{operation} must not be reached from {files}", "fields": ["id", "title", "from", "severity", "remediation"], "evidence": ["static"]},
        {"template": "allowed_transition", "label": "Allowed transition", "sentence": "{operation} applies at most once per {keys}, and only {duration} after {event}", "fields": ["id", "title", "per", "duration", "event", "severity"], "evidence": ["trace"]},
        {"template": "preserve_value", "label": "Preserve a value", "sentence": "{field} keeps the value it was created with", "fields": ["id", "title", "field", "severity", "evidence"], "evidence": ["static", "trace"]},
        {"template": "required_test", "label": "Required test", "sentence": "The test {name} passes at the evaluated revision", "fields": ["id", "name", "severity"], "evidence": ["test"]},
        {"template": "owner_approval", "label": "Owner approval", "sentence": "The contract's owner signed off the evaluated revision", "fields": ["id", "severity"], "evidence": ["approval"]}
    ]);
    let stages = json!(["pre-edit", "post-edit", "merge", "runtime"]);
    let lines = list
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            format!(
                "{}: {}",
                item["label"].as_str().unwrap_or_default(),
                item["sentence"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    let response = Response::new("contract.templates", Status::Ok, "6 contract templates")
        .reasons(["TEMPLATES"])
        .data(json!({"templates": list, "stages": stages, "units": ["ms", "s", "m", "h", "d"], "unsupported": ["comparisons other than == true|false", "arithmetic in arguments", "quantifiers (forall, exists, any, every)", "values that are not a check's result"]}));
    finish(&args, response, &lines)
}

/** 'status': the contracts and recent runs the dashboard shows (the same JSON 'crane status' sends)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn status(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let (workspace, _) = open()?;
    let collected = crate::contract::report::collect(&workspace);
    let runs = collected["runs"].as_array().map_or(0, Vec::len);
    let contracts = collected["contracts"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut lines = contracts
        .iter()
        .map(|contract| {
            format!(
                "{} on {}: {}",
                contract["name"].as_str().unwrap_or_default(),
                contract["flow"].as_str().unwrap_or_default(),
                contract["state"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    for run in collected["runs"].as_array().into_iter().flatten() {
        lines.push(format!(
            "run {} at {} on {}: {}{}",
            run["stage"].as_str().unwrap_or_default(),
            run["saved_at"],
            run["revision"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(12)
                .collect::<String>(),
            run["outcome"].as_str().unwrap_or_default(),
            if run["current"] == true {
                ""
            } else {
                " (not current)"
            }
        ));
    }
    let response = Response::new(
        "contract.status",
        Status::Ok,
        format!("{} contract(s), {runs} recent run(s)", contracts.len()),
    )
    .reasons([if collected["enabled"] == true {
        "ENABLED"
    } else {
        "NOT_ENABLED"
    }])
    .data(collected);
    finish(&args, response, &lines)
}

/** 'list': active contracts and drafts
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn list(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let (workspace, state) = open()?;
    let store = Store::of(&state)?;
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for (name, entry) in &store.contracts {
        let active = entry.active.and_then(|active| {
            entry
                .versions
                .iter()
                .find(|version| version.version == active)
        });
        let flow = entry
            .versions
            .last()
            .map(|version| version.contract.flow.clone())
            .unwrap_or_default();
        rows.push(json!({"name": name, "flow": flow, "active": entry.active, "versions": entry.versions.len(), "policy_version": active.map(|version| version.policy_version.clone()), "rules": active.map_or(0, |version| version.contract.rules.len()), "scope": active.map(|version| version.contract.scope.clone()).unwrap_or_default(), "state": if active.is_some() { "active" } else { "retired" }}));
        lines.push(format!(
            "{name} on {flow}: {}",
            active.map_or_else(
                || "retired".to_string(),
                |version| format!(
                    "v{} active ({}, {} rules)",
                    version.version,
                    version.policy_version,
                    version.contract.rules.len()
                )
            )
        ));
    }
    for (path, text) in store::drafts(&workspace) {
        let parsed = syntax::parse(&text);
        for contract in &parsed.contracts {
            rows.push(json!({"name": contract.name, "flow": contract.flow, "state": "draft", "path": path, "policy_version": store::policy_version(contract), "rules": contract.rules.len(), "scope": contract.scope, "syntax_errors": errors(&parsed.diagnostics)}));
            lines.push(format!(
                "{} on {}: draft at {path} (no authority)",
                contract.name, contract.flow
            ));
        }
    }
    let response = Response::new(
        "contract.list",
        Status::Ok,
        format!(
            "{} contract(s), {} active",
            rows.len(),
            store.active().len()
        ),
    )
    .reasons(["LISTED"])
    .data(json!({"contracts": rows, "policy_digest": store.policy_digest()}));
    finish(&args, response, &lines)
}

/** Read the draft of a contract
 * Input
    - workspace: &Workspace - repository
    - name: &str - contract
 * Output
    - Result<String, String>
*/
fn draft_text(workspace: &Workspace, name: &str) -> Result<String, String> {
    std::fs::read_to_string(store::draft_path(workspace, name)).map_err(|_| {
        format!(
            "NO_DRAFT: {name} has no draft; create one with 'crane flow contract add --file PATH'"
        )
    })
}

/** 'show': a contract's source, compiled form, and versions
 * Input
    - args: &[String] - NAME and options
 * Output
    - Result<(), String>
*/
fn show(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["version"], &["draft"])?;
    args.expect_positional(1, "crane flow contract show NAME [--version N | --draft]")?;
    let name = args.positional[0].clone();
    let (workspace, state) = open()?;
    if args.flag("draft") {
        let text = match draft_text(&workspace, &name) {
            Ok(text) => text,
            Err(error) => return refused(&args, "contract.show", error, ""),
        };
        let parsed = syntax::parse(&text);
        let response = Response::new("contract.show", Status::Ok, format!("draft of {name} (no authority)"))
            .reasons(["DRAFT"])
            .data(json!({"name": name, "draft": true, "source": text, "contracts": parsed.contracts, "diagnostics": parsed.diagnostics, "policy_version": parsed.contracts.first().map(store::policy_version)}));
        return finish(
            &args,
            response,
            &text.lines().map(str::to_string).collect::<Vec<_>>(),
        );
    }
    let store = Store::of(&state)?;
    let Some(entry) = store.contracts.get(&name) else {
        return refused(
            &args,
            "contract.show",
            format!("NOT_FOUND: {name} has no signed versions"),
            "list contracts with 'crane flow contract list'",
        );
    };
    let wanted = match args.value("version") {
        Some(text) => Some(
            text.parse::<u32>()
                .map_err(|_| "--version takes a number")?,
        ),
        None => entry
            .active
            .or_else(|| entry.versions.last().map(|version| version.version)),
    };
    let Some(version) = entry
        .versions
        .iter()
        .find(|version| Some(version.version) == wanted)
    else {
        return refused(
            &args,
            "contract.show",
            format!(
                "NOT_FOUND: {name} has no version {}",
                wanted.unwrap_or_default()
            ),
            "",
        );
    };
    let response = Response::new(
        "contract.show",
        Status::Ok,
        format!(
            "{name} v{} ({}, {})",
            version.version, version.policy_version, version.status
        ),
    )
    .reasons(["SHOWN"])
    .reference("policy_version", version.policy_version.clone())
    .data(json!({"name": name, "active": entry.active, "version": version}));
    finish(
        &args,
        response,
        &version
            .source
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>(),
    )
}

/** 'history': every version, exception, and sign-off of a contract
 * Input
    - args: &[String] - NAME
 * Output
    - Result<(), String>
*/
fn history(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    args.expect_positional(1, "crane flow contract history NAME")?;
    let name = args.positional[0].clone();
    let (_, state) = open()?;
    let store = Store::of(&state)?;
    let Some(entry) = store.contracts.get(&name) else {
        return refused(
            &args,
            "contract.history",
            format!("NOT_FOUND: {name} has no signed versions"),
            "",
        );
    };
    let versions = entry
        .versions
        .iter()
        .map(|version| json!({"version": version.version, "policy_version": version.policy_version, "status": version.status, "approved_by": version.approved_by, "approved_at": version.approved_at, "reason": version.reason, "supersedes": version.supersedes, "resolved_at": version.resolved_at}))
        .collect::<Vec<_>>();
    let mut lines = entry
        .versions
        .iter()
        .map(|version| {
            format!(
                "v{} {} {} by {} at {}: {}",
                version.version,
                version.status,
                version.policy_version,
                version.approved_by,
                version.approved_at,
                version.reason
            )
        })
        .collect::<Vec<_>>();
    let exceptions = store
        .exceptions
        .iter()
        .filter(|exception| exception.contract == name)
        .collect::<Vec<_>>();
    for exception in &exceptions {
        lines.push(format!(
            "exception {} {} on {} at {} until {}{}",
            exception.id,
            exception.rule,
            exception.scope,
            exception.revision,
            exception.until,
            if exception.revoked_at.is_some() {
                " (revoked)"
            } else {
                ""
            }
        ));
    }
    let signoffs = store
        .signoffs
        .iter()
        .filter(|signoff| signoff.contract == name)
        .collect::<Vec<_>>();
    for signoff in &signoffs {
        lines.push(format!(
            "sign-off of {} under v{} by {}",
            signoff.revision, signoff.version, signoff.signed_by
        ));
    }
    let response = Response::new("contract.history", Status::Ok, format!("{name}: {} version(s), active {}", entry.versions.len(), entry.active.map_or_else(|| "none".to_string(), |active| format!("v{active}"))))
        .reasons(["HISTORY"])
        .data(json!({"name": name, "active": entry.active, "versions": versions, "exceptions": exceptions, "signoffs": signoffs}));
    finish(&args, response, &lines)
}

/** 'symbols': the functions in a scope a rule can name, with their parameters
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn symbols(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["scope", "contract"], &[])?;
    let (workspace, state) = open()?;
    let snapshot = Snapshot::worktree(&workspace)?;
    let scope = match (args.value("scope"), args.value("contract")) {
        (Some(scope), _) => scope
            .split(',')
            .map(|glob| glob.trim().to_string())
            .collect::<Vec<_>>(),
        (None, Some(name)) => {
            let from_store = Store::of(&state)?
                .active()
                .into_iter()
                .find(|version| version.contract.name == name)
                .map(|version| version.contract.scope.clone());
            let from_draft = draft_text(&workspace, &name).ok().and_then(|text| {
                syntax::parse(&text)
                    .contracts
                    .first()
                    .map(|contract| contract.scope.clone())
            });
            from_draft
                .or(from_store)
                .ok_or_else(|| format!("{name} is neither a draft nor a signed contract"))?
        }
        (None, None) => return Err("give --scope GLOB or --contract NAME".into()),
    };
    let probe = Contract {
        name: String::new(),
        flow: String::new(),
        owner: String::new(),
        scope,
        keys: Vec::new(),
        protect: Call {
            name: String::new(),
            args: Vec::new(),
        },
        invalidate: Vec::new(),
        rules: Vec::new(),
        tests: None,
        gate: Stage::Merge,
        line: 0,
    };
    let files = snapshot.scope(&probe);
    let index = structural::index(&files);
    let rows = index
        .iter()
        .flat_map(|(name, definitions)| definitions.iter().map(move |definition| json!({"name": name, "file": definition.file, "line": definition.line, "params": definition.params})))
        .collect::<Vec<_>>();
    let lines = rows
        .iter()
        .map(|row| {
            format!(
                "{}({} params) {}:{}",
                row["name"].as_str().unwrap_or_default(),
                row["params"],
                row["file"].as_str().unwrap_or_default(),
                row["line"]
            )
        })
        .collect::<Vec<_>>();
    let response = Response::new("contract.symbols", Status::Ok, format!("{} function(s) in {} file(s)", rows.len(), files.len()))
        .reasons(["SYMBOLS"])
        .data(json!({"symbols": rows, "files": files.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>(), "observable": "a rule can require the result of any of these functions; trace evidence uses the events the registered suite records"}));
    finish(&args, response, &lines)
}

/** Read AgentScript from --file or --text
 * Input
    - workspace: &Workspace - repository
    - args: &Args - options
 * Output
    - Result<(String, String), String> (label, text)
*/
fn source(workspace: &Workspace, args: &Args) -> Result<(String, String), String> {
    if let Some(text) = args.value("text") {
        return Ok(("<text>".into(), text));
    }
    let file = args
        .value("file")
        .ok_or("give --file PATH or --text AGENTSCRIPT")?;
    let path = if std::path::Path::new(&file).is_absolute() {
        std::path::PathBuf::from(&file)
    } else {
        std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(&file)
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("could not read {file}: {error}"))?;
    let label = crate::platform::git::relative(&workspace.root, &path).unwrap_or(file);
    Ok((label, text))
}

/** 'add': save a draft (formatted when it parses), with its diagnostics
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn add(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["file", "text"], &[])?;
    let (workspace, state) = open()?;
    let (label, text) = source(&workspace, &args)?;
    if crate::telemetry::redact::redact(&text).1 > 0 {
        return refused(&args, "contract.add", "SECRET_DETECTED: the contract text looks like it holds a secret; secrets never go into contracts".into(), "remove it and try again");
    }
    let (contracts, diagnostics) = contract::check(&workspace, &state, &text)?;
    let [compiled] = contracts.as_slice() else {
        return refused(
            &args,
            "contract.add",
            format!(
                "ONE_CONTRACT: a draft holds exactly one contract, {label} has {}",
                contracts.len()
            ),
            "split the file",
        );
    };
    // A draft that parses is saved formatted; one with syntax errors is saved as written so no work is lost
    let syntax_errors = syntax::parse(&text)
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == "error");
    let saved_text = if syntax_errors {
        text.clone()
    } else {
        syntax::format(std::slice::from_ref(compiled))
    };
    let path = store::save_draft(&workspace, &compiled.name, &saved_text)?;
    let count = errors(&diagnostics);
    let status = if count == 0 {
        Status::Ok
    } else {
        Status::Failed
    };
    let mut lines = diagnostic_lines(&label, &diagnostics);
    lines.push(format!(
        "Next: crane flow contract simulate {} --draft, then 'crane flow contract diff {}'",
        compiled.name, compiled.name
    ));
    let response = Response::new("contract.add", status, format!("saved draft {} at {path} ({count} error(s); a draft has no authority)", compiled.name))
        .reasons([if count == 0 { "DRAFT_SAVED" } else { "DRAFT_SAVED_WITH_ERRORS" }])
        .reference("policy_version", store::policy_version(compiled))
        .data(json!({"name": compiled.name, "path": path, "source": saved_text, "diagnostics": diagnostics, "valid": count == 0, "policy_version": store::policy_version(compiled), "contract": compiled}));
    finish(&args, response, &lines)
}

/** Read a string field of a JSON object
 * Input
    - value: &Value - object
    - key: &str - field
 * Output
    - String ("" when absent)
*/
fn field(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().trim().to_string()
}

/** Read a list of strings of a JSON object
 * Input
    - value: &Value - object
    - key: &str - field
 * Output
    - Vec<String>
*/
fn strings(value: &Value, key: &str) -> Vec<String> {
    value[key]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|text| text.trim().to_string()))
                .filter(|text| !text.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/** Read a call shape {name, args} of a JSON object
 * Input
    - value: &Value - object
 * Output
    - Call
*/
fn call_of(value: &Value) -> Call {
    Call {
        name: field(value, "name"),
        args: strings(value, "args"),
    }
}

/** Build a rule from the sentence builder's fields
 * Input
    - spec: &Value - {template, id, title, severity, evidence, remediation, ...}
    - contract: &Contract - the contract it belongs to
 * Output
    - Result<Rule, String>
*/
fn rule_of(spec: &Value, contract: &Contract) -> Result<Rule, String> {
    let template = field(spec, "template");
    let op = contract.protect.name.clone();
    let assertion = match template.as_str() {
        "required_check" => Assertion::RequiredCheck {
            before: op,
            check: call_of(&spec["check"]),
            expect: spec["expect"].as_bool().unwrap_or(true),
        },
        "forbidden_path" => Assertion::Forbid {
            target: op,
            from: field(spec, "from"),
        },
        "allowed_transition" if !field(spec, "duration").is_empty() => {
            let text = field(spec, "duration");
            let millis = syntax::duration(&text).map_err(|code| {
                format!("{code}: '{text}' is not a duration (use 240m, 4h, ...)")
            })?;
            Assertion::Elapsed {
                from: field(spec, "event"),
                to: op,
                millis,
                text,
            }
        }
        "allowed_transition" => Assertion::Once {
            target: op,
            per: strings(spec, "per"),
        },
        "preserve_value" => Assertion::Preserve {
            field: field(spec, "field"),
        },
        "required_test" => Assertion::RequireTest {
            name: field(spec, "name"),
        },
        "owner_approval" => Assertion::Approval {
            role: "owner".into(),
        },
        other => {
            return Err(format!(
            "TEMPLATE_UNKNOWN: '{other}' is not a template (see 'crane flow contract templates')"
        ))
        }
    };
    let mut evidence = strings(spec, "evidence")
        .iter()
        .filter_map(|word| match word.as_str() {
            "static" => Some(Method::Static),
            "trace" => Some(Method::Trace),
            "test" => Some(Method::Test),
            "approval" => Some(Method::Approval),
            _ => None,
        })
        .collect::<Vec<_>>();
    if evidence.is_empty() {
        evidence.push(assertion.supported()[0]);
    }
    evidence.sort();
    evidence.dedup();
    Ok(Rule {
        id: field(spec, "id"),
        title: field(spec, "title"),
        assertion,
        severity: if field(spec, "severity") == "advisory" {
            Severity::Advisory
        } else {
            Severity::Blocking
        },
        evidence,
        remediation: field(spec, "remediation"),
        line: 0,
    })
}

/** 'compose': the sentence builder. A JSON spec ({contract: {name, flow, owner, scope, keys,
 * protect, invalidate, tests, gate}, rules: [...]}) becomes AgentScript, checked like any draft
 * Input
    - args: &[String] - --json SPEC (or @FILE)
 * Output
    - Result<(), String>
*/
fn compose(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["json"], &[])?;
    let (workspace, state) = open()?;
    let raw = args.value("json").ok_or("give --json SPEC")?;
    let raw = match raw.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|error| format!("could not read {path}: {error}"))?,
        None => raw,
    };
    let spec: Value =
        serde_json::from_str(&raw).map_err(|error| format!("--json is not JSON: {error}"))?;
    let head = &spec["contract"];
    let tests = (!field(head, "tests").is_empty()).then(|| Tests {
        adapter: "node".into(),
        path: field(head, "tests"),
    });
    let mut built = Contract {
        name: field(head, "name"),
        flow: field(head, "flow"),
        owner: field(head, "owner"),
        scope: strings(head, "scope"),
        keys: strings(head, "keys"),
        protect: call_of(&head["protect"]),
        invalidate: head["invalidate"]
            .as_array()
            .map(|items| items.iter().map(call_of).collect())
            .unwrap_or_default(),
        rules: Vec::new(),
        tests,
        gate: Stage::parse(&field(head, "gate")).unwrap_or(Stage::Merge),
        line: 0,
    };
    for rule in spec["rules"].as_array().into_iter().flatten() {
        match rule_of(rule, &built) {
            Ok(rule) => built.rules.push(rule),
            Err(error) => return refused(&args, "contract.compose", error, ""),
        }
    }
    let text = syntax::format(std::slice::from_ref(&built));
    let (contracts, diagnostics) = contract::check(&workspace, &state, &text)?;
    let rules = built
        .rules
        .iter()
        .map(syntax::render_rule)
        .collect::<Vec<_>>();
    let count = errors(&diagnostics);
    let response = Response::new("contract.compose", Status::Ok, format!("composed {} with {} rule(s): {count} error(s)", built.name, built.rules.len()))
        .reasons([if count == 0 { "COMPOSED" } else { "COMPOSED_WITH_ERRORS" }])
        .data(json!({"source": text, "rules": rules, "diagnostics": diagnostics, "valid": count == 0, "policy_version": contracts.first().map(store::policy_version)}));
    let mut lines = text.lines().map(str::to_string).collect::<Vec<_>>();
    lines.extend(diagnostic_lines("<composed>", &diagnostics));
    finish(&args, response, &lines)
}

/** 'fmt': format AgentScript canonically
 * Input
    - args: &[String] - --file PATH [--write]
 * Output
    - Result<(), String>
*/
fn fmt(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["file", "text"], &["write"])?;
    let (workspace, _) = open()?;
    let (label, text) = source(&workspace, &args)?;
    let parsed = syntax::parse(&text);
    if errors(&parsed.diagnostics) > 0 {
        let response = Response::new(
            "contract.fmt",
            Status::Failed,
            format!("{label} has syntax errors; nothing formatted"),
        )
        .reasons(["SYNTAX"])
        .data(json!({"diagnostics": parsed.diagnostics}));
        return finish(
            &args,
            response,
            &diagnostic_lines(&label, &parsed.diagnostics),
        );
    }
    let formatted = syntax::format(&parsed.contracts);
    let changed = formatted != text.replace("\r\n", "\n");
    if args.flag("write") && changed {
        let file = args.value("file").ok_or("--write needs --file")?;
        crate::platform::files::write_atomic(std::path::Path::new(&file), formatted.as_bytes())?;
    }
    let response = Response::new(
        "contract.fmt",
        Status::Ok,
        if changed {
            format!("{label} formatted")
        } else {
            format!("{label} is already formatted")
        },
    )
    .reasons([if changed { "FORMATTED" } else { "UNCHANGED" }])
    .data(json!({"source": formatted, "changed": changed}));
    let lines = if args.flag("write") {
        Vec::new()
    } else {
        formatted.lines().map(str::to_string).collect()
    };
    finish(&args, response, &lines)
}

/** Validate the active store: signatures, and selectors resolved at the current code
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
 * Output
    - Result<Vec<(String, Diagnostic)>, String> (contract, finding)
*/
fn validate_active(
    workspace: &Workspace,
    state: &State,
) -> Result<Vec<(String, Diagnostic)>, String> {
    let store = match verified_store(workspace, state) {
        Ok(store) => store,
        Err(error) => {
            return Ok(vec![(
                String::new(),
                Diagnostic::error(
                    "STALE_SIGNATURE",
                    0,
                    0,
                    error,
                    "restore .crane/contracts.json or have an admin sign the change",
                ),
            )])
        }
    };
    let snapshot = Snapshot::worktree(workspace)?;
    let mut out = Vec::new();
    let others = store
        .active()
        .into_iter()
        .map(|version| version.contract.clone())
        .collect::<Vec<_>>();
    for version in store.active() {
        if store::policy_version(&version.contract) != version.policy_version {
            out.push((
                version.contract.name.clone(),
                Diagnostic::error(
                    "STALE_SIGNATURE",
                    0,
                    0,
                    format!("v{} does not match its policy version", version.version),
                    "an admin must approve the contract again",
                ),
            ));
        }
        let facts = contract::facts(workspace, &snapshot, &version.contract);
        for pinned in &version.symbols {
            let now = facts
                .definitions
                .get(&pinned.name)
                .and_then(|definitions| definitions.first());
            match now {
                None => out.push((version.contract.name.clone(), Diagnostic::error("STALE_SELECTOR", 0, 0, format!("{} resolved to {}:{} when v{} was approved, and is not defined in scope now", pinned.name, pinned.file, pinned.line, version.version), "approve a new version that names the current symbol"))),
                Some(definition) if definition.file != pinned.file => out.push((version.contract.name.clone(), Diagnostic::warning("STALE_SELECTOR", 0, format!("{} moved from {} to {} since v{} was approved", pinned.name, pinned.file, definition.file, version.version), "approve a new version to pin the move"))),
                Some(_) => {}
            }
        }
        for diagnostic in crate::contract::validate::validate(
            std::slice::from_ref(&version.contract),
            &others,
            &|contract| crate::contract::facts(workspace, &snapshot, contract),
        ) {
            out.push((version.contract.name.clone(), diagnostic));
        }
    }
    Ok(out)
}

/** 'validate': check drafts (or a file, text, or the active store) for enforceability
 * Input
    - args: &[String] - [NAME] and options
 * Output
    - Result<(), String>
*/
fn validate(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["file", "text"], &["active"])?;
    let (workspace, state) = open()?;
    let mut all = Vec::new();
    let mut lines = Vec::new();
    if args.flag("active") {
        for (name, diagnostic) in validate_active(&workspace, &state)? {
            lines.push(format!(
                "{name}: {} {}: {}",
                diagnostic.severity, diagnostic.code, diagnostic.message
            ));
            all.push(json!({"contract": name, "diagnostic": diagnostic}));
        }
    } else {
        let sources = if args.value("file").is_some() || args.value("text").is_some() {
            vec![source(&workspace, &args)?]
        } else if let Some(name) = args.positional.first() {
            vec![(
                format!(".crane/{}/{name}.contract", store::DRAFTS),
                draft_text(&workspace, name)?,
            )]
        } else {
            store::drafts(&workspace)
        };
        for (label, text) in sources {
            let (contracts, diagnostics) = contract::check(&workspace, &state, &text)?;
            lines.extend(diagnostic_lines(&label, &diagnostics));
            for diagnostic in &diagnostics {
                all.push(json!({"file": label, "contract": contracts.first().map(|contract| contract.name.clone()), "diagnostic": diagnostic}));
            }
            if diagnostics.is_empty() {
                lines.push(format!("{label}: enforceable"));
            }
        }
    }
    let error_count = all
        .iter()
        .filter(|item| item["diagnostic"]["severity"] == "error")
        .count();
    let status = if error_count == 0 {
        Status::Passed
    } else {
        Status::Failed
    };
    let response = Response::new(
        "contract.validate",
        status,
        format!(
            "{error_count} error(s), {} warning(s)",
            all.len() - error_count
        ),
    )
    .reasons([if error_count == 0 {
        "ENFORCEABLE"
    } else {
        "NOT_ENFORCEABLE"
    }])
    .data(json!({"findings": all, "valid": error_count == 0}));
    finish(&args, response, &lines)
}

/** Compile a contract's draft, requiring it to parse
 * Input
    - workspace: &Workspace - repository
    - state: &State - loaded state
    - name: &str - contract
 * Output
    - Result<(Contract, Vec<Diagnostic>, String), String> compiled draft, its diagnostics, its text
*/
fn compiled_draft(
    workspace: &Workspace,
    state: &State,
    name: &str,
) -> Result<(Contract, Vec<Diagnostic>, String), String> {
    let text = draft_text(workspace, name)?;
    let (contracts, diagnostics) = contract::check(workspace, state, &text)?;
    let contract = contracts
        .into_iter()
        .find(|contract| contract.name == name)
        .ok_or_else(|| format!("NO_DRAFT: the draft of {name} does not define contract {name}"))?;
    Ok((contract, diagnostics, text))
}

/** Compare two compiled contracts rule by rule
 * Input
    - old: Option<&Contract> - the active version
    - new: &Contract - the draft
 * Output
    - Vec<Value> {change, rule, detail, weakens}
*/
fn rule_changes(old: Option<&Contract>, new: &Contract) -> Vec<Value> {
    let mut changes = Vec::new();
    let old_rules = old
        .map(|contract| {
            contract
                .rules
                .iter()
                .map(|rule| (rule.id.clone(), rule))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let new_rules = new
        .rules
        .iter()
        .map(|rule| (rule.id.clone(), rule))
        .collect::<BTreeMap<_, _>>();
    for (id, rule) in &new_rules {
        match old_rules.get(id) {
            None => changes.push(json!({"change": "added", "rule": id, "detail": syntax::render_rule(rule), "weakens": false})),
            Some(before) if *before != *rule => {
                let weakens = (before.severity == Severity::Blocking && rule.severity == Severity::Advisory) || before.evidence.iter().any(|method| !rule.evidence.contains(method));
                changes.push(json!({"change": "changed", "rule": id, "detail": format!("{} -> {}", syntax::render_rule(before), syntax::render_rule(rule)), "weakens": weakens}));
            }
            Some(_) => {}
        }
    }
    for (id, rule) in &old_rules {
        if !new_rules.contains_key(id) {
            changes.push(json!({"change": "removed", "rule": id, "detail": syntax::render_rule(rule), "weakens": true}));
        }
    }
    if let Some(old) = old {
        if old.gate != new.gate
            || old.scope != new.scope
            || old.protect != new.protect
            || old.keys != new.keys
        {
            changes.push(json!({"change": "changed", "rule": "(contract)", "detail": "gate, scope, keys, or protected operation changed", "weakens": old.gate < new.gate || old.scope != new.scope}));
        }
    }
    changes
}

/** 'diff': what approving a draft would change, the paths it affects, and what to confirm
 * Input
    - args: &[String] - NAME
 * Output
    - Result<(), String>
*/
fn diff(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    args.expect_positional(1, "crane flow contract diff NAME")?;
    let name = args.positional[0].clone();
    let (workspace, state) = open()?;
    let (draft, diagnostics, _) = match compiled_draft(&workspace, &state, &name) {
        Ok(found) => found,
        Err(error) => return refused(&args, "contract.diff", error, ""),
    };
    let store = Store::of(&state)?;
    let signature = match verified_store(&workspace, &state) {
        Ok(_) if state.contracts.is_some() => "verified",
        Ok(_) => "no signed contracts yet",
        Err(_) => "does not verify",
    };
    let active = store.contracts.get(&name).and_then(|entry| {
        entry.active.and_then(|active| {
            entry
                .versions
                .iter()
                .find(|version| version.version == active)
        })
    });
    let changes = rule_changes(active.map(|version| &version.contract), &draft);
    let snapshot = Snapshot::worktree(&workspace)?;
    let analysis = structural::analyze(&snapshot.scope(&draft), &evaluate::spec(&draft));
    let paths = analysis
        .arrivals
        .iter()
        .map(|arrival| {
            arrival
                .path
                .iter()
                .map(|step| format!("{}:{} {}", step.file, step.line, step.symbol))
                .collect::<Vec<_>>()
                .join(" -> ")
        })
        .collect::<Vec<_>>();
    let policy_version = store::policy_version(&draft);
    let trust = workspace.trust()?;
    let key = trust.signing_public_key().ok().flatten();
    let admin = key
        .as_ref()
        .is_some_and(|key| crate::governance::admins::signers(&state).contains(key));
    let mut lines = changes
        .iter()
        .map(|change| {
            format!(
                "{} {}: {}{}",
                change["change"].as_str().unwrap_or_default(),
                change["rule"].as_str().unwrap_or_default(),
                change["detail"].as_str().unwrap_or_default(),
                if change["weakens"] == true {
                    " (weakens the policy)"
                } else {
                    ""
                }
            )
        })
        .collect::<Vec<_>>();
    lines.extend(paths.iter().map(|path| format!("affected path: {path}")));
    lines.extend(diagnostic_lines(
        &format!(".crane/{}/{name}.contract", store::DRAFTS),
        &diagnostics,
    ));
    lines.push(format!(
        "Approver: an admin key ({}); signature of the active policy: {signature}",
        if admin {
            "this machine holds one"
        } else {
            "this machine does not hold one"
        }
    ));
    lines.push(format!(
        "To activate: crane flow contract approve {name} --confirm {policy_version} --reason TEXT"
    ));
    let response = Response::new("contract.diff", Status::Ok, format!("{} change(s) from {} to draft {policy_version}", changes.len(), active.map_or_else(|| "no active version".to_string(), |version| format!("v{}", version.version))))
        .reasons(["DIFF"])
        .reference("policy_version", policy_version.clone())
        .data(json!({
            "name": name,
            "policy_version": policy_version,
            "active": active.map(|version| json!({"version": version.version, "policy_version": version.policy_version, "source": version.source})),
            "draft_source": syntax::format(std::slice::from_ref(&draft)),
            "changes": changes,
            "affected_paths": paths,
            "entries": analysis.roots,
            "diagnostics": diagnostics,
            "valid": errors(&diagnostics) == 0,
            "approver": {"required": "an admin key of this repository", "this_machine_is_admin": admin},
            "signature": signature,
        }));
    finish(&args, response, &lines)
}

/** 'approve': sign the draft as the next version (an admin, after confirming the policy version)
 * Input
    - args: &[String] - NAME --confirm --reason
 * Output
    - Result<(), String>
*/
fn approve(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["confirm", "reason"], &[])?;
    args.expect_positional(
        1,
        "crane flow contract approve NAME --confirm POLICY_VERSION --reason TEXT",
    )?;
    let name = args.positional[0].clone();
    let (workspace, state) = open()?;
    if let Err(error) = crate::trust::require_human("crane flow contract approve") {
        return refused(
            &args,
            "contract.approve",
            format!("AGENT_CANNOT_APPROVE: {error}"),
            "an agent can draft and request; a person with an admin key approves",
        );
    }
    let reason = args.value("reason").unwrap_or_default();
    if reason.trim().is_empty() {
        return refused(
            &args,
            "contract.approve",
            "REASON_REQUIRED: give --reason TEXT".into(),
            "",
        );
    }
    let (draft, diagnostics, _) = match compiled_draft(&workspace, &state, &name) {
        Ok(found) => found,
        Err(error) => return refused(&args, "contract.approve", error, ""),
    };
    if errors(&diagnostics) > 0 {
        let codes = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == "error")
            .map(|diagnostic| format!("{} {}", diagnostic.code, diagnostic.message))
            .collect::<Vec<_>>();
        return refused(
            &args,
            "contract.approve",
            format!("NOT_ENFORCEABLE: {}", codes.join("; ")),
            &format!("fix the draft and run 'crane flow contract validate {name}'"),
        );
    }
    let policy_version = store::policy_version(&draft);
    let confirm = args.value("confirm").unwrap_or_default();
    if confirm != policy_version {
        return refused(&args, "contract.approve", format!("CONFIRMATION_MISMATCH: the draft's policy version is {policy_version}, but '{confirm}' was confirmed"), &format!("review 'crane flow contract diff {name}' and confirm the version it shows"));
    }
    // Pin what the selectors resolved to, and the test files the rules rely on
    let snapshot = Snapshot::worktree(&workspace)?;
    let facts = contract::facts(&workspace, &snapshot, &draft);
    let mut names = vec![draft.protect.name.clone()];
    names.extend(draft.invalidate.iter().map(|call| call.name.clone()));
    names.extend(draft.rules.iter().filter_map(|rule| match &rule.assertion {
        Assertion::RequiredCheck { check, .. } => Some(check.name.clone()),
        _ => None,
    }));
    names.sort();
    names.dedup();
    let symbols = names
        .iter()
        .filter_map(|name| {
            facts
                .definitions
                .get(name)
                .and_then(|definitions| definitions.first())
                .map(|definition| Pinned {
                    name: name.clone(),
                    file: definition.file.clone(),
                    line: definition.line,
                })
        })
        .collect::<Vec<_>>();
    let version = Version {
        version: 0,
        policy_version: policy_version.clone(),
        source: syntax::format(std::slice::from_ref(&draft)),
        test_files: evaluate::test_digests(&snapshot, &draft),
        contract: draft,
        resolved_at: snapshot.head.clone(),
        symbols,
        approved_by: actor(),
        approved_at: now_unix(),
        reason,
        supersedes: None,
        status: String::new(),
    };
    match store::approve(&workspace, version) {
        Ok(signed) => {
            let response = Response::new("contract.approve", Status::Ok, format!("{name} v{} is active ({policy_version}), signed by {}", signed.version, signed.approved_by))
                .reasons(["CONTRACT_ACTIVATED"])
                .reference("policy_version", policy_version)
                .data(json!({"name": name, "version": signed.version, "supersedes": signed.supersedes, "resolved_at": signed.resolved_at, "symbols": signed.symbols, "test_files": signed.test_files}));
            finish(&args, response, &[format!("Rollback: crane flow contract rollback {name} --to N --reason TEXT, or retire {name}")])
        }
        Err(error) => refused(&args, "contract.approve", error, ""),
    }
}

/** Human lines for a report: one block per result that needs attention, then a summary
 * Input
    - report: &Report - report
    - all: bool - include satisfied and not-applicable results
 * Output
    - Vec<String>
*/
fn report_lines(report: &Report, all: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for result in &report.results {
        if !all && matches!(result.outcome, Outcome::Satisfied | Outcome::NotApplicable) {
            continue;
        }
        let severity = match result.severity {
            Severity::Blocking if result.enforced => "blocking",
            Severity::Blocking => "blocking at the gate",
            Severity::Advisory => "advisory",
        };
        lines.push(format!(
            "{} [{} {}, {}]",
            result.headline,
            result.outcome.name(),
            result.method.word(),
            severity
        ));
        if !result.location.is_empty() {
            lines.push(format!("  {}", result.location));
        }
        lines.push(format!("  {}", result.message));
        for step in &result.witness {
            lines.push(format!(
                "    {}:{} {} {}",
                step.file, step.line, step.symbol, step.note
            ));
        }
        if let Some(gap) = &result.gap {
            lines.push(format!("  evidence needed: {}", gap.evidence));
        }
        if !result.actions.is_empty() {
            lines.push(format!(
                "  {}",
                result
                    .actions
                    .iter()
                    .map(|action| action.label.clone())
                    .collect::<Vec<_>>()
                    .join(" \u{b7} ")
            ));
        }
    }
    let counts = report
        .counts
        .iter()
        .map(|(outcome, count)| format!("{outcome} {count}"))
        .collect::<Vec<_>>()
        .join(", ");
    let verdict = if report.authority == "draft" {
        "preview only, no authority"
    } else if report.passes {
        "passes"
    } else {
        "does not pass"
    };
    lines.push(format!(
        "{} at {}: {verdict} ({counts}; authorization {}, assessment {}, execution {})",
        report.authority,
        report.stage.word(),
        report.authorization,
        report.assessment,
        report.execution
    ));
    lines
}

/** The command status of a report
 * Input
    - report: &Report - report
 * Output
    - Status
*/
fn status_of(report: &Report) -> Status {
    if report.authority == "draft" || report.stage == Stage::PreEdit {
        return Status::Ok;
    }
    if report.passes {
        return Status::Passed;
    }
    match report.authorization.as_str() {
        "DENY" => Status::Denied,
        "REQUIRE_APPROVAL" => Status::Unresolved,
        _ => Status::Ok,
    }
}

/** 'simulate': try a draft (or the signed contracts) against the current code; decides nothing
 * Input
    - args: &[String] - [NAME] and options
 * Output
    - Result<(), String>
*/
fn simulate(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["trace", "revision"], &["draft", "tests", "all"])?;
    let (workspace, state) = open()?;
    let name = args.positional.first().cloned();
    let store = Store::of(&state)?;
    let use_draft = args.flag("draft")
        || name.as_ref().is_some_and(|name| {
            store::draft_path(&workspace, name).exists() && !store.contracts.contains_key(name)
        });
    let applied = if use_draft {
        let name = name.clone().ok_or("give the draft's NAME with --draft")?;
        let (draft, diagnostics, _) = match compiled_draft(&workspace, &state, &name) {
            Ok(found) => found,
            Err(error) => return refused(&args, "contract.simulate", error, ""),
        };
        if errors(&diagnostics) > 0 {
            let response = Response::new(
                "contract.simulate",
                Status::Failed,
                format!("the draft of {name} is not enforceable yet"),
            )
            .reasons(["NOT_ENFORCEABLE"])
            .data(json!({"diagnostics": diagnostics}));
            return finish(&args, response, &diagnostic_lines(&name, &diagnostics));
        }
        contract::drafted(vec![draft])
    } else {
        contract::signed(&store, name.as_deref())
    };
    if applied.is_empty() {
        return refused(
            &args,
            "contract.simulate",
            "NOT_ENABLED: no signed contract or draft to try".into(),
            "create a draft with 'crane flow contract add --file PATH'",
        );
    }
    let snapshot = match args.value("revision") {
        Some(revision) => Snapshot::revision(&workspace, &revision)?,
        None => Snapshot::worktree(&workspace)?,
    };
    let trace = match args.value("trace") {
        Some(path) => Some((
            std::fs::read_to_string(&path)
                .map_err(|error| format!("could not read {path}: {error}"))?,
            false,
        )),
        None => None,
    };
    let options = Options {
        stage: Stage::PostEdit,
        run_tests: args.flag("tests"),
        trace,
        now: now_unix(),
        base: None,
        policy_changed: false,
    };
    let mut report = evaluate::evaluate(&workspace, &snapshot, &applied, &store, &options);
    if use_draft {
        report.authority = "draft".into();
    }
    let baseline = report
        .results
        .iter()
        .filter(|result| matches!(result.outcome, Outcome::Violation | Outcome::Unresolved))
        .count();
    let mut lines = report_lines(&report, args.flag("all"));
    lines.push("Preview only: nothing was stored, signed, or enforced.".into());
    let response = Response::new(
        "contract.simulate",
        Status::Ok,
        format!("{baseline} baseline violation(s) or gap(s) against the current code"),
    )
    .reasons(["SIMULATED"])
    .data(json!({"report": report, "simulated": true}));
    finish(&args, response, &lines)
}

/** Read a store from a revision, or say why it cannot be trusted
 * Input
    - workspace: &Workspace - repository
    - revision: &str - commit
 * Output
    - Result<Option<Value>, String>
*/
fn store_at(workspace: &Workspace, revision: &str) -> Result<Option<Value>, String> {
    state::store_at_revision(
        workspace,
        revision,
        CONTRACTS_FILE,
        |manifest| manifest.contracts_digest.as_str(),
        state::contracts_digest,
    )
}

/** Save the last verification (outside the repository, never committed)
 * Input
    - workspace: &Workspace - repository
    - report: &Report - report
 * Output
    - None
*/
fn remember(workspace: &Workspace, report: &Report) {
    if let Ok(trust) = workspace.trust() {
        let path = trust.runtime().join(LAST);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let saved_at = now_unix();
        if let Ok(value) = serde_json::to_value(report) {
            crate::contract::report::remember(workspace, &value, saved_at);
        }
        let value = json!({"saved_at": saved_at, "report": report});
        if let Ok(text) = serde_json::to_string_pretty(&value) {
            let _ = crate::platform::files::write_atomic(&path, text.as_bytes());
        }
    }
}

/** 'verify': the gate. With --base, the base revision's signed contracts apply to the head revision
 * Input
    - args: &[String] - [NAME] and options
 * Output
    - Result<(), String>
*/
fn verify(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &["stage", "base", "head", "report"],
        &["tests", "no-tests", "all"],
    )?;
    let (workspace, state) = open()?;
    let stage = match args.value("stage") {
        Some(word) => Stage::parse(&word).ok_or_else(|| {
            format!("'{word}' is not a stage (pre-edit, post-edit, merge, runtime)")
        })?,
        None => Stage::Merge,
    };
    let name = args.positional.first().cloned();
    let (store, policy_changed, snapshot) = match args.value("base") {
        Some(base) => {
            let base_store = match store_at(&workspace, &base) {
                Ok(value) => Store::from_value(value.as_ref())?,
                Err(error) => return refused(&args, "contract.verify", format!("BASE_UNVERIFIED: {error}"), "the base revision must carry signed contracts this machine trusts (CRANE_TRUSTED_PUBLIC_KEYS on CI)"),
            };
            let head = args.value("head").unwrap_or_else(|| "HEAD".into());
            let snapshot = Snapshot::revision(&workspace, &head)?;
            let base_commit = crate::platform::git::git_in(
                &workspace.root,
                &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
            )?;
            let base_raw = crate::platform::git::show(
                &workspace.root,
                &base_commit,
                &format!(".crane/{CONTRACTS_FILE}"),
            )?;
            let head_raw = crate::platform::git::show(
                &workspace.root,
                snapshot.revision.as_deref().unwrap_or("HEAD"),
                &format!(".crane/{CONTRACTS_FILE}"),
            )?;
            let parsed = |raw: Option<Vec<u8>>| {
                raw.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            };
            (base_store, parsed(base_raw) != parsed(head_raw), snapshot)
        }
        None => {
            let store = match verified_store(&workspace, &state) {
                Ok(store) => store,
                Err(error) => return refused(&args, "contract.verify", error, "restore .crane/contracts.json ('git checkout .crane/contracts.json') or have an admin sign the change"),
            };
            let snapshot = match args.value("head") {
                Some(head) => Snapshot::revision(&workspace, &head)?,
                None => Snapshot::worktree(&workspace)?,
            };
            (store, false, snapshot)
        }
    };
    let applied: Vec<Applied> = contract::signed(&store, name.as_deref());
    if applied.is_empty() {
        let response = Response::new(
            "contract.verify",
            Status::Ok,
            "no signed flow contract applies; nothing to enforce",
        )
        .reasons(["NOT_ENABLED"])
        .data(json!({"enabled": false}));
        return finish(&args, response, &[]);
    }
    let run_tests = !args.flag("no-tests") && (args.flag("tests") || stage == Stage::Merge);
    let options = Options {
        stage,
        run_tests,
        trace: None,
        now: now_unix(),
        base: args.value("base"),
        policy_changed,
    };
    let report = evaluate::evaluate(&workspace, &snapshot, &applied, &store, &options);
    remember(&workspace, &report);
    if let Some(path) = args.value("report") {
        let text = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())? + "\n";
        crate::platform::files::write_atomic(std::path::Path::new(&path), text.as_bytes())?;
    }
    let status = status_of(&report);
    let reasons = report
        .results
        .iter()
        .filter(|result| {
            result.outcome != Outcome::Satisfied && result.outcome != Outcome::NotApplicable
        })
        .map(|result| format!("{}:{}", result.rule, result.outcome.name()))
        .collect::<Vec<_>>();
    let summary = format!(
        "{} contract(s) at {} on {}: {}",
        applied.len(),
        stage.word(),
        evaluate::short(&report.subject.revision),
        if report.passes {
            "passes".to_string()
        } else {
            format!("does not pass ({})", report.outcome.name())
        }
    );
    let response = Response::new("contract.verify", status, summary)
        .reasons(if reasons.is_empty() {
            vec!["SATISFIED".to_string()]
        } else {
            reasons
        })
        .reference("policy_digest", report.subject.policy_digest.clone())
        .reference("revision", report.subject.revision.clone())
        .data(json!({"report": report}));
    finish(&args, response, &report_lines(&report, args.flag("all")))
}

/** 'explain': the last verification, marked stale when the code or the policy changed since
 * Input
    - args: &[String] - [RULE] and options
 * Output
    - Result<(), String>
*/
fn explain(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["revision"], &["request-review"])?;
    let (workspace, state) = open()?;
    let trust = workspace.trust()?;
    let saved = std::fs::read_to_string(trust.runtime().join(LAST))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let Some(saved) = saved else {
        return refused(
            &args,
            "contract.explain",
            "NO_RESULT: there is no verification result on this machine".into(),
            "run 'crane flow contract verify'",
        );
    };
    let report = saved["report"].clone();
    // Stale when the evaluated code or the applied policy is no longer the current one
    let store = Store::of(&state)?;
    let head = crate::platform::git::head(&workspace.root).unwrap_or_default();
    let mut stale = Vec::new();
    if report["subject"]["revision"].as_str() != Some(head.as_str()) {
        stale.push(format!(
            "the result is for {}, the checkout is at {}",
            report["subject"]["revision"].as_str().unwrap_or_default(),
            head
        ));
    }
    if report["subject"]["policy_digest"].as_str() != Some(store.policy_digest().as_str())
        && report["subject"]["base"].is_null()
    {
        stale.push("the signed contracts changed since the result".into());
    }
    if let Some(digest) = report["subject"]["worktree_digest"].as_str() {
        let applied = contract::signed(&store, None);
        let contracts = applied
            .iter()
            .map(|applied| applied.contract.clone())
            .collect::<Vec<_>>();
        if Snapshot::worktree(&workspace)
            .map(|snapshot| snapshot.digest(&contracts))
            .ok()
            .as_deref()
            != Some(digest)
        {
            stale.push("files in scope changed since the result".into());
        }
    }
    let rule = args.positional.first().cloned();
    let results = report["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|result| {
            rule.as_ref()
                .is_none_or(|rule| result["rule"].as_str() == Some(rule.as_str()))
        })
        .collect::<Vec<_>>();
    if rule.is_some() && results.is_empty() {
        return refused(
            &args,
            "contract.explain",
            format!(
                "NOT_FOUND: the last result has no rule {}",
                rule.unwrap_or_default()
            ),
            "",
        );
    }
    let mut lines = Vec::new();
    if !stale.is_empty() {
        lines.push(format!("STALE: {}; this result proves nothing about the current code. Run 'crane flow contract verify' again.", stale.join("; ")));
    }
    for result in &results {
        lines.push(format!(
            "{} [{}{}]",
            result["headline"].as_str().unwrap_or_default(),
            result["outcome"].as_str().unwrap_or_default(),
            if stale.is_empty() { "" } else { ", stale" }
        ));
        if let Some(location) = result["location"].as_str().filter(|text| !text.is_empty()) {
            lines.push(format!("  {location}"));
        }
        lines.push(format!(
            "  {}",
            result["message"].as_str().unwrap_or_default()
        ));
        for step in result["witness"].as_array().into_iter().flatten() {
            lines.push(format!(
                "    {}:{} {} {}",
                step["file"].as_str().unwrap_or_default(),
                step["line"],
                step["symbol"].as_str().unwrap_or_default(),
                step["note"].as_str().unwrap_or_default()
            ));
        }
        if let Some(evidence) = result["gap"]["evidence"].as_str() {
            lines.push(format!("  evidence needed: {evidence}"));
        }
        lines.push(format!(
            "  next: {}",
            result["next"].as_str().unwrap_or_default()
        ));
    }
    let mut data = json!({"stale": !stale.is_empty(), "stale_reasons": stale, "saved_at": saved["saved_at"], "subject": report["subject"], "stage": report["stage"], "passes": report["passes"] == true && stale.is_empty(), "results": results});
    if args.flag("request-review") {
        let revision = args.value("revision").unwrap_or_else(|| {
            report["subject"]["revision"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        });
        let mut text = format!("Owner review requested for revision {revision}\n");
        for result in &results {
            text.push_str(&format!(
                "\n- {} ({} v{}): {}\n  {}\n",
                result["headline"].as_str().unwrap_or_default(),
                result["contract"].as_str().unwrap_or_default(),
                result["contract_version"],
                result["outcome"].as_str().unwrap_or_default(),
                result["message"].as_str().unwrap_or_default()
            ));
        }
        text.push_str("\nAn admin can sign off ('crane flow contract signoff NAME --revision REV --reason TEXT') or sign a narrow exception ('crane flow contract except NAME RULE --scope GLOB --revision REV --until DATE --reason TEXT'). An agent cannot grant either.\n");
        data["review_request"] = json!(text);
        lines.push(text);
    }
    let status = if stale.is_empty() {
        Status::Ok
    } else {
        Status::Unresolved
    };
    let response = Response::new(
        "contract.explain",
        status,
        format!(
            "{} result(s){}",
            results.len(),
            if stale.is_empty() {
                String::new()
            } else {
                " (stale)".into()
            }
        ),
    )
    .reasons([if stale.is_empty() {
        "EXPLAINED"
    } else {
        "RESULT_STALE"
    }])
    .data(data);
    finish(&args, response, &lines)
}

/** Read an expiry: YYYY-MM-DD (UTC midnight), a duration from now (7d, 48h), or Unix seconds
 * Input
    - text: &str - expiry
    - now: u64 - Unix seconds
 * Output
    - Result<u64, String>
*/
fn expiry(text: &str, now: u64) -> Result<u64, String> {
    if let Ok(millis) = syntax::duration(text) {
        return Ok(now + millis / 1000);
    }
    if let Ok(seconds) = text.parse::<u64>() {
        return Ok(seconds);
    }
    let parts = text
        .split('-')
        .map(|part| part.parse::<i64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| {
            format!("'{text}' is not a date (YYYY-MM-DD), a duration (7d), or Unix seconds")
        })?;
    let [year, month, day] = parts.as_slice() else {
        return Err(format!("'{text}' is not a date (YYYY-MM-DD)"));
    };
    if !(1..=12).contains(month) || !(1..=31).contains(day) {
        return Err(format!("'{text}' is not a date"));
    }
    // Days from the civil date (Howard Hinnant's algorithm)
    let year = if *month <= 2 { year - 1 } else { *year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    u64::try_from(days * 86_400).map_err(|_| format!("'{text}' is before 1970"))
}

/** 'except': sign a narrow, time-bound exception (an admin; never an agent)
 * Input
    - args: &[String] - NAME RULE and options
 * Output
    - Result<(), String>
*/
fn except(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["scope", "revision", "until", "reason"], &[])?;
    args.expect_positional(2, "crane flow contract except NAME RULE --scope GLOB --revision REV --until DATE --reason TEXT")?;
    let (workspace, _) = open()?;
    let now = now_unix();
    let until = match expiry(
        &args
            .value("until")
            .ok_or("give --until YYYY-MM-DD or a duration such as 7d")?,
        now,
    ) {
        Ok(until) => until,
        Err(error) => {
            return refused(
                &args,
                "contract.except",
                format!("EXPIRY_INVALID: {error}"),
                "",
            )
        }
    };
    let revision = args.value("revision").unwrap_or_default();
    let revision = crate::platform::git::git_in(
        &workspace.root,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
    )
    .unwrap_or(revision);
    let exception = Exception {
        id: String::new(),
        contract: args.positional[0].clone(),
        rule: args.positional[1].clone(),
        scope: args.value("scope").unwrap_or_default(),
        revision,
        until,
        reason: args.value("reason").unwrap_or_default(),
        approved_by: String::new(),
        approved_at: 0,
        revoked_at: None,
    };
    match store::except(&workspace, exception) {
        Ok(signed) => {
            let response = Response::new(
                "contract.except",
                Status::Ok,
                format!(
                    "exception {} for {} on {} at {} until {}",
                    signed.id,
                    signed.rule,
                    signed.scope,
                    evaluate::short(&signed.revision),
                    signed.until
                ),
            )
            .reasons(["EXCEPTION_SIGNED"])
            .data(json!({"exception": signed}));
            finish(&args, response, &["Results it covers show EXCEPTION_APPLIED, never a pass; it stops applying at its expiry or on another revision.".into()])
        }
        Err(error) => refused(&args, "contract.except", error, ""),
    }
}

/** 'exceptions': list signed exceptions and whether each still applies
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn exceptions(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let (_, state) = open()?;
    let store = Store::of(&state)?;
    let now = now_unix();
    let rows = store
        .exceptions
        .iter()
        .map(|exception| {
            let state = if exception.revoked_at.is_some() {
                "revoked"
            } else if exception.until <= now {
                "expired"
            } else {
                "in force"
            };
            json!({"exception": exception, "state": state})
        })
        .collect::<Vec<_>>();
    let lines = rows
        .iter()
        .map(|row| {
            format!(
                "{} {} {} on {} at {}: {}",
                row["exception"]["id"].as_str().unwrap_or_default(),
                row["exception"]["contract"].as_str().unwrap_or_default(),
                row["exception"]["rule"].as_str().unwrap_or_default(),
                row["exception"]["scope"].as_str().unwrap_or_default(),
                row["exception"]["revision"].as_str().unwrap_or_default(),
                row["state"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    let response = Response::new(
        "contract.exceptions",
        Status::Ok,
        format!("{} exception(s)", rows.len()),
    )
    .reasons(["LISTED"])
    .data(json!({"exceptions": rows}));
    finish(&args, response, &lines)
}

/** 'exception revoke': revoke an exception
 * Input
    - args: &[String] - ID --reason
 * Output
    - Result<(), String>
*/
fn revoke(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason"], &[])?;
    args.expect_positional(1, "crane flow contract exception revoke ID --reason TEXT")?;
    let (workspace, _) = open()?;
    match store::revoke(
        &workspace,
        &args.positional[0],
        &args.value("reason").unwrap_or_default(),
    ) {
        Ok(()) => finish(
            &args,
            Response::new(
                "contract.exception.revoke",
                Status::Ok,
                format!("exception {} revoked", args.positional[0]),
            )
            .reasons(["EXCEPTION_REVOKED"]),
            &[],
        ),
        Err(error) => refused(&args, "contract.exception.revoke", error, ""),
    }
}

/** 'signoff': an owner's sign-off of one revision (an admin key)
 * Input
    - args: &[String] - NAME --revision --reason
 * Output
    - Result<(), String>
*/
fn signoff(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["revision", "reason"], &[])?;
    args.expect_positional(
        1,
        "crane flow contract signoff NAME --revision REV --reason TEXT",
    )?;
    let (workspace, _) = open()?;
    let revision = args.value("revision").ok_or("give --revision REV")?;
    let revision = match crate::platform::git::git_in(
        &workspace.root,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
    ) {
        Ok(commit) => commit,
        Err(_) => {
            return refused(
                &args,
                "contract.signoff",
                format!("REVISION_UNKNOWN: {revision} is not a commit here"),
                "",
            )
        }
    };
    match store::signoff(
        &workspace,
        &args.positional[0],
        &revision,
        &args.value("reason").unwrap_or_default(),
    ) {
        Ok(signed) => {
            let response = Response::new(
                "contract.signoff",
                Status::Ok,
                format!(
                    "{} signed off {} under v{}",
                    signed.signed_by,
                    evaluate::short(&signed.revision),
                    signed.version
                ),
            )
            .reasons(["SIGNED_OFF"])
            .data(json!({"signoff": signed}));
            finish(&args, response, &[])
        }
        Err(error) => refused(&args, "contract.signoff", error, ""),
    }
}

/** 'rollback': re-activate an older version
 * Input
    - args: &[String] - NAME --to --reason
 * Output
    - Result<(), String>
*/
fn rollback(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["to", "reason"], &[])?;
    args.expect_positional(1, "crane flow contract rollback NAME --to N --reason TEXT")?;
    let (workspace, _) = open()?;
    let to = args
        .value("to")
        .ok_or("give --to N")?
        .parse::<u32>()
        .map_err(|_| "--to takes a version number")?;
    let reason = args.value("reason").unwrap_or_default();
    if reason.trim().is_empty() {
        return refused(
            &args,
            "contract.rollback",
            "REASON_REQUIRED: give --reason TEXT".into(),
            "",
        );
    }
    match store::rollback(&workspace, &args.positional[0], to, &reason) {
        Ok(version) => finish(
            &args,
            Response::new(
                "contract.rollback",
                Status::Ok,
                format!("{} v{version} is active again", args.positional[0]),
            )
            .reasons(["CONTRACT_ROLLED_BACK"])
            .data(json!({"name": args.positional[0], "active": version})),
            &[],
        ),
        Err(error) => refused(&args, "contract.rollback", error, ""),
    }
}

/** 'disable': turn the feature off for this repository (the rollback of enabling it at all)
 * Input
    - args: &[String] - --reason
 * Output
    - Result<(), String>
*/
fn disable(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason"], &[])?;
    args.expect_positional(0, "crane flow contract disable --reason TEXT")?;
    let workspace = Workspace::locate()?;
    let reason = args.value("reason").unwrap_or_default();
    match store::disable(&workspace, &reason) {
        Ok(count) => finish(
            &args,
            Response::new(
                "contract.disable",
                Status::Ok,
                format!(
                    "flow contracts are off; .crane/{CONTRACTS_FILE} is removed and the manifest no longer covers it ({count} contract(s) stay in git history and the audit log)"
                ),
            )
            .reasons(["CONTRACTS_DISABLED"]),
            &[],
        ),
        Err(error) => refused(&args, "contract.disable", error, ""),
    }
}

/** 'retire': stop enforcing a contract (the rollback of enabling it)
 * Input
    - args: &[String] - NAME --reason
 * Output
    - Result<(), String>
*/
fn retire(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason"], &[])?;
    args.expect_positional(1, "crane flow contract retire NAME --reason TEXT")?;
    let (workspace, _) = open()?;
    let reason = args.value("reason").unwrap_or_default();
    if reason.trim().is_empty() {
        return refused(
            &args,
            "contract.retire",
            "REASON_REQUIRED: give --reason TEXT".into(),
            "",
        );
    }
    match store::retire(&workspace, &args.positional[0], &reason) {
        Ok(()) => finish(
            &args,
            Response::new(
                "contract.retire",
                Status::Ok,
                format!(
                    "{} is retired; its versions stay as history",
                    args.positional[0]
                ),
            )
            .reasons(["CONTRACT_RETIRED"]),
            &[],
        ),
        Err(error) => refused(&args, "contract.retire", error, ""),
    }
}
