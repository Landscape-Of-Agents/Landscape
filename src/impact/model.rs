// The versioned impact report (crane-impact/v1): the one structured result the CLI, the agent
// channel, the editor, DataSea, and the pull request report read. Every statement in it is typed
// and carries evidence ids; prose (the summary lines, text and Markdown views) is generated from
// these facts by deterministic templates (summary.rs), never written by hand or by a model.
//
// Three outcome families stay apart: an impact report decides no authority (authorization is never
// set here), runs nothing (a suggested test has no execution outcome), and assesses nothing as
// compliant. It says what changed, what may be affected, how certain each link is, and what was not
// examined.

use serde::{Deserialize, Serialize};

/** Version of the report layout */
pub(crate) const SCHEMA: &str = "crane-impact/v1";

/** Version of the analysis rules (part of every cache key); the extractor version is added to it */
pub(crate) const ENGINE_VERSION: &str = "impact-engine/1";

/** Version of the relationship graph built from the extraction */
pub(crate) const GRAPH_VERSION: &str = "impact-graph/1";

/** Default hops followed in each direction */
pub(crate) const DEFAULT_HOPS: usize = 2;

/** Default node budget of one traversal */
pub(crate) const DEFAULT_NODE_BUDGET: usize = 400;

/** Default time budget of the analysis, in milliseconds */
pub(crate) const DEFAULT_TIME_BUDGET_MS: u64 = 8000;

/** Entries shown per group before the remainder count */
pub(crate) const GROUP_PREVIEW: usize = 3;

