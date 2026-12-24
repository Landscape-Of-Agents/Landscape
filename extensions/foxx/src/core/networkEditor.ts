// The agent network editor's pure side: the Crane arguments each edit runs ('crane network
// node|edge|join|limits', presets, 'crane agent switch', the delivery controls), the graph the
// panel draws from a topology and a live snapshot ('crane run live'), and the checks a form runs
// before it asks Crane. Editor-independent, so it is unit-tested. Crane validates every edit again
// and is the authority; nothing here signs or activates anything.

/** A node of a topology, as 'crane network show' reports it (fields the editor uses). */
export interface TopologyNode {
  id: string;
  role: string;
  provider: string;
  owner?: string;
  operations: string[];
  read_scopes: string[];
  write_scopes: string[];
  commands: string[];
  subscribes: string[];
  activation?: string;
  parent?: string | null;
}

/** An edge of a topology. */
export interface TopologyEdge {
  id: string;
  from: string;
  to: string;
  kinds: string[];
  intent?: string;
  prerequisite?: boolean;
  delivery?: string;
  bound?: { max_iterations: number; counts_verdict: string; progress?: string; exit?: string } | null;
}

/** A join (a gate a node waits behind). */
export interface TopologyJoin {
  id: string;
  node: string;
  from: string[];
  mode: string;
  verdict?: string;
}

/** A topology. */
export interface Topology {
  task_id?: string;
  nodes: TopologyNode[];
  edges: TopologyEdge[];
  joins?: TopologyJoin[];
  completes_on?: string[];
  limits?: { max_hops?: number; max_messages_per_thread?: number; deadline_seconds?: number };
}

/** A live snapshot, as 'crane run live' reports it. */
export interface LiveSnapshot {
  at: number;
  held: number;
  runs: {
    id: string;
    task_id: string;
    state: string;
    at: string[];
    hops_used: number;
    max_hops: number;
    started_at: number;
    active: { node: string | null; message_id: string; kind: string; from: string; since: number | null; text?: string | null }[];
    waiting: { to: string; message_id: string; kind: string; from: string; state: string; edge?: string | null; since: number | null; text?: string | null }[];
    events?: { at: number; message_id: string; kind: string; from: string; to: string; state: string; reason: string }[];
  }[];
  nodes: { id: string; provider: string; presence: string; operator: string; working: number; queued: number; held: number; running?: string | null; running_since?: number | null; wakeable?: boolean }[];
  edges: { id: string; from: string; to: string; delivery: string; held: boolean; in_flight: number }[];
}

/** The shapes 'crane network init' builds. */
export const SHAPES = ["pipeline", "ring", "fanout", "blank", "review"] as const;

/** The providers a node can use. */
export const PROVIDERS = ["local", "claude", "codex", "gemini", "copilot"] as const;

/** Node fields the form edits, with the 'crane network node' flag of each. */
export const NODE_FIELDS: { field: string; flag: string; list?: boolean }[] = [
  { field: "role", flag: "--role" },
  { field: "provider", flag: "--provider" },
  { field: "owner", flag: "--owner" },
  { field: "ops", flag: "--ops", list: true },
  { field: "read", flag: "--read", list: true },
  { field: "write", flag: "--write", list: true },
  { field: "subscribes", flag: "--subscribes", list: true },
  { field: "activation", flag: "--activation" },
];

/** Edge fields the form edits, with the 'crane network edge' flag of each. */
export const EDGE_FIELDS: { field: string; flag: string }[] = [
  { field: "from", flag: "--from" },
  { field: "to", flag: "--to" },
  { field: "kinds", flag: "--kinds" },
  { field: "intent", flag: "--intent" },
  { field: "bound", flag: "--bound" },
  { field: "counts", flag: "--counts" },
  { field: "delivery", flag: "--delivery" },
];

/** A name Crane accepts for a node, edge or join id. */
const ID = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/;

/**
 * Why an id is not acceptable, or undefined when it is.
 * @param id id
 * @param taken ids already used
 * @returns problem
 */
export function idProblem(id: string, taken: string[] = []): string | undefined {
  if (!id.trim()) return "Give it a name.";
  if (!ID.test(id)) return "Use letters, digits, '.', '_' or '-' (up to 64), starting with a letter or digit.";
  if (taken.includes(id)) return `'${id}' is already used.`;
  return undefined;
}

/**
 * A comma-separated list, trimmed, without empty items.
 * @param text text
 * @returns items
 */
export const listOf = (text: unknown): string[] => String(text ?? "").split(",").map((item) => item.trim()).filter(Boolean);

/**
 * Text a value from the page holds ("" when absent).
 * @param value value
 * @returns text
 */
const textOf = (value: unknown): string => (typeof value === "string" ? value.trim() : typeof value === "number" ? String(value) : "");

/**
 * The arguments of 'crane network init' for a shape.
 * @param values shape, nodes (comma-separated), provider, laps, task, force
 * @returns arguments, or a problem
 */
