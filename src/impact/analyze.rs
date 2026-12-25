// The analysis: pin both sides, index them through the anchor extractor's cache, build both graphs,
// compute the delta, walk from each changed entity (callers and consumers in reverse, dependencies
// and effects forward, both bounded by hops, a node budget, and a deadline), and turn what was
// reached into ranked findings with their shortest explanatory path. Reviewed anchors, flow
// contracts, protected selections, and Flow tests are read from the signed state only when it
// verifies. Results are filtered for the viewer before anything is counted or written, so hidden
// code appears in no line, total, or evidence entry.
//
// Ranking keeps severity, certainty, and coverage apart and explains itself: confirmed compatibility
// breaks first, then protected resources (selections, reviewed rules, contracts), data mutations,
// public interfaces, short declared paths, and plausible secondary effects; ties by stable id.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::anchor::extract::{self, EntityKind};
use crate::anchor::index::{self, Index};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::governance::zones::Criticality;
use crate::platform::git;
use crate::scope::{Access, Boundary, Request as ScopeRequest};
use crate::telemetry::model::Decision;
use crate::trust::crypto::digest;

use super::delta::{self, location, Delta, Touched};
use super::evidence::Book;
use super::graph::{self, Certainty, Graph, Relation};
use super::model::{
    Changed, Coverage, Detail, Finding, Gap, Location, Report, Step, Subject, Test, Totals,
    DEFAULT_HOPS, DEFAULT_NODE_BUDGET, DEFAULT_TIME_BUDGET_MS, ENGINE_VERSION, GRAPH_VERSION,
    SCHEMA,
};
use super::snapshot::{self, FileChange, Snapshot};
use super::{store, summary};

/** What to compare
 * Variants
    - Worktree - the working tree (staged, unstaged, untracked) against HEAD
    - Staged - the staged index against HEAD
    - Range - a head commit against its merge base with a base commit
    - Patch - a unified diff applied to a commit in an isolated workspace
    - At - one entity as it is (hypothetical: nothing changed)
    - Unsaved - the working tree with one unsaved editor buffer, against HEAD
*/
#[derive(Debug, Clone)]
pub(crate) enum Target {
    Worktree,
    Staged,
    Range { base: String, head: String },
    Patch { file: PathBuf, base: Option<String> },
    At { path: String, line: usize },
    Unsaved { path: String, text: String },
}

/** One analysis request
 * Fields
    - target: Target - what to compare
    - agent: bool - the viewer is an agent session (results are filtered for its access)
    - mode: String - the viewer's autonomy mode
    - hops: usize - hops per direction
    - node_budget: usize - nodes a traversal may visit
    - time_budget_ms: u64 - deadline of the whole analysis
    - task: Option<String> - task id
    - session: Option<String> - session id
    - agent_name: Option<String> - provider
    - requested_at: u64 - Unix nanoseconds of the request (newer requests supersede it)
    - use_cache: bool - read and write the report cache
*/
#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) target: Target,
    pub(crate) agent: bool,
    pub(crate) mode: String,
    pub(crate) hops: usize,
    pub(crate) node_budget: usize,
    pub(crate) time_budget_ms: u64,
    pub(crate) task: Option<String>,
    pub(crate) session: Option<String>,
    pub(crate) agent_name: Option<String>,
    pub(crate) requested_at: u64,
    pub(crate) use_cache: bool,
}

impl Request {
    /** A request with the default bounds, made by a person, now
     * Input
        - target: Target - what to compare
     * Output
        - Request
    */
    pub(crate) fn new(target: Target) -> Self {
        Self {
            target,
            agent: false,
            mode: "delegated".into(),
            hops: DEFAULT_HOPS,
            node_budget: DEFAULT_NODE_BUDGET,
            time_budget_ms: DEFAULT_TIME_BUDGET_MS,
            task: None,
            session: None,
            agent_name: None,
            requested_at: now_nanos(),
            use_cache: true,
        }
    }
}

/** Unix nanoseconds now
 * Input
    - None
 * Output
    - u64
*/
pub(crate) fn now_nanos() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
        })
}

/** Source extensions counted as excluded when no adapter reads them */
const SOURCE_EXTENSIONS: &[&str] = &[
    "go", "rb", "php", "kt", "kts", "swift", "scala", "cs", "c", "h", "cc", "cpp", "hpp", "m",
    "mm", "rs", "py", "java", "lua", "dart", "ex", "exs", "erl", "clj", "hs", "ml", "fs", "vb",
    "pl", "r", "jl", "groovy", "vue", "svelte",
];

/** What the signed state contributes, when it verifies
 * Fields
    - state: Option<State> - the verified state
    - boundary: Option<Boundary> - the guard boundary (for the viewer's access)
    - policy_digest: String - digest of the signed manifest ("" without one)
    - unavailable: Option<String> - why rules are not used (unverified state)
*/
struct Rules {
    state: Option<State>,
    boundary: Option<Boundary>,
    policy_digest: String,
    unavailable: Option<String>,
}

/** Load the signed state and the boundary; a repository without Crane governance gives none, and
 * a state that fails verification is not used for rules (and says so)
 * Input
    - workspace: &Workspace - repository
 * Output
    - Rules
*/
fn rules(workspace: &Workspace) -> Rules {
    let policy_digest = std::fs::read(workspace.root.join(".crane/registry.json"))
        .map(|bytes| digest("impact/policy/v1", &[bytes.as_slice()]))
        .unwrap_or_default();
    // A repository that never ran 'crane init' has no rules to apply, and none are missing
    let boundary = workspace
        .crane
        .is_dir()
        .then(|| Boundary::load(workspace.clone()).ok())
        .flatten();
    let Some(boundary) = boundary else {
        return Rules {
            state: None,
            boundary: None,
            policy_digest,
            unavailable: None,
        };
    };
    match crate::anchor::context::verified(workspace, &boundary.state) {
        Ok(()) => Rules {
            state: Some(boundary.state.clone()),
            boundary: Some(boundary),
            policy_digest,
            unavailable: None,
        },
        Err(error) => Rules {
            state: None,
            boundary: Some(boundary),
            policy_digest,
            unavailable: Some(error),
        },
    }
}

/** Whether a viewer may not see a file: for an agent, a file the guard denies reading, or one in a
 * restricted zone (people see everything their checkout holds)
 * Input
    - boundary: Option<&Boundary> - boundary
    - request: &Request - viewer
    - path: &str - file
 * Output
    - bool
*/
fn hidden(boundary: Option<&Boundary>, request: &Request, path: &str) -> bool {
    if !request.agent {
        return false;
    }
    let Some(boundary) = boundary else {
        return false;
    };
    let restricted = boundary
        .enforcement
        .limits
        .get(path)
        .is_some_and(|limit| limit.criticality >= Criticality::Restricted);
    let readable = boundary
        .decide(&ScopeRequest {
            access: Access::Read,
            target: boundary
                .workspace
                .root
                .join(path)
                .to_string_lossy()
                .to_string(),
            lines: None,
            mode: request.mode.clone(),
        })
        .is_ok_and(|outcome| {
            !matches!(
                outcome.decided.verdict.decision,
                Decision::Deny | Decision::Quarantine | Decision::Error
            )
        });
    restricted || !readable
}

/** The pinned sides and their changes
 * Fields
    - base: Snapshot - base contents
    - candidate: Snapshot - candidate contents
    - changes: Vec<FileChange> - changed files and ranges
    - kind: &'static str - subject kind
*/
struct Pinned {
    base: Snapshot,
    candidate: Snapshot,
    changes: Vec<FileChange>,
    kind: &'static str,
}

/** Pin both sides of a request
 * Input
    - workspace: &Workspace - repository
    - target: &Target - what to compare
 * Output
    - Result<Pinned, String>
*/
fn pin(workspace: &Workspace, target: &Target) -> Result<Pinned, String> {
    let root = &workspace.root;
    let head = git::head(root).ok();
    let head_snapshot = || -> Result<Snapshot, String> {
        let head = head.clone().ok_or(
            "NO_COMMIT: the repository has no commit to compare against; commit once first",
        )?;
        snapshot::of_commit(root, &head, Some("HEAD"))
    };
    match target {
        Target::Worktree => {
            let base = head_snapshot()?;
            let candidate = snapshot::of_worktree(root, head.as_deref(), None)?;
            let mut changes = snapshot::diff(root, &["HEAD"])?;
            changes.extend(snapshot::untracked(root, &candidate.texts));
            Ok(Pinned {
                base,
                candidate,
                changes,
                kind: "worktree",
            })
        }
        Target::Staged => Ok(Pinned {
            base: head_snapshot()?,
            candidate: snapshot::of_index(root)?,
            changes: snapshot::diff(root, &["--cached"])?,
            kind: "staged",
        }),
        Target::Range {
            base,
            head: candidate,
        } => {
            let base_commit = snapshot::commit_of(root, base)?;
            let head_commit = snapshot::commit_of(root, candidate)?;
            let merge_base = git::git_in(root, &["merge-base", &base_commit, &head_commit])
                .map(|text| text.trim().to_string())
                .map_err(|_| format!("NO_MERGE_BASE: {base} and {candidate} share no history"))?;
            Ok(Pinned {
                base: snapshot::of_commit(root, &merge_base, Some(base))?,
                candidate: snapshot::of_commit(root, &head_commit, Some(candidate))?,
                changes: snapshot::diff(root, &[&merge_base, &head_commit])?,
                kind: "range",
            })
        }
        Target::Patch { file, base } => {
            let commit = match base {
                Some(reference) => snapshot::commit_of(root, reference)?,
                None => head
                    .clone()
                    .ok_or("NO_COMMIT: the repository has no commit to apply the patch to")?,
            };
            let base_snapshot =
                snapshot::of_commit(root, &commit, base.as_deref().or(Some("HEAD")))?;
            let (candidate, changes) = snapshot::of_patch(root, &commit, file)?;
            Ok(Pinned {
                base: base_snapshot,
                candidate,
                changes,
                kind: "patch",
            })
        }
        Target::At { .. } => {
            let candidate = snapshot::of_worktree(root, head.as_deref(), None)?;
            let mut base = candidate.clone();
            base.side.kind = "hypothetical".into();
            Ok(Pinned {
                base,
                candidate,
                changes: Vec::new(),
                kind: "symbol",
            })
        }
        Target::Unsaved { path, text } => {
            let base = head_snapshot()?;
            let candidate = snapshot::of_worktree(root, head.as_deref(), Some((path, text)))?;
            let mut changes = snapshot::diff(root, &["HEAD"])?
                .into_iter()
                .filter(|change| {
                    change.new_path.as_deref() != Some(path.as_str())
                        && change.old_path.as_deref() != Some(path.as_str())
                })
                .collect::<Vec<_>>();
            changes.extend(
                snapshot::untracked(root, &candidate.texts)
                    .into_iter()
                    .filter(|change| change.new_path.as_deref() != Some(path.as_str())),
            );
            changes.extend(snapshot::buffer_change(
                path,
                base.texts.get(path).map(String::as_str),
                text,
            ));
            Ok(Pinned {
                base,
                candidate,
                changes,
                kind: "unsaved",
            })
        }
    }
}

