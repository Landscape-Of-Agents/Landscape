// Tests of the flow knowledge base: deterministic tracing and its drafts, appending a flow to
// governance.yaml without touching the rest, model tags and routing and its rule (stores written
// with tiers read as tags), the agent channel's parsing, and subagents: places on every flow and
// zone they work on, bounds across several targets, and configurations with models.

use std::collections::BTreeSet;

use serde_json::json;

use super::agent::{slug, words};
use super::context::{guidance, model_findings};
use super::model::{route, tag_of, FlowBook, FlowKnowledge, ModelEntry, Priority, Tag};
use super::store::{append_flow, NewFlow, NewPack};
use super::trace::{add_revision, check_starts, diff, rewind, trace_index};
use super::watch::{may_start, Parent, Watcher};
use super::{scenarios, subagent};
use crate::governance::flows::Index;
use crate::governance::zones::{Ceiling, Governance};

/** A small repository: submit calls charge and audit; charge calls send
 * Input
    - with_refund: bool - charge also calls refund (a changed codebase)
 * Output
    - Index
*/
fn index(with_refund: bool) -> Index {
    let charge = if with_refund {
        "def charge(x):\n    send(x)\n    return refund(x)\n\ndef refund(x):\n    return x\n"
    } else {
        "def charge(x):\n    return send(x)\n"
    };
    Index::build([
        (
            "api/pay.py".to_string(),
            format!("def submit(x):\n    audit(x)\n    return charge(x)\n\n{charge}"),
        ),
        (
            "api/net.py".to_string(),
            "def send(x):\n    return x\n".to_string(),
        ),
        (
            "api/log.py".to_string(),
            "def audit(x):\n    return None\n".to_string(),
        ),
    ])
}