export function presetArgs(values: Record<string, unknown>): { args?: string[]; problem?: string } {
  const shape = textOf(values.shape);
  if (!(SHAPES as readonly string[]).includes(shape)) return { problem: `Choose a shape: ${SHAPES.join(", ")}.` };
  const args = ["network", "init", "--preset", shape];
  if (shape !== "review") {
    const nodes = listOf(values.nodes);
    if (shape !== "blank" && nodes.length < 2) return { problem: "Name at least two nodes, separated by commas." };
    for (const node of nodes) { const problem = idProblem(node); if (problem) return { problem: `${node}: ${problem}` }; }
    if (new Set(nodes).size !== nodes.length) return { problem: "Each node needs its own name." };
    if (nodes.length) args.push("--nodes", nodes.join(","));
    const provider = textOf(values.provider);
    if (provider) args.push("--provider", provider);
    const laps = textOf(values.laps);
    if (shape === "ring" && laps) {
      if (!/^[1-9][0-9]?$/.test(laps)) return { problem: "Laps is a whole number from 1 to 99." };
      args.push("--laps", laps);
    }
  }
  const task = textOf(values.task);
  if (task) args.push("--task", task);
  if (values.force === true) args.push("--force");
  return { args };
}

/**
 * The arguments of 'crane network node add|set|remove'.
 * @param verb add, set or remove
 * @param id node id
 * @param values the form (fields of NODE_FIELDS; lists comma-separated); set sends only fields
 *   that were given and changed
 * @param before the node as it is (set), to send only what changed
 * @returns arguments
 */
export function nodeArgs(verb: "add" | "set" | "remove", id: string, values: Record<string, unknown> = {}, before?: TopologyNode): string[] {
  const args = ["network", "node", verb, id];
  if (verb === "remove") return args;
  const current: Record<string, string> = before ? {
    role: before.role, provider: before.provider, owner: before.owner ?? "", ops: before.operations.join(","), read: before.read_scopes.join(","),
    write: before.write_scopes.join(","), subscribes: before.subscribes.join(","), activation: before.activation ?? "",
  } : {};
  for (const { field, flag, list } of NODE_FIELDS) {
    // A field the form did not send stays as it is (only a sent, emptied list clears)
    if (!(field in values) || values[field] === undefined) continue;
    const value = list ? listOf(values[field]).join(",") : textOf(values[field]);
    if (!value && verb === "add") continue;
    if (before && value === (current[field] ?? "")) continue;
    if (!value && !list) continue;
    args.push(flag, value);
  }
  return args;
}

/**
 * The arguments of 'crane network edge add|set|remove'.
 * @param verb add, set or remove
 * @param id edge id
 * @param values from, to, kinds, intent, bound, counts, delivery, prerequisite (boolean), withResults (boolean)
 * @param before the edge as it is (set)
 * @returns arguments, or a problem
 */
export function edgeArgs(verb: "add" | "set" | "remove", id: string, values: Record<string, unknown> = {}, before?: TopologyEdge): { args?: string[]; problem?: string } {
  const args = ["network", "edge", verb, id];
  if (verb === "remove") return { args };
  if (verb === "add" && (!textOf(values.from) || !textOf(values.to))) return { problem: "An edge needs a sender (from) and a recipient (to)." };
  const bound = textOf(values.bound);
  if (bound && !/^[1-9][0-9]{0,2}$/.test(bound)) return { problem: "The loop bound is a whole number of messages (1 to 999)." };
  const current: Record<string, string> = before ? {
    from: before.from, to: before.to, kinds: before.kinds.join(","), intent: before.intent ?? "", delivery: before.delivery ?? "auto",
    bound: before.bound ? String(before.bound.max_iterations) : "", counts: before.bound ? before.bound.counts_verdict : "",
  } : {};
  for (const { field, flag } of EDGE_FIELDS) {
    const value = field === "kinds" ? listOf(values[field]).join(",") : textOf(values[field]);
    if (!value) continue;
    if (before && value === (current[field] ?? "")) continue;
    args.push(flag, value);
  }
  if (before?.bound && !bound) args.push("--no-bound");
  if (values.prerequisite === true && !before?.prerequisite) args.push("--prerequisite");
  if (values.prerequisite === false && before?.prerequisite) args.push("--no-prerequisite");
  if (verb === "add" && values.withResults === true) args.push("--with-results");
  return { args };
}

/**
 * The arguments of 'crane network join add|remove'.
 * @param verb add or remove
 * @param id join id
 * @param values node, from (comma-separated), mode, verdict
 * @returns arguments
 */
export function joinArgs(verb: "add" | "remove", id: string, values: Record<string, unknown> = {}): string[] {
  const args = ["network", "join", verb, id];
  if (verb === "remove") return args;
  args.push("--node", textOf(values.node), "--from", listOf(values.from).join(","));
  if (textOf(values.mode)) args.push("--mode", textOf(values.mode));
  if (textOf(values.verdict)) args.push("--verdict", textOf(values.verdict));
  return args;
}

/**
 * The arguments of 'crane network limits'.
 * @param values maxHops, maxPerThread, deadline (seconds), completesOn (comma-separated or "any")
 * @returns arguments, or a problem
 */
