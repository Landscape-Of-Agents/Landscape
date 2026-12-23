// Semantic anchors in the editor, without the editor: the Crane arguments the extension runs
// ('crane anchor ...' and 'crane context'), the shape of their JSON (contract crane-anchor/v1), and
// the text of decorations, hovers, and review choices. Every state is spelled out in words, never by
// color alone. Editor-independent, so it is unit-tested.

/** The contract version of anchor lookups this extension reads. */
export const ANCHOR_CONTRACT = "crane-anchor/v1";

/** One level of the breadcrumb of entities around a place, smallest first. */
export interface Crumb {
  level: number;
  kind: string;
  qualified: string;
  path: string;
  start_line: number;
  end_line: number;
  chosen: boolean;
}

/** An extracted fact with its evidence. */
export interface AnchorFact {
  kind: string;
  value: string;
  resolution: "RESOLVED" | "PARTIAL" | "UNRESOLVED";
  evidence_ref?: string;
  origin?: string;
}

/** A lookup object (the data of 'crane context --format json' and 'crane anchor show'). */
export interface Lookup {
  contract?: string;
  anchor_id: string | null;
  version: number | null;
  title: string | null;
  revision: string;
  binding: "RESOLVED" | "RELOCATED" | "AMBIGUOUS" | "UNRESOLVED" | "NONE";
  review: "CURRENT" | "STALE" | "PENDING" | "NONE";
  freshness: "FRESH" | "STALE" | "PREVIEW";
  meaning: string | null;
  header: string;
  entity: { kind: string; qualified: string; signature: string; path: string; start_line: number; end_line: number } | null;
  facts: AnchorFact[];
  hidden_facts: number;
  tests: { id?: string; name: string | null; resolution: string; origin?: string; evidence_ref?: string | null }[];
  owner: string | null;
  scope: { flow_id: string | null; zone_id: string | null; task_id: string | null; session_id: string | null };
  access: { read: boolean; edit: boolean; decision: string; rule_id: string | null; rules: string[] };
  obligation: string | null;
  restrictions: { rule_id: string | null; code: string; message: string }[];
  conflicts: { code: string; rules: string[]; message: string }[];
  policy: { mode: string; state: string; selection_id: string | null } | null;
  reasons: { code: string; message: string }[];
  changed_since_review?: { added: { kind: string; value: string }[]; removed: { kind: string; value: string }[] } | null;
  suggestions: { text: string; by: string; label: string }[];
  attestation: { state: string; reviewer?: string; reviewed_at?: number } | null;
  uses?: { method: string; items: { path: string; line: number }[]; hidden: number; more: number } | null;
  evidence?: { ref: string; path: string; start_line: number; end_line: number }[];
  text?: string;
  budget?: { tokens: number; used: number; method: string; truncated: boolean };
}

/** One row of the review queue ('crane anchor list --format json'). */
export interface QueueRow {
  anchor_id: string;
  version: number | null;
  title: string;
  status: "current" | "stale" | "ambiguous" | "missing" | "pending" | "changes_requested" | "rejected";
  owner: string | null;
  mode: string;
  reasons: { code: string; message: string }[];
  reviewed: { kind: string; qualified: string; path: string; line: number; end_line: number } | null;
  now: { kind: string; qualified: string; path: string; line: number; end_line: number } | null;
  pending_draft: boolean;
}

/** The envelope every Crane --format json command prints. */
export interface Envelope<T> {
  status: string;
  reason_codes: string[];
  summary: string;
  data?: T;
}

/** What the "Attach meaning" form collects. */
export interface MeaningInput {
  file: string;
  startLine: number;
  endLine?: number;
  scope?: number;
  meaning: string;
  title?: string;
  owner?: string;
  flow?: string;
  zone?: string;
  tests?: string[];
  mode?: "guidance" | "protect" | "target";
  buffer?: string;
  dryRun?: boolean;
}

/**
 * The place argument of a selection: one line, or a range.
 * @param file repository-relative path
 * @param startLine first line (1-based)
 * @param endLine last line, when a range was selected
 * @returns PATH:LINE or PATH:START-END
 */
export function placeOf(file: string, startLine: number, endLine?: number): string {
  return endLine && endLine > startLine ? `${file}:${startLine}-${endLine}` : `${file}:${startLine}`;
}

/**
 * The arguments of 'crane anchor add' for the form's values.
 * @param input form values
 * @returns arguments, ending with --format json
 */
export function addArgs(input: MeaningInput): string[] {
  const args = ["anchor", "add", "--at", placeOf(input.file, input.startLine, input.endLine), "--meaning", input.meaning];
  if (input.scope !== undefined && input.scope > 0) args.push("--scope", String(input.scope));
  const optional: [string, string | undefined][] = [
    ["--title", input.title],
    ["--owner", input.owner],
    ["--flow", input.flow],
    ["--zone", input.zone],
    ["--test", input.tests && input.tests.length ? input.tests.join(",") : undefined],
    ["--mode", input.mode && input.mode !== "guidance" ? input.mode : undefined],
    ["--buffer", input.buffer],
  ];
  for (const [flag, value] of optional) if (value && value.trim()) args.push(flag, value.trim());
  if (input.dryRun) args.push("--dry-run");
  args.push("--format", "json");
  return args;
}

