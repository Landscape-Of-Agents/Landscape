// Flow contracts, the editor-independent side: where a contract result is underlined (the earliest
// actionable place Crane names), the words of its diagnostic and its related path steps, the
// actions a diagnostic offers, the spec the sentence builder hands to 'crane flow contract
// compose', and the sentence a person reads back before composing. Crane evaluates, signs and
// decides; nothing here passes or fails a change, and a stale result is never shown as current.

/** One step of a witness path, as Crane reports it. */
export interface ContractStep {
  file: string;
  line: number;
  symbol: string;
  note: string;
}

/** An action Crane attached to a result. */
export interface ContractAction {
  label: string;
  kind: "open" | "run" | "inspect" | "review" | string;
  command?: string;
  file?: string;
  line?: number;
}

/** One rule result of a contract report (fields the editor uses). */
export interface ContractResult {
  rule: string;
  contract: string;
  contract_version: number;
  policy_version?: string;
  flow: string;
  template: string;
  title?: string;
  severity: "blocking" | "advisory" | string;
  enforced: boolean;
  stage: string;
  method: string;
  outcome: string;
  revision: string;
  headline: string;
  location: string;
  message: string;
  witness: ContractStep[];
  gap?: { code: string; message: string; evidence: string; path?: ContractStep[] } | null;
  limitations: string[];
  next: string;
  actions: ContractAction[];
}

/** The subject of a report. */
export interface ContractSubject {
  revision: string;
  worktree_digest?: string | null;
  policy_digest: string;
  base?: string | null;
  contracts?: { name: string; version: number; policy_version: string }[];
  flows?: string[];
}

/** A report ('crane flow contract verify|simulate'), or what 'explain' returns. */
export interface ContractReport {
  subject: ContractSubject;
  stage: string;
  outcome?: string;
  passes: boolean;
  results: ContractResult[];
  authority?: string;
}

/** What 'crane flow contract explain --format json' returns. */
export interface ExplainData extends ContractReport {
  stale: boolean;
  stale_reasons: string[];
  saved_at?: number;
  review_request?: string;
}

/** Where and how one result is shown in the editor. */
export interface ContractDiagnostic {
  /** Repository-relative file and 1-based line of the earliest actionable place. */
  file: string;
  line: number;
  severity: "error" | "warning" | "information";
  /** Stable code: the rule and its outcome ("ESC-02 VIOLATION"). */
  code: string;
  message: string;
  /** The path, condition, counterexample or gap, step by step. */
  related: { file: string; line: number; message: string }[];
  result: ContractResult;
}

/** Outcomes that need someone to act. */
const ACTIONABLE = new Set(["VIOLATION", "UNRESOLVED", "PENDING_EVIDENCE"]);

/** The words for each outcome (text always goes with color). */
export const OUTCOME_WORDS: Record<string, string> = {
  NOT_APPLICABLE: "not applicable",
  PENDING_EVIDENCE: "pending evidence",
  VIOLATION: "violation",
  SATISFIED: "satisfied",
  UNRESOLVED: "unresolved",
  EXCEPTION_APPLIED: "exception applied (not a pass)",
};

/**
 * The earliest actionable place of a result: the place Crane's "open" action names (for a
 * forbidden origin, the call that leaves it; otherwise the protected write on the path), else the
 * last step of the witness or the gap's path in a file. Undefined when the result has no place in
 * the code (a missing trace, a test that did not run).
 * @param result rule result
 * @returns file and line, or undefined
 */
export function placeOf(result: ContractResult): { file: string; line: number } | undefined {
  const open = result.actions.find((action) => action.kind === "open" && action.file);
  if (open?.file) return { file: open.file, line: Math.max(1, open.line ?? 1) };
  const steps = [...result.witness, ...(result.gap?.path ?? [])].filter((step) => step.file && !step.file.startsWith("trace:"));
  const last = steps[steps.length - 1];
  return last ? { file: last.file, line: Math.max(1, last.line) } : undefined;
}

/**
 * The severity a result shows with: an enforced violation is an error; an advisory violation, an
 * unresolved or pending result, and any result of a stale run are warnings or information. A stale
 * run is never shown as an error that a re-run could clear without the person seeing why.
 * @param result rule result
 * @param stale the result no longer describes the current code or policy
 * @returns severity
 */
