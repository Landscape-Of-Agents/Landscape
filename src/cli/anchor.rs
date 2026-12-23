// 'crane anchor' and 'crane context': attaching reviewed meaning to code entities and reading it
// back. Every command answers with the shared response envelope (--format json prints it as is; the
// text view is rendered from the same object). Lookups ('show', 'context', 'list', 'diff',
// 'preview', 'refresh', 'bench') are read-only and need no network; drafting writes only
// .crane/drafts/anchors/; reviewing, rebinding, and retiring are signed by a person with an admin
// key (anchor/store.rs).

use std::time::Instant;

use serde_json::{json, Value};

use super::args::Args;
use super::protocol::{finish, parse, Response, Status};
use crate::anchor::context::{self, Ask, Viewer};
use crate::anchor::draft::{self, At};
use crate::anchor::index::{self, Overlay};
use crate::anchor::model::{self, Carry, Intent, Mode, Purpose};
use crate::anchor::store;
use crate::governance::workspace::Workspace;
use crate::platform::{actor, now_millis};
use crate::trust::require_human;

/** Usage of 'crane anchor' */
const USAGE: &str = "usage:
  crane anchor add --at PATH:LINE|PATH:START-END|SYMBOL --meaning TEXT [--title T] [--owner O]
                   [--flow ID] [--zone ID] [--test NAME[,NAME]] [--mode guidance|protect|target]
                   [--change-type KIND] [--carry format,line_shift,file_move|none] [--scope N|KIND]
                   [--id a-N] [--buffer FILE] [--dry-run]
  crane anchor show ID|PATH:LINE|SYMBOL [--task ID] [--session ID] [--mode MODE] [--agent] [--budget N]
  crane anchor list [--status current|stale|ambiguous|missing|pending] [--search TEXT]
  crane anchor diff ID
  crane anchor review ID approve|approve-policy|reject|request-changes --reason TEXT [--evidence DIGEST] [--policy NAME]
  crane anchor rebind ID --to PATH:LINE|SYMBOL --reason TEXT
  crane anchor retire ID --reason TEXT
  crane anchor preview ID
  crane anchor refresh
  crane anchor bench --at PATH:LINE
  crane context --at PATH:LINE|SYMBOL | --anchor ID | --proposed PATH --content-file FILE
                [--task ID] [--session ID] [--mode MODE] [--agent] [--budget N] [--buffer FILE]
(every command takes --format json)";

/** Indexing deadline of interactive commands, in milliseconds */
const DEADLINE_MS: u64 = 10_000;

/** Run 'crane anchor ...'
 * Input
    - args: &[String] - arguments after 'anchor'
 * Output
    - Result<(), String>
*/
pub(crate) fn anchor(args: &[String]) -> Result<(), String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let rest = |count: usize| args.get(count..).unwrap_or_default();
    match words.as_slice() {
        ["add", ..] => add(rest(1)),
        ["show", ..] => show(rest(1), "anchor.show"),
        ["list", ..] | ["queue", ..] => list(rest(1)),
        ["diff", ..] => diff(rest(1)),
        ["review", ..] => review(rest(1)),
        ["rebind", ..] => rebind(rest(1)),
        ["retire", ..] => retire(rest(1)),
        ["preview", ..] => preview(rest(1)),
        ["refresh", ..] => refresh(rest(1)),
        ["bench", ..] => bench(rest(1)),
        _ => Err(USAGE.into()),
    }
}

/** Run 'crane context ...' (the same lookup as 'crane anchor show', by place)
 * Input
    - args: &[String] - arguments after 'context'
 * Output
    - Result<(), String>
*/
pub(crate) fn context_command(args: &[String]) -> Result<(), String> {
    show(args, "context")
}

/** Read an unsaved buffer given with --buffer FILE for the file named by --at
 * Input
    - args: &Args - arguments
    - workspace: &Workspace - repository
    - path: Option<&str> - the file the buffer stands for
 * Output
    - Result<Option<Overlay>, String>
*/
fn overlay(
    args: &Args,
    workspace: &Workspace,
    path: Option<&str>,
) -> Result<Option<Overlay>, String> {
    let Some(file) = args.value("buffer") else {
        return Ok(None);
    };
    let path = path.ok_or("--buffer needs --at PATH:LINE naming the file it stands for")?;
    let text = std::fs::read_to_string(&file)
        .map_err(|error| format!("could not read the buffer {file}: {error}"))?;
    let _ = workspace;
    Ok(Some(Overlay {
        path: path.to_string(),
        text,
    }))
}