/** Tracing is deterministic, its digest names what was found (not when), a change of the code
 * shows as a difference, and drafts keep revisions: retrace adds one, rewind moves back without
 * deleting anything
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn traces_are_deterministic_and_drafts_keep_revisions() {
    let starts = vec!["submit".to_string()];
    let first = trace_index(&index(false), &starts, 8);
    let again = trace_index(&index(false), &starts, 8);
    assert_eq!(first, again);
    assert_eq!(first.digest(), again.digest());
    assert_eq!(first.status, "RESOLVED");
    assert_eq!(first.nodes.len(), 4, "{:?}", first.nodes);
    assert_eq!(first.files, vec!["api/log.py", "api/net.py", "api/pay.py"]);
    // Depth bounds the walk
    assert_eq!(trace_index(&index(false), &starts, 1).nodes.len(), 3);
    let changed = trace_index(&index(true), &starts, 8);
    assert_ne!(changed.digest(), first.digest());
    let changes = diff(&first, &changed);
    assert_eq!(changes.added_nodes, vec!["api/pay.py:refund"]);
    assert!(changes.removed_nodes.is_empty());
    assert!(diff(&first, &again).is_empty());

    let draft = add_revision(
        None,
        "checkout",
        "Pay for an order",
        starts.clone(),
        8,
        first.clone(),
        "ana",
        "cli",
        "traced",
        1,
    );
    assert_eq!((draft.current, draft.revisions.len()), (1, 1));
    let mut draft = add_revision(
        Some(draft),
        "checkout",
        "",
        starts.clone(),
        8,
        changed,
        "ana",
        "cli",
        "code changed",
        2,
    );
    assert_eq!((draft.current, draft.revisions.len()), (2, 2));
    assert_eq!(
        draft.description, "Pay for an order",
        "an empty description keeps the old one"
    );
    rewind(&mut draft, 1, 3).unwrap();
    assert_eq!(draft.current, 1);
    assert_eq!(draft.revisions.len(), 2, "rewinding deletes nothing");
    assert_eq!(draft.current().unwrap().digest, first.digest());
    assert!(rewind(&mut draft, 9, 4).is_err());
    // A third revision continues the numbering
    let draft = add_revision(
        Some(draft),
        "checkout",
        "",
        starts,
        8,
        first,
        "ana",
        "cli",
        "again",
        5,
    );
    assert_eq!(draft.current, 3);

    // Unresolved starting points are reported, never guessed
    let missing = trace_index(&index(false), &["nothing".to_string()], 8);
    assert_eq!(missing.status, "UNRESOLVED");
    for bad in [vec![], vec!["../x".to_string()], vec!["a b".to_string()]] {
        assert!(check_starts(&bad, 8).is_err(), "{bad:?}");
    }
    assert!(check_starts(&["submit".to_string()], 0).is_err());
    assert_eq!(
        check_starts(&["a.py:f, g".to_string()], 8).unwrap(),
        vec!["a.py:f", "g"]
    );
}

/** Approving a flow appends exactly one entry to governance.yaml, in the file's own list style,
 * keeping comments, other keys, and line endings; anything else is refused
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn approved_flows_are_appended_without_touching_the_rest() {
    let entry = vec!["api/pay.py:submit".to_string()];
    let flow = |id: &str, description: &str, status: &str| NewFlow {
        id: id.into(),
        description: description.into(),
        entry_points: entry.clone(),
        max_depth: 8,
        status: status.into(),
        pack: format!("{id}-flow"),
    };
    let pack = |id: &str| NewPack {
        id: format!("{id}-flow"),
        description: "guidance".into(),
        content: vec!["Starts at submit.".into()],
    };
    let file = "version: 1\n# the payment zone\nzones:\n  - id: payments\n    description: Payments\n    selectors:\n      paths: [\"api/**\"]\nflows:\n  - id: refund\n    entry_points: [refund]\ncontext_packs: []\n";
    let added = append_flow(
        file,
        &flow("checkout", "Pay \"now\"", "active"),
        &pack("checkout"),
    )
    .unwrap();
    assert!(added.contains("# the payment zone"), "comments are kept");
    assert!(added.contains("  - id: \"checkout\""), "{added}");
    assert!(added.contains("\"Pay \\\"now\\\"\""), "{added}");
    assert!(
        added.contains("context_packs:\n  - id: \"checkout-flow\""),
        "the inline empty pack list becomes a block list: {added}"
    );
    let parsed: crate::governance::zones::Governance = serde_yaml::from_str(&added).unwrap();
    assert_eq!(parsed.flows.len(), 2);
    assert_eq!(parsed.flows[1].entry_points, entry);
    assert_eq!(parsed.flows[1].max_depth, Some(8));
    assert_eq!(parsed.flows[1].context_packs, vec!["checkout-flow"]);
    assert_eq!(parsed.context_packs[0].content, vec!["Starts at submit."]);
    // An inline empty list, a missing list, an empty file, items at column 0, and CRLF
    for text in [
        "version: 1\nflows: []\n",
        "version: 1\nzones: []\n",
        "",
        "version: 1\nflows:\n- id: refund\n  entry_points: [refund]\n",
        "version: 1\r\nflows:\r\n  - id: refund\r\n    entry_points: [refund]\r\n",
    ] {
        let added = append_flow(text, &flow("checkout", "", "proposed"), &pack("checkout"))
            .unwrap_or_else(|error| panic!("{text:?}: {error}"));
        let parsed: crate::governance::zones::Governance = serde_yaml::from_str(&added).unwrap();
        assert!(
            parsed.flows.iter().any(|flow| flow.id == "checkout"),
            "{added}"
        );
        if text.contains("\r\n") {
            assert!(
                !added.replace("\r\n", "").contains('\n'),
                "line endings are kept"
            );
        }
    }
    assert!(
        append_flow(file, &flow("refund", "", "active"), &pack("refund"))
            .unwrap_err()
            .contains("already")
    );
    assert!(append_flow(
        "version: 1\nflows: [{id: a}]\n",
        &flow("checkout", "", "active"),
        &pack("checkout")
    )
    .is_err());
}

/** A priority routes to the first available model of its tags (the asking provider's first), the
 * routing rule holds changes from models outside those tags only when the flow enforces it, and
 * the guidance an agent receives names the routing and the required tests
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn priorities_route_models_and_the_rule_only_tightens() {
    let mut book = FlowBook::default();
    for (provider, model, tag, available) in [
        ("claude", "claude-opus-5-5", Tag::Strong, true),
        ("codex", "gpt-frontier", Tag::Strong, true),
        ("claude", "claude-sonnet-5-5", Tag::Frontier, true),
        ("claude", "claude-haiku-5-5", Tag::Light, false),
    ] {
        book.models.push(ModelEntry {
            provider: provider.into(),
            model: model.into(),
            tag: Some(tag),
            tier: None,
            available,
        });
    }
    assert_eq!(
        route(&book, Priority::P0, None).1.unwrap().model,
        "claude-opus-5-5"
    );
    assert_eq!(
        route(&book, Priority::P0, Some("codex")).1.unwrap().model,
        "gpt-frontier"
    );
    // The light model is unavailable, so P3 falls back to frontier
    assert_eq!(
        route(&book, Priority::P3, None).1.unwrap().model,
        "claude-sonnet-5-5"
    );
    book.routes.insert(Priority::P2, vec![Tag::Light]);
    assert!(
        route(&book, Priority::P2, None).1.is_none(),
        "an override is followed exactly"
    );
    assert_eq!(tag_of(&book, "CLAUDE-SONNET-5-5"), Some(Tag::Frontier));

    let flows = BTreeSet::from(["checkout".to_string()]);
    book.flows.insert(
        "checkout".into(),
        FlowKnowledge {
            priority: Some(Priority::P0),
            ..FlowKnowledge::default()
        },
    );
    assert!(
        model_findings(&book, &flows, Some("claude-sonnet-5-5")).is_empty(),
        "guidance only until enforced"
    );
    book.flows.get_mut("checkout").unwrap().enforce_model = true;
    assert!(model_findings(&book, &flows, Some("claude-opus-5-5")).is_empty());
    assert_eq!(
        model_findings(&book, &flows, Some("claude-sonnet-5-5")).len(),
        1
    );
    assert_eq!(
        model_findings(&book, &flows, Some("unknown-model")).len(),
        1
    );
    assert_eq!(
        model_findings(&book, &flows, None).len(),
        1,
        "an unreported model is outside"
    );
    let text = guidance(&book, &flows, Some("claude-sonnet-5-5")).unwrap();
    assert!(
        text.contains("Priority P0") && text.contains("not one of these"),
        "{text}"
    );
    assert!(guidance(&book, &BTreeSet::from(["other".to_string()]), None).is_none());
}

/** A store written with tiers reads as tags (frontier is strong, balanced is frontier, fast is
 * light), its routing too, a model may have no tag, and a store written with tags keeps them
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn tiers_written_before_tags_read_as_tags() {
    let mut book: FlowBook = serde_json::from_value(json!({
        "version": 1,
        "models": [
            {"provider": "claude", "model": "opus", "tier": "frontier"},
            {"provider": "claude", "model": "sonnet", "tier": "balanced"},
            {"provider": "claude", "model": "haiku", "tier": "fast", "available": false},
            {"provider": "codex", "model": "plain"}
        ],
        "routing": {"P2": ["fast", "balanced"]}
    }))
    .unwrap();
    book.upgrade_tiers();
    let tags = book
        .models
        .iter()
        .map(|entry| entry.tag)
        .collect::<Vec<_>>();
    assert_eq!(
        tags,
        [
            Some(Tag::Strong),
            Some(Tag::Frontier),
            Some(Tag::Light),
            None
        ]
    );
    assert_eq!(book.routes[&Priority::P2], [Tag::Light, Tag::Frontier]);
    // Written again, it holds tags and routes only
    let written = book.value();
    assert_eq!(written["models"][0]["tag"], "strong");
    assert!(written["models"][0].get("tier").is_none(), "{written}");
    assert!(written.get("routing").is_none(), "{written}");
    assert!(
        written["models"][3].get("tag").is_none(),
        "an untagged model stays untagged"
    );
    let again: FlowBook = serde_json::from_value(written).unwrap();
    assert_eq!(again.models[1].tag, Some(Tag::Frontier));
    assert_eq!(Tag::parse_optional("none").unwrap(), None);
    assert!(
        Tag::parse("balanced").is_err(),
        "the old names are not tags"
    );
}

/** The agent channel is one command: quoted text stays whole, shell operators make it malformed,
 * and anything else is not a request
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn requests_are_one_command() {
    assert!(words("ls -la").is_none());
    assert!(words("echo crane-request").is_none());
    assert_eq!(
        words("crane-request test --flow checkout --name 'charges once' --description \"says \\\"once\\\"\"").unwrap().unwrap(),
        vec!["crane-request", "test", "--flow", "checkout", "--name", "charges once", "--description", "says \"once\""]
    );
    assert_eq!(
        words("/usr/bin/crane-request help").unwrap().unwrap()[1],
        "help"
    );
    for bad in [
        "crane-request flows; rm -rf /",
        "crane-request flows | cat",
        "crane-request flows && echo",
        "crane-request flow $(whoami)",
        "crane-request flow `id`",
        "crane-request flows > out",
        "crane-request flow 'open",
    ] {
        assert!(words(bad).unwrap().is_err(), "{bad}");
    }
    assert_eq!(
        words("crane-request flow 'a;b'").unwrap().unwrap()[2],
        "a;b",
        "operators inside quotes are text"
    );
    assert_eq!(
        slug("api/pay.py:CheckoutService.submit"),
        "checkout-service-submit"
    );
    assert_eq!(slug("9lives"), "flow-9lives");
}

/** A subagent for the limit tests, working on one flow (more targets are set by the tests)
 * Input
    - id: &str - id
    - flow: &str - flow
    - session: &str - parent session ("" for a person)
    - status: &str - lifecycle state
 * Output
    - Watcher
*/
fn subagent_of(id: &str, flow: &str, session: &str, status: &str) -> Watcher {
    Watcher {
        watcher_id: id.into(),
        flow: flow.into(),
        purpose: "watch".into(),
        parent: Parent {
            session: session.into(),
            ..Parent::default()
        },
        created_by: if session.is_empty() {
            "ana".into()
        } else {
            "agent".into()
        },
        created_at: 1,
        active: status == subagent::ACTIVE,
        checks: vec!["denials".into()],
        status: status.into(),
        config: subagent::SubagentConfig {
            targets: vec![format!("flow:{flow}")],
            ..subagent::SubagentConfig::default()
        },
        ..Watcher::default()
    }
}