/**
 * The arguments of a lookup at a place.
 * @param file repository-relative path
 * @param line line (1-based)
 * @param options agent view, task, session, and unsaved buffer
 * @returns arguments, ending with --format json
 */
export function contextArgs(file: string, line: number, options: { agent?: boolean; task?: string; session?: string; buffer?: string } = {}): string[] {
  const args = ["context", "--at", placeOf(file, line)];
  if (options.agent) args.push("--agent");
  if (options.task) args.push("--task", options.task);
  if (options.session) args.push("--session", options.session);
  if (options.buffer) args.push("--buffer", options.buffer);
  args.push("--format", "json");
  return args;
}

/** A reviewer's decision on a draft. */
export type Decision = "approve" | "approve-policy" | "reject" | "request-changes";

/**
 * The arguments of a review decision.
 * @param id anchor id
 * @param decision what the reviewer decided
 * @param reason why (recorded)
 * @param evidence the evidence digest the reviewer saw (approval of meaning only)
 * @returns arguments
 */
export function reviewArgs(id: string, decision: Decision, reason: string, evidence?: string): string[] {
  const args = ["anchor", "review", id, decision, "--reason", reason];
  if (evidence && decision === "approve") args.push("--evidence", evidence);
  args.push("--format", "json");
  return args;
}

/**
 * Parse the JSON envelope of a Crane command.
 * @param stdout what Crane printed
 * @returns the envelope, or undefined when it is not JSON
 */
export function parseEnvelope<T>(stdout: string): Envelope<T> | undefined {
  try {
    const value = JSON.parse(stdout) as Envelope<T>;
    return value && typeof value.status === "string" ? value : undefined;
  } catch {
    return undefined;
  }
}

/**
 * The review state in words.
 * @param lookup lookup
 * @returns label
 */
export function reviewLabel(lookup: Pick<Lookup, "review" | "binding" | "reasons" | "revision">): string {
  if (lookup.binding === "AMBIGUOUS") return "Ambiguous: a person must rebind it";
  if (lookup.binding === "UNRESOLVED") return "Unresolved: the code was not found";
  switch (lookup.review) {
    case "CURRENT":
      return `Current at ${lookup.revision.replace(/^worktree:/, "").slice(0, 4)}…${lookup.binding === "RELOCATED" ? " (moved)" : ""}`;
    case "STALE": {
      const reason = lookup.reasons.find((item) => item.code !== "COPY_EXISTS" && item.code !== "VERIFIED_MOVE");
      return `Stale${reason ? ` (${reason.code})` : ""}: review it again`;
    }
    case "PENDING":
      return "Pending review";
    default:
      return "No reviewed meaning";
  }
}

/**
 * What the session may do here, in words.
 * @param lookup lookup
 * @returns label
 */
export function accessLabel(lookup: Pick<Lookup, "access" | "scope">): string {
  const task = lookup.scope.task_id ? ` for ${lookup.scope.task_id}` : "";
  if (!lookup.access.read) return "Not readable in this session";
  if (lookup.access.edit) return `Edit allowed${task}`;
  if (lookup.access.decision === "REQUIRE_APPROVAL") return `Edit needs a person's approval${task}`;
  if (lookup.access.decision === "ERROR") return "Unknown: the guard could not decide";
  return `Read only${task}${lookup.access.rule_id ? ` (${lookup.access.rule_id})` : ""}`;
}

/**
 * The short label shown after the first line of an anchored entity.
 * @param row queue row
 * @returns label, e.g. "⚓ a-1 Eligibility · current"
 */
export function decorationLabel(row: Pick<QueueRow, "anchor_id" | "title" | "status" | "mode">): string {
  const status = row.status.replace(/_/g, " ");
  const mode = row.mode && row.mode !== "guidance" ? ` · ${row.mode}` : "";
  return `⚓ ${row.anchor_id} ${row.title} · ${status}${mode}`;
}

/**
 * The hover of an anchored entity, as Markdown lines. Commands are given as [label](command:...)
 * links built by the caller from the anchor id and place.
 * @param lookup lookup
 * @param links command links: evidence, uses, preview
 * @returns markdown
 */