/** The repository-relative path of an At, if it names one
 * Input
    - at: &At - place
    - workspace: &Workspace - repository
 * Output
    - Option<String>
*/
fn at_path(at: &At, workspace: &Workspace) -> Option<String> {
    let raw = match at {
        At::Line(path, _) | At::Range(path, _, _) => path.clone(),
        At::Symbol(symbol) => symbol.rsplit_once(':').map(|(path, _)| path.to_string())?,
    };
    Some(workspace.resolve_file(&raw).unwrap_or(raw))
}

/** Normalize an At's path to repository-relative form
 * Input
    - at: At - place
    - workspace: &Workspace - repository
 * Output
    - At
*/
fn normalized(at: At, workspace: &Workspace) -> At {
    match at {
        At::Line(path, line) => At::Line(workspace.resolve_file(&path).unwrap_or(path), line),
        At::Range(path, start, end) => {
            At::Range(workspace.resolve_file(&path).unwrap_or(path), start, end)
        }
        At::Symbol(symbol) => At::Symbol(symbol),
    }
}

/** Choose the entity from the breadcrumb: --scope N (0 is the smallest) or --scope KIND
 * Input
    - crumbs: &[&Entity] - breadcrumb, smallest first
    - scope: Option<String> - choice
 * Output
    - Result<usize, String> position
*/
fn chosen(
    crumbs: &[&crate::anchor::extract::Entity],
    scope: Option<String>,
) -> Result<usize, String> {
    match scope {
        None => Ok(0),
        Some(value) => match value.parse::<usize>() {
            Ok(position) if position < crumbs.len() => Ok(position),
            Ok(position) => Err(format!(
                "--scope {position} is beyond the breadcrumb ({} levels)",
                crumbs.len()
            )),
            Err(_) => crumbs
                .iter()
                .position(|entity| entity.kind.name() == value)
                .ok_or_else(|| {
                    format!(
                        "no {value} surrounds that place; the breadcrumb is {}",
                        crumbs
                            .iter()
                            .map(|entity| entity.kind.name())
                            .collect::<Vec<_>>()
                            .join(" > ")
                    )
                }),
        },
    }
}

