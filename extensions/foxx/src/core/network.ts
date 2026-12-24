// The governed agent network in the editor, without the editor: the Crane arguments the sidebar runs
// ('crane inbox', 'crane message ...', 'crane agent list'), the shape of their JSON (contract
// crane-network/v1), delivery states in words, the preview shown before a request is sent, the
// reviewer's actions on a request, and the patch digest the broker records. Editor-independent, so
// it is unit-tested against JSON the real Crane CLI printed.

import { createHash } from "crypto";

import { Envelope, parseEnvelope } from "./anchors";

export { parseEnvelope };
export type { Envelope };

/** A message as an inbox lists it. */
export interface InboxItem {
  message_id: string;
  sequence: number;
  thread_id: string;
  run: string;
  causation_id: string | null;
  task_id: string;
  from: string;
  to: string;
  kind: string;
  subject: { revision: string; artifact_ref?: string | null; digest?: string | null; anchors?: string[]; zones?: string[]; flows?: string[] };
  payload: Record<string, unknown>;
  policy_version: string;
  sent_at: number;
  expires_at: number;
  remaining_hops: number;
  state: string;
  work: string | null;
  attempts: number;
  redelivery: boolean;
  lease: { holder: string; generation: number; epoch: number; expires_at: number } | null;
  reason: string | null;
  result: string | null;
  result_of: string | null;
  system: boolean;
}

/** The data of 'crane inbox --as NODE --format json'. */
export interface InboxData {
  node: string;
  operator: string;
  delivered: InboxItem[];
  open: InboxItem[];
  backpressure: boolean;
  in_flight: number;
}

/** One row of 'crane agent list --format json'. */
export interface AgentRow {
  id: string;
  role: string;
  provider: string;
  presence: "online" | "idle" | "disconnected" | "unknown";
  operator: "enabled" | "paused" | "draining" | "revoked" | "expired";
  stale_heartbeat: boolean;
  work: string;
  current_task: string | null;
  queue_depth: number;
  operations: string[];
  subscribes: string[];
  write_scopes: string[];
  credential: boolean;
}

/** A refusal in an envelope's data. */
export interface Refusal {
  code: string;
  message: string;
  next: string;
}

/** What a person asks for when requesting an inspection. */
export interface InspectionRequest {
  /** The node the session acts as (the editor). */
  from: string;
  /** The reviewer. */
  to: string;
  /** Short revision of the change. */
  revision: string;
  /** The patch file, relative to the repository or absolute. */
  patchFile: string;
  /** The question for the reviewer. */
  question: string;
  /** Due in minutes from now (optional). */
  dueMinutes?: number;
  /** Flows the change concerns (optional scope). */
  flows?: string[];
  /** The run to continue (optional). */
  run?: string;
  /** The message this resubmission answers (optional). */
  causation?: string;
}

/** A reviewer's result. */
export interface InspectionResult {
  node: string;
  messageId: string;
  verdict: "pass" | "changes_requested" | "fail";
  /** The digest of the patch the reviewer read. */
  digest: string;
  findings: string[];
  /** Evidence actually obtained (for example flow_context). */
  evidence: string[];
  lease: number;
}

/** The arguments of 'crane agent list'. */
export const agentsArgs = (): string[] => ["agent", "list", "--format", "json"];

/** The arguments of a node's inbox. */
export const inboxArgs = (node: string): string[] => ["inbox", "--as", node, "--format", "json"];

/** The arguments to accept (lease) a request. */
export const acceptArgs = (id: string, node: string): string[] => ["message", "accept", id, "--as", node, "--format", "json"];

/** The arguments to read an artifact through the broker. */
export const artifactArgs = (reference: string, node: string): string[] => ["message", "artifact", reference, "--as", node, "--format", "json"];

/** The arguments to fetch the Flow context of a request through the broker. */
export const contextArgs = (id: string, node: string): string[] => ["message", "context", id, "--as", node, "--format", "json"];

/**
 * The arguments to send an inspection request. The idempotency key is derived from the revision
 * and the patch digest, so sending the same request twice is one message.
 * @param request what to send
 * @param digest the patch digest (artifactDigest of its content)
 * @returns arguments
 */
export function requestArgs(request: InspectionRequest, digest: string): string[] {
  const args = ["message", "send", "--as", request.from, "--to", request.to, "--kind", "inspection.request", "--revision", request.revision, "--patch", request.patchFile];
  if (request.question.trim()) args.push("--question", request.question.trim());
  if (request.dueMinutes && request.dueMinutes > 0) args.push("--due", String(Math.round(request.dueMinutes)));
  if (request.flows && request.flows.length) args.push("--flows", request.flows.join(","));
  if (request.run) args.push("--run", request.run);
  if (request.causation) args.push("--causation", request.causation);
  args.push("--key", `vscode:${request.to}:${request.revision}:${digest.slice(0, 16)}`, "--format", "json");
  return args;
}