export function severityOf(result: ContractResult, stale: boolean): ContractDiagnostic["severity"] {
  if (stale) return "information";
  if (result.outcome === "VIOLATION" && result.enforced) return "error";
  if (result.outcome === "UNRESOLVED" && result.enforced) return "error";
  return "warning";
}

/**
 * The diagnostic text of a result: headline, location, message, the evidence a gap needs, the
 * next step, and what kind of result it is (enforced or advisory, method, contract version).
 * @param result rule result
 * @param stale stale reasons (empty when current)
 * @returns text
 */
export function messageOf(result: ContractResult, stale: string[] = []): string {
  const kind = `${OUTCOME_WORDS[result.outcome] ?? result.outcome.toLowerCase()}, ${result.method}, ${result.enforced ? "blocking" : result.severity === "advisory" ? "advisory" : "not enforced at this stage"}`;
  const lines = [`${result.headline} [${kind}] (${result.contract} v${result.contract_version})`];
  if (stale.length) lines.unshift(`Stale result: ${stale.join("; ")}. It proves nothing about the current code; run 'crane flow contract verify' again.`);
  if (result.location) lines.push(result.location);
  lines.push(result.message);
  if (result.gap?.evidence) lines.push(`Evidence needed: ${result.gap.evidence}`);
  if (result.next) lines.push(`Next: ${result.next}`);
  return lines.join("\n");
}

/**
 * The diagnostics of a report: one per actionable result that has a place in the code, ordered by
 * file, line and rule. Results without a place are returned apart, for the panel.
 * @param report report or explain data
 * @param stale stale reasons (empty when current)
 * @returns diagnostics, and the actionable results with no place in the code
 */