/** Run 'crane anchor add': draft an anchor (or a new version of one) for the entity at a place
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn add(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &[
            "at",
            "symbol",
            "meaning",
            "title",
            "owner",
            "flow",
            "zone",
            "test",
            "mode",
            "change-type",
            "carry",
            "scope",
            "id",
            "buffer",
        ],
        &["dry-run"],
    )?;
    let workspace = Workspace::locate()?;
    let place = args
        .value("at")
        .or_else(|| args.value("symbol"))
        .or_else(|| args.positional.first().cloned())
        .ok_or("name the code: --at PATH:LINE, --at PATH:START-END, or --at SYMBOL")?;
    let at = normalized(At::parse(&place), &workspace);
    let overlay = overlay(&args, &workspace, at_path(&at, &workspace).as_deref())?;
    let (_, book, drafts, index) = context::open(&workspace, overlay.as_ref(), DEADLINE_MS)?;
    let crumbs = draft::locate(&index, &at)?;
    let position = chosen(&crumbs, args.value("scope"))?;
    let entity = crumbs[position];
    let given_id = args.value("id");
    if let Some(id) = &given_id {
        if !model::is_anchor_id(id) {
            return Err(format!("'{id}' is not an anchor id (a-N)"));
        }
    }
    // An entity that already has an anchor gets a new version of it, not a second anchor
    let existing = given_id
        .clone()
        .or_else(|| {
            context::bind_all(&book, &index)
                .iter()
                .find(|item| {
                    item.resolution
                        .entity
                        .is_some_and(|bound| bound.key() == entity.key())
                })
                .map(|item| item.anchor.anchor_id.clone())
        })
        .or_else(|| {
            drafts
                .iter()
                .find(|draft| {
                    draft.binding.module == entity.module
                        && draft.binding.qualified == entity.qualified
                        && draft.binding.kind == entity.kind
                })
                .map(|draft| draft.anchor_id.clone())
        });
    let id = existing
        .clone()
        .unwrap_or_else(|| draft::next_id(&workspace, &book));
    let base = book.anchors.get(&id).and_then(model::Anchor::current);
    let previous = draft::load(&workspace, &id)?;
    let earlier = previous
        .as_ref()
        .map(|draft| draft.intent.clone())
        .or_else(|| base.map(|version| version.intent.clone()));
    let meaning = args
        .value("meaning")
        .or_else(|| earlier.as_ref().map(|intent| intent.meaning.clone()))
        .filter(|text| !text.trim().is_empty())
        .ok_or("--meaning is required: what should someone changing this know?")?;
    crate::flow::agent::no_secret("the meaning", &meaning)?;
    let mode = match args.value("mode") {
        Some(value) => Mode::parse(&value)?,
        None => earlier
            .as_ref()
            .map_or(Mode::Guidance, |intent| intent.mode),
    };
    let change_type = args.value("change-type").or_else(|| {
        earlier
            .as_ref()
            .and_then(|intent| intent.change_type.clone())
    });
    if let Some(kind) = &change_type {
        crate::governance::changes::ChangeType::parse(kind)?;
        if mode != Mode::Target {
            return Err("--change-type applies only to --mode target".into());
        }
    }
    let list = |value: Option<String>| {
        value.map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
    };
    let intent = Intent {
        title: args
            .value("title")
            .or_else(|| earlier.as_ref().map(|intent| intent.title.clone()))
            .unwrap_or_else(|| draft::inferred_title(entity)),
        meaning,
        owner: args
            .value("owner")
            .or_else(|| earlier.as_ref().and_then(|intent| intent.owner.clone())),
        flow: args
            .value("flow")
            .or_else(|| earlier.as_ref().and_then(|intent| intent.flow.clone())),
        zone: args
            .value("zone")
            .or_else(|| earlier.as_ref().and_then(|intent| intent.zone.clone())),
        tests: list(args.value("test"))
            .or_else(|| earlier.as_ref().map(|intent| intent.tests.clone()))
            .unwrap_or_default(),
        mode,
        change_type,
    };
    for (what, value) in [("flow", &intent.flow), ("zone", &intent.zone)] {
        if let Some(value) = value {
            crate::platform::validate_name(what, value)?;
        }
    }
    let carry = match args.value("carry") {
        Some(value) => Carry::parse_list(&value)?,
        None => previous
            .as_ref()
            .map(|draft| draft.carry.clone())
            .or_else(|| base.map(|version| version.carry.clone()))
            .unwrap_or_else(Carry::defaults),
    };
    let binding = draft::binding(&workspace.repository_id, entity, &index);
    let purpose = match base {
        None => Purpose::Create,
        Some(version)
            if version.binding.qualified != binding.qualified
                || version.binding.module != binding.module =>
        {
            Purpose::Rebind
        }
        Some(_) => Purpose::Update,
    };
    let made = draft::build(
        draft::NewDraft {
            anchor_id: id.clone(),
            purpose,
            base,
            proposed_by: actor(),
            binding,
            entity,
            intent,
            carry,
            suggestion: None,
            preview: index.preview,
        },
        previous,
        now_millis(),
    );
    let crumbs_view = crumbs.iter().enumerate().map(|(level, entity)| json!({"level": level, "kind": entity.kind, "qualified": entity.qualified, "path": entity.path, "start_line": entity.start_line, "end_line": entity.end_line, "chosen": level == position})).collect::<Vec<_>>();
    let tests_found = made
        .intent
        .tests
        .iter()
        .map(|test| json!({"name": test, "found": index.test_named(test).is_some()}))
        .collect::<Vec<_>>();
    let evidence = model::evidence_digest(&made.binding, &made.facts);
    let preview = crate::anchor::agentscript(
        &made.intent.title,
        entity.kind.name(),
        &entity.qualified,
        &made.intent,
    );
    let diff = draft::diff(base, &made);
    let dry = args.flag("dry-run");
    if !dry {
        if crate::trust::agent_environment().is_some() {
            return Err("crane anchor add cannot be run by an AI agent; agents suggest with 'crane-request anchor suggest'".into());
        }
        draft::save(&workspace, &made)?;
    }
    let scope_line = format!(
        "{} {} ({}:{}-{})",
        entity.kind.name(),
        entity.qualified,
        entity.path,
        entity.start_line,
        entity.end_line
    );
    let summary = if dry {
        format!("would draft {id} for {scope_line}; nothing saved")
    } else {
        format!("drafted {id} revision {} for {scope_line}; a reviewer approves it with 'crane anchor review {id} approve --reason TEXT'", made.revision)
    };
    let mut detail = vec![
        format!(
            "Scope: {}",
            crumbs
                .iter()
                .rev()
                .map(|entity| entity.qualified.as_str())
                .collect::<Vec<_>>()
                .join(" › ")
        ),
        String::new(),
        preview.clone(),
        String::new(),
    ];
    detail.push(format!(
        "Policy: {}",
        diff["policy"]["consequence"].as_str().unwrap_or_default()
    ));
    detail.push(format!("Evidence: {}", &evidence[..16]));
    detail.push(format!(
        "Keeps its review through: {} (anything else needs a fresh review)",
        made.carry
            .iter()
            .map(|carry| carry.name())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    for test in &tests_found {
        if test["found"] == false {
            detail.push(format!(
                "Note: no test named {} was found; it is kept as UNRESOLVED",
                test["name"]
            ));
        }
    }
    if made.preview {
        detail.push("Preview: made from an unsaved buffer; save the file and draft again before it can be approved".into());
    }
    let response = Response::new("anchor.add", Status::Ok, summary)
        .reference("anchor_id", id.clone())
        .reference("evidence_digest", evidence.clone())
        .reasons(if made.preview { vec!["PREVIEW_NOT_SIGNABLE"] } else { vec![] })
        .data(json!({
            "contract": model::CONTRACT, "anchor_id": id, "saved": !dry, "draft": made, "breadcrumb": crumbs_view,
            "agentscript": preview, "diff": diff, "tests": tests_found, "evidence_digest": evidence, "preview": made.preview,
        }));
    finish(&args, response, &detail)
}

/** The viewer described by options
 * Input
    - args: &Args - options
 * Output
    - Viewer
*/
fn viewer(args: &Args, workspace: &Workspace) -> Viewer {
    let session = args.value("session");
    // A known session's mode and provider are read from its runtime record
    let record = session.as_ref().and_then(|id| {
        let runtime = workspace.trust().ok()?.runtime();
        crate::telemetry::Stores::open(&runtime)
            .identity
            .sessions()
            .into_iter()
            .find(|record| {
                record.foxx_session_id == *id
                    || record.provider_session_id.as_deref() == Some(id.as_str())
            })
    });
    Viewer {
        agent: args.flag("agent") || record.is_some(),
        task: args.value("task"),
        agent_name: record.as_ref().map(|record| record.provider.clone()),
        mode: args
            .value("mode")
            .or_else(|| record.as_ref().map(|record| record.autonomy_mode.clone()))
            .unwrap_or_else(|| "delegated".into()),
        session,
    }
}