/**
 * The arguments to return a reviewer's result under its lease.
 * @param result the result
 * @returns arguments
 */
export function replyArgs(result: InspectionResult): string[] {
  const args = ["message", "reply", result.messageId, "--as", result.node, "--kind", "inspection.result", "--verdict", result.verdict, "--digest", result.digest];
  const findings = result.findings.map((finding) => finding.replace(/\s*\|\s*/g, " / ").trim()).filter(Boolean);
  if (findings.length) args.push("--finding", findings.join(" | "));
  for (const evidence of result.evidence) args.push("--evidence", evidence);
  args.push("--lease", String(result.lease), "--format", "json");
  return args;
}

/**
 * The digest the broker records for an artifact: Crane's domain-separated SHA-512 (prefix
 * "crane-digest\0", the length-prefixed domain "network/artifact/v1", the part count, and the
 * length-prefixed content; lengths as 64-bit big-endian).
 * @param content the artifact's text, exactly as sent
 * @returns 128 lowercase hex characters
 */
export function artifactDigest(content: string): string {
  const domain = Buffer.from("network/artifact/v1", "utf8");
  const body = Buffer.from(content, "utf8");
  const length = (value: number) => { const buffer = Buffer.alloc(8); buffer.writeBigUInt64BE(BigInt(value)); return buffer; };
  return createHash("sha512")
    .update(Buffer.from("crane-digest\0", "utf8"))
    .update(length(domain.length))
    .update(domain)
    .update(length(1))
    .update(length(body.length))
    .update(body)
    .digest("hex");
}

/**
 * The files a patch changes (its "+++ b/" lines), in order.
 * @param patch unified diff
 * @returns paths
 */
export function patchFiles(patch: string): string[] {
  const files: string[] = [];
  for (const line of patch.split(/\r?\n/)) {
    const match = /^\+\+\+ b\/(.+)$/.exec(line);
    if (match && !files.includes(match[1])) files.push(match[1]);
  }
  return files;
}

/** Delivery states in words (never by color alone). */
const STATES: Record<string, string> = {
  QUEUED: "Queued",
  WAITING_FOR_AGENT: "Waiting for the agent to connect",
  DELIVERED: "Delivered, not acknowledged",
  RECEIVED: "Received",
  ACCEPTED: "Accepted (being worked on)",
  COMPLETED: "Answered",
  FAILED: "Failed",
  EXPIRED: "Expired before anyone handled it",
  DEAD_LETTERED: "Not delivered",
  CANCELLED: "Cancelled",
  SUPERSEDED: "Superseded by a newer revision",
};

/**
 * A delivery state in words.
 * @param state delivery state
 * @returns label
 */
export function stateLabel(state: string): string {
  return STATES[state] ?? state.replace(/_/g, " ").toLowerCase();
}

/**
 * The text of a message for the sidebar: kind, counterpart, and what it is about.
 * @param item message
 * @param me the node viewing it
 * @returns label and description
 */
export function itemText(item: InboxItem, me: string): { label: string; description: string; tooltip: string } {
  const counterpart = item.from === me ? `to ${item.to}` : `from ${item.from}`;
  const verdict = typeof item.payload.verdict === "string" ? ` · ${String(item.payload.verdict).replace(/_/g, " ")}` : "";
  const label = `${item.kind}${verdict} ${counterpart}`;
  const description = `${stateLabel(item.state)}${item.redelivery ? " (redelivered)" : ""} · ${item.message_id}`;
  const lines = [
    `${item.message_id} ${item.kind} ${item.from} → ${item.to}`,
    `State: ${stateLabel(item.state)}${item.reason && item.reason !== item.state ? ` (${item.reason})` : ""}`,
    `Run ${item.run} · thread ${item.thread_id} · task ${item.task_id}`,
    `Revision ${item.subject.revision}${item.subject.artifact_ref ? ` · ${item.subject.artifact_ref} (${(item.subject.digest ?? "").slice(0, 16)})` : ""}`,
  ];
  if (typeof item.payload.question === "string") lines.push(`Question: ${item.payload.question}`);
  if (Array.isArray(item.payload.findings) && item.payload.findings.length) lines.push(`Findings: ${(item.payload.findings as unknown[]).map(findingText).join("; ")}`);
  if (typeof item.payload.due_at === "number") lines.push(`Due ${new Date((item.payload.due_at as number) * 1000).toISOString()}`);
  return { label, description, tooltip: lines.join("\n") };
}

/**
 * The text of one finding: Crane sends {summary, ...} objects; plain text is shown as it is.
 * @param finding finding
 * @returns text
 */
export function findingText(finding: unknown): string {
  if (finding && typeof finding === "object" && typeof (finding as { summary?: unknown }).summary === "string") return (finding as { summary: string }).summary;
  return typeof finding === "string" ? finding : JSON.stringify(finding);
}