export function hoverMarkdown(lookup: Lookup, links: { evidence: string; uses: string; preview: string }): string {
  const lines: string[] = [];
  const id = lookup.anchor_id ? ` · ${lookup.anchor_id}${lookup.version ? ` v${lookup.version}` : ""}` : "";
  lines.push(`**${escapeMarkdown(lookup.title ?? lookup.header)}**${id}`);
  lines.push("");
  lines.push("`" + lookup.header.replace(/`/g, "'") + "`");
  lines.push("");
  if (lookup.meaning) lines.push(escapeMarkdown(lookup.meaning), "");
  else lines.push("_No reviewed meaning is attached to this code; facts below are extracted only._", "");
  const reads = lookup.facts.filter((fact) => fact.kind === "reads").map((fact) => fact.value);
  if (reads.length) lines.push(`Reads: ${reads.map((value) => "`" + value + "`").join(" · ")}`);
  const writes = lookup.facts.filter((fact) => fact.kind === "writes").map((fact) => fact.value);
  if (writes.length) lines.push(`Writes: ${writes.map((value) => "`" + value + "`").join(" · ")}`);
  if (lookup.hidden_facts) lines.push(`_${lookup.hidden_facts} fact(s) hidden for this session_`);
  const scope = [lookup.scope.flow_id && `Flow ${lookup.scope.flow_id}`, lookup.scope.zone_id && `Zone ${lookup.scope.zone_id}`].filter(Boolean).join(" · ");
  lines.push("", "| | |", "|---|---|");
  lines.push(`| Scope | ${lookup.entity ? `${lookup.entity.kind} ${escapeMarkdown(lookup.entity.qualified)}, lines ${lookup.entity.start_line}–${lookup.entity.end_line}` : "—"}${scope ? ` (${scope})` : ""} |`);
  lines.push(`| Review | ${reviewLabel(lookup)} |`);
  lines.push(`| Access | ${accessLabel(lookup)} |`);
  if (lookup.owner) lines.push(`| Owner | ${escapeMarkdown(lookup.owner)} |`);
  const test = lookup.tests.find((item) => item.resolution === "RESOLVED");
  if (test) lines.push(`| Test | ${test.name ? escapeMarkdown(test.name) : "(description restricted)"} |`);
  if (lookup.policy && lookup.policy.state !== "NONE") lines.push(`| Policy | ${lookup.policy.mode}: ${lookup.policy.state.replace(/_/g, " ").toLowerCase()} |`);
  for (const restriction of lookup.restrictions) lines.push("", `**Restricted:** ${escapeMarkdown(restriction.message)} (${restriction.rule_id ?? restriction.code})`);
  for (const conflict of lookup.conflicts) lines.push("", `**Conflict:** ${escapeMarkdown(conflict.message)} (${conflict.rules.join(", ")})`);
  if (lookup.obligation) lines.push("", `**Must change:** ${escapeMarkdown(lookup.obligation)}`);
  const changed = lookup.changed_since_review;
  if (changed && (changed.added.length || changed.removed.length)) {
    const parts = changed.removed.map((fact) => `− ${fact.kind} ${fact.value}`).concat(changed.added.map((fact) => `+ ${fact.kind} ${fact.value}`));
    lines.push("", `**Changed since review:** ${escapeMarkdown(parts.join(" · "))}`);
  }
  if (lookup.freshness === "PREVIEW") lines.push("", "_Preview of unsaved changes: not signed, not used by CI._");
  if (lookup.suggestions.length) lines.push("", `_${lookup.suggestions.length} unreviewed suggestion(s) waiting_`);
  lines.push("", `[Show evidence](${links.evidence}) · [Where used](${links.uses}) · [Preview agent context](${links.preview})`);
  return lines.join("\n");
}

/**
 * Escape Markdown control characters in text that came from people or code.
 * @param text text
 * @returns escaped text
 */
export function escapeMarkdown(text: string): string {
  return text.replace(/[\\`*_{}\[\]()#+!|<>]/g, (character) => `\\${character}`);
}

/**
 * The breadcrumb as choices, smallest first, with the exact lines each covers.
 * @param crumbs breadcrumb
 * @returns label and description per level
 */
export function crumbChoices(crumbs: Crumb[]): { label: string; description: string; level: number }[] {
  return crumbs.map((crumb) => ({
    label: `${crumb.kind} ${crumb.qualified}`,
    description: `${crumb.path} lines ${crumb.start_line}–${crumb.end_line}${crumb.level === 0 ? " · smallest" : ""}`,
    level: crumb.level,
  }));
}

/** The modes a person can choose, with what each does (the existing rule semantics). */
export const MODES: { mode: "guidance" | "protect" | "target"; label: string; detail: string }[] = [
  { mode: "guidance", label: "Guidance", detail: "Agents are told the meaning; what they may change stays the same" },
  { mode: "protect", label: "Protect", detail: "After a separate policy approval, the lines must stay as they are (crane protect)" },
  { mode: "target", label: "Target", detail: "After a separate policy approval, the lines must change (crane target)" },
];

/** The statuses the review queue filters by. */
export const QUEUE_FILTERS = ["current", "stale", "ambiguous", "missing", "pending"] as const;

/**
 * The text of a review choice for a draft row.
 * @param row queue row
 * @returns decisions that apply to it, in order
 */
export function decisionsFor(row: Pick<QueueRow, "status" | "mode" | "pending_draft">): Decision[] {
  const decisions: Decision[] = [];
  if (row.pending_draft || row.status === "pending") decisions.push("approve", "request-changes", "reject");
  if (row.mode !== "guidance" && (row.status === "current" || row.pending_draft)) decisions.push("approve-policy");
  return decisions;
}