/** A node reached by a walk
 * Fields
    - distance: usize - hops from the nearest start
    - parent: Option<(usize, usize)> - (previous node, edge) on the shortest path
    - alternatives: usize - other edges that reach it from already reached nodes
    - cycle: bool - an edge from it leads back to a node on its own path
*/
#[derive(Debug, Clone)]
struct Reached {
    distance: usize,
    parent: Option<(usize, usize)>,
    alternatives: usize,
    cycle: bool,
}

/** The result of one walk
 * Fields
    - reached: BTreeMap<usize, Reached> - reached nodes (starts excluded)
    - truncated: Option<String> - BUDGET_CUTOFF or TIME_CUTOFF when a limit stopped it
    - visited: usize - nodes visited
*/
struct Walk {
    reached: BTreeMap<usize, Reached>,
    truncated: Option<String>,
    visited: usize,
}

/** Which way a walk goes
 * Variants
    - Up - callers and consumers (reverse code edges; producers of a consumed event)
    - Down - dependencies and effects (forward code edges; consumers of an emitted event; the
      writers of a newly read field and the readers of a newly written one)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Up,
    Down,
}

/** The next steps from a node in a walk
 * Input
    - graph: &Graph - graph
    - node: usize - where the walk is
    - way: Way - direction
    - introduced: &BTreeSet<(usize, Relation)> - (field, relation) pairs the change introduced
 * Output
    - Vec<(usize, usize)> - (next node, edge)
*/
fn steps(
    graph: &Graph,
    node: usize,
    way: Way,
    introduced: &BTreeSet<(usize, Relation)>,
) -> Vec<(usize, usize)> {
    let mut next = Vec::new();
    match way {
        Way::Up => {
            for edge in &graph.incoming[node] {
                let found = &graph.edges[*edge];
                if matches!(
                    found.relation,
                    Relation::Calls | Relation::Renders | Relation::Handles
                ) {
                    next.push((found.from, *edge));
                }
            }
            // A consumer of an event depends on its producers
            for edge in &graph.outgoing[node] {
                let found = &graph.edges[*edge];
                if found.relation == Relation::Consumes {
                    for back in &graph.incoming[found.to] {
                        if graph.edges[*back].relation == Relation::Produces {
                            next.push((graph.edges[*back].from, *back));
                        }
                    }
                }
            }
        }
        Way::Down => {
            let kind = graph.nodes[node].kind.as_str();
            if kind == "event" {
                for edge in &graph.incoming[node] {
                    if graph.edges[*edge].relation == Relation::Consumes {
                        next.push((graph.edges[*edge].from, *edge));
                    }
                }
                return next;
            }
            if kind == "field" {
                // Only for what the change introduced: who now influences or is influenced
                for edge in &graph.incoming[node] {
                    let found = &graph.edges[*edge];
                    if found.relation == Relation::Writes
                        && introduced.contains(&(node, Relation::Reads))
                    {
                        next.push((found.from, *edge));
                    }
                    if found.relation == Relation::Reads
                        && introduced.contains(&(node, Relation::Writes))
                    {
                        next.push((found.from, *edge));
                    }
                }
                return next;
            }
            for edge in &graph.outgoing[node] {
                let found = &graph.edges[*edge];
                if !matches!(found.relation, Relation::Tests | Relation::Consumes) {
                    next.push((found.to, *edge));
                }
            }
        }
    }
    next.sort();
    next.dedup();
    next
}

/** Walk a graph breadth first from start nodes, keeping the shortest path to each node, the count
 * of alternative edges, and cycles (a cycle is collapsed: no node is visited twice)
 * Input
    - graph: &Graph - graph
    - starts: &[usize] - start nodes
    - way: Way - direction
    - introduced: &BTreeSet<(usize, Relation)> - introduced field relations
    - hops: usize - hops to follow
    - budget: usize - nodes to visit at most
    - deadline: Instant - stop after this
 * Output
    - Walk
*/
fn walk(
    graph: &Graph,
    starts: &[usize],
    way: Way,
    introduced: &BTreeSet<(usize, Relation)>,
    hops: usize,
    budget: usize,
    deadline: Instant,
) -> Walk {
    let mut reached: BTreeMap<usize, Reached> = BTreeMap::new();
    let start_set = starts.iter().copied().collect::<BTreeSet<_>>();
    let mut queue = starts
        .iter()
        .map(|start| (*start, 0usize, *start))
        .collect::<VecDeque<_>>();
    let mut visited = starts.len();
    let mut truncated = None;
    let on_path = |reached: &BTreeMap<usize, Reached>, from: usize, target: usize| {
        let mut cursor = Some(from);
        while let Some(node) = cursor {
            if node == target {
                return true;
            }
            cursor = reached
                .get(&node)
                .and_then(|entry| entry.parent.map(|(previous, _)| previous));
        }
        false
    };
    while let Some((node, distance, start)) = queue.pop_front() {
        if distance >= hops {
            continue;
        }
        if Instant::now() > deadline {
            truncated = Some("TIME_CUTOFF".to_string());
            break;
        }
        for (next, edge) in steps(graph, node, way, introduced) {
            if start_set.contains(&next) || reached.contains_key(&next) {
                // Already reached: an alternative path, or a cycle back onto this path
                if on_path(&reached, node, next) || start_set.contains(&next) && next == start {
                    if let Some(entry) = reached.get_mut(&node) {
                        entry.cycle = true;
                    }
                } else if let Some(entry) = reached.get_mut(&next) {
                    if entry.parent.map(|(_, existing)| existing) != Some(edge) {
                        entry.alternatives += 1;
                    }
                }
                continue;
            }
            if visited >= budget {
                truncated = Some("BUDGET_CUTOFF".to_string());
                break;
            }
            visited += 1;
            reached.insert(
                next,
                Reached {
                    distance: distance + 1,
                    parent: Some((node, edge)),
                    alternatives: 0,
                    cycle: false,
                },
            );
            queue.push_back((next, distance + 1, start));
        }
        if truncated.is_some() {
            break;
        }
    }
    Walk {
        reached,
        truncated,
        visited,
    }
}

/** A node's location on a side
 * Input
    - graph: &Graph - graph
    - node: usize - node
    - side: &str - base or candidate
 * Output
    - Option<Location>
*/
fn node_location(graph: &Graph, node: usize, side: &str) -> Option<Location> {
    let found = &graph.nodes[node];
    found.path.as_ref().map(|path| Location {
        side: side.into(),
        path: path.clone(),
        start_line: found.start_line,
        end_line: found.end_line,
        qualified: (found.kind != "module").then(|| found.label.clone()),
    })
}

/** The short display name of a node (a method without its class when unambiguous)
 * Input
    - label: &str - qualified name or resource label
 * Output
    - String
*/
fn short(label: &str) -> String {
    label.to_string()
}

/** The context the finding builder needs
 * Fields
    - book: Book - evidence
    - deadline: Instant - analysis deadline
    - request: &Request - the request
*/
struct Context<'a> {
    book: Book,
    deadline: Instant,
    request: &'a Request,
}

/** Rebuild the shortest path from a start to a reached node, as steps in reading order
 * (the start first)
 * Input
    - graph: &Graph - graph
    - walk: &Walk - the walk
    - node: usize - the reached node
    - side: &str - base or candidate
 * Output
    - (Vec<Step>, Vec<usize>, Certainty) - steps, the edges used, the weakest certainty
*/
fn path_of(
    graph: &Graph,
    walk: &Walk,
    node: usize,
    side: &str,
) -> (Vec<Step>, Vec<usize>, Certainty) {
    let mut nodes = vec![node];
    let mut edges = Vec::new();
    let mut cursor = node;
    while let Some((previous, edge)) = walk.reached.get(&cursor).and_then(|entry| entry.parent) {
        nodes.push(previous);
        edges.push(edge);
        cursor = previous;
    }
    nodes.reverse();
    edges.reverse();
    let mut certainty = Certainty::Declared;
    let mut steps = Vec::new();
    for (index, current) in nodes.iter().enumerate() {
        let relation = edges.get(index).map(|edge| {
            let found = &graph.edges[*edge];
            certainty = certainty.max(found.certainty);
            // Read in the walk's order: "A <- calls - B" reads as "is called by"
            let forward = found.from == *current;
            match (found.relation, forward) {
                (Relation::Calls, true) => "calls".to_string(),
                (Relation::Calls, false) => "is called by".to_string(),
                (Relation::Renders, true) => "renders".to_string(),
                (Relation::Renders, false) => "is rendered by".to_string(),
                (Relation::Handles, true) => "is handled by".to_string(),
                (Relation::Handles, false) => "handles route".to_string(),
                (Relation::Reads, true) => "reads".to_string(),
                (Relation::Reads, false) => "is read by".to_string(),
                (Relation::Writes, true) => "writes".to_string(),
                (Relation::Writes, false) => "is written by".to_string(),
                (Relation::Queries, true) => "queries".to_string(),
                (Relation::Updates, true) => "changes".to_string(),
                (Relation::Produces, true) => "emits".to_string(),
                (Relation::Produces, false) => "is emitted by".to_string(),
                (Relation::Consumes, true) => "consumes".to_string(),
                (Relation::Consumes, false) => "is consumed by".to_string(),
                (relation, _) => relation.verb().to_string(),
            }
        });
        let location = edges.get(index).map(|edge| {
            let found = &graph.edges[*edge];
            Location {
                side: side.into(),
                path: found.path.clone(),
                start_line: found.line,
                end_line: found.line,
                qualified: None,
            }
        });
        steps.push(Step {
            entity: graph.nodes[*current].label.clone(),
            relation: relation.unwrap_or_default(),
            location: location.or_else(|| node_location(graph, *current, side)),
        });
    }
    (steps, edges, certainty)
}

