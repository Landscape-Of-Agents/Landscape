// crane impact: the command line of change impact analysis (src/impact). One Response per command;
// text and --format json describe the same report. Exit codes follow the CLI: 0 when the analysis
// ran (a partial one says so in its coverage and reason codes), 5 when a side cannot be pinned (an
// unknown revision, a patch that does not apply, no entity at a line), 1 for usage errors.

use std::path::PathBuf;

use serde_json::json;

use crate::cli::protocol::{finish, parse, Response, Status};
use crate::governance::workspace::Workspace;
use crate::impact::analyze::{self, Request, Target};
use crate::impact::{store, summary};

/** The usage of 'crane impact' */
pub(crate) const USAGE: &str = "usage:
  crane impact [--staged | --base REF --head REF | --patch FILE [--base REF] | --at PATH:LINE
               | --unsaved PATH --content-file FILE]
               [--why] [--all] [--markdown FILE] [--report FILE] [--format json]
               [--hops N] [--node-budget N] [--time-budget MS] [--no-cache]
               [--agent] [--mode MODE] [--task ID] [--session ID] [--request-time NANOS]
  crane impact explain ID [--report REPORT_ID] [--format json]
  (no option: the working tree against HEAD; --at without a patch is hypothetical)";

/** Run 'crane impact'
 * Input
    - args: &[String] - arguments after "impact"
 * Output
    - Result<(), String>
*/
pub(crate) fn impact(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("explain") => explain(&args[1..]),
        Some("help" | "--help" | "-h") => Err(USAGE.into()),
        _ => run(args),
    }
}

/** A number option
 * Input
    - args: &crate::cli::args::Args - parsed arguments
    - key: &str - option
    - default: T - when absent
 * Output
    - Result<T, String>
*/
fn number<T: std::str::FromStr>(
    args: &crate::cli::args::Args,
    key: &str,
    default: T,
) -> Result<T, String> {
    match args.value(key) {
        None => Ok(default),
        Some(value) => value
            .parse()
            .map_err(|_| format!("--{key} must be a number, got '{value}'")),
    }
}

/** Run an analysis and print it
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn run(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &[
            "base",
            "head",
            "patch",
            "at",
            "unsaved",
            "content-file",
            "markdown",
            "report",
            "hops",
            "node-budget",
            "time-budget",
            "mode",
            "task",
            "session",
            "request-time",
        ],
        &["staged", "why", "all", "no-cache", "agent"],
    )?;
    let workspace = Workspace::discover()?;
    let target = if args.flag("staged") {
        Target::Staged
    } else if let Some(file) = args.value("patch") {
        Target::Patch {
            file: PathBuf::from(file),
            base: args.value("base"),
        }
    } else if let Some(at) = args.value("at") {
        let (path, line) = at.rsplit_once(':').ok_or("--at takes PATH:LINE")?;
        let line = line
            .parse()
            .map_err(|_| format!("--at takes PATH:LINE, got '{at}'"))?;
        Target::At {
            path: relative(&workspace, path),
            line,
        }
    } else if let Some(path) = args.value("unsaved") {
        let file = args
            .value("content-file")
            .ok_or("--unsaved needs --content-file FILE (the buffer's text)")?;
        let text = std::fs::read_to_string(&file)
            .map_err(|error| format!("could not read {file}: {error}"))?;
        Target::Unsaved {
            path: relative(&workspace, &path),
            text,
        }
    } else if let Some(head) = args.value("head") {
        let base = args.value("base").ok_or("--head needs --base REF")?;
        Target::Range { base, head }
    } else if args.value("base").is_some() {
        return Err("--base needs --head REF (or --patch FILE)".into());
    } else {
        Target::Worktree
    };
    let mut request = Request::new(target);
    request.agent = args.flag("agent") || crate::trust::agent_environment().is_some();
    request.mode = args.value("mode").unwrap_or_else(|| "delegated".into());
    request.task = args
        .value("task")
        .or_else(|| std::env::var("CRANE_TASK_ID").ok());
    request.session = args.value("session");
    request.hops = number(&args, "hops", request.hops)?.clamp(1, 6);
    request.node_budget = number(&args, "node-budget", request.node_budget)?.max(1);
    request.time_budget_ms = number(&args, "time-budget", request.time_budget_ms)?.max(100);
    request.requested_at = number(&args, "request-time", request.requested_at)?;
    request.use_cache = !args.flag("no-cache");
    let report = match analyze::analyze(&workspace, &request) {
        Ok(report) => report,
        Err(error) => {
            let code = error
                .split(':')
                .next()
                .filter(|code| {
                    code.chars()
                        .all(|character| character.is_ascii_uppercase() || character == '_')
                })
                .unwrap_or("IMPACT_UNAVAILABLE")
                .to_string();
            let response = Response::new("impact.analyze", Status::Unresolved, error.clone())
                .reasons([code])
                .data(json!({"error": error}));
            return finish(&args, response, &[]);
        }
    };
    let latest = store::publish(&workspace, &report);
    if let Some(file) = args.value("report") {
        let bytes = serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?;
        std::fs::write(&file, bytes).map_err(|error| format!("could not write {file}: {error}"))?;
    }
    if let Some(file) = args.value("markdown") {
        std::fs::write(&file, summary::markdown(&report))
            .map_err(|error| format!("could not write {file}: {error}"))?;
    }
    let mut reasons = Vec::new();
    if report.coverage.status == "partial" {
        reasons.push("IMPACT_PARTIAL".to_string());
    }
    if report.subject.hypothetical {
        reasons.push("HYPOTHETICAL".to_string());
    }
    if !report.semantic_change {
        reasons.push("NO_SEMANTIC_CHANGE".to_string());
    }
    if !latest {
        reasons.push("SUPERSEDED".to_string());
    }
    let summary_text = report.summary.first().map_or_else(
        || "nothing to analyze".to_string(),
        |line| line.text.clone(),
    );
    let mut detail = vec![summary::header(&report)];
    for line in &report.summary {
        let evidence = if line.evidence.is_empty() {
            String::new()
        } else {
            format!("  [{}]", line.evidence.join(" "))
        };
        detail.push(format!("{:<11} {}{evidence}", line.label, line.text));
    }
    if args.flag("why") || args.flag("all") {
        detail.push(String::new());
        detail.extend(summary::why(&report, args.flag("all")));
    } else {
        detail.push(format!(
            "why: crane impact --why{} · explain: crane impact explain ID · report {}",
            if report.subject.kind == "staged" {
                " --staged"
            } else {
                ""
            },
            report.id
        ));
    }
    let response = Response::new("impact.analyze", Status::Ok, summary_text)
        .reasons(reasons)
        .reference("report", report.id.clone())
        .reference("base", report.base.revision.clone())
        .reference("candidate", report.candidate.revision.clone())
        .data(serde_json::to_value(&report).map_err(|error| error.to_string())?);
    finish(&args, response, &detail)
}

/** A path as the repository names it (forward slashes, relative to the top level)
 * Input
    - workspace: &Workspace - repository
    - path: &str - as given
 * Output
    - String
*/
fn relative(workspace: &Workspace, path: &str) -> String {
    let given = PathBuf::from(path);
    if given.is_absolute() {
        if let Some(relative) = crate::platform::git::relative(&workspace.root, &given) {
            return relative;
        }
    }
    path.replace('\\', "/").trim_start_matches("./").to_string()
}

