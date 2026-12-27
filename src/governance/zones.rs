// Zones, Flows, and Context Packs (.crane/governance.yaml). A Zone is a persistent governance
// boundary over repository resources (paths, files, directories, symbols, selections); a Flow is
// the execution path from entry points through the functions they call; a Context Pack is
// reusable, versioned guidance. Zone and Flow identities stay distinct even when they cover the
// same code, and every entity can reference policies and context packs (many-to-many).
//
// Zones and Flows only restrict. Where several cover a resource, the strictest autonomy ceiling and
// the highest criticality apply (deterministic overlap semantics), so a change to repository
// structure or to this file can never broaden authority beyond the policies. Only entities with
// status "active" are enforced; "proposed" ones are shown for review. Context is guidance, never
// authorization.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Read};

use serde::{Deserialize, Serialize};

use super::flows::{self, Graph, Index};
use super::policy::PolicySet;
use super::state::State;
use super::workspace::Workspace;
use super::{Finding, Severity};
use crate::platform::{git, glob};
use crate::selection::anchors::{Boundary, Marker, MarkerKind};
use crate::selection::tracker::scan_repository;

/** File holding the zones, flows, and context packs */
pub(crate) const FILE: &str = "governance.yaml";

/** Default depth of flow discovery */
const DEFAULT_DEPTH: usize = 8;

/** How critical a resource is
 * Variants
    - Routine - ordinary code
    - Sensitive - deserves care
    - Critical - failures are severe
    - Restricted - changes always need a human
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Criticality {
    #[default]
    Routine,
    Sensitive,
    Critical,
    Restricted,
}

/** The most autonomy an agent may have within an entity (ordered from strictest)
 * Variants
    - Observe - no changes
    - Assisted - every change needs approval
    - Delegated - changes allowed within policy
    - Autonomous - changes allowed within policy (no stricter than delegated in 0.4)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Ceiling {
    Observe,
    Assisted,
    Delegated,
    Autonomous,
}

impl Default for Ceiling {
    /** The default ceiling: delegated
     * Input
        - None
     * Output
        - Ceiling
    */
    fn default() -> Self {
        Self::Delegated
    }
}

impl Ceiling {
    /** Return the ceiling's name
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Assisted => "assisted",
            Self::Delegated => "delegated",
            Self::Autonomous => "autonomous",
        }
    }
}

/** Lifecycle of an entity
 * Variants
    - Proposed - shown for review, not enforced
    - Active - enforced
    - Deprecated - kept for history, not enforced
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Lifecycle {
    Proposed,
    #[default]
    Active,
    Deprecated,
}

/** What a zone covers
 * Fields
    - paths: Vec<String> - glob patterns
    - files: Vec<String> - exact files
    - directories: Vec<String> - directories (everything below)
    - symbols: Vec<String> - functions (SYMBOL, Type.SYMBOL, or path:SYMBOL); their files are covered
    - selections: Vec<String> - selection identifiers; their files are covered
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Selectors {
    pub(crate) paths: Vec<String>,
    pub(crate) files: Vec<String>,
    pub(crate) directories: Vec<String>,
    pub(crate) symbols: Vec<String>,
    pub(crate) selections: Vec<String>,
}

/** A zone
 * Fields
    - id: String - identifier
    - description: String - purpose
    - selectors: Selectors - what it covers
    - owner: Option<String> - owner
    - criticality: Criticality - criticality
    - autonomy_ceiling: Ceiling - most autonomy allowed
    - policies: Vec<String> - policy references
    - context_packs: Vec<String> - context pack references
    - status: Lifecycle - lifecycle
    - version: u32 - version
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Zone {
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) parent: Option<String>,
    pub(crate) description: String,
    pub(crate) selectors: Selectors,
    pub(crate) owner: Option<String>,
    pub(crate) criticality: Criticality,
    pub(crate) autonomy_ceiling: Ceiling,
    pub(crate) policies: Vec<String>,
    pub(crate) context_packs: Vec<String>,
    pub(crate) status: Lifecycle,
    pub(crate) version: u32,
}

/** A flow
 * Fields
    - id: String - identifier
    - description: String - purpose
    - entry_points: Vec<String> - SYMBOL, Type.SYMBOL, or path:SYMBOL
    - include: Vec<String> - extra paths (globs) belonging to the flow
    - exclude: Vec<String> - paths (globs) removed from the discovered flow
    - max_depth: Option<usize> - deepest call chain followed (default 8)
    - owner: Option<String> - owner
    - criticality: Criticality - criticality
    - autonomy_ceiling: Ceiling - most autonomy allowed
    - policies: Vec<String> - policy references
    - context_packs: Vec<String> - context pack references
    - status: Lifecycle - lifecycle
    - version: u32 - version
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Flow {
    pub(crate) id: String,
    pub(crate) description: String,
    pub(crate) entry_points: Vec<String>,
    pub(crate) stages: Vec<Zone>,
    pub(crate) include: Vec<String>,
    pub(crate) exclude: Vec<String>,
    pub(crate) max_depth: Option<usize>,
    pub(crate) owner: Option<String>,
    pub(crate) criticality: Criticality,
    pub(crate) autonomy_ceiling: Ceiling,
    pub(crate) policies: Vec<String>,
    pub(crate) context_packs: Vec<String>,
    pub(crate) status: Lifecycle,
    pub(crate) version: u32,
}

/** A context pack
 * Fields
    - id: String - identifier
    - version: u32 - version
    - description: String - purpose
    - content: Vec<String> - guidance lines
    - files: Vec<String> - repository text files included as guidance
    - owner: Option<String> - owner
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ContextPack {
    pub(crate) id: String,
    pub(crate) version: u32,
    pub(crate) description: String,
    pub(crate) content: Vec<String>,
    pub(crate) files: Vec<String>,
    pub(crate) owner: Option<String>,
}

/** The content of .crane/governance.yaml
 * Fields
    - version: u32 - layout version (1)
    - zones: Vec<Zone> - zones
    - flows: Vec<Flow> - flows
    - context_packs: Vec<ContextPack> - context packs
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Governance {
    pub(crate) version: u32,
    pub(crate) zones: Vec<Zone>,
    pub(crate) flows: Vec<Flow>,
    pub(crate) context_packs: Vec<ContextPack>,
}

/** Load .crane/governance.yaml (empty when missing)
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<Governance, String>
    - Error if the file is unreadable or not valid YAML for the schema
*/
pub(crate) fn load(workspace: &Workspace) -> Result<Governance, String> {
    match fs::read_to_string(workspace.file(FILE)) {
        Ok(text) => serde_yaml::from_str(&text).map_err(|error| format!(".crane/{FILE}: {error}")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Governance::default()),
        Err(error) => Err(format!("could not read .crane/{FILE}: {error}")),
    }
}

/** A zone or flow resolved against the repository
 * Fields
    - kind: &'static str - zone or flow
    - id: String - identifier
    - status: Lifecycle - lifecycle
    - criticality: Criticality - criticality
    - ceiling: Ceiling - autonomy ceiling
    - files: BTreeSet<String> - covered files
    - graph: Option<Graph> - discovered call graph (flows)
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Resolved {
    pub(crate) kind: &'static str,
    pub(crate) id: String,
    pub(crate) status: Lifecycle,
    pub(crate) criticality: Criticality,
    pub(crate) ceiling: Ceiling,
    pub(crate) files: BTreeSet<String>,
    pub(crate) graph: Option<Graph>,
}

/** Zones and flows resolved against the repository, with findings
 * Fields
    - entities: Vec<Resolved> - resolved zones and flows
    - findings: Vec<Finding> - problems (stale selectors, conflicts, unresolved flows, ...)
    - uncovered: Vec<String> - source files covered by no active zone or flow
    - analyzed: usize - files the flow analysis understood
    - unsupported: usize - source files in languages the flow analysis does not support
    - source_scopes: Vec<SourceScope> - the line blocks zone and flow markers enclose
    - source_markers: Vec<String> - every well-formed zone and flow block as "kind:ID:PATH", the
      set 'crane governance sign' signs
*/
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Resolution {
    pub(crate) entities: Vec<Resolved>,
    pub(crate) findings: Vec<Finding>,
    pub(crate) uncovered: Vec<String>,
    pub(crate) analyzed: usize,
    pub(crate) unsupported: usize,
    #[serde(default)]
    pub(crate) source_scopes: Vec<SourceScope>,
    #[serde(default)]
    pub(crate) source_markers: Vec<String>,
}

/** A zone or flow marked by comments in a source file, resolved to the lines it covers
 * Fields
    - path: String - repository-relative file
    - start_line: usize - first covered line
    - end_line: usize - last covered line
    - kind: String - zone or flow
    - id: String - the entity's id
    - ceiling: Ceiling - its autonomy ceiling
    - criticality: Criticality - its criticality
*/
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SourceScope {
    pub(crate) path: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) kind: String,
    pub(crate) id: String,
    pub(crate) ceiling: Ceiling,
    pub(crate) criticality: Criticality,
}