/** One target, as the limit tests give it
 * Input
    - target: &str - "flow:ID" or "zone:ID"
 * Output
    - Vec<String>
*/
fn on(target: &str) -> Vec<String> {
    vec![target.to_string()]
}

/** A flow holds at most 3 subagents, pending or active, at most one created by an agent; agent
 * sessions are capped by the signed limits, and a flow can only lower the repository's limit
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn watchers_are_capped_by_signed_limits() {
    let mut book = FlowBook::default();
    book.limits.max_watchers_per_session = 1;
    book.limits.max_watchers_per_flow = 9;
    let mut existing = Vec::new();
    assert!(may_start(&book, &existing, &on("flow:checkout"), Some("s1")).is_ok());
    existing.push(subagent_of("w1", "checkout", "s1", subagent::PENDING));
    assert!(
        may_start(&book, &existing, &on("flow:checkout"), Some("s2"))
            .unwrap_err()
            .contains("created by an agent"),
        "one agent-created subagent per flow, pending ones included"
    );
    assert!(may_start(&book, &existing, &on("flow:search"), Some("s1"))
        .unwrap_err()
        .contains("this session"));
    existing.push(subagent_of("w2", "checkout", "", subagent::ACTIVE));
    existing.push(subagent_of("w3", "checkout", "", subagent::ACTIVE));
    assert!(
        may_start(&book, &existing, &on("flow:checkout"), None)
            .unwrap_err()
            .contains("at most 3"),
        "a flow holds at most 3 subagents, whatever the repository's limit"
    );
    existing[0].status = subagent::STOPPED.into();
    assert!(
        may_start(&book, &existing, &on("flow:checkout"), Some("s1")).is_ok(),
        "stopped subagents do not count"
    );
    existing[1].status = subagent::TERMINATED.into();
    book.limits.max_watchers_per_flow = 2;
    book.flows.insert(
        "checkout".into(),
        FlowKnowledge {
            max_watchers: Some(9),
            ..FlowKnowledge::default()
        },
    );
    assert_eq!(
        book.watcher_limit("checkout"),
        2,
        "a flow cannot raise the repository's limit"
    );
    book.flows.get_mut("checkout").unwrap().max_watchers = Some(0);
    assert!(may_start(&book, &[], &on("flow:checkout"), None).is_err());
    assert_eq!(json!(book.limits)["max_watchers_per_session"], 1);
}

/** A subagent takes a place on every flow and zone it works on: one that spans two flows counts on
 * both, a zone has its own 3 places, a pending travel holds its new place, and a subagent that
 * changes its own targets is not counted against itself
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn subagents_take_a_place_on_every_target() {
    let book = FlowBook::default();
    let mut wide = subagent_of("w1", "checkout", "", subagent::ACTIVE);
    wide.config.targets = vec![
        "flow:checkout".into(),
        "flow:search".into(),
        "zone:web".into(),
    ];
    let mut others = vec![
        wide,
        subagent_of("w2", "search", "", subagent::ACTIVE),
        subagent_of("w3", "search", "", subagent::ACTIVE),
    ];
    let error = subagent::has_room(&book, &others, &on("flow:search"), false, None).unwrap_err();
    assert!(error.contains("flow:search already has 3"), "{error}");
    assert!(subagent::has_room(&book, &others, &on("flow:checkout"), false, None).is_ok());
    // Moving w1 off search to billing: it is not counted against itself
    assert!(subagent::has_room(&book, &others, &on("flow:search"), false, Some("w1")).is_ok());
    // A zone counts on its own; a pending travel holds the new place
    others[1].pending = Some(subagent::PendingChange {
        kind: "travel".into(),
        purpose: None,
        checks: None,
        config: subagent::SubagentConfig {
            targets: vec!["flow:search".into(), "zone:web".into()],
            ..subagent::SubagentConfig::default()
        },
        requested_by: "ana".into(),
        requested_at: 1,
    });
    others[2].config.targets.push("zone:web".into());
    assert!(
        subagent::has_room(&book, &others, &on("zone:web"), false, None)
            .unwrap_err()
            .contains("zone:web")
    );
    assert!(subagent::has_room(&book, &others, &on("zone:payments"), true, None).is_ok());
}

/** A subagent written before targets and types reads as working on its flow, without the removed
 * actions, and a zone target covers the flows that run through the zone
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn old_subagents_read_as_targets_and_zones_cover_flows() {
    let mut old: Watcher = serde_json::from_value(json!({
        "watcher_id": "w1", "flow": "checkout", "purpose": "watch", "parent": {"session": "", "agent": "", "agent_id": ""},
        "created_by": "ana", "created_at": 1, "active": true, "inherited": {"targets": ["flow:checkout"], "bricks": [], "ceiling": "assisted", "criticality": "high", "mode": "read_only"},
        "checks": ["denials"], "subtype": "monitor", "status": "ACTIVE",
        "config": {"actions": ["watch_checks", "activate_incident"], "ceiling": "assisted", "targets": []}
    }))
    .unwrap();
    subagent::upgrade(&mut old);
    assert_eq!(old.config.targets, ["flow:checkout"]);
    assert_eq!(old.config.actions, ["watch_checks"]);
    assert_eq!(old.flows, ["checkout"]);

    let governance: Governance = serde_yaml::from_str(
        "version: 1\nzones:\n  - id: web\n    autonomy_ceiling: delegated\n    selectors: {paths: [\"web/**\"]}\n  - id: payments\n    autonomy_ceiling: assisted\n    selectors: {paths: [\"pay/**\"]}\nflows:\n  - id: checkout\n    autonomy_ceiling: delegated\n    stages:\n      - id: web\n        selectors: {paths: [\"web/**\"]}\n      - id: payments\n        selectors: {paths: [\"pay/**\"]}\n  - id: search\n    autonomy_ceiling: autonomous\n    stages:\n      - id: web\n        selectors: {paths: [\"web/**\"]}\n",
    )
    .unwrap();
    let covered = subagent::covered_flows(&on("zone:web"), &governance);
    assert_eq!(
        covered.into_iter().collect::<Vec<_>>(),
        ["checkout", "search"]
    );
    let bounds =
        subagent::bounds_in(&governance, &["flow:search".into(), "zone:payments".into()]).unwrap();
    assert_eq!(
        bounds.ceiling,
        Ceiling::Assisted,
        "the lowest ceiling of its targets"
    );
    assert!(subagent::bounds_in(&governance, &on("flow:gone"))
        .unwrap_err()
        .contains("flow:gone"));
    assert!(subagent::bounds_in(&governance, &[]).is_err());
}

/** The bounds of targets with an assisted ceiling: checkout through zones web and payments, and
 * search
 * Input
    - None
 * Output
    - Bounds
*/
fn assisted_bounds() -> subagent::Bounds {
    subagent::Bounds {
        ceiling: Ceiling::Assisted,
        declared: BTreeSet::from([
            "flow:checkout".to_string(),
            "flow:search".to_string(),
            "zone:web".to_string(),
            "zone:payments".to_string(),
        ]),
    }
}