/** Run 'crane anchor show' or 'crane context'
 * Input
    - args: &[String] - options
    - name: &str - response command name
 * Output
    - Result<(), String>
*/
fn show(args: &[String], name: &str) -> Result<(), String> {
    let args = parse(
        args,
        &[
            "at",
            "anchor",
            "symbol",
            "proposed",
            "content-file",
            "task",
            "session",
            "mode",
            "budget",
            "buffer",
        ],
        &["agent"],
    )?;
    let workspace = Workspace::locate()?;
    let given = args
        .value("anchor")
        .or_else(|| args.value("at"))
        .or_else(|| args.value("symbol"))
        .or_else(|| args.positional.first().cloned());
    let ask = match (given, args.value("proposed")) {
        (_, Some(path)) => {
            let file = args
                .value("content-file")
                .ok_or("--proposed PATH needs --content-file FILE with the proposed content")?;
            let text = std::fs::read_to_string(&file)
                .map_err(|error| format!("could not read {file}: {error}"))?;
            Ask::Proposed(workspace.resolve_file(&path).unwrap_or(path), text)
        }
        (Some(value), None) if model::is_anchor_id(&value) => Ask::Anchor(value),
        (Some(value), None) => Ask::At(normalized(At::parse(&value), &workspace)),
        (None, None) => {
            return Err(format!(
                "name what to look up: an anchor id, --at PATH:LINE, or --proposed PATH\n{USAGE}"
            ))
        }
    };
    let path = match &ask {
        Ask::At(at) => at_path(at, &workspace),
        _ => None,
    };
    if let Some(path) = &path {
        if context::outside(&workspace, path) {
            return Err(format!(
                "{path} is outside this worktree; anchors are answered per checkout"
            ));
        }
    }
    let overlay = overlay(&args, &workspace, path.as_deref())?;
    let budget = match args.value("budget") {
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|value| *value >= 40)
            .ok_or("--budget must be a number of tokens, at least 40")?,
        None => context::configured_budget(),
    };
    let viewer = viewer(&args, &workspace);
    let (boundary, book, drafts, index) = context::open(&workspace, overlay.as_ref(), DEADLINE_MS)?;
    let answer = context::answer(&boundary, &book, &drafts, &index, &ask, &viewer, budget)?;
    let status = match answer.outcome {
        "UNRESOLVED" | "STALE" => Status::Unresolved,
        _ => Status::Ok,
    };
    let summary = match answer.outcome {
        "RESOLVED" => format!(
            "{} is current",
            answer.data["anchor_id"].as_str().unwrap_or("the anchor")
        ),
        "STALE" => format!(
            "{} is STALE: review it again before relying on it",
            answer.data["anchor_id"].as_str().unwrap_or("the anchor")
        ),
        "UNRESOLVED" => format!(
            "{} is UNRESOLVED: its code cannot be bound with certainty",
            answer.data["anchor_id"].as_str().unwrap_or("the anchor")
        ),
        "PENDING" => format!(
            "{} awaits review; its meaning is not reviewed yet",
            answer.data["anchor_id"].as_str().unwrap_or("the draft")
        ),
        _ => "no anchor covers this code; extracted facts only".into(),
    };
    let mut response = Response::new(name, status, summary)
        .reasons(answer.codes.clone())
        .data(answer.data.clone());
    if let Some(id) = answer.data["anchor_id"].as_str() {
        response = response.reference("anchor_id", id);
    }
    if let Some(digest) = answer.data["subject"]["policy_digest"].as_str() {
        response = response.reference("policy_digest", digest);
    }
    let detail = answer.text.lines().map(str::to_string).collect::<Vec<_>>();
    finish(&args, response, &detail)
}