/**
 * The preview shown before an inspection request is sent: recipient, scope, patch digest, due
 * time, and question, plus what the recipient may and may not do.
 * @param request the request
 * @param patch the patch text
 * @param recipient the recipient's row, when known
 * @returns lines
 */
export function previewLines(request: InspectionRequest, patch: string, recipient?: AgentRow): string[] {
  const digest = artifactDigest(patch);
  const files = patchFiles(patch);
  const lines = [
    `To: ${request.to}${recipient ? ` (${recipient.role}, ${recipient.provider}; ${presenceLabel(recipient)})` : ""}`,
    `Revision: ${request.revision}`,
    `Scope: ${files.length ? files.join(", ") : "the patch"}${request.flows && request.flows.length ? ` · flows ${request.flows.join(", ")}` : ""}`,
    `Patch digest: ${digest.slice(0, 16)}… (${Buffer.byteLength(patch, "utf8")} bytes)`,
    `Due: ${request.dueMinutes && request.dueMinutes > 0 ? `in ${Math.round(request.dueMinutes)} minutes` : "no due time"}`,
    `Question: ${request.question.trim() || "(none)"}`,
  ];
  if (recipient) {
    lines.push(recipient.write_scopes.length ? `The recipient may write ${recipient.write_scopes.join(", ")}.` : "The recipient may read the patch but cannot edit the checkout: a message never grants tool access.");
    if (recipient.presence === "unknown" || recipient.presence === "disconnected") lines.push("The recipient is not connected; the request waits until it is (WAITING_FOR_AGENT).");
    if (recipient.operator !== "enabled") lines.push(`The recipient is ${recipient.operator}; Crane will refuse or hold the request.`);
  }
  return lines;
}

/**
 * Presence and operator state in words; a stale heartbeat is not a pause.
 * @param agent agent row
 * @returns label
 */
export function presenceLabel(agent: Pick<AgentRow, "presence" | "operator" | "stale_heartbeat">): string {
  if (agent.operator !== "enabled") return agent.operator === "paused" ? "paused by an operator" : agent.operator;
  if (agent.stale_heartbeat) return "heartbeat stopped (not paused)";
  return { online: "online", idle: "idle", disconnected: "disconnected", unknown: "never connected" }[agent.presence];
}

/** A reviewer's action on a request. */
export interface ReviewerAction {
  id: "inspect" | "requestChanges" | "returnFinding";
  title: string;
  enabled: boolean;
  why?: string;
}

/**
 * The reviewer's actions on a request, with why one is unavailable.
 * @param item the message
 * @param me the node viewing it
 * @param operations the node's operations
 * @returns actions
 */
export function reviewerActions(item: InboxItem, me: string, operations: string[]): ReviewerAction[] {
  if (item.kind !== "inspection.request" || item.to !== me) return [];
  const open = !["COMPLETED", "CANCELLED", "SUPERSEDED", "EXPIRED", "DEAD_LETTERED", "FAILED"].includes(item.state);
  const canRead = operations.includes("artifact.read");
  const canAnswer = operations.includes("inspection.result");
  const why = !open ? `the request is ${stateLabel(item.state).toLowerCase()}` : undefined;
  return [
    { id: "inspect", title: "Inspect diff", enabled: open && canRead, why: why ?? (canRead ? undefined : "this node may not read artifacts") },
    { id: "requestChanges", title: "Request changes", enabled: open && canAnswer, why: why ?? (canAnswer ? undefined : "this node may not return inspection results") },
    { id: "returnFinding", title: "Return finding", enabled: open && canAnswer, why: why ?? (canAnswer ? undefined : "this node may not return inspection results") },
  ];
}

/**
 * The messages of one thread, oldest first.
 * @param items messages
 * @param thread thread id
 * @returns messages
 */
export function threadOf(items: InboxItem[], thread: string): InboxItem[] {
  return items.filter((item) => item.thread_id === thread).sort((a, b) => a.sequence - b.sequence);
}

/**
 * The text of a refused command: code, message, and the next step.
 * @param envelope Crane's envelope
 * @returns text
 */
export function refusalText(envelope: Envelope<{ refusal?: Refusal }> | undefined): string {
  const refusal = envelope?.data?.refusal;
  if (refusal) return `${refusal.code}: ${refusal.message}${refusal.next ? `. Next: ${refusal.next}` : ""}`;
  return envelope ? `${(envelope.reason_codes ?? []).join(", ")}: ${envelope.summary}` : "Crane printed no JSON";
}

/**
 * Whether a background refresh may change what is on screen: never while the person is typing
 * (an edit within the quiet period), so polling does not interrupt them.
 * @param lastEditAt when the person last edited (Unix milliseconds; 0 for never)
 * @param now now (Unix milliseconds)
 * @param quietMs the quiet period
 * @returns true when it may update
 */
export function mayUpdate(lastEditAt: number, now: number, quietMs = 4000): boolean {
  return now - lastEditAt >= quietMs;
}
