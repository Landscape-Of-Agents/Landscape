// Session protection in the editor, without VS Code: the status item's text and tooltip, the
// six-row coverage table, blocked actions grouped by rule (each answering what was attempted,
// which rule applied, and what can be done next), and the commands a person may type. Everything
// is read from 'crane session status --format json'; Crane is the authority, the editor only shows
// what it says.

/** One row of the coverage table. */
export interface CoverageRow {
  layer: number;
  name: string;
  status: string;
  reason: string;
  fix: string;
}

/** The session, as 'crane session status' shows it. */
export interface SessionView {
  id: string;
  generation: number;
  state: string;
  state_reason?: string | null;
  agent: string;
  task: string;
  mode: string;
  policy_version: string;
  expires_at: number;
  remaining_seconds: number;
  operations: { used: number; max: number };
  write_scopes: string[];
  assessment?: string | null;
}

/** A group of blocked actions with one rule and tool. */
export interface Notice {
  rule: string;
  tool: string;
  count: number;
  authorization: string;
  ops: string[];
  resources: string[];
  which_rule: string;
  next: string;
}

/** A quarantined patch. */
export interface QuarantineItem {
  id: string;
  session: string;
  state: string;
  stage?: string;
  files?: string[];
  rules?: string[];
}

/** 'crane session status --format json' data. */
export interface ProtectionStatus {
  enabled: boolean;
  policy?: { state: string; policy_version?: string; minimum_mode?: string; reason?: string };
  session?: SessionView | null;
  sessions?: SessionView[];
  coverage?: CoverageRow[];
  counts?: { operations: number; prevented: number; observed: number; pending_approvals: number; quarantined: number };
  notices?: Notice[];
  pending_approvals?: { op: string; session: string; tool?: string; resources?: { path: string }[] }[];
  quarantine?: QuarantineItem[];
  evidence?: { ok: boolean; entries: number; findings: { code: string; message: string }[]; anchored?: string };
  last_verdict?: { assessment: string; head: string; base: string } | null;
}

/** Coverage states and the words, icon and tone the editor uses (never color alone). */
const COVERAGE: Record<string, [string, string, "ok" | "warn" | "bad" | "muted"]> = {
  active: ["Active", "✓", "ok"],
  observing: ["Observing only", "◐", "warn"],
  degraded: ["Degraded", "!", "warn"],
  blocked: ["Blocked", "✕", "bad"],
  missing: ["Missing", "✕", "bad"],
  unavailable: ["Unavailable", "✕", "bad"],
  off: ["Off", "–", "muted"],
  not_run: ["Not run", "–", "muted"],
};

/**
 * The words, icon and tone of a coverage state.
 * @param status coverage state
 * @returns [label, icon, tone]
 */
export function coverageLabel(status: string): [string, string, "ok" | "warn" | "bad" | "muted"] {
  return COVERAGE[status] ?? [status.replace(/_/g, " "), "?", "muted"];
}

/**
 * A duration in words.
 * @param seconds seconds
 * @returns "2h 5m", "12m", "40s"
 */