/** Explain a finding, test, changed entity, or evidence entry of the latest (or a named) report
 * Input
    - args: &[String] - ID and options
 * Output
    - Result<(), String>
*/
fn explain(args: &[String]) -> Result<(), String> {
    let id = args
        .first()
        .filter(|id| !id.starts_with("--"))
        .cloned()
        .ok_or("usage: crane impact explain ID [--report REPORT_ID]")?;
    let args = parse(&args[1..], &["report"], &[])?;
    let workspace = Workspace::discover()?;
    let report = match args.value("report") {
        Some(report_id) => store::by_id(&workspace, &report_id),
        None => store::latest(&workspace),
    };
    let Some(report) = report else {
        let response = Response::new(
            "impact.explain",
            Status::Unresolved,
            "no impact report on this machine yet; run 'crane impact' first",
        )
        .reasons(["NO_REPORT"]);
        return finish(&args, response, &[]);
    };
    let Some(lines) = summary::explain(&report, &id) else {
        let response = Response::new(
            "impact.explain",
            Status::Unresolved,
            format!(
                "report {} has no finding, test, entity, or evidence {id}",
                report.id
            ),
        )
        .reasons(["UNKNOWN_ID"])
        .reference("report", report.id.clone());
        return finish(&args, response, &[]);
    };
    let entry = report
        .findings()
        .find(|finding| finding.id == id)
        .map(|finding| serde_json::to_value(finding).unwrap_or_default())
        .or_else(|| {
            report
                .tests
                .iter()
                .find(|test| test.id == id)
                .map(|test| serde_json::to_value(test).unwrap_or_default())
        })
        .or_else(|| {
            report
                .changed
                .iter()
                .find(|changed| changed.id == id)
                .map(|changed| serde_json::to_value(changed).unwrap_or_default())
        })
        .or_else(|| {
            report
                .evidence_of(&id)
                .map(|evidence| serde_json::to_value(evidence).unwrap_or_default())
        })
        .unwrap_or_default();
    let evidence = entry["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().and_then(|id| report.evidence_of(id)))
        .cloned()
        .collect::<Vec<_>>();
    let response = Response::new(
        "impact.explain",
        Status::Ok,
        lines.first().cloned().unwrap_or_default(),
    )
    .reference("report", report.id.clone())
    .data(json!({"report": report.id, "entry": entry, "evidence": evidence}));
    finish(&args, response, &lines[1..])
}