/** Run 'crane anchor list': the review queue
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn list(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["status", "search"], &[])?;
    let workspace = Workspace::locate()?;
    let (_, book, drafts, index) = context::open(&workspace, None, DEADLINE_MS)?;
    let wanted = args.value("status");
    if let Some(status) = &wanted {
        if !["current", "stale", "ambiguous", "missing", "pending"].contains(&status.as_str()) {
            return Err("--status must be current, stale, ambiguous, missing, or pending".into());
        }
    }
    let search = args.value("search").map(|text| text.to_ascii_lowercase());
    let all = context::queue(&book, &drafts, &index);
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for row in &all {
        *counts
            .entry(row["status"].as_str().unwrap_or_default().to_string())
            .or_default() += 1;
    }
    let rows = all
        .into_iter()
        .filter(|row| {
            wanted.as_deref().is_none_or(|status| {
                row["status"] == status || (status == "pending" && row["pending_draft"] == true)
            })
        })
        .filter(|row| {
            search
                .as_deref()
                .is_none_or(|search| row.to_string().to_ascii_lowercase().contains(search))
        })
        .collect::<Vec<_>>();
    let detail = rows
        .iter()
        .map(|row| {
            format!(
                "{:<7} {:<10} {} — {}{}",
                row["anchor_id"].as_str().unwrap_or_default(),
                row["status"].as_str().unwrap_or_default(),
                row["title"].as_str().unwrap_or_default(),
                row["now"]["qualified"]
                    .as_str()
                    .or(row["reviewed"]["qualified"].as_str())
                    .unwrap_or_default(),
                row["reasons"]
                    .as_array()
                    .and_then(|reasons| reasons.first())
                    .and_then(|reason| reason["code"].as_str())
                    .map(|code| format!(" ({code})"))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    let response = Response::new("anchor.list", Status::Ok, format!("{} anchor(s) and draft(s) shown at {}", rows.len(), index.revision))
        .data(json!({"contract": model::CONTRACT, "revision": index.revision, "counts": counts, "rows": rows}));
    finish(&args, response, &detail)
}

/** Run 'crane anchor diff ID': what a draft changes, with the reviewed and drafted definitions side
 * by side (read locally from the worktree; never uploaded)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn diff(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    args.expect_positional(1, "crane anchor diff ID")?;
    let id = &args.positional[0];
    let workspace = Workspace::locate()?;
    let (_, book, _, index) = context::open(&workspace, None, DEADLINE_MS)?;
    let draft = draft::load(&workspace, id)?.ok_or_else(|| format!("there is no draft of {id}"))?;
    let base = book.anchors.get(id).and_then(model::Anchor::current);
    let changes = draft::diff(base, &draft);
    let candidate = index
        .named(&format!(
            "{}:{}",
            draft.binding.locator.path, draft.binding.qualified
        ))
        .into_iter()
        .find(|entity| entity.kind == draft.binding.kind);
    let reviewed = base.and_then(|version| {
        crate::anchor::resolve::resolve(&version.binding, &version.carry, &index).entity
    });
    let side = json!({
        "old": base.map(|version| json!({"qualified": version.binding.qualified, "signature": version.binding.signature, "path": version.binding.locator.path, "source": reviewed.map(|entity| index.source(entity))})),
        "candidate": candidate.map(|entity| json!({"qualified": entity.qualified, "signature": entity.signature, "path": entity.path, "start_line": entity.start_line, "source": index.source(entity)})),
    });
    let approvable = store::approvable(&draft, &index, None);
    let mut detail = vec![format!(
        "Meaning: {} -> {}",
        changes["meaning"]["before"].as_str().unwrap_or("(new)"),
        changes["meaning"]["after"].as_str().unwrap_or_default()
    )];
    for change in changes["binding"].as_array().into_iter().flatten() {
        detail.push(format!(
            "  {}: {} -> {}",
            change["field"].as_str().unwrap_or_default(),
            change["before"],
            change["after"]
        ));
    }
    detail.push(format!(
        "Policy: {}",
        changes["policy"]["consequence"]
            .as_str()
            .unwrap_or_default()
    ));
    if let Err(error) = &approvable {
        detail.push(format!("Cannot be approved now: {error}"));
    }
    let evidence = model::evidence_digest(&draft.binding, &draft.facts);
    let response = Response::new("anchor.diff", if approvable.is_ok() { Status::Ok } else { Status::Blocked }, format!("draft {id} revision {} ({:?})", draft.revision, draft.purpose))
        .reference("evidence_digest", evidence.clone())
        .reasons(approvable.err().map(|error| error.split(':').next().unwrap_or_default().to_string()))
        .data(json!({"anchor_id": id, "diff": changes, "side_by_side": side, "evidence_digest": evidence, "draft": draft}));
    finish(&args, response, &detail)
}

/** Run 'crane anchor review ID DECISION --reason TEXT'
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn review(args: &[String]) -> Result<(), String> {
    require_human("crane anchor review")?;
    let args = parse(args, &["reason", "evidence", "policy"], &[])?;
    args.expect_positional(
        2,
        "crane anchor review ID approve|approve-policy|reject|request-changes --reason TEXT",
    )?;
    let id = args.positional[0].clone();
    let reason = args
        .value("reason")
        .filter(|text| !text.trim().is_empty())
        .ok_or("--reason is required; it is recorded with the decision")?;
    let workspace = Workspace::locate()?;
    match args.positional[1].as_str() {
        "approve" => {
            let (_, _, _, index) = context::open(&workspace, None, DEADLINE_MS)?;
            let (state, version) = match store::approve(
                &workspace,
                &id,
                &reason,
                args.value("evidence").as_deref(),
                &index,
            ) {
                Ok(done) => done,
                Err(error) => return refused(&args, &id, error),
            };
            let pending = version.intent.mode != Mode::Guidance;
            let response = Response::new("anchor.review", Status::Ok, format!(
                "approved {id} v{} at generation {}{}; commit .crane so the team shares it",
                version.version,
                state.generation(),
                if pending { format!("; the requested {} is not in force until 'crane anchor review {id} approve-policy'", version.intent.mode.name()) } else { String::new() }
            ))
            .reference("anchor_id", id.clone())
            .reference("record_digest", version.attestation.record_digest.clone())
            .data(json!({"anchor_id": id, "version": version, "generation": state.generation(), "policy_pending": pending}));
            finish(&args, response, &[])
        }
        "approve-policy" => {
            let (_, _, _, index) = context::open(&workspace, None, DEADLINE_MS)?;
            let (state, link) =
                match store::approve_policy(&workspace, &id, &reason, &index, args.value("policy"))
                {
                    Ok(done) => done,
                    Err(error) => return refused(&args, &id, error),
                };
            let response = Response::new(
                "anchor.review",
                Status::Ok,
                format!(
                    "{} of {id} is in force as selection {} (generation {}); commit .crane",
                    link.mode.name(),
                    link.selection_id,
                    state.generation()
                ),
            )
            .reference("anchor_id", id.clone())
            .reference("selection_id", link.selection_id.clone())
            .data(json!({"anchor_id": id, "policy": link, "generation": state.generation()}));
            finish(&args, response, &[])
        }
        decision @ ("reject" | "request-changes") => {
            let draft = store::decide_draft(&workspace, &id, decision == "reject", &reason)?;
            let response = Response::new(
                "anchor.review",
                Status::Ok,
                format!(
                    "{id}: {}",
                    if decision == "reject" {
                        "rejected"
                    } else {
                        "changes requested"
                    }
                ),
            )
            .reference("anchor_id", id.clone())
            .data(json!({"anchor_id": id, "status": draft.status, "notes": draft.notes}));
            finish(&args, response, &[])
        }
        other => Err(format!(
            "unknown decision '{other}'; use approve, approve-policy, reject, or request-changes"
        )),
    }
}

/** Report a refused review: an error that starts with a stable reason code ("STALE_DRAFT: ...")
 * is a blocked result (exit 3) carrying that code; any other error stays an error (exit 1)
 * Input
    - args: &Args - options (output format)
    - id: &str - anchor id
    - error: String - the refusal
 * Output
    - Result<(), String>
*/
fn refused(args: &Args, id: &str, error: String) -> Result<(), String> {
    let code = error.split_once(':').map(|(code, _)| code).filter(|code| {
        !code.is_empty()
            && code
                .chars()
                .all(|character| character.is_ascii_uppercase() || character == '_')
    });
    let Some(code) = code else { return Err(error) };
    let message = error[code.len() + 1..].trim().to_string();
    let response = Response::new(
        "anchor.review",
        Status::Blocked,
        format!("{id} was not approved: {message}"),
    )
    .reasons([code.to_string()])
    .reference("anchor_id", id.to_string())
    .data(json!({"anchor_id": id, "approved": false, "code": code, "message": message}));
    finish(args, response, &[])
}