/** Build a finding about an entity
 * Input
    - code: &str - category
    - severity: Severity - seriousness
    - message: String - explanation
 * Output
    - Finding
*/
fn finding(code: &str, severity: Severity, message: String) -> Finding {
    Finding::new(code, severity, message)
}

/** Check whether a file contains any Crane marker tag, reading it in 8 KiB chunks and carrying the tail of each chunk so a tag split across chunks is still found
 * Input
    - path: &std::path::Path - file to inspect
 * Output
    - Result<bool, String>
    - Error if the file cannot be read
*/
fn contains_marker_tag(path: &std::path::Path) -> Result<bool, String> {
    let mut file = fs::File::open(path)
        .map_err(|error| format!("could not inspect {}: {error}", path.display()))?;
    let tag = crate::selection::anchors::ANY_MARKER_TAG.as_bytes();
    let mut buffer = [0u8; 8192];
    let mut carry = Vec::new();
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("could not inspect {}: {error}", path.display()))?;
        if count == 0 {
            return Ok(false);
        }
        let mut chunk = std::mem::take(&mut carry);
        chunk.extend_from_slice(&buffer[..count]);
        if chunk.windows(tag.len()).any(|window| window == tag) {
            return Ok(true);
        }
        carry.extend_from_slice(&chunk[chunk.len().saturating_sub(tag.len() - 1)..]);
    }
}

/** Whether a flow gives agents context: one of its context packs (or a stage's) exists and has
 * guidance lines or files
 * Input
    - flow: &Flow - flow
    - governance: &Governance - configuration
 * Output
    - bool
*/
fn flow_has_context(flow: &Flow, governance: &Governance) -> bool {
    flow.context_packs
        .iter()
        .chain(
            flow.stages
                .iter()
                .flat_map(|stage| stage.context_packs.iter()),
        )
        .any(|id| {
            governance.context_packs.iter().any(|pack| {
                &pack.id == id
                    && (pack.content.iter().any(|line| !line.trim().is_empty())
                        || !pack.files.is_empty())
            })
        })
}