/** One side of the comparison, pinned
 * Fields
    - kind: String - commit, index (staged), worktree, patch (a candidate applied in an isolated
      workspace), or hypothetical (no patch: the code as it is)
    - reference: Option<String> - the ref or path asked for ("main", "HEAD", a patch file)
    - revision: String - the exact identity: a commit, or "index:DIGEST", "worktree:DIGEST",
      "patch:DIGEST" for content that is not a commit
    - tree: String - digest of the analyzed paths and their content digests
    - files: usize - files read by an adapter
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Side {
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reference: Option<String>,
    pub(crate) revision: String,
    pub(crate) tree: String,
    pub(crate) files: usize,
}

/** What was analyzed, for whom, under which policy
 * Fields
    - repository_id: String - the repository identity Crane binds records to
    - kind: String - staged, worktree, range, patch, or symbol
    - hypothetical: bool - a symbol query without a patch: nothing changed, the report says what
      depends on the code as it is
    - worktree: String - digest of the worktree's top-level path (two checkouts never share results)
    - policy_digest: String - digest of the signed governance manifest ("" when none)
    - analyzer: String - extractor version
    - engine: String - ENGINE_VERSION
    - graph: String - GRAPH_VERSION
    - viewer: String - "person", or "agent:MODE" (results are filtered for the viewer)
    - task: Option<String> - task id (MER-184)
    - session: Option<String> - agent session id
    - agent: Option<String> - agent provider
    - flows: Vec<String> - Flow ids the changed code belongs to
    - zones: Vec<String> - Zone ids the changed code belongs to
    - anchors: Vec<String> - reviewed anchors bound to the changed code
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Subject {
    pub(crate) repository_id: String,
    pub(crate) kind: String,
    pub(crate) hypothetical: bool,
    pub(crate) worktree: String,
    pub(crate) policy_digest: String,
    pub(crate) analyzer: String,
    pub(crate) engine: String,
    pub(crate) graph: String,
    pub(crate) viewer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    #[serde(default)]
    pub(crate) flows: Vec<String>,
    #[serde(default)]
    pub(crate) zones: Vec<String>,
    #[serde(default)]
    pub(crate) anchors: Vec<String>,
}

/** A source location on one side
 * Fields
    - side: String - base or candidate
    - path: String - repository-relative file
    - start_line: usize - first line (1-based)
    - end_line: usize - last line
    - qualified: Option<String> - the entity there, when one is
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Location {
    pub(crate) side: String,
    pub(crate) path: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) qualified: Option<String>,
}

/** One piece of evidence a statement rests on (never code text: a location, a rule, a test)
 * Fields
    - id: String - "ev-N", stable within the report
    - kind: String - diff (a changed range), fact (a read, write, call at a line), path (a
      relationship path), rule (a reviewed anchor or contract), test (a test case), selection
    - label: String - what it shows, in words
    - location: Option<Location> - where to open it
    - reference: Option<String> - the record it names (anchor a-1 v2, contract NAME v3, finding id)
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) location: Option<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reference: Option<String>,
}

/** One established difference inside a changed entity
 * Fields
    - kind: String - field_substitution, reads_added, reads_removed, writes_added, writes_removed,
      calls_added, calls_removed, parameter_added, parameter_removed, signature, value, route,
      query, event_produced, event_consumed, literal, body, formatting
    - before: Option<String> - the old value (a field, a parameter, a signature)
    - after: Option<String> - the new value
    - evidence: Vec<String> - evidence ids
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Detail {
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<String>,
    #[serde(default)]
    pub(crate) evidence: Vec<String>,
}

/** An entity the change touches, resolved on both sides
 * Fields
    - id: String - stable id ("c-" and a digest of its identity)
    - kind: String - function, method, class, object, property, endpoint, query, test
    - qualified: String - qualified name (the new one after a rename)
    - name: String - its own name
    - change: String - added, removed, modified, moved, renamed, formatting
    - old: Option<Location> - base location (None when added)
    - new: Option<Location> - candidate location (None when removed)
    - public: bool - exported, an endpoint, or a class member others call
    - signature: String - its declared shape on the candidate side (the base side when removed)
    - details: Vec<Detail> - what changed in it
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Changed {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) qualified: String,
    pub(crate) name: String,
    pub(crate) change: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) old: Option<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) new: Option<Location>,
    pub(crate) public: bool,
    #[serde(default)]
    pub(crate) signature: String,
    #[serde(default)]
    pub(crate) details: Vec<Detail>,
}

/** One step of an explanatory path
 * Fields
    - entity: String - qualified name or resource label
    - relation: String - how it relates to the next step, in words ("calls", "reads")
    - location: Option<Location> - where the relationship is written
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Step {
    pub(crate) entity: String,
    pub(crate) relation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) location: Option<Location>,
}

/** One possibly affected entity or resource
 * Fields
    - id: String - stable id ("f-" and a digest), the argument of 'crane impact explain'
    - group: String - callers (Callers and consumers), effects (Dependencies and effects), contracts
      (Contracts and tests)
    - relation: String - the real relation in plain words ("calls canEscalate", "reads
      Ticket.updatedAt", "consumes event ticket.escalated")
    - direction: String - upstream (depends on the change), downstream (the change depends on it or
      affects it), or lateral (a rule or contract that governs it)
    - distance: usize - hops from the changed entity (1 direct, 2 and more transitive)
    - entity: String - qualified name or resource label
    - kind: String - function, method, endpoint, field, table, event, test, contract, anchor,
      selection
    - certainty: String - declared (resolved through an import, a declaration, or a signed record),
      observed (a trusted trace), inferred (by name), unresolved, external, not_analyzed
    - severity: String - breaking, protected, mutation, interface, behavior, secondary
    - severity_reason: String - why, in words (no numeric score)
    - location: Option<Location> - where the entity is
    - path: Vec<Step> - the shortest explanatory path from the changed entity
    - alternatives: usize - other paths of the same length or longer that reach it
    - old: Option<Location> - base reference (for a caller of a removed or changed contract)
    - new: Option<Location> - candidate reference
    - evidence: Vec<String> - evidence ids
    - gaps: Vec<String> - what is unresolved about this link
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) id: String,
    pub(crate) group: String,
    pub(crate) relation: String,
    pub(crate) direction: String,
    pub(crate) distance: usize,
    pub(crate) entity: String,
    pub(crate) kind: String,
    pub(crate) certainty: String,
    pub(crate) severity: String,
    pub(crate) severity_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) location: Option<Location>,
    #[serde(default)]
    pub(crate) path: Vec<Step>,
    #[serde(default)]
    pub(crate) alternatives: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) old: Option<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) new: Option<Location>,
    #[serde(default)]
    pub(crate) evidence: Vec<String>,
    #[serde(default)]
    pub(crate) gaps: Vec<String>,
}

/** A test worth running, with why (a recommendation: it has no execution outcome)
 * Fields
    - id: String - stable id ("t-" and a digest)
    - name: String - test name
    - location: Option<Location> - where it is declared
    - source: String - required_flow_test, observed, linked (named by a reviewed anchor),
      reference (calls the changed code), suggestion (a name match only)
    - reason: String - why it is recommended
    - state: String - always "suggested": a recommendation is never shown as passed
    - runner: Option<String> - the permitted command that runs it ('crane flow tests run FLOW'),
      None when no registered runner covers it
    - evidence: Vec<String> - evidence ids
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Test {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) location: Option<Location>,
    pub(crate) source: String,
    pub(crate) reason: String,
    pub(crate) state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) runner: Option<String>,
    #[serde(default)]
    pub(crate) evidence: Vec<String>,
}

/** Something the analysis could not establish (shown as incomplete coverage, never as zero)
 * Fields
    - code: String - DYNAMIC_CALL, EXTERNAL_EVENT_CONSUMER, DYNAMIC_EVENT, MISSING_SCHEMA,
      PARSE_INCOMPLETE, BUDGET_CUTOFF, TIME_CUTOFF, UNRESOLVED_RENAME, AMBIGUOUS_CALL,
      EXCLUDED_LANGUAGE, PENDING_FILES, NOT_ANALYZED
    - message: String - what is missing, in words
    - location: Option<Location> - where
    - relevant: bool - it lies on a path from the changed code (otherwise it is repository coverage)
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Gap {
    pub(crate) code: String,
    pub(crate) message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) location: Option<Location>,
    pub(crate) relevant: bool,
}

/** How much was examined
 * Fields
    - status: String - complete, or partial (a relevant gap exists)
    - analyzed_files: usize - candidate files an adapter read
    - languages: Vec<(String, usize)> - analyzed files per language
    - excluded: Vec<(String, usize)> - files of languages no adapter reads, per extension
    - hops: usize - hops followed per direction
    - node_budget: usize - node budget
    - nodes_visited: usize - nodes the traversals visited
    - time_budget_ms: u64 - time budget
    - truncated: bool - a budget cut the traversal short
    - gaps: Vec<Gap> - gaps, relevant ones first
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Coverage {
    pub(crate) status: String,
    pub(crate) analyzed_files: usize,
    pub(crate) languages: Vec<(String, usize)>,
    pub(crate) excluded: Vec<(String, usize)>,
    pub(crate) hops: usize,
    pub(crate) node_budget: usize,
    pub(crate) nodes_visited: usize,
    pub(crate) time_budget_ms: u64,
    pub(crate) truncated: bool,
    pub(crate) gaps: Vec<Gap>,
}

/** One line of the compact summary
 * Fields
    - label: String - Changed, Upstream, Downstream, Risk, Gap, or Verify
    - text: String - the sentence, from a template
    - evidence: Vec<String> - evidence ids that support it
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Line {
    pub(crate) label: String,
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) evidence: Vec<String>,
}

/** Unique visible counts (hidden code is removed before anything is counted)
 * Fields
    - changed: usize - changed entities
    - upstream: usize - upstream findings
    - downstream: usize - downstream findings
    - contracts: usize - contract, rule, and selection findings
    - tests: usize - recommended tests
    - gaps: usize - relevant gaps
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Totals {
    pub(crate) changed: usize,
    pub(crate) upstream: usize,
    pub(crate) downstream: usize,
    pub(crate) contracts: usize,
    pub(crate) tests: usize,
    pub(crate) gaps: usize,
}

/** The impact report
 * Fields
    - schema: String - SCHEMA
    - id: String - report id ("ir-" and a digest of the cache key)
    - subject: Subject - what, for whom, under which policy
    - base: Side - the pinned base
    - candidate: Side - the pinned candidate
    - semantic_change: bool - false only when every changed entity is formatting under a known
      parser (then the summary says "No semantic change detected in analyzed code")
    - summary: Vec<Line> - at most five lines and 90 words
    - changed: Vec<Changed> - changed entities, most important first
    - upstream: Vec<Finding> - callers and consumers, ranked
    - downstream: Vec<Finding> - dependencies and effects, ranked
    - contracts: Vec<Finding> - contracts, reviewed rules, protected selections, ranked
    - tests: Vec<Test> - recommended tests, ranked
    - coverage: Coverage - what was examined
    - totals: Totals - unique visible counts
    - evidence: Vec<Evidence> - every evidence entry the report cites
    - requested_at: u64 - Unix nanoseconds when the analysis was requested (a later request
      supersedes it even if this one finishes last)
    - elapsed_ms: u128 - analysis time
    - cache: String - "hit" or "miss"
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Report {
    pub(crate) schema: String,
    pub(crate) id: String,
    pub(crate) subject: Subject,
    pub(crate) base: Side,
    pub(crate) candidate: Side,
    pub(crate) semantic_change: bool,
    pub(crate) summary: Vec<Line>,
    pub(crate) changed: Vec<Changed>,
    pub(crate) upstream: Vec<Finding>,
    pub(crate) downstream: Vec<Finding>,
    pub(crate) contracts: Vec<Finding>,
    pub(crate) tests: Vec<Test>,
    pub(crate) coverage: Coverage,
    pub(crate) totals: Totals,
    pub(crate) evidence: Vec<Evidence>,
    pub(crate) requested_at: u64,
    pub(crate) elapsed_ms: u128,
    pub(crate) cache: String,
}

impl Report {
    /** Every finding of the report, in group order
     * Input
        - None (uses self)
     * Output
        - impl Iterator<Item = &Finding>
    */
    pub(crate) fn findings(&self) -> impl Iterator<Item = &Finding> {
        self.upstream
            .iter()
            .chain(self.downstream.iter())
            .chain(self.contracts.iter())
    }

    /** An evidence entry by id
     * Input
        - id: &str - "ev-N"
     * Output
        - Option<&Evidence>
    */
    pub(crate) fn evidence_of(&self, id: &str) -> Option<&Evidence> {
        self.evidence.iter().find(|evidence| evidence.id == id)
    }
}