export function limitsArgs(values: Record<string, unknown>): { args?: string[]; problem?: string } {
  const args = ["network", "limits"];
  const numbers: [string, string][] = [["maxHops", "--max-hops"], ["maxPerThread", "--max-per-thread"], ["deadline", "--deadline"]];
  for (const [field, flag] of numbers) {
    const value = textOf(values[field]);
    if (!value) continue;
    if (!/^[1-9][0-9]*$/.test(value)) return { problem: `${flag.slice(2)} is a whole number.` };
    args.push(flag, value);
  }
  const completes = textOf(values.completesOn);
  if (completes) args.push("--completes-on", completes);
  return args.length > 2 ? { args } : { problem: "Change at least one limit." };
}

/**
 * The arguments of 'crane agent switch' (a model change writes the unsigned adapter settings; a
 * provider change edits the draft, which an admin approves).
 * @param node node
 * @param model model, or "" for the provider's default
 * @param reason why (recorded)
 * @param provider a new provider (optional)
 * @returns arguments
 */
export function switchArgs(node: string, model: string, reason: string, provider?: string): string[] {
  const args = ["agent", "switch", node];
  if (model.trim()) args.push("--model", model.trim()); else args.push("--default");
  if (provider?.trim()) args.push("--provider", provider.trim());
  return args.concat(["--reason", reason]);
}

/** The delivery controls a person runs (each needs the admin key, so they run in a terminal). */
export const DELIVERY_ACTIONS = ["hold", "release", "drop", "retry", "redirect"] as const;

/**
 * The command line of a delivery control, quoted for a terminal.
 * @param action hold, release, drop, retry, redirect, edge_hold or edge_release
 * @param id message id (or edge id for edge_*)
 * @param reason why
 * @param to the new recipient (redirect)
 * @returns command line after the Crane executable
 */
export function deliveryLine(action: string, id: string, reason: string, to?: string): string {
  const quoted = shellQuote(reason);
  if (action === "edge_hold" || action === "edge_release") return `network edge ${action.slice(5)} ${id} --reason ${quoted}`;
  if (action === "redirect") return `message redirect ${id} --to ${to ?? "NODE"} --reason ${quoted}`;
  return `message ${action} ${id} --reason ${quoted}`;
}

/**
 * Quote text for a POSIX or PowerShell terminal (single quotes; a single quote doubled for
 * PowerShell is not portable, so single quotes are dropped from the text).
 * @param text text
 * @returns quoted
 */
export function shellQuote(text: string): string {
  return `'${text.replace(/'/g, "")}'`;
}

/** A node of the drawing (the shared webview graph's model). */
export interface DrawNode {
  id: string;
  kind: "item";
  name: string;
  sub: string;
  tone: "ok" | "busy" | "attention" | "bad" | "off";
}

/** An edge of the drawing. */
export interface DrawEdge {
  from: string;
  to: string;
  kind: "plain" | "bound" | "held" | "busy";
  id: string;
}

/**
 * The drawing of a topology with its live state: a node that holds work is busy, one with held
 * messages needs attention, a revoked or paused one is off; an edge held by a person is drawn as
 * held, one carrying messages as busy.
 * @param topology topology
 * @param live snapshot (optional)
 * @param models the model each node's adapter uses (node → model)
 * @returns nodes and edges
 */
export function drawing(topology: Topology, live?: LiveSnapshot, models: Record<string, string | null | undefined> = {}): { nodes: DrawNode[]; edges: DrawEdge[] } {
  const nodeState = new Map((live?.nodes ?? []).map((node) => [node.id, node]));
  const edgeState = new Map((live?.edges ?? []).map((edge) => [edge.id, edge]));
  const nodes = topology.nodes.map((node): DrawNode => {
    const state = nodeState.get(node.id);
    const tone = !state ? "ok" : state.operator !== "enabled" ? "off" : state.held ? "attention" : state.working ? "busy" : "ok";
    const doing = state?.working ? `working${state.running ? " · running" : ""}` : state?.queued ? `${state.queued} queued` : state?.held ? `${state.held} held` : state?.presence ?? "";
    return { id: node.id, kind: "item", name: node.id, sub: [node.provider + (models[node.id] ? `/${models[node.id]}` : ""), doing].filter(Boolean).join(" · "), tone };
  });
  const edges: DrawEdge[] = [];
  for (const edge of topology.edges) {
    const state = edgeState.get(edge.id);
    const kind = state?.held || edge.delivery === "hold" ? "held" : state?.in_flight ? "busy" : edge.bound ? "bound" : "plain";
    for (const to of edge.to.startsWith("fleet:") ? [] : [edge.to]) edges.push({ from: edge.from, to, kind, id: edge.id });
  }
  return { nodes, edges };
}

/**
 * One line per run of a snapshot: where it is, and how long it has run.
 * @param live snapshot
 * @returns lines
 */
export function liveLines(live: LiveSnapshot): string[] {
  return live.runs.map((run) => `${run.id} (${run.task_id}) ${run.state.toLowerCase()} · at ${run.at.join(", ") || "—"} · hops ${run.hops_used}/${run.max_hops} · ${Math.round((live.at - run.started_at) / 1000)}s`);
}