/** Findings comparing the zone and flow source blocks in the code with the set an admin signed.
 * Before the first sign that covers markers, existing blocks are only reported (Medium); after
 * it, a block added or moved to another file, or a signed block that is gone, is blocking (High)
 * until an admin signs again, like an unsigned edit of governance.yaml
 * Input
    - found: &[String] - blocks in the code ("kind:ID:PATH")
    - signed: Option<&[String]> - blocks the last sign covered, None before any
 * Output
    - Vec<Finding>
*/
pub(crate) fn marker_signature_findings(
    found: &[String],
    signed: Option<&[String]>,
) -> Vec<Finding> {
    let describe = |block: &str| {
        let mut parts = block.splitn(3, ':');
        let (kind, id, path) = (
            parts.next().unwrap_or("zone"),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        (format!("{kind} {id}"), path.to_string())
    };
    let Some(signed) = signed else {
        return if found.is_empty() {
            Vec::new()
        } else {
            vec![finding(
                "source_marker_unsigned",
                Severity::Medium,
                format!("{} zone or flow source block(s) are not signed yet; an admin can run 'crane governance sign' to protect their markers", found.len()),
            )]
        };
    };
    let mut findings = Vec::new();
    for block in found.iter().filter(|block| !signed.contains(block)) {
        let (entity, path) = describe(block);
        findings.push(
            finding(
                "source_marker_unsigned",
                Severity::High,
                format!("{path}: the {entity} markers were added or moved since governance was signed; if an admin made the change, run 'crane governance sign', otherwise remove them"),
            )
            .with_path(&path),
        );
    }
    for block in signed.iter().filter(|block| !found.contains(block)) {
        let (entity, path) = describe(block);
        findings.push(
            finding(
                "source_marker_removed",
                Severity::High,
                format!("{path}: the signed {entity} markers are gone; restore them, or an admin signs the change with 'crane governance sign'"),
            )
            .with_path(&path),
        );
    }
    findings
}

/** Findings for flow stages that do not keep one acyclic order: a flow that runs through the same
 * zone twice, and flows whose stage orders loop back together (one runs a before b, another b
 * before a). Deprecated flows are ignored
 * Input
    - governance: &Governance - configuration
 * Output
    - Vec<Finding> - flow_stage_cycle findings (High, so signing refuses them)
*/
fn stage_findings(governance: &Governance) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut order = Vec::new();
    for flow in governance
        .flows
        .iter()
        .filter(|flow| flow.status != Lifecycle::Deprecated)
    {
        let mut seen = BTreeSet::new();
        let repeated = flow
            .stages
            .iter()
            .filter(|stage| !seen.insert(stage.id.as_str()))
            .map(|stage| stage.id.clone())
            .collect::<BTreeSet<_>>();
        if repeated.is_empty() {
            order.extend(
                flow.stages
                    .windows(2)
                    .map(|pair| (pair[0].id.clone(), pair[1].id.clone())),
            );
        } else {
            findings.push(finding(
                "flow_stage_cycle",
                Severity::High,
                format!(
                    "flow {} runs through zone {} more than once; a flow's stages must form an acyclic order",
                    flow.id,
                    repeated.into_iter().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
    }
    if let Some(cycle) = super::graph::find_cycle(&order) {
        findings.push(finding(
            "flow_stage_cycle",
            Severity::High,
            format!(
                "the stage orders of the flows form a cycle ({}); zones connected into flows must keep one acyclic order",
                cycle.join(" → ")
            ),
        ));
    }
    findings
}

/** Resolve zones and flows against the repository and validate the configuration: unique and
 * distinct identifiers, references to existing policies, context packs, and selections, stale
 * selectors, unresolved or partial flows, missing context files, overlapping scopes with
 * different limits (reported; the strictest applies), and uncovered source files
 * Input
    - workspace: &Workspace - repository
    - governance: &Governance - configuration
    - state: &State - governance state (for selections)
    - policies: &PolicySet - parsed policies
 * Output
    - Result<Resolution, String>
    - Error if Git cannot list the files
*/
pub(crate) fn resolve(
    workspace: &Workspace,
    governance: &Governance,
    state: &State,
    policies: &PolicySet,
) -> Result<Resolution, String> {
    // Crane's own state is never part of a zone or flow
    let files = git::list_files(&workspace.root)?
        .into_iter()
        .filter(|path| !path.starts_with(".crane/"))
        .collect::<Vec<_>>();
    let mut resolution = Resolution::default();
    let mut ids: BTreeMap<String, &'static str> = BTreeMap::new();
    // Every id must be well formed and unique across zones, flows and context packs
    let mut check_id = |kind: &'static str, id: &str, findings: &mut Vec<Finding>| {
        if crate::platform::validate_name(kind, id).is_err() {
            findings.push(finding(
                "governance_invalid_id",
                Severity::High,
                format!(
                    "{kind} id '{id}' must use letters, digits, '_' or '-', starting with a letter"
                ),
            ));
        }
        if let Some(other) = ids.insert(id.to_string(), kind) {
            findings.push(finding("governance_duplicate_id", Severity::High, format!("'{id}' is used by a {other} and a {kind}; zone, flow, and context pack identities must be distinct")));
        }
    };
    // Context packs first: they are referenced by zones and flows below, and every file they name
    // must exist
    let packs = governance
        .context_packs
        .iter()
        .map(|pack| pack.id.clone())
        .collect::<BTreeSet<_>>();
    for pack in &governance.context_packs {
        check_id("context pack", &pack.id, &mut resolution.findings);
        for file in &pack.files {
            if !workspace.root.join(file).is_file() {
                resolution.findings.push(finding(
                    "context_stale",
                    Severity::Medium,
                    format!(
                        "context pack {} names {file}, which does not exist",
                        pack.id
                    ),
                ));
            }
        }
    }
    // A zone or flow may only reference policies and context packs that exist
    let references = |kind: &str,
                      id: &str,
                      policy_refs: &[String],
                      pack_refs: &[String],
                      findings: &mut Vec<Finding>| {
        for policy in policy_refs {
            if policies.find(policy).is_none() {
                findings.push(finding(
                    "governance_unknown_policy",
                    Severity::High,
                    format!("{kind} {id} references policy {policy}, which does not exist"),
                ));
            }
        }
        for pack in pack_refs {
            if !packs.contains(pack) {
                findings.push(finding(
                    "governance_unknown_context",
                    Severity::High,
                    format!("{kind} {id} references context pack {pack}, which does not exist"),
                ));
            }
        }
    };
    // The symbol index (a call graph over the repository's source) is costly, so it is built only
    // when a flow or a symbol selector needs it
    let needs_index = governance
        .flows
        .iter()
        .any(|flow| flow.status != Lifecycle::Deprecated)
        || governance
            .zones
            .iter()
            .any(|zone| !zone.selectors.symbols.is_empty());
    let index = if needs_index {
        let contents = files
            .iter()
            .filter(|path| {
                flows::supported(path) || crate::selection::anchors::language_for(path).is_some()
            })
            .filter_map(|path| {
                fs::read_to_string(workspace.root.join(path))
                    .ok()
                    .map(|text| (path.clone(), text))
            });
        Index::build(contents)
    } else {
        Index::default()
    };
    resolution.analyzed = index.analyzed;
    resolution.unsupported = index.unsupported;
    // Zones: each selector kind adds the files it matches; a selector that matches nothing is stale
    for zone in &governance.zones {
        check_id("zone", &zone.id, &mut resolution.findings);
        references(
            "zone",
            &zone.id,
            &zone.policies,
            &zone.context_packs,
            &mut resolution.findings,
        );
        let mut covered = BTreeSet::new();
        let stale = |selector: String, matched: usize, findings: &mut Vec<Finding>| {
            if matched == 0 {
                findings.push(finding("selector_stale", Severity::Medium, format!("zone {} selector {selector} matches nothing (stale after a rename or deletion?); it covers nothing and grants nothing", zone.id)));
            }
        };
        // Path patterns
        for pattern in &zone.selectors.paths {
            let matched = files
                .iter()
                .filter(|path| glob::matches(pattern, path))
                .cloned()
                .collect::<Vec<_>>();
            stale(
                format!("paths: {pattern}"),
                matched.len(),
                &mut resolution.findings,
            );
            covered.extend(matched);
        }
        // Exact files
        for file in &zone.selectors.files {
            let matched = files
                .iter()
                .filter(|path| *path == file)
                .cloned()
                .collect::<Vec<_>>();
            stale(
                format!("files: {file}"),
                matched.len(),
                &mut resolution.findings,
            );
            covered.extend(matched);
        }
        // Whole directories
        for directory in &zone.selectors.directories {
            let prefix = format!("{}/", directory.trim_end_matches('/'));
            let matched = files
                .iter()
                .filter(|path| path.starts_with(&prefix))
                .cloned()
                .collect::<Vec<_>>();
            stale(
                format!("directories: {directory}"),
                matched.len(),
                &mut resolution.findings,
            );
            covered.extend(matched);
        }
        // Symbols, resolved through the index to the files that define them
        for symbol in &zone.selectors.symbols {
            let graph = index.discover(std::slice::from_ref(symbol), 0);
            if graph.status == "UNRESOLVED" {
                resolution.findings.push(finding(
                    "selector_stale",
                    Severity::Medium,
                    format!(
                        "zone {} symbol selector: {}",
                        zone.id,
                        graph.unresolved.join("; ")
                    ),
                ));
            }
            covered.extend(graph.files);
        }
        // Signed selections cover the file they currently sit in
        for id in &zone.selectors.selections {
            match state.record(id) {
                Some(record) => {
                    covered.insert(record.current.span.path.clone());
                }
                None => resolution.findings.push(finding(
                    "selector_stale",
                    Severity::High,
                    format!(
                        "zone {} references selection {id}, which is not registered",
                        zone.id
                    ),
                )),
            }
        }
        resolution.entities.push(Resolved {
            kind: "zone",
            id: zone.id.clone(),
            status: zone.status,
            criticality: zone.criticality,
            ceiling: zone.autonomy_ceiling,
            files: covered,
            graph: None,
        });
    }
    // Flows: check references and context, then follow the call graph from the entry points (and
    // the stage symbols) to find every file the flow reaches
    for flow in &governance.flows {
        check_id("flow", &flow.id, &mut resolution.findings);
        references(
            "flow",
            &flow.id,
            &flow
                .stages
                .iter()
                .flat_map(|stage| stage.policies.iter())
                .chain(flow.policies.iter())
                .cloned()
                .collect::<Vec<_>>(),
            &flow
                .stages
                .iter()
                .flat_map(|stage| stage.context_packs.iter())
                .chain(flow.context_packs.iter())
                .cloned()
                .collect::<Vec<_>>(),
            &mut resolution.findings,
        );
        if flow.status != Lifecycle::Deprecated && !flow_has_context(flow, governance) {
            resolution.findings.push(finding(
                "flow_context_missing",
                Severity::High,
                format!("flow {} has no context: attach a context pack with guidance for agents working in it (context_packs: [ID], with content or files)", flow.id),
            ));
        }
        if flow.entry_points.is_empty() && flow.stages.is_empty() {
            resolution.findings.push(finding(
                "flow_unresolved",
                Severity::High,
                format!("flow {} has no entry points or linked zone stages", flow.id),
            ));
        }
        // The call graph starts at the declared entry points and at the symbols of each stage
        let entry_points = flow
            .entry_points
            .iter()
            .cloned()
            .chain(
                flow.stages
                    .iter()
                    .flat_map(|stage| stage.selectors.symbols.iter().cloned()),
            )
            .collect::<Vec<_>>();
        let graph = index.discover(&entry_points, flow.max_depth.unwrap_or(DEFAULT_DEPTH));
        let mut covered = graph.files.clone();
        // Files named by the stages' path, file, directory and selection selectors join the flow
        // too
        let stage_paths = flow
            .stages
            .iter()
            .flat_map(|stage| {
                stage
                    .selectors
                    .paths
                    .iter()
                    .chain(stage.selectors.files.iter())
                    .chain(stage.selectors.directories.iter())
                    .cloned()
                    .chain(stage.selectors.selections.iter().filter_map(|id| {
                        state
                            .record(id)
                            .map(|record| record.current.span.path.clone())
                    }))
            })
            .collect::<Vec<_>>();
        // Then the flow's include patterns and the stage paths add files, and its exclude patterns
        // remove them
        for pattern in flow.include.iter().chain(stage_paths.iter()) {
            covered.extend(
                files
                    .iter()
                    .filter(|path| glob::matches(pattern, path))
                    .cloned(),
            );
        }
        covered.retain(|path| {
            !flow
                .exclude
                .iter()
                .any(|pattern| glob::matches(pattern, path))
        });
        // A flow whose graph could not be followed fully is reported; an active one that is
        // unresolved is serious
        match graph.status {
            "UNRESOLVED" => resolution.findings.push(finding(
                "flow_unresolved",
                if flow.status == Lifecycle::Active { Severity::High } else { Severity::Medium },
                format!("flow {} is UNRESOLVED: {}", flow.id, graph.unresolved.iter().take(3).cloned().collect::<Vec<_>>().join("; ")),
            )),
            "PARTIAL" => resolution.findings.push(finding(
                "flow_partial",
                Severity::Low,
                format!("flow {} is partially resolved: {} calls are external, dynamic, or ambiguous (not followed)", flow.id, graph.unresolved.len()),
            )),
            _ => {}
        }
        resolution.entities.push(Resolved {
            kind: "flow",
            id: flow.id.clone(),
            status: flow.status,
            criticality: flow.criticality,
            ceiling: flow.autonomy_ceiling,
            files: covered,
            graph: Some(graph),
        });
    }
    // Hierarchy is explicit. Two unrelated teams can legitimately overlap.
    // Strict ceiling descent also makes cycles impossible.
    let by_id: BTreeMap<_, _> = governance.zones.iter().map(|z| (&z.id, z)).collect();
    let coverage: BTreeMap<_, _> = resolution
        .entities
        .iter()
        .filter(|e| e.kind == "zone")
        .map(|e| (&e.id, &e.files))
        .collect();
    for child in &governance.zones {
        let Some(id) = &child.parent else { continue };
        let valid = by_id.get(id).is_some_and(|parent| {
            child.autonomy_ceiling < parent.autonomy_ceiling
                && child.criticality >= parent.criticality
                && (child.status != Lifecycle::Active || parent.status == Lifecycle::Active)
                && coverage
                    .get(&child.id)
                    .zip(coverage.get(id))
                    .is_some_and(|(inner, outer)| inner.is_subset(outer))
        });
        if !valid {
            resolution.findings.push(finding("zone_hierarchy",Severity::High,
                format!("zone {} must be inside parent {id} with a strictly lower autonomy ceiling and no lower criticality. Active children require active parents.",child.id)));
        }
    }
    // Source markers: zones and flows can also be marked by comments inside files. A file too large
    // to scan that still holds a marker cannot be enforced, so it is reported
    resolution.findings.extend(stage_findings(governance));
    for path in &files {
        let full = workspace.root.join(path);
        if fs::metadata(&full).is_ok_and(|metadata| metadata.len() > 8 * 1024 * 1024)
            && contains_marker_tag(&full)?
        {
            resolution.findings.push(
                finding(
                    "source_marker_unresolved",
                    Severity::High,
                    format!("{path} exceeds the source marker scan limit; its markers cannot be validated or enforced"),
                )
                .with_path(path),
            );
        }
    }
    // Group the zone and flow markers by entity; malformed markers and markers naming no governance
    // entity are reported and skipped
    let source_scan = scan_repository(workspace)?;
    let zone_ids = governance
        .zones
        .iter()
        .map(|zone| zone.id.as_str())
        .collect::<BTreeSet<_>>();
    let flow_ids = governance
        .flows
        .iter()
        .map(|flow| flow.id.as_str())
        .collect::<BTreeSet<_>>();
    let mut source_markers = BTreeMap::<(&str, &str), Vec<(&str, &Marker)>>::new();
    for (path, marker) in &source_scan.markers {
        if let Some(problem) = &marker.problem {
            resolution.findings.push(
                finding(
                    "source_marker_malformed",
                    Severity::High,
                    format!("{path}:{}: {problem}", marker.line),
                )
                .with_path(path),
            );
            continue;
        }
        if !matches!(marker.kind, MarkerKind::Zone | MarkerKind::Flow) {
            continue;
        }
        let kind = if marker.kind == MarkerKind::Zone {
            "zone"
        } else {
            "flow"
        };
        let id = marker.id.as_deref().unwrap_or_default();
        let known = if kind == "zone" {
            zone_ids.contains(id)
        } else {
            flow_ids.contains(id)
        };
        if !known {
            resolution.findings.push(
                finding(
                    "source_marker_unresolved",
                    Severity::High,
                    format!(
                        "{path}:{}: {kind} marker {id} does not resolve to a governance {kind}",
                        marker.line
                    ),
                )
                .with_path(path),
            );
            continue;
        }
        source_markers
            .entry((kind, id))
            .or_default()
            .push((path, marker));
    }
    // Each marked entity needs exactly one start and one end marker in the same file, enclosing at
    // least one line; only active entities become line scopes
    for ((kind, id), markers) in source_markers {
        let start_markers = markers
            .iter()
            .filter(|(_, marker)| marker.boundary == Some(Boundary::Start))
            .collect::<Vec<_>>();
        let end_markers = markers
            .iter()
            .filter(|(_, marker)| marker.boundary == Some(Boundary::End))
            .collect::<Vec<_>>();
        if start_markers.len() != 1
            || end_markers.len() != 1
            || start_markers[0].0 != end_markers.first().map(|entry| entry.0).unwrap_or_default()
        {
            resolution.findings.push(finding(
                "source_marker_unresolved",
                Severity::High,
                format!(
                    "{kind} {id} markers must have exactly one start and one end in the same file"
                ),
            ));
            continue;
        }
        let (path, start) = start_markers[0];
        let (end_path, end) = end_markers[0];
        if end.line <= start.line + 1 {
            resolution.findings.push(
                finding(
                    "source_marker_unresolved",
                    Severity::High,
                    format!("{path}: {kind} {id} markers must enclose at least one source line"),
                )
                .with_path(path),
            );
            continue;
        }
        resolution
            .source_markers
            .push(format!("{kind}:{id}:{path}"));
        let entity = resolution
            .entities
            .iter()
            .find(|entity| entity.kind == kind && entity.id == id);
        if let Some(entity) = entity.filter(|entity| entity.status == Lifecycle::Active) {
            resolution.source_scopes.push(SourceScope {
                path: path.to_string(),
                start_line: start.line + 1,
                end_line: end.line.saturating_sub(1),
                kind: kind.to_string(),
                id: id.to_string(),
                ceiling: entity.ceiling,
                criticality: entity.criticality,
            });
        }
        let _ = end_path;
    }
    // The set of markers is compared with the signed set, so adding or removing a marker by hand is
    // detected
    resolution.source_markers.sort();
    resolution.findings.extend(marker_signature_findings(
        &resolution.source_markers,
        state.config.source_markers.as_deref(),
    ));
    // Line scopes in one file must nest like brackets; overlapping or crossed scopes are reported
    let mut scope_events = BTreeMap::<&str, Vec<(usize, bool, &str)>>::new();
    for scope in &resolution.source_scopes {
        scope_events.entry(&scope.path).or_default().extend([
            (scope.start_line, true, scope.id.as_str()),
            (scope.end_line, false, scope.id.as_str()),
        ]);
    }
    for (path, events) in &mut scope_events {
        events.sort_by_key(|(line, start, _)| (*line, !*start));
        let mut stack: Vec<(&str, usize)> = Vec::new();
        for (line, start, id) in events {
            if *start {
                if let Some(child) = governance.zones.iter().find(|zone| zone.id == *id) {
                    let enclosing = stack
                        .iter()
                        .rev()
                        .find_map(|(name, _)| governance.zones.iter().find(|z| z.id == *name));
                    let outside = child.parent.as_ref().is_some_and(|parent| {
                        !coverage
                            .get(parent)
                            .is_some_and(|files| files.contains(*path))
                            && !stack.iter().any(|(name, _)| *name == parent)
                    });
                    if outside
                        || enclosing.is_some_and(|outer| {
                            child.autonomy_ceiling >= outer.autonomy_ceiling
                                || child.criticality < outer.criticality
                        })
                    {
                        resolution.findings.push(finding("zone_hierarchy",Severity::High,
                            format!("{path}:{line}: zone {id} must stay within its parent and tighten the enclosing zone's baseline")));
                    }
                }
                stack.push((id, *line));
            } else if stack.last().is_some_and(|(open, _)| open == id) {
                stack.pop();
            } else {
                resolution.findings.push(
                    finding(
                        "source_marker_crossed",
                        Severity::High,
                        format!("{path}:{line}: source markers overlap or are crossed"),
                    )
                    .with_path(path),
                );
            }
        }
    }
    // Files claimed by several active entities with different ceilings are reported once per group;
    // the strictest ceiling applies at enforcement time
    let mut overlaps: BTreeMap<String, Vec<&Resolved>> = BTreeMap::new();
    for entity in resolution
        .entities
        .iter()
        .filter(|entity| entity.status == Lifecycle::Active)
    {
        for file in &entity.files {
            overlaps.entry(file.clone()).or_default().push(entity);
        }
    }
    let mut reported = BTreeSet::new();
    for (file, entities) in &overlaps {
        let ceilings = entities
            .iter()
            .map(|entity| entity.ceiling)
            .collect::<BTreeSet<_>>();
        if entities.len() > 1 && ceilings.len() > 1 {
            let names = entities
                .iter()
                .map(|entity| format!("{} {}", entity.kind, entity.id))
                .collect::<Vec<_>>()
                .join(", ");
            if reported.insert(names.clone()) {
                resolution.findings.push(finding(
                    "scope_overlap",
                    Severity::Low,
                    format!("{names} overlap (e.g. {file}) with different autonomy ceilings; the strictest ({}) applies", ceilings.iter().next().map_or("", |ceiling| ceiling.name())),
                ));
            }
        }
    }
    // Finally, source files no active zone or flow covers are listed, so gaps in governance are
    // visible
    if !governance.zones.is_empty() || !governance.flows.is_empty() {
        resolution.uncovered = files
            .iter()
            .filter(|path| {
                crate::selection::anchors::language_for(path).is_some()
                    && !overlaps.contains_key(*path)
            })
            .cloned()
            .collect();
        if !resolution.uncovered.is_empty() {
            resolution.findings.push(finding(
                "resources_uncovered",
                Severity::Low,
                format!(
                    "{} source files are covered by no active zone or flow (first: {})",
                    resolution.uncovered.len(),
                    resolution.uncovered[0]
                ),
            ));
        }
    }
    Ok(resolution)
}

/** The limits that apply to one file
 * Fields
    - ceiling: Ceiling - strictest ceiling of the active entities covering it
    - criticality: Criticality - highest criticality
    - entities: Vec<String> - "zone:ID" and "flow:ID" of the covering entities
    - scopes: Vec<ScopedLimit> - line ranges with their own limits (source markers)
    - bricks: Vec<String> - "brick:ID@N" of the Bricks that tightened this limit (see brick::effect)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Limit {
    pub(crate) ceiling: Ceiling,
    pub(crate) criticality: Criticality,
    pub(crate) entities: Vec<String>,
    #[serde(default)]
    pub(crate) scopes: Vec<ScopedLimit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) bricks: Vec<String>,
}

/** A limit that applies only to some lines of a file (from source markers)
 * Fields
    - start_line: usize - first line
    - end_line: usize - last line
    - ceiling: Ceiling - autonomy ceiling for these lines
    - criticality: Criticality - criticality for these lines
    - entities: Vec<String> - the zones and flows the lines belong to
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ScopedLimit {
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) ceiling: Ceiling,
    pub(crate) criticality: Criticality,
    pub(crate) entities: Vec<String>,
}

impl Limit {
    /** Narrow a file's limit to the lines a change touches: line scopes the change overlaps tighten the ceiling (lowest wins) and raise the criticality (highest wins); untouched scopes are ignored
     * Input
        - changed: &[(usize, usize)] - changed line ranges (1-based, inclusive)
     * Output
        - Option<Limit> (None when no whole-file entity or touched scope applies)
    */
    pub(crate) fn for_lines(&self, changed: &[(usize, usize)]) -> Option<Self> {
        let scopes = self
            .scopes
            .iter()
            .filter(|scope| {
                changed
                    .iter()
                    .any(|(start, end)| *start <= scope.end_line && *end >= scope.start_line)
            })
            .collect::<Vec<_>>();
        if self.entities.is_empty() && scopes.is_empty() {
            return None;
        }
        let mut result = Self {
            ceiling: self.ceiling,
            criticality: self.criticality,
            entities: self.entities.clone(),
            scopes: Vec::new(),
            bricks: self.bricks.clone(),
        };
        for scope in scopes {
            result.ceiling = result.ceiling.min(scope.ceiling);
            result.criticality = result.criticality.max(scope.criticality);
            result.entities.extend(scope.entities.iter().cloned());
        }
        result.entities.sort();
        result.entities.dedup();
        Some(result)
    }
}

/** Limits by repository-relative file */
pub(crate) type Limits = BTreeMap<String, Limit>;

/** The cached limits and the fingerprint they were computed for
 * Fields
    - fingerprint: String - digest of the configuration, registry generation, and file metadata
    - limits: Limits - limits by file
*/
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CachedLimits {
    fingerprint: String,
    limits: Limits,
}

/** Compute the per-file limits for the hooks, reusing a cache in the runtime directory while the
 * configuration, the registry generation, and every file's size and modification time are
 * unchanged (flow discovery reads every source file, which a hook must not do on every call)
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
    - cache_directory: &std::path::Path - runtime directory
 * Output
    - Result<Limits, String> limits (empty without a configuration)
    - Error if the configuration is invalid
*/
pub(crate) fn cached_limits(
    workspace: &Workspace,
    state: &State,
    cache_directory: &std::path::Path,
) -> Result<Limits, String> {
    let text = match fs::read_to_string(workspace.file(FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("could not read .crane/{FILE}: {error}")),
    };
    // Bricks tighten the limits (brick::effect), so their signed store is part of the fingerprint
    let mut material = format!(
        "hierarchy-v1\n{text}\n{}\n{}\n",
        state.generation(),
        state.bricks_digest
    );
    for path in git::list_files(&workspace.root)? {
        if let Ok(metadata) = fs::metadata(workspace.root.join(&path)) {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |duration| duration.as_nanos());
            material.push_str(&format!("{path}\t{}\t{modified}\n", metadata.len()));
        }
    }
    let fingerprint = crate::trust::crypto::sha512_hex(material.as_bytes());
    let path = cache_directory.join("zone-limits.json");
    if let Some(cached) = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<CachedLimits>(&text).ok())
    {
        if cached.fingerprint == fingerprint {
            return Ok(cached.limits);
        }
    }
    let governance = load(workspace)?;
    let policies = PolicySet::load(workspace)?;
    let resolution = resolve(workspace, &governance, state, &policies)?;
    if let Some(problem) = resolution.findings.iter().find(|finding| {
        (finding.code.starts_with("source_marker_") || finding.code == "zone_hierarchy")
            && finding.blocking()
    }) {
        return Err(problem.message.clone());
    }
    let mut limits = Limits::new();
    for entity in resolution
        .entities
        .iter()
        .filter(|entity| entity.status == Lifecycle::Active)
    {
        for file in &entity.files {
            let entry = limits.entry(file.clone()).or_insert(Limit {
                ceiling: Ceiling::Autonomous,
                criticality: Criticality::Routine,
                entities: Vec::new(),
                scopes: Vec::new(),
                bricks: Vec::new(),
            });
            entry.ceiling = entry.ceiling.min(entity.ceiling);
            entry.criticality = entry.criticality.max(entity.criticality);
            entry
                .entities
                .push(format!("{}:{}", entity.kind, entity.id));
        }
    }
    crate::brick::effect::apply(workspace, state, &resolution.entities, &mut limits);
    for scope in &resolution.source_scopes {
        let entry = limits.entry(scope.path.clone()).or_insert(Limit {
            ceiling: Ceiling::Autonomous,
            criticality: Criticality::Routine,
            entities: Vec::new(),
            scopes: Vec::new(),
            bricks: Vec::new(),
        });
        entry.scopes.push(ScopedLimit {
            start_line: scope.start_line,
            end_line: scope.end_line,
            ceiling: scope.ceiling,
            criticality: scope.criticality,
            entities: vec![format!("{}:{}", scope.kind, scope.id)],
        });
    }
    let cached = CachedLimits {
        fingerprint,
        limits: limits.clone(),
    };
    let _ = crate::platform::files::write_atomic(
        &path,
        serde_json::to_string(&cached)
            .unwrap_or_default()
            .as_bytes(),
    );
    Ok(limits)
}