/** Run 'crane anchor rebind ID --to PLACE --reason TEXT': draft the anchor bound to other code,
 * with the diff a reviewer approves through 'crane anchor review ID approve'
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn rebind(args: &[String]) -> Result<(), String> {
    require_human("crane anchor rebind")?;
    let args = parse(args, &["to", "reason", "scope"], &[])?;
    args.expect_positional(
        1,
        "crane anchor rebind ID --to PATH:LINE|SYMBOL --reason TEXT",
    )?;
    let id = args.positional[0].clone();
    let reason = args.value("reason").ok_or("--reason is required")?;
    let to = args
        .value("to")
        .ok_or("--to PATH:LINE|SYMBOL is required")?;
    let workspace = Workspace::locate()?;
    let (_, book, _, index) = context::open(&workspace, None, DEADLINE_MS)?;
    let base = book
        .anchors
        .get(&id)
        .and_then(model::Anchor::current)
        .ok_or_else(|| format!("there is no reviewed anchor {id}"))?;
    let crumbs = draft::locate(&index, &normalized(At::parse(&to), &workspace))?;
    let entity = crumbs[chosen(&crumbs, args.value("scope"))?];
    let made = draft::build(
        draft::NewDraft {
            anchor_id: id.clone(),
            purpose: Purpose::Rebind,
            base: Some(base),
            proposed_by: actor(),
            binding: draft::binding(&workspace.repository_id, entity, &index),
            entity,
            intent: base.intent.clone(),
            carry: base.carry.clone(),
            suggestion: None,
            preview: false,
        },
        draft::load(&workspace, &id)?,
        now_millis(),
    );
    let mut made = made;
    made.notes.push(model::Note {
        by: actor(),
        at: now_millis(),
        decision: "rebind".into(),
        reason: reason.clone(),
    });
    draft::save(&workspace, &made)?;
    let changes = draft::diff(Some(base), &made);
    let detail = changes["binding"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| {
            format!(
                "  {}: {} -> {}",
                change["field"].as_str().unwrap_or_default(),
                change["before"],
                change["after"]
            )
        })
        .collect::<Vec<_>>();
    let response = Response::new("anchor.rebind", Status::ApprovalRequired, format!("drafted a rebind of {id} to {} {}; the owner approves it with 'crane anchor review {id} approve --reason TEXT'", entity.kind.name(), entity.qualified))
        .reference("anchor_id", id.clone())
        .reasons(["REBIND_NEEDS_REVIEW"])
        .data(json!({"anchor_id": id, "diff": changes, "draft": made}));
    finish(&args, response, &detail)
}

/** Run 'crane anchor retire ID --reason TEXT'
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn retire(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason"], &[])?;
    args.expect_positional(1, "crane anchor retire ID --reason TEXT")?;
    let id = args.positional[0].clone();
    let reason = args.value("reason").ok_or("--reason is required")?;
    let workspace = Workspace::locate()?;
    let state = store::retire(&workspace, &id, &reason)?;
    let response = Response::new(
        "anchor.retire",
        Status::Ok,
        format!(
            "retired {id} at generation {}; its history stays",
            state.generation()
        ),
    )
    .reference("anchor_id", id.clone())
    .data(json!({"anchor_id": id}));
    finish(&args, response, &[])
}

/** Run 'crane anchor preview ID': the AgentScript form of an anchor or draft
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn preview(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    args.expect_positional(1, "crane anchor preview ID")?;
    let id = &args.positional[0];
    let workspace = Workspace::locate()?;
    let state = crate::governance::state::State::load(&workspace)?;
    let book = model::Book::of(&state)?;
    let draft = draft::load(&workspace, id)?;
    let (binding, intent, metadata) = match (
        book.anchors.get(id).and_then(model::Anchor::current),
        &draft,
    ) {
        (_, Some(draft)) => (
            draft.binding.clone(),
            draft.intent.clone(),
            json!({"state": "draft", "revision": draft.revision}),
        ),
        (Some(version), None) => (
            version.binding.clone(),
            version.intent.clone(),
            json!({"state": "reviewed", "version": version.version, "record_digest": version.attestation.record_digest}),
        ),
        (None, None) => return Err(format!("there is no anchor or draft {id}")),
    };
    let text = crate::anchor::agentscript(
        &intent.title,
        binding.kind.name(),
        &binding.qualified,
        &intent,
    );
    let generated = json!({"anchor_id": id, "kind": binding.kind, "module": binding.module, "signature": binding.signature, "syntax_fingerprint": binding.syntax_fingerprint, "source_digest": binding.source_digest, "index_revision": binding.index_revision, "analyzer": binding.analyzer, "record": metadata});
    let response = Response::new(
        "anchor.preview",
        Status::Ok,
        format!("{id} in AgentScript form"),
    )
    .data(json!({"agentscript": text, "generated": generated}));
    finish(
        &args,
        response,
        &text.lines().map(str::to_string).collect::<Vec<_>>(),
    )
}

/** Run 'crane anchor refresh': rebuild the index now and report what it read
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn refresh(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let workspace = Workspace::locate()?;
    let cache = index::cache_directory(&workspace);
    let index = index::build(&workspace.root, cache.as_deref(), None, None)?;
    let response = Response::new("anchor.refresh", Status::Ok, format!("indexed {} file(s), {} entities at {} in {} ms ({} from cache)", index.files.len(), index.entities.len(), index.revision, index.elapsed_ms, index.cache_hits))
        .data(json!({"revision": index.revision, "files": index.files.len(), "entities": index.entities.len(), "elapsed_ms": index.elapsed_ms, "cache_hits": index.cache_hits, "cache_misses": index.cache_misses,
                "adapters": crate::anchor::extract::adapters().iter().map(|adapter| adapter.name()).collect::<Vec<_>>(), "analyzer": crate::anchor::extract::ANALYZER_VERSION}));
    finish(&args, response, &[])
}

/** Run 'crane anchor bench --at PLACE': measure a cold lookup (empty cache) and a warm one, and
 * compare the context sent with sending the whole file
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn bench(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["at", "budget"], &[])?;
    let workspace = Workspace::locate()?;
    let place = args
        .value("at")
        .or_else(|| args.positional.first().cloned())
        .ok_or("--at PATH:LINE is required")?;
    let at = normalized(At::parse(&place), &workspace);
    let budget = args
        .value("budget")
        .and_then(|value| value.parse().ok())
        .unwrap_or(context::DEFAULT_BUDGET);
    let scratch = std::env::temp_dir().join(format!("crane-anchor-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let boundary = crate::scope::Boundary::load(workspace.clone())?;
    let book = model::Book::of(&boundary.state)?;
    let (drafts, _) = draft::all(&workspace);
    let viewer = Viewer {
        agent: true,
        ..Viewer::default()
    };
    let mut runs = Vec::new();
    let mut last = None;
    for label in ["cold", "warm", "warm"] {
        let started = Instant::now();
        let index = index::build(&workspace.root, Some(&scratch), None, None)?;
        let answer = context::answer(
            &boundary,
            &book,
            &drafts,
            &index,
            &Ask::At(at.clone()),
            &viewer,
            budget,
        )?;
        runs.push(json!({"run": label, "total_ms": started.elapsed().as_millis(), "index_ms": index.elapsed_ms, "cache_hits": index.cache_hits, "cache_misses": index.cache_misses, "files": index.files.len()}));
        last = Some((answer, index));
    }
    let _ = std::fs::remove_dir_all(&scratch);
    let (answer, index) = last.ok_or("no run")?;
    let path = at_path(&at, &workspace).unwrap_or_default();
    let file = index.texts.get(&path).cloned().unwrap_or_default();
    let sizes = json!({
        "context_chars": answer.text.chars().count(), "context_tokens_estimate": context::estimate_tokens(&answer.text),
        "full_file_chars": file.chars().count(), "full_file_tokens_estimate": context::estimate_tokens(&file),
        "method": "tokens estimated as characters / 4, rounded up; not a tokenizer count",
    });
    let detail = runs
        .iter()
        .map(|run| {
            format!(
                "{:<5} {} ms total, {} ms indexing, {} cache hits, {} misses",
                run["run"].as_str().unwrap_or_default(),
                run["total_ms"],
                run["index_ms"],
                run["cache_hits"],
                run["cache_misses"]
            )
        })
        .chain([format!(
            "context: {} chars (~{} tokens) vs full file {} chars (~{} tokens)",
            sizes["context_chars"],
            sizes["context_tokens_estimate"],
            sizes["full_file_chars"],
            sizes["full_file_tokens_estimate"]
        )])
        .collect::<Vec<_>>();
    let response = Response::new(
        "anchor.bench",
        Status::Ok,
        format!("measured a lookup at {place} on this machine"),
    )
    .data(json!({"runs": runs, "sizes": sizes, "budget": budget}));
    finish(&args, response, &detail)
}

/** Report whether a value looks like a JSON object (used by tests of the envelope)
 * Input
    - value: &Value - value
 * Output
    - bool
*/
#[allow(dead_code)]
fn is_object(value: &Value) -> bool {
    value.is_object()
}