/** The stable id of a finding
 * Input
    - group: &str - group
    - entity: &str - entity or resource
    - start: &str - the changed entity it is reached from
 * Output
    - String
*/
fn finding_id(group: &str, entity: &str, start: &str) -> String {
    format!(
        "f-{}",
        &digest(
            "impact/finding/v1",
            &[group.as_bytes(), entity.as_bytes(), start.as_bytes()]
        )[..12]
    )
}

/** Severity order (lower first) */
fn severity_rank(severity: &str) -> usize {
    match severity {
        "breaking" => 0,
        "protected" => 1,
        "mutation" => 2,
        "interface" => 3,
        "behavior" => 4,
        _ => 5,
    }
}

/** Sort findings: severity, then distance, then declared before inferred, then stable id
 * Input
    - findings: &mut [Finding] - findings
 * Output
    - None
*/
pub(crate) fn rank(findings: &mut [Finding]) {
    findings.sort_by(|left, right| {
        severity_rank(&left.severity)
            .cmp(&severity_rank(&right.severity))
            .then(left.distance.cmp(&right.distance))
            .then((left.certainty != "declared").cmp(&(right.certainty != "declared")))
            .then(left.id.cmp(&right.id))
    });
}

/** The kinds of change that alter what a caller receives or must pass */
fn behavior_changed(changed: &Changed) -> bool {
    changed
        .details
        .iter()
        .any(|detail| !matches!(detail.kind.as_str(), "formatting" | "moved" | "literal"))
}