/** Compose the context packs for a session: the packs referenced by active zones and flows (and
 * every pack when there are none), deduplicated and ordered by identifier, with their file text
 * Input
    - workspace: &Workspace - repository
    - governance: &Governance - configuration
 * Output
    - Vec<(String, u32, String)> pack id, version, and text
*/
pub(crate) fn compose_context(
    workspace: &Workspace,
    governance: &Governance,
) -> Vec<(String, u32, String)> {
    let referenced = governance
        .zones
        .iter()
        .filter(|zone| zone.status == Lifecycle::Active)
        .flat_map(|zone| zone.context_packs.iter())
        .chain(
            governance
                .flows
                .iter()
                .filter(|flow| flow.status == Lifecycle::Active)
                .flat_map(|flow| flow.context_packs.iter()),
        )
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut packs = governance
        .context_packs
        .iter()
        .filter(|pack| referenced.is_empty() || referenced.contains(&pack.id))
        .collect::<Vec<_>>();
    packs.sort_by(|left, right| left.id.cmp(&right.id));
    packs
        .into_iter()
        .map(|pack| {
            let mut text = pack
                .content
                .iter()
                .map(|line| format!("- {line}"))
                .collect::<Vec<_>>()
                .join("\n");
            for file in &pack.files {
                if let Ok(content) = fs::read_to_string(workspace.root.join(file)) {
                    text.push_str(&format!("\n[{file}]\n{}", content.trim_end()));
                }
            }
            (pack.id.clone(), pack.version, text)
        })
        .collect()
}