export function diagnosticsFrom(report: Pick<ContractReport, "results">, stale: string[] = []): { placed: ContractDiagnostic[]; unplaced: ContractResult[] } {
  const placed: ContractDiagnostic[] = [];
  const unplaced: ContractResult[] = [];
  const seen = new Set<string>();
  for (const result of report.results ?? []) {
    if (!ACTIONABLE.has(result.outcome)) continue;
    const place = placeOf(result);
    if (!place) {
      unplaced.push(result);
      continue;
    }
    const key = `${result.contract}|${result.rule}|${result.outcome}|${place.file}|${place.line}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const steps = result.witness.length ? result.witness : result.gap?.path ?? [];
    placed.push({
      file: place.file,
      line: place.line,
      severity: severityOf(result, stale.length > 0),
      code: `${result.rule} ${result.outcome}`,
      message: messageOf(result, stale),
      related: steps.filter((step) => step.file && !step.file.startsWith("trace:")).map((step, index) => ({ file: step.file, line: Math.max(1, step.line), message: `${index + 1}. ${step.symbol ? `${step.symbol}: ` : ""}${step.note}` })),
      result,
    });
  }
  placed.sort((a, b) => a.file.localeCompare(b.file) || a.line - b.line || a.code.localeCompare(b.code));
  return { placed, unplaced };
}

/** A code action a contract diagnostic offers. */
export interface ContractQuickAction {
  title: string;
  kind: "open" | "run" | "review";
  /** For "open": where to go. */
  file?: string;
  line?: number;
  /** For "run" and "review": the arguments after "crane". */
  args?: string[];
}

/**
 * Split a Crane command line Crane printed ("crane flow contract verify NAME --tests") into the
 * arguments after "crane". Crane prints these without quoting; a word with a space is refused.
 * @param command command line
 * @returns arguments, or undefined when it is not a plain crane command
 */
export function craneArgs(command: string | undefined): string[] | undefined {
  const words = (command ?? "").trim().split(/\s+/).filter(Boolean);
  if (words[0] !== "crane" || words.length < 2) return undefined;
  return words.slice(1);
}

/**
 * The actions of a diagnostic: open the start of the path (the source the change came in from),
 * run the contract's tests, and request owner review. Only what Crane attached is offered; an
 * action Crane did not attach is not invented.
 * @param result rule result
 * @returns actions
 */
export function quickActions(result: ContractResult): ContractQuickAction[] {
  const out: ContractQuickAction[] = [];
  const steps = [...result.witness, ...(result.gap?.path ?? [])].filter((step) => step.file && !step.file.startsWith("trace:"));
  const first = steps[0];
  const place = placeOf(result);
  if (first && (!place || first.file !== place.file || Math.max(1, first.line) !== place.line)) {
    out.push({ title: `Open source: ${first.file}:${first.line} (where the path starts)`, kind: "open", file: first.file, line: Math.max(1, first.line) });
  } else if (place) {
    out.push({ title: `Open source: ${place.file}:${place.line}`, kind: "open", file: place.file, line: place.line });
  }
  const run = result.actions.find((action) => action.kind === "run");
  const runArgs = craneArgs(run?.command);
  if (runArgs) out.push({ title: run!.label, kind: "run", args: runArgs });
  const review = result.actions.find((action) => action.kind === "review");
  const reviewArgs = craneArgs(review?.command);
  if (reviewArgs) out.push({ title: "Request owner review", kind: "review", args: reviewArgs });
  return out;
}

/** The head of a contract the sentence builder fills in. */
export interface ComposeHead {
  name: string;
  flow: string;
  owner: string;
  scope: string;
  keys: string;
  protect: string;
  invalidate: string;
  tests: string;
  gate: string;
}

/** One rule the sentence builder fills in (fields by template). */
export interface ComposeRule {
  template: string;
  id: string;
  title?: string;
  severity?: string;
  evidence?: string[];
  remediation?: string;
  check?: string;
  expect?: boolean;
  from?: string;
  per?: string;
  duration?: string;
  event?: string;
  field?: string;
  name?: string;
}

/** The templates a person picks from (the same six Crane lists in 'crane flow contract templates'). */
export const TEMPLATES = ["required_check", "forbidden_path", "allowed_transition", "preserve_value", "required_test", "owner_approval"] as const;

/**
 * Split a comma-separated list.
 * @param text text
 * @returns items
 */
const list = (text: string | undefined): string[] => (text ?? "").split(",").map((item) => item.trim()).filter(Boolean);

/**
 * Split on the commas outside parentheses ("a(x, y), b(z)" → ["a(x, y)", "b(z)"]).
 * @param text text
 * @returns parts
 */
export function splitTop(text: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let current = "";
  for (const char of text) {
    if (char === "(") depth++;
    if (char === ")") depth = Math.max(0, depth - 1);
    if (char === "," && depth === 0) {
      parts.push(current);
      current = "";
    } else current += char;
  }
  parts.push(current);
  return parts.map((part) => part.trim()).filter(Boolean);
}

/**
 * Read a call the person typed ("slaElapsed(ticket.id, _)" or "slaElapsed").
 * @param text text
 * @returns name and args, or a problem
 */
export function parseCall(text: string): { call?: { name: string; args: string[] }; problem?: string } {
  const trimmed = text.trim();
  const match = /^([A-Za-z_$][\w$]*)\s*(?:\(([^()]*)\))?$/.exec(trimmed);
  if (!match) return { problem: `'${trimmed}' is not a function call such as check(ticket.id); operators, comparisons and nested calls are not supported here` };
  return { call: { name: match[1], args: list(match[2]) } };
}

/**
 * The spec 'crane flow contract compose --json' reads, built from the form; problems name the
 * field to fix. Crane checks it again (types, keys, endpoints) and is the authority.
 * @param head contract head
 * @param rules rules
 * @returns spec, or problems by field
 */
export function composeSpec(head: ComposeHead, rules: ComposeRule[]): { spec?: Record<string, unknown>; problems: Record<string, string> } {
  const problems: Record<string, string> = {};
  if (!/^[A-Za-z][\w]*$/.test(head.name.trim())) problems.name = "Give the contract a name of letters, digits and _ (EscalationEligibility).";
  if (!head.flow.trim()) problems.flow = "Pick the Flow the contract protects.";
  if (!head.owner.trim()) problems.owner = "Name the owner who approves changes.";
  if (!list(head.scope).length) problems.scope = "Give at least one file glob (src/tickets/**).";
  if (!list(head.keys).length) problems.keys = "Declare what identifies the subject (ticket.id, requested_level).";
  const protect = parseCall(head.protect);
  if (!protect.call) problems.protect = protect.problem ?? "Name the protected operation.";
  const invalidators = splitTop(head.invalidate).map(parseCall);
  const bad = invalidators.find((item) => !item.call);
  if (bad) problems.invalidate = bad.problem ?? "Check the state changes.";
  const ids = new Set<string>();
  const built = rules.map((rule, index) => {
    const at = `rule-${index}`;
    if (!/^[A-Za-z][\w-]*$/.test(rule.id.trim())) problems[`${at}-id`] = "Give the rule a stable id (ESC-02).";
    else if (ids.has(rule.id.trim())) problems[`${at}-id`] = `${rule.id} is used twice.`;
    ids.add(rule.id.trim());
    const out: Record<string, unknown> = { template: rule.template, id: rule.id.trim(), title: rule.title?.trim() ?? "", severity: rule.severity === "advisory" ? "advisory" : "blocking", evidence: rule.evidence ?? [], remediation: rule.remediation?.trim() ?? "" };
    switch (rule.template) {
      case "required_check": {
        const check = parseCall(rule.check ?? "");
        if (!check.call) problems[`${at}-check`] = check.problem ?? "Name the check.";
        out.check = check.call;
        out.expect = rule.expect !== false;
        break;
      }
      case "forbidden_path":
        if (!rule.from?.trim()) problems[`${at}-from`] = "Give the files it must not be reached from.";
        out.from = rule.from?.trim();
        break;
      case "allowed_transition":
        if (rule.duration?.trim()) {
          if (!/^\d+(ms|s|m|h|d)$/.test(rule.duration.trim())) problems[`${at}-duration`] = "Write a duration with its unit (240m, 4h).";
          if (!rule.event?.trim()) problems[`${at}-event`] = "Name the event the time counts from (createTicket).";
          out.duration = rule.duration.trim();
          out.event = rule.event?.trim();
        } else {
          if (!list(rule.per).length) problems[`${at}-per`] = "Give the keys it applies once per, or a duration.";
          out.per = list(rule.per);
        }
        break;
      case "preserve_value":
        if (!rule.field?.trim()) problems[`${at}-field`] = "Name the value that must not change (createdAt).";
        out.field = rule.field?.trim();
        break;
      case "required_test":
        if (!rule.name?.trim()) problems[`${at}-name`] = "Name the test that must pass.";
        out.name = rule.name?.trim();
        break;
      case "owner_approval":
        break;
      default:
        problems[`${at}-template`] = `'${rule.template}' is not a template.`;
    }
    return out;
  });
  if (!rules.length) problems.rules = "Add at least one rule.";
  if (Object.keys(problems).length) return { problems };
  return {
    problems,
    spec: {
      contract: {
        name: head.name.trim(),
        flow: head.flow.trim(),
        owner: head.owner.trim(),
        scope: list(head.scope),
        keys: list(head.keys),
        protect: protect.call,
        invalidate: invalidators.map((item) => item.call),
        tests: head.tests.trim(),
        gate: head.gate || "merge",
      },
      rules: built,
    },
  };
}

/**
 * The sentence a rule reads as, so the person can check it before composing.
 * @param rule rule
 * @param protect the protected operation's name
 * @returns sentence
 */
export function sentence(rule: ComposeRule, protect: string): string {
  const op = parseCall(protect).call?.name || "the protected operation";
  const level = rule.severity === "advisory" ? "Advisory" : "Blocking";
  switch (rule.template) {
    case "required_check":
      return `${level}: before ${op}, ${rule.check || "a check"} must return ${rule.expect === false ? "false" : "true"} for the same subject.`;
    case "forbidden_path":
      return `${level}: ${op} must not be reached from ${rule.from || "the given files"}.`;
    case "allowed_transition":
      return rule.duration ? `${level}: ${op} only ${rule.duration} or more after ${rule.event || "the starting event"}.` : `${level}: ${op} applies at most once per ${list(rule.per).join(", ") || "subject"}.`;
    case "preserve_value":
      return `${level}: ${rule.field || "the value"} keeps the value it was created with.`;
    case "required_test":
      return `${level}: the test ${rule.name ? `"${rule.name}"` : "named"} passes at the evaluated revision.`;
    case "owner_approval":
      return `${level}: the contract's owner signs off the evaluated revision.`;
    default:
      return `Unknown template '${rule.template}'.`;
  }
}

/**
 * Whether a repository-relative file is inside one of the globs (** any depth, * one segment).
 * The same shape of globs Crane matches; Crane decides what is in scope.
 * @param file repository-relative path with forward slashes
 * @param globs globs
 * @returns inside
 */
export function inScope(file: string, globs: string[]): boolean {
  return globs.some((glob) => {
    const pattern = glob
      .replace(/[.+^${}()|[\]\\]/g, "\\$&")
      .replace(/\*\*\/?/g, "\u0000")
      .replace(/\*/g, "[^/]*")
      .replace(/\?/g, "[^/]")
      .replace(/\u0000/g, "(?:.*/)?.*");
    return new RegExp(`^${pattern}$`).test(file);
  });
}