/** Run an analysis
 * Input
    - workspace: &Workspace - repository
    - request: &Request - what and for whom
 * Output
    - Result<Report, String>
*/
pub(crate) fn analyze(workspace: &Workspace, request: &Request) -> Result<Report, String> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(request.time_budget_ms);
    let pinned = pin(workspace, &request.target)?;
    let rules = rules(workspace);
    let viewer = if request.agent {
        format!("agent:{}", request.mode)
    } else {
        "person".to_string()
    };
    let target_key = match &request.target {
        Target::At { path, line } => format!("at:{path}:{line}"),
        Target::Patch { file, .. } => format!("patch:{}", file.display()),
        other => format!("{other:?}").chars().take(16).collect(),
    };
    let key = store::cache_key(&[
        SCHEMA,
        ENGINE_VERSION,
        extract::ANALYZER_VERSION,
        GRAPH_VERSION,
        pinned.kind,
        &target_key,
        &pinned.base.side.revision,
        &pinned.base.side.tree,
        &pinned.candidate.side.revision,
        &pinned.candidate.side.tree,
        &viewer,
        &rules.policy_digest,
        &format!(
            "{}:{}:{}",
            request.hops, request.node_budget, request.time_budget_ms
        ),
        request.task.as_deref().unwrap_or(""),
    ]);
    if request.use_cache {
        if let Some(mut cached) = store::cached(workspace, &key) {
            cached.cache = "hit".into();
            cached.requested_at = request.requested_at;
            cached.elapsed_ms = started.elapsed().as_millis();
            return Ok(cached);
        }
    }
    let cache = index::cache_directory(workspace);
    let base_index = index::from_texts(
        &pinned.base.side.revision,
        pinned.base.texts.clone(),
        cache.as_deref(),
        Some(deadline),
    );
    let candidate_index = index::from_texts(
        &pinned.candidate.side.revision,
        pinned.candidate.texts.clone(),
        cache.as_deref(),
        Some(deadline),
    );
    let sql = |snapshot: &Snapshot| {
        snapshot
            .texts
            .iter()
            .filter(|(path, _)| path.to_ascii_lowercase().ends_with(".sql"))
            .map(|(path, text)| (path.clone(), text.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let base_graph = graph::build(&base_index, &sql(&pinned.base));
    let candidate_graph = graph::build(&candidate_index, &sql(&pinned.candidate));
    let mut context = Context {
        book: Book::default(),
        deadline,
        request,
    };
    let delta = match &request.target {
        Target::At { path, line } => {
            hypothetical(&mut context.book, &candidate_index, path, *line)?
        }
        _ => delta::compare(
            &mut context.book,
            &pinned.changes,
            (&base_index, &base_graph),
            (&candidate_index, &candidate_graph),
        ),
    };
    let hypothetical_query = matches!(request.target, Target::At { .. });
    let mut report = build(
        &mut context,
        &rules,
        &pinned,
        (&base_index, &base_graph),
        (&candidate_index, &candidate_graph),
        &delta,
        hypothetical_query,
    );
    report.id = format!("ir-{}", &key[..16]);
    report.requested_at = request.requested_at;
    report.subject.viewer = viewer;
    report.subject.policy_digest = rules.policy_digest.clone();
    report.elapsed_ms = started.elapsed().as_millis();
    report.cache = "miss".into();
    if request.use_cache {
        store::save_cached(workspace, &key, &report);
    }
    Ok(report)
}

/** A symbol query without a patch: the entity at a line, as the only "changed" entry, labeled
 * hypothetical
 * Input
    - book: &mut Book - evidence
    - index: &Index - the code as it is
    - path: &str - file
    - line: usize - line
 * Output
    - Result<Delta, String>
    - Error "NO_ENTITY_AT: ..." when no entity holds the line
*/
fn hypothetical(book: &mut Book, index: &Index, path: &str, line: usize) -> Result<Delta, String> {
    let entity = index
        .at(path, line)
        .into_iter()
        .find(|entity| entity.kind != EntityKind::Object)
        .ok_or_else(|| format!("NO_ENTITY_AT: no function, method, field, endpoint, or query of an analyzed language holds {path}:{line}"))?;
    let position = index
        .entities
        .iter()
        .position(|candidate| candidate.key() == entity.key())
        .unwrap_or(0);
    let evidence = book.add(
        "fact",
        format!("{} as written (no patch)", entity.qualified),
        Some(location("candidate", entity)),
        None,
    );
    Ok(Delta {
        touched: vec![Touched {
            changed: Changed {
                id: format!(
                    "c-{}",
                    &digest("impact/changed/v1", &[entity.key().as_bytes()])[..12]
                ),
                kind: entity.kind.name().into(),
                qualified: entity.qualified.clone(),
                name: entity.name.clone(),
                change: "hypothetical".into(),
                old: None,
                new: Some(location("candidate", entity)),
                public: false,
                signature: entity.signature.clone(),
                details: vec![Detail {
                    kind: "hypothetical".into(),
                    before: None,
                    after: None,
                    evidence: vec![evidence],
                }],
            },
            old: None,
            new: Some(position),
        }],
        ..Delta::default()
    })
}

/** Assemble the report from the delta and both graphs
 * Input
    - context: &mut Context - evidence, deadline, request
    - rules: &Rules - the signed state (when it verifies)
    - pinned: &Pinned - both sides
    - base: (&Index, &Graph) - base side
    - candidate: (&Index, &Graph) - candidate side
    - delta: &Delta - changed entities
    - hypothetical_query: bool - a symbol query without a patch
 * Output
    - Report
*/
#[allow(clippy::too_many_lines)]
fn build(
    context: &mut Context,
    rules: &Rules,
    pinned: &Pinned,
    base: (&Index, &Graph),
    candidate: (&Index, &Graph),
    delta: &Delta,
    hypothetical_query: bool,
) -> Report {
    let request = context.request;
    let mut upstream: Vec<Finding> = Vec::new();
    let mut downstream: Vec<Finding> = Vec::new();
    let mut contracts: Vec<Finding> = Vec::new();
    let mut gaps: Vec<Gap> = Vec::new();
    let mut visited = 0;
    let mut truncated = None;
    let mut relevant_nodes: BTreeSet<(bool, usize)> = BTreeSet::new();
    let mut direct_callers: Vec<(usize, String)> = Vec::new();
    let mut reached_tables = BTreeSet::new();
    let mut reached_events = BTreeSet::new();
    for touched in &delta.touched {
        let changed = &touched.changed;
        if matches!(changed.change.as_str(), "formatting" | "moved") {
            continue;
        }
        let new_entity = touched.new.map(|position| &candidate.0.entities[position]);
        let old_entity = touched.old.map(|position| &base.0.entities[position]);
        let start_new = new_entity.and_then(|entity| candidate.1.find(&entity.key()));
        let start_old = old_entity.and_then(|entity| base.1.find(&entity.key()));
        if let Some(node) = start_new {
            relevant_nodes.insert((true, node));
        }
        if let Some(node) = start_old {
            relevant_nodes.insert((false, node));
        }
        let interface_changed = changed.details.iter().any(|detail| {
            matches!(
                detail.kind.as_str(),
                "parameter_removed"
                    | "parameter_added"
                    | "signature"
                    | "renamed"
                    | "removed"
                    | "route"
            )
        });
        let removed_params = changed
            .details
            .iter()
            .filter(|detail| detail.kind == "parameter_removed")
            .count();
        // Introduced field relations, for the data walk
        let mut introduced = BTreeSet::new();
        if let (Some(entity), Some(node)) = (new_entity, start_new) {
            for detail in &changed.details {
                let (relation, value) = match detail.kind.as_str() {
                    "field_substitution" | "reads_added" => (Relation::Reads, detail.after.clone()),
                    "writes_added" => (Relation::Writes, detail.after.clone()),
                    _ => continue,
                };
                let Some(value) = value else { continue };
                for edge in &candidate.1.outgoing[node] {
                    let found = &candidate.1.edges[*edge];
                    if found.relation == relation
                        && found.line > 0
                        && entity
                            .facts
                            .iter()
                            .any(|fact| fact.value == value && fact.span.start_line == found.line)
                    {
                        introduced.insert((found.to, relation));
                    }
                }
            }
        }
        // Upstream: the candidate graph, and the base graph for what the change removed or whose
        // interface it changed (a deleted or renamed dependency is still found there)
        let mut sides = Vec::new();
        if let Some(node) = start_new {
            sides.push((true, node));
        }
        if let Some(node) = start_old {
            if new_entity.is_none() || interface_changed {
                sides.push((false, node));
            }
        }
        let mut seen_upstream = BTreeSet::new();
        for (is_candidate, start) in sides {
            let (graph, index, side) = if is_candidate {
                (candidate.1, candidate.0, "candidate")
            } else {
                (base.1, base.0, "base")
            };
            let walked = walk(
                graph,
                &[start],
                Way::Up,
                &BTreeSet::new(),
                request.hops,
                request.node_budget,
                context.deadline,
            );
            visited += walked.visited;
            if walked.truncated.is_some() {
                truncated = walked.truncated.clone();
            }
            for (node, entry) in &walked.reached {
                relevant_nodes.insert((is_candidate, *node));
                let label = graph.nodes[*node].label.clone();
                if !seen_upstream.insert(label.clone()) {
                    continue;
                }
                let (steps, edges, certainty) = path_of(graph, &walked, *node, side);
                let first_edge = edges.last().map(|edge| &graph.edges[*edge]);
                let relation_word = first_edge
                    .map(|edge| edge.relation)
                    .unwrap_or(Relation::Calls);
                let mut evidence = Vec::new();
                for edge in &edges {
                    let found = &graph.edges[*edge];
                    evidence.push(context.book.add(
                        "fact",
                        format!(
                            "{} {} {}",
                            graph.nodes[found.from].label,
                            found.relation.verb(),
                            graph.nodes[found.to].label
                        ),
                        Some(Location {
                            side: side.into(),
                            path: found.path.clone(),
                            start_line: found.line,
                            end_line: found.line,
                            qualified: None,
                        }),
                        None,
                    ));
                }
                // Does the caller still exist, unchanged, in the candidate?
                let caller_entity = graph.nodes[*node]
                    .entity
                    .map(|position| &index.entities[position]);
                let in_candidate = caller_entity.and_then(|entity| {
                    candidate.0.entities.iter().find(|other| {
                        other.kind == entity.kind
                            && other.qualified == entity.qualified
                            && other.path == entity.path
                    })
                });
                let caller_changed = caller_entity.is_some_and(|entity| {
                    delta.touched.iter().any(|other| {
                        other.changed.qualified == entity.qualified
                            && other
                                .changed
                                .new
                                .as_ref()
                                .or(other.changed.old.as_ref())
                                .is_some_and(|location| location.path == entity.path)
                    })
                });
                let mut severity = if entry.distance == 1 {
                    "behavior"
                } else {
                    "secondary"
                };
                let mut reason = if entry.distance == 1 {
                    format!("{} {} {}, whose behavior changed; reachability alone does not prove it breaks", label, relation_word.verb(), changed.name)
                } else {
                    format!(
                        "reaches {} through {} hop(s); a secondary effect at most",
                        changed.name, entry.distance
                    )
                };
                let mut gaps_here = Vec::new();
                if entry.distance == 1 && interface_changed {
                    severity = "interface";
                    reason = format!(
                        "{} uses {}, whose interface changed; it must be checked",
                        label, changed.name
                    );
                    if removed_params > 0 {
                        if let (Some(edge), Some(current)) = (first_edge, in_candidate) {
                            let text = candidate
                                .0
                                .texts
                                .get(&current.path)
                                .cloned()
                                .unwrap_or_default();
                            let old_count = old_entity.map_or(0, |entity| entity.params.len());
                            let new_count = new_entity.map_or(0, |entity| entity.params.len());
                            let call_line = current
                                .facts
                                .iter()
                                .find(|fact| {
                                    fact.kind == "calls"
                                        && fact.value.rsplit('.').next()
                                            == Some(changed.name.as_str())
                                })
                                .map_or(edge.line, |fact| fact.span.start_line);
                            match Graph::arguments_at(&text, call_line, &changed.name) {
                                Some(count) if count > new_count && !caller_changed => {
                                    severity = "breaking";
                                    reason = format!("{} still passes {count} argument(s); {} now takes {new_count} (it took {old_count})", label, changed.name);
                                    evidence.push(context.book.add(
                                        "fact",
                                        format!(
                                            "{label} passes {count} argument(s) to {}",
                                            changed.name
                                        ),
                                        Some(Location {
                                            side: "candidate".into(),
                                            path: current.path.clone(),
                                            start_line: call_line,
                                            end_line: call_line,
                                            qualified: Some(current.qualified.clone()),
                                        }),
                                        None,
                                    ));
                                }
                                Some(_) => {}
                                None => gaps_here.push(
                                    "the call site's arguments could not be counted".to_string(),
                                ),
                            }
                        }
                    }
                }
                if certainty == Certainty::Inferred {
                    gaps_here.push(format!(
                        "resolved by name only{}",
                        first_edge
                            .filter(|edge| edge.alternatives > 0)
                            .map(|edge| format!(" ({} other candidate(s))", edge.alternatives))
                            .unwrap_or_default()
                    ));
                }
                if entry.cycle {
                    gaps_here.push("part of a call cycle (collapsed)".to_string());
                }
                if entry.distance == 1 && graph.nodes[*node].entity.is_some() {
                    direct_callers.push((*node, label.clone()));
                }
                let finding = Finding {
                    id: finding_id("callers", &label, &changed.qualified),
                    group: "callers".into(),
                    relation: match entry.distance {
                        1 => format!("{} {} {}", label, relation_word.verb(), changed.name),
                        _ => format!(
                            "{} reaches {} through {}",
                            label,
                            changed.name,
                            steps
                                .iter()
                                .skip(1)
                                .take(steps.len().saturating_sub(2))
                                .map(|step| step.entity.clone())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    },
                    direction: "upstream".into(),
                    distance: entry.distance,
                    entity: label.clone(),
                    kind: graph.nodes[*node].kind.clone(),
                    certainty: certainty.word().into(),
                    severity: severity.into(),
                    severity_reason: reason,
                    location: node_location(graph, *node, side),
                    path: steps.into_iter().rev().collect(),
                    alternatives: entry.alternatives,
                    old: (!is_candidate)
                        .then(|| node_location(graph, *node, "base"))
                        .flatten(),
                    new: in_candidate.map(|entity| location("candidate", entity)),
                    evidence,
                    gaps: gaps_here,
                };
                upstream.push(finding);
            }
        }
        // Downstream: the candidate graph (what the new code depends on and affects)
        if let Some(start) = start_new {
            let walked = walk(
                candidate.1,
                &[start],
                Way::Down,
                &introduced,
                request.hops,
                request.node_budget,
                context.deadline,
            );
            visited += walked.visited;
            if walked.truncated.is_some() {
                truncated = walked.truncated.clone();
            }
            let added_values = changed
                .details
                .iter()
                .filter(|detail| {
                    matches!(
                        detail.kind.as_str(),
                        "field_substitution" | "reads_added" | "writes_added" | "calls_added"
                    )
                })
                .filter_map(|detail| detail.after.clone())
                .collect::<BTreeSet<_>>();
            for (node, entry) in &walked.reached {
                relevant_nodes.insert((true, *node));
                let found = &candidate.1.nodes[*node];
                if found.kind == "table" {
                    reached_tables.insert(*node);
                }
                if found.kind == "event" {
                    reached_events.insert(*node);
                }
                let (steps, edges, certainty) = path_of(candidate.1, &walked, *node, "candidate");
                let last_edge = edges.last().map(|edge| &candidate.1.edges[*edge]);
                let Some(edge) = last_edge else { continue };
                let label = found.label.clone();
                let first = edges.first().map(|edge| &candidate.1.edges[*edge]);
                let introduced_here = first.is_some_and(|first| {
                    let value_line = first.line;
                    new_entity.is_some_and(|entity| {
                        entity.facts.iter().any(|fact| {
                            fact.span.start_line == value_line && added_values.contains(&fact.value)
                        })
                    })
                });
                let (severity, reason, relation) = match (edge.relation, entry.distance) {
                    (Relation::Writes, 1) => (
                        "mutation",
                        format!("{} writes {label}", changed.name),
                        format!("{} writes {label}", changed.name),
                    ),
                    (Relation::Updates, _) => (
                        "mutation",
                        format!("changes {label}"),
                        format!(
                            "{} changes {label}",
                            steps
                                .get(steps.len().saturating_sub(2))
                                .map_or(String::new(), |step| step.entity.clone())
                        ),
                    ),
                    (Relation::Writes, _) => (
                        "behavior",
                        format!(
                            "{} writes the field {} now reads, so it now influences the result",
                            graph_label(candidate.1, edge.from),
                            changed.name
                        ),
                        format!(
                            "{} writes {}, which {} now reads",
                            graph_label(candidate.1, edge.from),
                            graph_label(candidate.1, edge.to),
                            changed.name
                        ),
                    ),
                    (Relation::Reads, _) if entry.distance >= 2 => (
                        "behavior",
                        format!("reads the field {} now writes", changed.name),
                        format!(
                            "{} reads {}, which {} now writes",
                            graph_label(candidate.1, edge.from),
                            graph_label(candidate.1, edge.to),
                            changed.name
                        ),
                    ),
                    (Relation::Reads, _) => {
                        if introduced_here {
                            (
                                "behavior",
                                format!("a new data dependency of {}", changed.name),
                                format!("{} now reads {label}", changed.name),
                            )
                        } else {
                            (
                                "secondary",
                                "an unchanged dependency on the path".to_string(),
                                format!("{} still reads {label} (unchanged)", changed.name),
                            )
                        }
                    }
                    (Relation::Consumes, _) => (
                        "behavior",
                        format!("consumes an event {} emits", changed.name),
                        format!("{} consumes {}", label, graph_label(candidate.1, edge.to)),
                    ),
                    (Relation::Produces, _) => (
                        "behavior",
                        "an event the changed code emits".to_string(),
                        format!("{} emits {label}", graph_label(candidate.1, edge.from)),
                    ),
                    (relation, 1) => {
                        if introduced_here {
                            (
                                "behavior",
                                format!("a dependency {} introduced", changed.name),
                                format!("{} now {} {label}", changed.name, relation.verb()),
                            )
                        } else {
                            (
                                "secondary",
                                "an unchanged dependency".to_string(),
                                format!("{} {} {label} (unchanged)", changed.name, relation.verb()),
                            )
                        }
                    }
                    (relation, _) => (
                        "secondary",
                        format!("{} hops from the change", entry.distance),
                        format!(
                            "{} {} {label}",
                            graph_label(candidate.1, edge.from),
                            relation.verb()
                        ),
                    ),
                };
                let mut evidence = Vec::new();
                for edge in &edges {
                    let found = &candidate.1.edges[*edge];
                    evidence.push(context.book.add(
                        "fact",
                        format!(
                            "{} {} {}",
                            graph_label(candidate.1, found.from),
                            found.relation.verb(),
                            graph_label(candidate.1, found.to)
                        ),
                        Some(Location {
                            side: "candidate".into(),
                            path: found.path.clone(),
                            start_line: found.line,
                            end_line: found.line,
                            qualified: None,
                        }),
                        None,
                    ));
                }
                let mut gaps_here = Vec::new();
                if certainty == Certainty::Inferred {
                    gaps_here.push("resolved by name only".to_string());
                }
                if entry.cycle {
                    gaps_here.push("part of a cycle (collapsed)".to_string());
                }
                downstream.push(Finding {
                    id: finding_id("effects", &label, &changed.qualified),
                    group: "effects".into(),
                    relation,
                    direction: "downstream".into(),
                    distance: entry.distance,
                    entity: label,
                    kind: found.kind.clone(),
                    certainty: certainty.word().into(),
                    severity: severity.into(),
                    severity_reason: reason,
                    location: node_location(candidate.1, *node, "candidate"),
                    path: steps,
                    alternatives: entry.alternatives,
                    old: None,
                    new: node_location(candidate.1, *node, "candidate"),
                    evidence,
                    gaps: gaps_here,
                });
            }
        }
        // A removed write or call is an effect too, read from the base side
        for detail in changed
            .details
            .iter()
            .filter(|detail| detail.kind == "writes_removed")
        {
            let value = detail.before.clone().unwrap_or_default();
            downstream.push(Finding {
                id: finding_id(
                    "effects",
                    &format!("no longer writes {value}"),
                    &changed.qualified,
                ),
                group: "effects".into(),
                relation: format!("{} no longer writes {value}", changed.name),
                direction: "downstream".into(),
                distance: 1,
                entity: value.clone(),
                kind: "field".into(),
                certainty: "declared".into(),
                severity: "mutation".into(),
                severity_reason: "a write the base performed is gone".into(),
                location: changed.old.clone(),
                path: Vec::new(),
                alternatives: 0,
                old: changed.old.clone(),
                new: None,
                evidence: detail.evidence.clone(),
                gaps: Vec::new(),
            });
        }
        // A rename whose old name is still referenced in the candidate: the binding is unresolved
        if changed.change == "renamed" || changed.change == "removed" {
            let old_name = old_entity
                .map(|entity| entity.name.clone())
                .unwrap_or_default();
            let still = candidate
                .0
                .references
                .iter()
                .filter(|(name, span)| {
                    *name == old_name
                        && !candidate.0.entities.iter().any(|entity| {
                            entity.name == old_name
                                && entity.path == span.path
                                && entity.start_line == span.start_line
                        })
                })
                .map(|(_, span)| span.clone())
                .collect::<Vec<_>>();
            let defined = candidate.0.entities.iter().any(|entity| {
                entity.name == old_name
                    && matches!(entity.kind, EntityKind::Function | EntityKind::Method)
            });
            if !still.is_empty() && !defined {
                for span in still {
                    gaps.push(Gap {
                        code: if changed.change == "renamed" { "UNRESOLVED_RENAME" } else { "UNRESOLVED_REFERENCE" }.into(),
                        message: format!("{}:{} still names {old_name}, which {}; the binding cannot be resolved", span.path, span.start_line, if changed.change == "renamed" { format!("was renamed to {}", changed.name) } else { "was removed".to_string() }),
                        location: Some(Location { side: "candidate".into(), path: span.path.clone(), start_line: span.start_line, end_line: span.end_line, qualified: None }),
                        relevant: true,
                    });
                }
            }
        }
    }
    // Contracts and tests: protected selections, reviewed anchors, flow contracts, Flow tests
    let mut tests: Vec<Test> = Vec::new();
    let mut anchors_bound = BTreeSet::new();
    let mut flows = BTreeSet::new();
    let mut zones = BTreeSet::new();
    let changed_files = delta
        .touched
        .iter()
        .filter_map(|touched| {
            touched
                .changed
                .new
                .as_ref()
                .or(touched.changed.old.as_ref())
                .map(|location| location.path.clone())
        })
        .chain(delta.top_level.iter().map(|(path, _)| path.clone()))
        .collect::<BTreeSet<_>>();
    if let Some(boundary) = &rules.boundary {
        // Covering entities are named "zone:ID" and "flow:ID"; a flow's own include globs count too
        let governance = crate::governance::zones::load(&boundary.workspace).ok();
        for path in &changed_files {
            if let Some(limit) = boundary.enforcement.limits.get(path) {
                for entity in &limit.entities {
                    if let Some(flow) = entity.strip_prefix("flow:") {
                        flows.insert(flow.to_string());
                    } else {
                        zones.insert(entity.strip_prefix("zone:").unwrap_or(entity).to_string());
                    }
                }
            }
            for flow in governance
                .iter()
                .flat_map(|governance| governance.flows.iter())
            {
                if flow
                    .include
                    .iter()
                    .any(|pattern| crate::platform::glob::matches(pattern, path))
                {
                    flows.insert(flow.id.clone());
                }
            }
        }
    }
    if let Some(state) = &rules.state {
        // Protected and target selections over changed lines
        for touched in &delta.touched {
            let Some(at) = touched
                .changed
                .new
                .as_ref()
                .or(touched.changed.old.as_ref())
            else {
                continue;
            };
            for record in state
                .registry
                .selections
                .iter()
                .filter(|record| record.status == crate::selection::registry::Status::Active)
            {
                let span = &record.current.span;
                if span.path == at.path
                    && span.start_line <= at.end_line
                    && span.end_line >= at.start_line
                {
                    let protect =
                        record.operation == crate::selection::registry::Operation::Preserve;
                    let evidence = context.book.add(
                        "selection",
                        format!(
                            "selection {} covers {}",
                            record.id, touched.changed.qualified
                        ),
                        Some(Location {
                            side: at.side.clone(),
                            path: span.path.clone(),
                            start_line: span.start_line,
                            end_line: span.end_line,
                            qualified: None,
                        }),
                        Some(format!("selection:{}", record.id)),
                    );
                    contracts.push(Finding {
                        id: finding_id("contracts", &format!("selection:{}", record.id), &touched.changed.qualified),
                        group: "contracts".into(),
                        relation: format!("{} {} selection {}", touched.changed.qualified, if protect { "lies in protected" } else { "lies in target" }, record.id),
                        direction: "lateral".into(),
                        distance: 0,
                        entity: format!("selection {}", record.id),
                        kind: "selection".into(),
                        certainty: "declared".into(),
                        severity: if protect { "protected" } else { "interface" }.into(),
                        severity_reason: if protect { "a person marked this code to stay as it was; the guard decides any change".into() } else { "a target selection requires this code to change".into() },
                        location: Some(Location { side: at.side.clone(), path: span.path.clone(), start_line: span.start_line, end_line: span.end_line, qualified: None }),
                        path: Vec::new(),
                        alternatives: 0,
                        old: None,
                        new: None,
                        evidence: vec![evidence],
                        gaps: Vec::new(),
                    });
                }
            }
        }
        // Reviewed anchors bound to a changed entity: what their reviewed facts cite and no longer
        // holds, and the tests they link
        if let Ok(book) = crate::anchor::model::Book::of(state) {
            for anchor in book.ordered() {
                let Some(version) = anchor.current() else {
                    continue;
                };
                if anchor.retired.is_some() {
                    continue;
                }
                for touched in &delta.touched {
                    let matches = |location: &Option<Location>| {
                        location.as_ref().is_some_and(|location| {
                            location.path == version.binding.locator.path
                                && location.qualified.as_deref()
                                    == Some(version.binding.qualified.as_str())
                        })
                    };
                    let renamed_from = touched.changed.details.iter().any(|detail| {
                        detail.kind == "renamed"
                            && detail.before.as_deref() == Some(version.binding.qualified.as_str())
                    });
                    if !(matches(&touched.changed.old)
                        || matches(&touched.changed.new)
                        || renamed_from
                        || (touched.changed.qualified == version.binding.qualified
                            && touched.changed.old.as_ref().is_some_and(|location| {
                                location.path == version.binding.locator.path
                            })))
                    {
                        continue;
                    }
                    anchors_bound.insert(anchor.anchor_id.clone());
                    let reference = format!("anchor:{} v{}", anchor.anchor_id, version.version);
                    let rule_evidence = context.book.add(
                        "rule",
                        format!(
                            "reviewed rule \u{201c}{}\u{201d} ({} v{})",
                            version.intent.title, anchor.anchor_id, version.version
                        ),
                        touched.changed.new.clone().or(touched.changed.old.clone()),
                        Some(reference.clone()),
                    );
                    let current = touched.new.map(|position| &candidate.0.entities[position]);
                    let cited_gone = version
                        .facts
                        .iter()
                        .filter(|fact| {
                            matches!(fact.kind.as_str(), "reads" | "writes" | "calls" | "param")
                        })
                        .filter(|fact| {
                            !current.is_some_and(|entity| {
                                entity
                                    .facts
                                    .iter()
                                    .any(|now| now.kind == fact.kind && now.value == fact.value)
                                    || (fact.kind == "param" && entity.params.contains(&fact.value))
                            })
                        })
                        .map(|fact| format!("{} {}", fact.kind, fact.value))
                        .collect::<Vec<_>>();
                    if touched.changed.change == "hypothetical" {
                        contracts.push(Finding {
                            id: finding_id("contracts", &reference, &touched.changed.qualified),
                            group: "contracts".into(),
                            relation: format!(
                                "reviewed rule \u{201c}{}\u{201d} ({}) governs {}",
                                version.intent.title, anchor.anchor_id, touched.changed.name
                            ),
                            direction: "lateral".into(),
                            distance: 0,
                            entity: format!("anchor {}", anchor.anchor_id),
                            kind: "anchor".into(),
                            certainty: "declared".into(),
                            severity: "protected".into(),
                            severity_reason: "a reviewed meaning is bound to this code".into(),
                            location: touched.changed.new.clone(),
                            path: Vec::new(),
                            alternatives: 0,
                            old: None,
                            new: None,
                            evidence: vec![rule_evidence.clone()],
                            gaps: Vec::new(),
                        });
                    } else if !cited_gone.is_empty() || behavior_changed(&touched.changed) {
                        contracts.push(Finding {
                            id: finding_id("contracts", &reference, &touched.changed.qualified),
                            group: "contracts".into(),
                            relation: if cited_gone.is_empty() {
                                format!("reviewed rule \u{201c}{}\u{201d} ({}) is bound to the changed {}", version.intent.title, anchor.anchor_id, touched.changed.name)
                            } else {
                                format!("reviewed rule \u{201c}{}\u{201d} ({}) cites {}, which no longer holds", version.intent.title, anchor.anchor_id, cited_gone.join(", "))
                            },
                            direction: "lateral".into(),
                            distance: 0,
                            entity: format!("anchor {}", anchor.anchor_id),
                            kind: "anchor".into(),
                            certainty: "declared".into(),
                            severity: "protected".into(),
                            severity_reason: if cited_gone.is_empty() { "the code a reviewed rule describes changed; its review goes stale".into() } else { "a fact the reviewed rule was approved with changed".into() },
                            location: touched.changed.new.clone().or(touched.changed.old.clone()),
                            path: Vec::new(),
                            alternatives: 0,
                            old: touched.changed.old.clone(),
                            new: touched.changed.new.clone(),
                            evidence: vec![rule_evidence.clone()],
                            gaps: Vec::new(),
                        });
                    }
                    for name in &version.intent.tests {
                        if let Some(test) = candidate.0.test_named(name) {
                            let evidence = context.book.add(
                                "test",
                                format!("test {name}"),
                                Some(location("candidate", test)),
                                Some(reference.clone()),
                            );
                            tests.push(Test {
                                id: format!(
                                    "t-{}",
                                    &digest("impact/test/v1", &[name.as_bytes()])[..12]
                                ),
                                name: name.clone(),
                                location: Some(location("candidate", test)),
                                source: "linked".into(),
                                reason: format!(
                                    "named by reviewed rule \u{201c}{}\u{201d} ({})",
                                    version.intent.title, anchor.anchor_id
                                ),
                                state: "suggested".into(),
                                runner: None,
                                evidence: vec![evidence, rule_evidence.clone()],
                            });
                        } else {
                            gaps.push(Gap {
                                code: "LINKED_TEST_MISSING".into(),
                                message: format!("reviewed rule {} names test {name}, which no analyzed test file declares", anchor.anchor_id),
                                location: None,
                                relevant: true,
                            });
                        }
                    }
                    if let Some(flow) = &version.intent.flow {
                        flows.insert(flow.clone());
                    }
                }
            }
        }
        // Flow contracts whose scope holds a changed file
        if let Ok(store) = crate::contract::store::Store::of(state) {
            for version in store.active() {
                let contract = &version.contract;
                for path in &changed_files {
                    if !contract
                        .scope
                        .iter()
                        .any(|glob| crate::platform::glob::matches(glob, path))
                    {
                        continue;
                    }
                    let reference = format!("contract:{} v{}", contract.name, version.version);
                    let named = delta.touched.iter().any(|touched| {
                        contract.protect.name == touched.changed.name
                            || touched.changed.name
                                == contract.protect.name.rsplit('.').next().unwrap_or_default()
                    });
                    let evidence = context.book.add(
                        "rule",
                        format!(
                            "flow contract {} v{} (flow {}) covers {path}",
                            contract.name, version.version, contract.flow
                        ),
                        None,
                        Some(reference.clone()),
                    );
                    contracts.push(Finding {
                        id: finding_id("contracts", &reference, path),
                        group: "contracts".into(),
                        relation: if named { format!("{path} holds the operation flow contract {} protects", contract.name) } else { format!("{path} is in the scope of flow contract {}", contract.name) },
                        direction: "lateral".into(),
                        distance: 0,
                        entity: format!("contract {}", contract.name),
                        kind: "contract".into(),
                        certainty: "declared".into(),
                        severity: if named { "protected" } else { "interface" }.into(),
                        severity_reason: format!("its gate decides at '{}'; run 'crane flow contract verify {}' (impact decides nothing)", contract.gate.word(), contract.name),
                        location: None,
                        path: Vec::new(),
                        alternatives: 0,
                        old: None,
                        new: None,
                        evidence: vec![evidence],
                        gaps: Vec::new(),
                    });
                    flows.insert(contract.flow.clone());
                    break;
                }
            }
        }
        // Required Flow tests of the flows the change belongs to, when their file holds a test that
        // references a changed entity or a direct caller
        if let Ok(flow_book) = crate::flow::model::FlowBook::of(state) {
            let names = delta
                .touched
                .iter()
                .map(|touched| touched.changed.name.clone())
                .chain(direct_callers.iter().filter_map(|(node, _)| {
                    candidate.1.nodes[*node]
                        .entity
                        .map(|position| candidate.0.entities[position].name.clone())
                }))
                .collect::<BTreeSet<_>>();
            for (flow_id, knowledge) in &flow_book.flows {
                for approved in &knowledge.tests {
                    let cases = candidate
                        .0
                        .entities
                        .iter()
                        .filter(|entity| {
                            entity.kind == EntityKind::Test && entity.path == approved.path
                        })
                        .filter(|entity| {
                            entity.facts.iter().any(|fact| {
                                fact.kind == "references" && names.contains(&fact.value)
                            })
                        })
                        .collect::<Vec<_>>();
                    if cases.is_empty() && !flows.contains(flow_id) {
                        continue;
                    }
                    for case in cases {
                        let evidence = context.book.add(
                            "test",
                            format!(
                                "test {} in Flow {flow_id}'s approved test {}",
                                case.name, approved.id
                            ),
                            Some(location("candidate", case)),
                            Some(format!("flow:{flow_id} test:{}", approved.id)),
                        );
                        tests.push(Test {
                            id: format!(
                                "t-{}",
                                &digest("impact/test/v1", &[case.name.as_bytes()])[..12]
                            ),
                            name: case.name.clone(),
                            location: Some(location("candidate", case)),
                            source: if approved.required {
                                "required_flow_test"
                            } else {
                                "linked"
                            }
                            .into(),
                            reason: format!(
                                "{} test of Flow {flow_id} ({}) and it references the changed code",
                                if approved.required {
                                    "a required"
                                } else {
                                    "an approved"
                                },
                                approved.id
                            ),
                            state: "suggested".into(),
                            runner: approved.command.as_ref().map(|_| {
                                format!(
                                    "crane flow tests run {flow_id}{}",
                                    if approved.required { " --required" } else { "" }
                                )
                            }),
                            evidence: vec![evidence],
                        });
                    }
                }
            }
        }
    }
    // Tests that reference the changed code or a direct caller, then name-only suggestions
    // Words that suggest a test exercises the change: the changed fields and values weigh most,
    // then the changed entity's name and the other data it reads (receivers are left out)
    let last_segment = |value: &str| value.rsplit('.').next().unwrap_or(value).to_string();
    let mut field_words = BTreeSet::new();
    let mut name_words = BTreeSet::new();
    for touched in &delta.touched {
        name_words.extend(words_of(&touched.changed.name));
        for detail in &touched.changed.details {
            for value in [&detail.before, &detail.after].into_iter().flatten() {
                field_words.extend(words_of(&last_segment(value)));
            }
        }
        if let Some(entity) = touched.new.map(|position| &candidate.0.entities[position]) {
            for fact in entity.facts.iter().filter(|fact| fact.kind == "reads") {
                let parts = fact.value.split('.').skip(1).collect::<Vec<_>>().join(".");
                name_words.extend(words_of(&parts));
            }
        }
    }
    let change_words = field_words
        .union(&name_words)
        .cloned()
        .collect::<BTreeSet<_>>();
    let score = |name: &str| {
        let words = words_of(name);
        3 * words.intersection(&field_words).count() + words.intersection(&name_words).count()
    };
    let mut referencing = Vec::new();
    for touched in &delta.touched {
        if matches!(touched.changed.change.as_str(), "formatting" | "moved") {
            continue;
        }
        let Some(node) = touched
            .new
            .and_then(|position| candidate.1.find(&candidate.0.entities[position].key()))
        else {
            continue;
        };
        for edge in &candidate.1.incoming[node] {
            let found = &candidate.1.edges[*edge];
            if found.relation == Relation::Tests {
                if let Some(position) = candidate.1.nodes[found.from].entity {
                    referencing.push((1, position, touched.changed.name.clone(), found.certainty));
                }
            }
        }
    }
    for (node, label) in &direct_callers {
        if candidate.1.nodes.get(*node).map(|found| &found.label) != Some(label) {
            continue;
        }
        for edge in &candidate.1.incoming[*node] {
            let found = &candidate.1.edges[*edge];
            if found.relation == Relation::Tests {
                if let Some(position) = candidate.1.nodes[found.from].entity {
                    referencing.push((2, position, label.clone(), found.certainty));
                }
            }
        }
    }
    referencing.sort_by(|left, right| {
        let left_name = &candidate.0.entities[left.1].name;
        let right_name = &candidate.0.entities[right.1].name;
        left.0
            .cmp(&right.0)
            .then(score(right_name).cmp(&score(left_name)))
            .then(left_name.cmp(right_name))
    });
    for (distance, position, through, certainty) in referencing {
        let test = &candidate.0.entities[position];
        let evidence = context.book.add(
            "test",
            format!("test {} references {through}", test.name),
            Some(location("candidate", test)),
            None,
        );
        tests.push(Test {
            id: format!(
                "t-{}",
                &digest("impact/test/v1", &[test.name.as_bytes()])[..12]
            ),
            name: test.name.clone(),
            location: Some(location("candidate", test)),
            source: "reference".into(),
            reason: if distance == 1 {
                format!(
                    "calls {through} directly{}",
                    if certainty == Certainty::Inferred {
                        " (matched by name)"
                    } else {
                        ""
                    }
                )
            } else {
                format!("calls {through}, a direct caller")
            },
            state: "suggested".into(),
            runner: None,
            evidence: vec![evidence],
        });
    }
    // Name-only suggestions: a test whose name shares words with the change, nothing more
    let changed_names = delta
        .touched
        .iter()
        .flat_map(|touched| words_of(&touched.changed.name))
        .collect::<BTreeSet<_>>();
    for test in candidate
        .0
        .entities
        .iter()
        .filter(|entity| entity.kind == EntityKind::Test)
    {
        let words = words_of(&test.name);
        let fields = words.intersection(&field_words).count();
        let overlap = words
            .intersection(&change_words)
            .cloned()
            .collect::<Vec<_>>();
        if fields >= 1 && words.intersection(&changed_names).count() >= 1 {
            let evidence = context.book.add(
                "test",
                format!("test {} (name match: {})", test.name, overlap.join(", ")),
                Some(location("candidate", test)),
                None,
            );
            tests.push(Test {
                id: format!(
                    "t-{}",
                    &digest("impact/test/v1", &[test.name.as_bytes()])[..12]
                ),
                name: test.name.clone(),
                location: Some(location("candidate", test)),
                source: "suggestion".into(),
                reason: format!(
                    "its name shares {} with the change; a guess, not a link",
                    overlap.join(", ")
                ),
                state: "suggested".into(),
                runner: None,
                evidence: vec![evidence],
            });
        }
    }
    // Keep each test once, at its strongest source, in source order
    let source_rank = |source: &str| match source {
        "required_flow_test" => 0,
        "observed" => 1,
        "linked" => 2,
        "reference" => 3,
        _ => 4,
    };
    let mut unique: Vec<Test> = Vec::new();
    for test in tests {
        match unique
            .iter_mut()
            .find(|existing| existing.name == test.name)
        {
            Some(existing) if source_rank(&test.source) < source_rank(&existing.source) => {
                let mut evidence = test.evidence.clone();
                evidence.extend(existing.evidence.clone());
                *existing = Test { evidence, ..test };
            }
            Some(existing) => existing.evidence.extend(test.evidence),
            None => unique.push(test),
        }
    }
    for test in &mut unique {
        test.evidence.sort();
        test.evidence.dedup();
    }
    let order = unique
        .iter()
        .map(|test| test.name.clone())
        .collect::<Vec<_>>();
    unique.sort_by(|left, right| {
        source_rank(&left.source)
            .cmp(&source_rank(&right.source))
            .then(
                order
                    .iter()
                    .position(|name| *name == left.name)
                    .cmp(&order.iter().position(|name| *name == right.name)),
            )
    });
    // Gaps on reached nodes, and parse failures in a changed file (its entities may be missing,
    // so the change itself may be unseen)
    for gap in &candidate.1.gaps {
        let relevant = relevant_nodes.contains(&(true, gap.node))
            || (gap.code == "PARSE_INCOMPLETE" && changed_files.contains(&gap.path));
        gaps.push(Gap {
            code: gap.code.clone(),
            message: gap.message.clone(),
            location: Some(Location {
                side: "candidate".into(),
                path: gap.path.clone(),
                start_line: gap.line,
                end_line: gap.line,
                qualified: None,
            }),
            relevant,
        });
    }
    for table in &reached_tables {
        let name = candidate.1.nodes[*table]
            .key
            .trim_start_matches("table:")
            .to_string();
        if !candidate.1.schemas.contains(&name) {
            gaps.push(Gap { code: "MISSING_SCHEMA".into(), message: format!("no analyzed file declares table {name} (CREATE TABLE), so its columns and other users are unknown"), location: None, relevant: true });
        }
    }
    for event in &reached_events {
        let consumers = candidate.1.incoming[*event]
            .iter()
            .filter(|edge| candidate.1.edges[**edge].relation == Relation::Consumes)
            .count();
        if consumers == 0 {
            gaps.push(Gap {
                code: "EXTERNAL_EVENT_CONSUMER".into(),
                message: format!(
                    "{} has no consumer in analyzed code; one may live outside this repository",
                    candidate.1.nodes[*event].label
                ),
                location: None,
                relevant: true,
            });
        }
    }
    for touched in &delta.touched {
        for (is_candidate, position) in [(true, touched.new), (false, touched.old)] {
            let Some(position) = position else { continue };
            let graph = if is_candidate { candidate.1 } else { base.1 };
            let index = if is_candidate { candidate.0 } else { base.0 };
            let Some(node) = graph.find(&index.entities[position].key()) else {
                continue;
            };
            for edge in &graph.incoming[node] {
                let found = &graph.edges[*edge];
                if found.alternatives > 0
                    && found.certainty == Certainty::Inferred
                    && found.relation == Relation::Calls
                {
                    gaps.push(Gap {
                        code: "AMBIGUOUS_CALL".into(),
                        message: format!(
                            "{}:{} calls {} by a name {} other entities share",
                            found.path, found.line, touched.changed.name, found.alternatives
                        ),
                        location: Some(Location {
                            side: if is_candidate { "candidate" } else { "base" }.into(),
                            path: found.path.clone(),
                            start_line: found.line,
                            end_line: found.line,
                            qualified: None,
                        }),
                        relevant: true,
                    });
                }
            }
        }
    }
    // Module-level changes (outside every entity) are not attributed to any entity: say so, unless
    // the changed line is an import, a comment, or blank
    for (path, line) in &delta.top_level {
        let text = candidate
            .0
            .texts
            .get(path)
            .and_then(|text| text.lines().nth(line.saturating_sub(1)))
            .unwrap_or("")
            .trim();
        if text.is_empty()
            || text.starts_with("import ")
            || text.starts_with("//")
            || text.starts_with("/*")
            || text.starts_with('*')
            || text.starts_with("--")
        {
            continue;
        }
        gaps.push(Gap {
            code: "TOP_LEVEL_CHANGE".into(),
            message: format!("{path}:{line} changed outside any analyzed entity; module-level code is not traced"),
            location: Some(Location { side: "candidate".into(), path: path.clone(), start_line: *line, end_line: *line, qualified: None }),
            relevant: true,
        });
    }
    for path in &delta.unanalyzed {
        gaps.push(Gap {
            code: "NOT_ANALYZED".into(),
            message: format!("{path} changed, but no adapter reads its language"),
            location: Some(Location {
                side: "candidate".into(),
                path: path.clone(),
                start_line: 1,
                end_line: 1,
                qualified: None,
            }),
            relevant: true,
        });
    }
    let pending = candidate.0.pending.len() + base.0.pending.len();
    if pending > 0 {
        gaps.push(Gap { code: "PENDING_FILES".into(), message: format!("{pending} file(s) were not indexed before the deadline; anything bound to them is unknown, not empty"), location: None, relevant: true });
    }
    if let Some(cutoff) = &truncated {
        gaps.push(Gap {
            code: cutoff.clone(),
            message: if cutoff == "TIME_CUTOFF" {
                format!(
                    "the {} ms time budget ended the walk; run again with a larger --time-budget",
                    request.time_budget_ms
                )
            } else {
                format!(
                    "the {}-node budget ended the walk; run again with a larger --node-budget",
                    request.node_budget
                )
            },
            location: None,
            relevant: true,
        });
    }
    if let Some(reason) = &rules.unavailable {
        gaps.push(Gap {
            code: "RULES_UNAVAILABLE".into(),
            message: format!("reviewed rules, contracts, and Flow tests were not used: {reason}"),
            location: None,
            relevant: true,
        });
    }
    // The viewer's filter, before anything is counted or written
    let boundary = rules.boundary.as_ref();
    let visible = |location: &Option<Location>| {
        location
            .as_ref()
            .is_none_or(|location| !hidden(boundary, request, &location.path))
    };
    let steps_visible = |finding: &Finding| finding.path.iter().all(|step| visible(&step.location));
    let mut changed = delta
        .touched
        .iter()
        .map(|touched| touched.changed.clone())
        .filter(|changed| visible(&changed.new) && visible(&changed.old))
        .collect::<Vec<_>>();
    upstream.retain(|finding| visible(&finding.location) && steps_visible(finding));
    downstream.retain(|finding| visible(&finding.location) && steps_visible(finding));
    contracts.retain(|finding| visible(&finding.location));
    unique.retain(|test| visible(&test.location));
    gaps.retain(|gap| visible(&gap.location));
    // Deduplicate findings by entity within a group (the shortest path wins)
    for list in [&mut upstream, &mut downstream, &mut contracts] {
        rank(list);
        let mut seen = BTreeSet::new();
        list.retain(|finding| seen.insert(finding.entity.clone()));
    }
    gaps.sort_by(|left, right| {
        right
            .relevant
            .cmp(&left.relevant)
            .then(left.code.cmp(&right.code))
            .then(left.message.cmp(&right.message))
    });
    gaps.dedup_by(|left, right| left.code == right.code && left.message == right.message);
    changed.sort_by_key(changed_rank);
    // Evidence: only entries something visible cites
    let cited = changed
        .iter()
        .flat_map(|changed| {
            changed
                .details
                .iter()
                .flat_map(|detail| detail.evidence.clone())
        })
        .chain(
            upstream
                .iter()
                .chain(downstream.iter())
                .chain(contracts.iter())
                .flat_map(|finding| finding.evidence.clone()),
        )
        .chain(unique.iter().flat_map(|test| test.evidence.clone()))
        .collect::<BTreeSet<_>>();
    let evidence = context
        .book
        .entries
        .iter()
        .filter(|entry| cited.contains(&entry.id))
        .cloned()
        .collect::<Vec<_>>();
    let mut languages: BTreeMap<String, usize> = BTreeMap::new();
    for path in pinned
        .candidate
        .texts
        .keys()
        .filter(|path| extract::supported(path))
    {
        if visible(&Some(Location {
            path: path.clone(),
            ..Location::default()
        })) {
            *languages.entry(extract::language_of(path)).or_default() += 1;
        }
    }
    let mut excluded: BTreeMap<String, usize> = BTreeMap::new();
    for path in &pinned.candidate.all_paths {
        let extension = path
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_ascii_lowercase())
            .unwrap_or_default();
        if SOURCE_EXTENSIONS.contains(&extension.as_str()) && !extract::supported(path) {
            *excluded.entry(extension).or_default() += 1;
        }
    }
    for (extension, count) in &excluded {
        gaps.push(Gap {
            code: "EXCLUDED_LANGUAGE".into(),
            message: format!("{count} .{extension} file(s) are not analyzed"),
            location: None,
            relevant: false,
        });
    }
    let relevant_gaps = gaps.iter().filter(|gap| gap.relevant).count();
    let semantic_change =
        hypothetical_query || changed.iter().any(|changed| changed.change != "formatting");
    let analyzed_files = languages.values().sum();
    let mut report = Report {
        schema: SCHEMA.into(),
        id: String::new(),
        subject: Subject {
            repository_id: rules
                .boundary
                .as_ref()
                .map(|boundary| boundary.workspace.repository_id.clone())
                .unwrap_or_default(),
            kind: pinned.kind.into(),
            hypothetical: hypothetical_query,
            worktree: digest("impact/worktree/v1", &[context_root(rules).as_bytes()])[..16]
                .to_string(),
            policy_digest: String::new(),
            analyzer: extract::ANALYZER_VERSION.into(),
            engine: ENGINE_VERSION.into(),
            graph: GRAPH_VERSION.into(),
            viewer: String::new(),
            task: request.task.clone(),
            session: request.session.clone(),
            agent: request.agent_name.clone(),
            flows: flows.into_iter().collect(),
            zones: zones.into_iter().collect(),
            anchors: anchors_bound.into_iter().collect(),
        },
        base: pinned.base.side.clone(),
        candidate: pinned.candidate.side.clone(),
        semantic_change,
        summary: Vec::new(),
        totals: Totals {
            changed: changed.len(),
            upstream: upstream.len(),
            downstream: downstream.len(),
            contracts: contracts.len(),
            tests: unique.len(),
            gaps: relevant_gaps,
        },
        changed,
        upstream,
        downstream,
        contracts,
        tests: unique,
        coverage: Coverage {
            status: if relevant_gaps == 0 {
                "complete"
            } else {
                "partial"
            }
            .into(),
            analyzed_files,
            languages: languages.into_iter().collect(),
            excluded: excluded.into_iter().collect(),
            hops: request.hops,
            node_budget: request.node_budget,
            nodes_visited: visited,
            time_budget_ms: request.time_budget_ms,
            truncated: truncated.is_some(),
            gaps,
        },
        evidence,
        requested_at: 0,
        elapsed_ms: 0,
        cache: String::new(),
    };
    report.summary = summary::lines(&report);
    report
}

/** The worktree path an analysis ran in (its identity in the subject)
 * Input
    - rules: &Rules - rules (holding the workspace)
 * Output
    - String
*/
fn context_root(rules: &Rules) -> String {
    rules
        .boundary
        .as_ref()
        .map(|boundary| boundary.workspace.root.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/** A graph node's label
 * Input
    - graph: &Graph - graph
    - node: usize - node
 * Output
    - String
*/
fn graph_label(graph: &Graph, node: usize) -> String {
    short(&graph.nodes[node].label)
}

/** Order changed entities: interface and data changes first, formatting last
 * Input
    - changed: &Changed - entity
 * Output
    - (usize, String)
*/
fn changed_rank(changed: &Changed) -> (usize, String) {
    let best = changed
        .details
        .iter()
        .map(|detail| match detail.kind.as_str() {
            "parameter_removed" | "removed" | "renamed" | "route" => 0,
            "field_substitution" | "writes_added" | "writes_removed" | "query" => 1,
            "signature" | "parameter_added" | "value" | "calls_added" | "calls_removed"
            | "reads_added" | "reads_removed" | "event_produced" | "event_consumed" => 2,
            "body" | "added" | "hypothetical" => 3,
            "literal" => 4,
            _ => 5,
        })
        .min()
        .unwrap_or(5);
    (best, changed.id.clone())
}

/** The lowercase words of an identifier or field path, with common suffixes stemmed
 * ("eligibility_uses_creation_time" -> eligibility, uses, creat, time; "createdAt" -> creat, at)
 * Input
    - text: &str - identifier
 * Output
    - BTreeSet<String>
*/
pub(crate) fn words_of(text: &str) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for character in text.chars() {
        if character.is_ascii_alphanumeric() {
            if character.is_ascii_uppercase() && previous_lower && !current.is_empty() {
                words.insert(std::mem::take(&mut current));
            }
            previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
            current.push(character.to_ascii_lowercase());
        } else {
            if !current.is_empty() {
                words.insert(std::mem::take(&mut current));
            }
            previous_lower = false;
        }
    }
    if !current.is_empty() {
        words.insert(current);
    }
    words
        .into_iter()
        .filter(|word| {
            word.len() > 2
                && !matches!(
                    word.as_str(),
                    "the"
                        | "and"
                        | "uses"
                        | "use"
                        | "should"
                        | "test"
                        | "when"
                        | "with"
                        | "for"
                        | "not"
                        | "this"
                        | "can"
                )
        })
        .map(|word| {
            for suffix in ["ation", "ions", "ion", "ing", "ed", "es", "s", "e"] {
                if let Some(stem) = word.strip_suffix(suffix) {
                    if stem.len() >= 4 {
                        return stem.to_string();
                    }
                }
            }
            word
        })
        .collect()
}

/** Run the analysis on two sets of file contents, without git or a repository (unit tests): the
 * same indexing, graphs, delta, walks, and summary as analyze(), with the changes computed per file
 * Input
    - base: BTreeMap<String, String> - base contents
    - candidate: BTreeMap<String, String> - candidate contents
    - request: &Request - bounds and viewer (its target is ignored unless it is At)
 * Output
    - Report
*/
#[cfg(test)]
pub(crate) fn analyze_texts(
    base: BTreeMap<String, String>,
    candidate: BTreeMap<String, String>,
    request: &Request,
) -> Report {
    use super::model::Side;
    let side = |kind: &str, texts: &BTreeMap<String, String>| Side {
        kind: kind.into(),
        reference: None,
        revision: format!("{kind}:{}", &snapshot::tree_digest(texts)[..24]),
        tree: snapshot::tree_digest(texts),
        files: texts.len(),
    };
    let mut changes = Vec::new();
    for path in base.keys().chain(candidate.keys()).collect::<BTreeSet<_>>() {
        match (base.get(path), candidate.get(path)) {
            (Some(before), Some(after)) => {
                changes.extend(snapshot::buffer_change(path, Some(before), after))
            }
            (None, Some(after)) => changes.extend(snapshot::buffer_change(path, None, after)),
            (Some(before), None) => changes.push(FileChange {
                old_path: Some(path.clone()),
                new_path: None,
                status: "deleted".into(),
                hunks: vec![snapshot::Hunk {
                    old_start: 1,
                    old_len: before.lines().count(),
                    new_start: 0,
                    new_len: 0,
                }],
            }),
            (None, None) => {}
        }
    }
    let pinned = Pinned {
        base: Snapshot {
            side: side("commit", &base),
            all_paths: base.keys().cloned().collect(),
            texts: base,
        },
        candidate: Snapshot {
            side: side("index", &candidate),
            all_paths: candidate.keys().cloned().collect(),
            texts: candidate,
        },
        changes,
        kind: "staged",
    };
    let base_index = index::from_texts(
        &pinned.base.side.revision,
        pinned.base.texts.clone(),
        None,
        None,
    );
    let candidate_index = index::from_texts(
        &pinned.candidate.side.revision,
        pinned.candidate.texts.clone(),
        None,
        None,
    );
    let sql = |snapshot: &Snapshot| {
        snapshot
            .texts
            .iter()
            .filter(|(path, _)| path.ends_with(".sql"))
            .map(|(path, text)| (path.clone(), text.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let base_graph = graph::build(&base_index, &sql(&pinned.base));
    let candidate_graph = graph::build(&candidate_index, &sql(&pinned.candidate));
    let deadline = Instant::now() + Duration::from_millis(request.time_budget_ms);
    let mut context = Context {
        book: Book::default(),
        deadline,
        request,
    };
    let rules = Rules {
        state: None,
        boundary: None,
        policy_digest: String::new(),
        unavailable: None,
    };
    let (delta, hypothetical_query) = match &request.target {
        Target::At { path, line } => (
            hypothetical(&mut context.book, &candidate_index, path, *line).unwrap_or_default(),
            true,
        ),
        _ => (
            delta::compare(
                &mut context.book,
                &pinned.changes,
                (&base_index, &base_graph),
                (&candidate_index, &candidate_graph),
            ),
            false,
        ),
    };
    let mut report = build(
        &mut context,
        &rules,
        &pinned,
        (&base_index, &base_graph),
        (&candidate_index, &candidate_graph),
        &delta,
        hypothetical_query,
    );
    report.subject.viewer = "person".into();
    report
}