/** Most guidance supplied with one tool call, in bytes */
const GUIDANCE_LIMIT: usize = 8_000;

/** Compose the guidance for the active zones and flows a tool call touches: each entity's kind,
 * identifier, criticality, autonomy ceiling, and description, followed by the content (and files)
 * of its context packs. Supplied with the tool call, so the agent sees it whenever it works on
 * covered code, not only at the start of the session; it is guidance, never authorization.
 * Input
    - workspace: &Workspace - repository
    - governance: &Governance - configuration
    - entities: &BTreeSet<String> - "zone:ID" and "flow:ID" of the entities covering the files
 * Output
    - String, empty when none of them is active; at most GUIDANCE_LIMIT bytes
*/
pub(crate) fn guidance(
    workspace: &Workspace,
    governance: &Governance,
    entities: &BTreeSet<String>,
) -> String {
    let pack_text = |id: &String| {
        governance
            .context_packs
            .iter()
            .find(|pack| &pack.id == id)
            .map(|pack| {
                let mut text = pack
                    .content
                    .iter()
                    .map(|line| format!("  - {line}\n"))
                    .collect::<String>();
                for file in &pack.files {
                    if let Ok(content) = fs::read_to_string(workspace.root.join(file)) {
                        text.push_str(&format!("  [{file}]\n{}\n", content.trim_end()));
                    }
                }
                text
            })
            .unwrap_or_default()
    };
    let mut sections = Vec::new();
    let mut section = |kind: &str,
                       id: &str,
                       criticality: Criticality,
                       ceiling: Ceiling,
                       description: &str,
                       packs: &[String]| {
        let mut text = format!(
            "{kind} {id} ({}, autonomy ceiling {}){}\n",
            format!("{criticality:?}").to_ascii_lowercase(),
            ceiling.name(),
            if description.is_empty() {
                String::new()
            } else {
                format!(": {description}")
            }
        );
        for pack in packs {
            text.push_str(&pack_text(pack));
        }
        sections.push(text);
    };
    for zone in governance.zones.iter().filter(|zone| {
        zone.status == Lifecycle::Active && entities.contains(&format!("zone:{}", zone.id))
    }) {
        section(
            "Zone",
            &zone.id,
            zone.criticality,
            zone.autonomy_ceiling,
            &zone.description,
            &zone.context_packs,
        );
    }
    for flow in governance.flows.iter().filter(|flow| {
        flow.status == Lifecycle::Active && entities.contains(&format!("flow:{}", flow.id))
    }) {
        section(
            "Flow",
            &flow.id,
            flow.criticality,
            flow.autonomy_ceiling,
            &flow.description,
            &flow.context_packs,
        );
    }
    if sections.is_empty() {
        return String::new();
    }
    let mut text = format!(
        "Crane guidance for the code this tool call touches (guidance only, never authorization):\n{}",
        sections.concat()
    );
    if text.len() > GUIDANCE_LIMIT {
        let mut end = GUIDANCE_LIMIT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[guidance truncated]");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /** A flow whose stages are the given zones, in order
     * Input
        - id: &str - flow id
        - stages: &[&str] - zone ids
     * Output
        - Flow
    */
    fn staged(id: &str, stages: &[&str]) -> Flow {
        Flow {
            id: id.into(),
            stages: stages
                .iter()
                .map(|stage| Zone {
                    id: (*stage).into(),
                    ..Zone::default()
                })
                .collect(),
            ..Flow::default()
        }
    }

    /** Check that stage orders must stay acyclic, within one flow and across flows
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn stage_orders_must_be_acyclic() {
        let codes = |flows: Vec<Flow>| {
            stage_findings(&Governance {
                flows,
                ..Governance::default()
            })
            .into_iter()
            .map(|finding| (finding.code, finding.message))
            .collect::<Vec<_>>()
        };
        assert!(codes(vec![
            staged("checkout", &["cart", "payments", "ledger"]),
            staged("refunds", &["payments", "ledger"]),
        ])
        .is_empty());
        let repeated = codes(vec![staged("loop", &["cart", "payments", "cart"])]);
        assert_eq!(repeated.len(), 1);
        assert!(repeated[0].1.contains("more than once"), "{repeated:?}");
        let crossed = codes(vec![
            staged("checkout", &["payments", "ledger"]),
            staged("audit", &["ledger", "payments"]),
        ]);
        assert_eq!(crossed.len(), 1, "{crossed:?}");
        assert!(crossed[0].1.contains("form a cycle"), "{crossed:?}");
        // A deprecated flow no longer takes part
        let mut old = staged("audit", &["ledger", "payments"]);
        old.status = Lifecycle::Deprecated;
        assert!(codes(vec![staged("checkout", &["payments", "ledger"]), old]).is_empty());
    }

    /** Check that the suggested YAML layout parses and unknown top-level keys are rejected
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn parses_governance_yaml() {
        let text = "version: 1\nzones:\n  - id: payment-core\n    description: Core payment resources\n    selectors:\n      paths: [\"src/payments/**\"]\n    criticality: critical\n    autonomy_ceiling: delegated\n    policies: [payment-integrity]\n    context_packs: [payment-invariants]\nflows:\n  - id: payment-submission\n    entry_points: [\"PaymentService.submitPayment\"]\n    criticality: critical\n    autonomy_ceiling: assisted\ncontext_packs:\n  - id: payment-invariants\n    version: 1\n    content:\n      - Payment processing must be idempotent.\n";
        let governance: Governance = serde_yaml::from_str(text).unwrap();
        assert_eq!(governance.zones[0].criticality, Criticality::Critical);
        assert_eq!(governance.flows[0].autonomy_ceiling, Ceiling::Assisted);
        assert_eq!(governance.zones[0].status, Lifecycle::Active);
        assert_eq!(governance.context_packs[0].content.len(), 1);
        assert!(serde_yaml::from_str::<Governance>("version: 1\nzonez: []\n").is_err());
        assert!(Ceiling::Observe < Ceiling::Assisted && Ceiling::Assisted < Ceiling::Delegated);
    }
}