export function words(seconds: number): string {
  if (seconds >= 3600) return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`;
  if (seconds >= 60) return `${Math.floor(seconds / 60)}m`;
  return `${Math.max(0, Math.floor(seconds))}s`;
}

/**
 * The time left of a session now (the status carries its expiry, so the item stays right between
 * reads).
 * @param session the session
 * @param nowSeconds Unix seconds now
 * @returns seconds left (0 when expired)
 */
export function remaining(session: SessionView, nowSeconds: number): number {
  return Math.max(0, session.expires_at - nowSeconds);
}

/** What the status item shows. */
export interface StatusItem {
  /** Hidden for repositories that have not enabled session protection. */
  visible: boolean;
  text: string;
  tooltip: string;
  /** warning or error background, or none. */
  tone: "none" | "warning" | "error";
}

/**
 * The compact status item: mode, agent, task, and expiry, or why there is no protected session.
 * @param status the status
 * @param nowSeconds Unix seconds now
 * @returns the item
 */
export function statusItem(status: ProtectionStatus | undefined, nowSeconds: number): StatusItem {
  if (!status || !status.enabled) return { visible: false, text: "", tooltip: "", tone: "none" };
  if (status.policy && status.policy.state === "blocked") {
    return { visible: true, text: "$(shield) Protection blocked", tooltip: `Session protection: ${status.policy.reason ?? "the policy does not verify"}. Click for the fix.`, tone: "error" };
  }
  const session = status.session;
  if (!session || session.state === "closed" || session.state === "replaced") {
    const minimum = status.policy?.minimum_mode ?? "enforce";
    return { visible: true, text: "$(shield) No session", tooltip: `Session protection is on (minimum ${minimum}); agents cannot change files until a person starts a session. Click for details.`, tone: "warning" };
  }
  const left = remaining(session, nowSeconds);
  const ended = session.state !== "active" || left === 0;
  const state = left === 0 && session.state === "active" ? "expired" : session.state;
  const text = ended
    ? `$(shield) ${session.mode} · ${session.agent} · ${session.task} · ${state}`
    : `$(shield) ${session.mode} · ${session.agent} · ${session.task} · ${words(left)}`;
  const counts = status.counts;
  const tooltip = [
    `Session ${session.id} (generation ${session.generation}) ${state}`,
    `Agent ${session.agent} · task ${session.task} · mode ${session.mode}`,
    ended ? "" : `${words(left)} left · operations ${session.operations.used}/${session.operations.max}`,
    counts ? `${counts.prevented} prevented · ${counts.pending_approvals} waiting for approval · ${counts.quarantined} quarantined` : "",
    "Click to open Session protection.",
  ].filter(Boolean).join("\n");
  return { visible: true, text, tooltip, tone: state === "revoked" || state === "expired" ? "error" : state === "paused" || (counts?.pending_approvals ?? 0) > 0 ? "warning" : "none" };
}

/** A blocked action, as the editor explains it. */
export interface Explained {
  attempted: string;
  rule: string;
  next: string;
  count: number;
  ops: string[];
}

/**
 * Explain a group of blocked actions: what was attempted, which rule applied, what can be done next.
 * @param notice the group
 * @returns the three answers
 */
export function explain(notice: Notice): Explained {
  const files = notice.resources.filter((item) => !item.startsWith("command:") && !item.startsWith("outside:"));
  const target = files.length ? ` on ${files.join(", ")}` : notice.resources.some((item) => item.startsWith("command:")) ? " (a shell command)" : "";
  const verb = notice.authorization === "WOULD_DENY" ? "would have been stopped" : notice.authorization === "REQUIRE_APPROVAL" ? "waits for an owner" : "was stopped";
  return {
    attempted: `${notice.tool || "A tool"}${target} ${verb}${notice.count > 1 ? ` (${notice.count}×)` : ""}`,
    rule: `${notice.rule}: ${notice.which_rule}`,
    next: notice.next,
    count: notice.count,
    ops: notice.ops,
  };
}

/**
 * The editor's one-line notification for newly blocked actions, grouped by rule so repeats do not
 * stack up.
 * @param before the notices already shown
 * @param after the notices now
 * @returns one line per group that grew, or none
 */
export function newNotices(before: Notice[], after: Notice[]): string[] {
  const seen = new Map(before.map((notice) => [`${notice.rule}|${notice.tool}`, notice.count]));
  return after
    .filter((notice) => notice.count > (seen.get(`${notice.rule}|${notice.tool}`) ?? 0))
    .map((notice) => {
      const grown = notice.count - (seen.get(`${notice.rule}|${notice.tool}`) ?? 0);
      const explained = explain(notice);
      return `Crane ${notice.authorization === "REQUIRE_APPROVAL" ? "is holding" : "blocked"} ${notice.tool || "a tool"}${grown > 1 ? ` ${grown}×` : ""}: ${explained.rule}. Next: ${explained.next}`;
    });
}

/**
 * Whether a value is an ID Crane issued (checked before it reaches a command line).
 * @param prefix ses, op, or q
 * @param value value
 * @returns valid
 */
export function validId(prefix: "ses" | "op" | "q", value: unknown): value is string {
  return typeof value === "string" && new RegExp(`^${prefix}_[0-9a-f]{8,32}$`).test(value);
}