/** A book with a strong model and an untagged one
 * Input
    - None
 * Output
    - FlowBook
*/
fn models_book() -> FlowBook {
    let mut book = FlowBook::default();
    for (model, tag) in [("opus", Some(Tag::Strong)), ("plain", None)] {
        book.models.push(ModelEntry {
            provider: "claude".into(),
            model: model.into(),
            tag,
            tier: None,
            available: true,
        });
    }
    book
}

/** A subagent's default configuration stays within its targets, and asking for more fails with
 * every problem and how to resolve it (raise the ceilings or list the model first)
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn subagent_configurations_stay_within_their_targets() {
    let bounds = assisted_bounds();
    let book = models_book();
    let targets = vec!["flow:checkout".to_string(), "zone:web".to_string()];
    let config = subagent::default_config(&targets, &bounds);
    assert!(subagent::check(&config, &["denials".into()], &bounds, &book).is_ok());
    assert_eq!(config.targets, targets);
    assert!(
        config.actions.iter().all(|action| subagent::ACTIONS
            .iter()
            .any(|spec| spec.id == action && spec.ceiling == Ceiling::Observe)),
        "a new subagent starts with the read-only actions: {:?}",
        config.actions
    );
    assert_eq!(config.ceiling, "assisted");
    let mut greedy = config.clone();
    greedy.ceiling = "delegated".into();
    greedy.actions.push("open_pull_request".into());
    greedy.actions.push("activate_incident".into());
    greedy.targets.push("zone:billing".into());
    greedy.models = vec!["opus".into(), "ghost".into()];
    greedy.pinned_model = Some("plain".into());
    greedy.quiet_days = Some(0);
    let error = subagent::check(&greedy, &["denials".into()], &bounds, &book).unwrap_err();
    for expected in [
        "above assisted, the lowest ceiling",
        "open_pull_request",
        "'activate_incident' is not a subagent action",
        "zone:billing' is not a flow or zone",
        "model 'ghost' is not in the organization's list",
        "pinned model 'plain' has no tag",
        "quiet_days is from 1",
        "raise their autonomy ceilings",
    ] {
        assert!(error.contains(expected), "{expected}: {error}");
    }
    // Any subagent may have a branch, as long as it is a branch name; checks are needed to run them
    let mut branch = config.clone();
    branch.branch = Some("bad branch".into());
    let error = subagent::check(&branch, &[], &bounds, &book).unwrap_err();
    assert!(error.contains("not a valid branch name"), "{error}");
    assert!(error.contains("needs at least one check"), "{error}");
    branch.branch = Some("incident/pay".into());
    branch.pinned_model = Some("opus".into());
    branch.models = vec!["opus".into()];
    branch.quiet_days = Some(3);
    assert!(subagent::check(&branch, &["denials".into()], &bounds, &book).is_ok());
}

/** A JSON configuration merges into the current one: given fields replace, null resets,
 * parameters merge key by key, unknown fields are refused
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn subagent_configurations_merge() {
    let bounds = assisted_bounds();
    let mut base = subagent::default_config(&["flow:checkout".to_string()], &bounds);
    base.parameters.insert("jira_issue".into(), json!("PAY-1"));
    base.parameters.insert("keep".into(), json!(true));
    let merged = subagent::merge(&base, &json!({"branch": "incident/pay", "parameters": {"jira_issue": "PAY-2", "keep": null}, "context": ["refunds go through the ledger"]})).unwrap();
    assert_eq!(merged.branch.as_deref(), Some("incident/pay"));
    assert_eq!(merged.parameters["jira_issue"], json!("PAY-2"));
    assert!(!merged.parameters.contains_key("keep"));
    assert_eq!(merged.actions, base.actions, "fields not given stay");
    assert!(subagent::merge(&base, &json!({"model": "x"}))
        .unwrap_err()
        .contains("unknown configuration field"));
    // The model settings merge like the rest, and null resets them
    let models = subagent::merge(
        &base,
        &json!({"models": ["opus"], "pinned_model": "opus", "quiet_days": 3}),
    )
    .unwrap();
    assert_eq!((models.models.len(), models.quiet_days), (1, Some(3)));
    let reset = subagent::merge(&models, &json!({"models": null, "pinned_model": null})).unwrap();
    assert!(reset.models.is_empty() && reset.pinned_model.is_none());
    assert!(subagent::merge(&base, &json!([1])).is_err());
    let reset = subagent::merge(&merged, &json!({"branch": null})).unwrap();
    assert!(reset.branch.is_none());
}

/** Reviewed scenarios are checked before they are saved
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn scenarios_are_validated_before_saving() {
    let good = scenarios::Scenario {
        id: "sc_1".into(),
        kind: "smoke".into(),
        title: "checkout answers".into(),
        ..scenarios::Scenario::default()
    };
    assert!(scenarios::validate(std::slice::from_ref(&good)).is_ok());
    let mut odd = good.clone();
    odd.kind = "vibes".into();
    assert!(scenarios::validate(&[odd]).unwrap_err().contains("type"));
    assert!(scenarios::validate(&[good.clone(), good.clone()])
        .unwrap_err()
        .contains("unique"));
    let text = scenarios::to_text("checkout", &[good]);
    assert!(text.contains("[smoke] checkout answers"));
}
