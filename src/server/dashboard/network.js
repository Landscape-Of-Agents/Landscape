"use strict";
// The DataSea Agents section: Network, Inbox, and Runs of a repository's governed agent network, as
// the latest member's machine reported it (crane network; structure and state only: payloads,
// findings, questions, patches, credentials, and code never leave a machine).
//   Network  the signed topology as a graph and as an equivalent table: node cards (name, role,
//            provider, presence, work, task, queue depth, last contact), labeled edges, a legend,
//            search, filters, collapsed fleets, and a drawer per node with its permissions, parent,
//            pending messages, decisions, and the controls (pause, resume, drain, revoke, reroute) as
//            the exact commands an admin runs on a machine. A stale heartbeat is shown apart from a
//            pause. Positions are saved in this browser and, with 'crane network layout', in the
//            unsigned layout file, never in the signed topology. A draft's validation findings show
//            the exact invalid path on the graph.
//            Without a network, "Create review workflow" builds a draft (task, agents, roles,
//            connections, limits), previews a message, and shows the permissions diff; a person
//            activates it on a machine with 'crane network diff' and 'crane network approve'.
//   Inbox    open messages per recipient with their delivery state, and dead letters with reasons
//   Runs     each run's ordered handoff, gates, loop counters, and the decisions behind each step
//   Live     the snapshot the machine took when it uploaded: which node holds each run's work, what
//            waits where, held edges and messages (with the release/drop commands), each node's
//            model, session totals, and the model recommendation with its switch command. It is
//            labeled with its age: DataSea is only as fresh as the last upload ('crane run watch'
//            and the VS Code live panel are the live views). The page re-reads the report every 30
//            seconds while it is open.
// Nothing is changed from here: every control is a signed admin action on a machine.
// Data: GET /api/network (the last status a member's machine reported).
// The pure functions are in window.FOXX_NETWORK_LIB so they can be tested without a browser.

(function (root) {
  // ------------------------------------------------------------------ pure functions

  const ROLE_ORDER = ["editor", "reviewer", "tester"];
  const KIND_OPERATION = {
    "inspection.request": "inspection.request", "inspection.result": "inspection.result", "work.request": "work.request",
    "approval.request": "approval.request", acceptance: "work.report", progress: "work.report", completion: "work.report", failure: "work.report",
  };
  const PRESENCE = {
    online: ["Online", "ok", "Connected and working"],
    idle: ["Idle", "info", "Connected, nothing leased"],
    disconnected: ["Disconnected", "warn", "Not seen within 90 seconds"],
    unknown: ["Never connected", "", "No contact yet: messages wait for the agent"],
  };
  const OPERATOR = {
    enabled: ["Enabled", "ok"], paused: ["Paused", "warn"], draining: ["Draining", "info"], revoked: ["Revoked", "bad"], expired: ["Expired", "bad"],
  };
  const DELIVERY_TONE = {
    QUEUED: "info", WAITING_FOR_AGENT: "warn", DELIVERED: "info", RECEIVED: "info", ACCEPTED: "info", COMPLETED: "ok",
    FAILED: "bad", EXPIRED: "bad", DEAD_LETTERED: "bad", CANCELLED: "", SUPERSEDED: "", HELD: "warn",
  };
  /** Snapshots older than this (milliseconds) are called out as stale */
  const STALE_MS = 10 * 60 * 1000;

  /** The operation a message kind needs. */
  const operationOf = (kind) => KIND_OPERATION[kind] || "message.send";

  /** Members of a fleet address ("fleet:ID"), or the address itself. */
  function membersOf(topology, address) {
    if (!String(address).startsWith("fleet:")) return [address];
    const fleet = (topology.fleets || []).find((item) => "fleet:" + item.id === address);
    return fleet ? fleet.members.slice() : [];
  }

  /**
   * The graph to draw: nodes (a collapsed fleet is one node) and edges (one per declared edge and
   * recipient), each with a label naming its kinds and bound.
   */
  function graphOf(topology, collapsed) {
    const folded = new Map();
    for (const fleet of topology.fleets || []) if ((collapsed || []).includes("fleet:" + fleet.id)) for (const member of fleet.members) folded.set(member, "fleet:" + fleet.id);
    const shown = (id) => folded.get(id) || id;
    const nodes = [];
    const seen = new Set();
    for (const node of topology.nodes || []) {
      const id = shown(node.id);
      if (seen.has(id)) continue;
      seen.add(id);
      if (id !== node.id) {
        const fleet = (topology.fleets || []).find((item) => "fleet:" + item.id === id);
        nodes.push({ id, fleet: true, role: node.role, members: fleet ? fleet.members.slice() : [] });
      } else nodes.push({ id, fleet: false, role: node.role, provider: node.provider });
    }
    const edges = [];
    const keys = new Set();
    for (const edge of topology.edges || []) {
      const recipients = String(edge.to).startsWith("fleet:") && (collapsed || []).includes(edge.to) ? [edge.to] : membersOf(topology, edge.to);
      for (const recipient of recipients) {
        const from = shown(edge.from), to = shown(recipient);
        const key = edge.id + ">" + from + ">" + to;
        if (keys.has(key)) continue;
        keys.add(key);
        edges.push({ id: edge.id, from, to, kinds: edge.kinds.slice(), bound: edge.bound || null, prerequisite: Boolean(edge.prerequisite), label: edgeLabel(edge) });
      }
    }
    return { nodes, edges };
  }

  /** The label of an edge: its kinds, and its loop bound when it closes a cycle. */
  function edgeLabel(edge) {
    return edge.kinds.join(", ") + (edge.bound ? " · at most " + edge.bound.max_iterations + "× " + edge.bound.counts_verdict : "") + (edge.prerequisite ? " · prerequisite" : "");
  }

  /**
   * Positions: saved ones first, else columns by role (editor, reviewer, tester); nodes of other
   * roles (pipelines, rings, fan-outs) go in columns by their distance from the first node along
   * unbounded edges, so a chain reads left to right.
   */
  function positionsOf(graph, saved) {
    const places = {};
    const columns = new Map();
    const depth = new Map();
    if (graph.nodes.length) {
      const queue = [graph.nodes[0].id];
      depth.set(queue[0], 0);
      while (queue.length) {
        const id = queue.shift();
        for (const edge of graph.edges) if (edge.from === id && !edge.bound && !depth.has(edge.to)) { depth.set(edge.to, depth.get(id) + 1); queue.push(edge.to); }
      }
    }
    const known = graph.nodes.some((node) => ROLE_ORDER.includes(node.role));
    for (const node of graph.nodes) {
      const index = ROLE_ORDER.indexOf(node.role);
      const column = index >= 0 ? index : known ? ROLE_ORDER.length : (depth.has(node.id) ? depth.get(node.id) : depth.size);
      const row = columns.get(column) || 0;
      columns.set(column, row + 1);
      places[node.id] = { x: 40 + column * 260, y: 40 + row * 150 };
    }
    for (const [id, place] of Object.entries((saved && saved.nodes) || {})) if (places[id] && Number.isFinite(place.x) && Number.isFinite(place.y)) places[id] = { x: place.x, y: place.y };
    return places;
  }

  /** The table view: one row per edge, the same edges the graph draws, in the same order. */
  function tableOf(graph) {
    return graph.edges.map((edge) => ({ edge: edge.id, from: edge.from, to: edge.to, kinds: edge.kinds.join(", "), bound: edge.bound ? edge.bound.max_iterations + "× " + edge.bound.counts_verdict + ", then " + edge.bound.exit : "", prerequisite: edge.prerequisite ? "yes" : "" }));
  }

  /** Whether an agent row matches the search text and the filters (presence, operator, role). */
  function matches(agent, query, filters) {
    const text = String(query || "").trim().toLowerCase();
    if (text && ![agent.id, agent.role, agent.provider, agent.owner, agent.current_task].some((value) => String(value || "").toLowerCase().includes(text))) return false;
    if (filters && filters.presence && agent.presence !== filters.presence) return false;
    if (filters && filters.operator && agent.operator !== filters.operator) return false;
    if (filters && filters.role && agent.role !== filters.role) return false;
    if (filters && filters.stale && !agent.stale_heartbeat) return false;
    return true;
  }

  /**
   * A preview of one message against a topology, from what the page knows: the sender's operation,
   * an edge carrying the kind, and the recipient's subscription. Labeled a preview: the broker
   * decides with the signed policy, budgets, gates, and payload checks this page cannot see.
   */
  function preview(topology, from, to, kind) {
    const steps = [];
    const sender = (topology.nodes || []).find((node) => node.id === from);
    if (!sender) return { decision: "DENY", code: "UNKNOWN_NODE", steps: ["'" + from + "' is not a node"] };
    const operation = operationOf(kind);
    if (!sender.operations.includes(operation)) return { decision: "DENY", code: "OPERATION_NOT_ALLOWED", steps: ["'" + from + "' does not hold " + operation + ", which " + kind + " needs"] };
    steps.push("'" + from + "' holds " + operation);
    const edge = (topology.edges || []).find((item) => item.from === from && membersOf(topology, item.to).includes(to) && item.kinds.includes(kind));
    if (!edge) return { decision: "DENY", code: "NO_EDGE", steps: steps.concat(["no edge carries " + kind + " from '" + from + "' to '" + to + "'"]) };
    steps.push("edge '" + edge.id + "' carries " + kind + (edge.bound ? " (at most " + edge.bound.max_iterations + "× " + edge.bound.counts_verdict + ")" : ""));
    const recipient = (topology.nodes || []).find((node) => node.id === to);
    if (!recipient || !(recipient.subscribes || []).includes(kind)) return { decision: "DENY", code: "NOT_SUBSCRIBED", steps: steps.concat(["'" + to + "' does not subscribe to " + kind]) };
    steps.push("'" + to + "' subscribes to " + kind);
    const gate = (topology.joins || []).find((join) => join.node === to);
    if (gate) steps.push("gate '" + gate.id + "' holds '" + to + "' until " + gate.mode + " of " + gate.from.join(", ") + " return " + gate.verdict);
    return { decision: "ALLOW", code: "EDGE_PERMITS", steps, gate: gate ? gate.id : null };
  }

  /** The first cycle among edges without a loop bound (fleets expanded), as a node path. */
  function unboundedCycle(topology) {
    const next = new Map();
    for (const edge of topology.edges || []) {
      if (edge.bound) continue;
      for (const to of membersOf(topology, edge.to)) { if (!next.has(edge.from)) next.set(edge.from, new Set()); next.get(edge.from).add(to); }
    }
    const state = new Map();
    const stack = [];
    let found = null;
    function visit(node) {
      if (found) return;
      state.set(node, 1);
      stack.push(node);
      for (const to of [...(next.get(node) || [])].sort()) {
        if (found) return;
        if (state.get(to) === 1) { found = stack.slice(stack.indexOf(to)).concat([to]); return; }
        if (!state.has(to)) visit(to);
      }
      stack.pop();
      state.set(node, 2);
    }
    for (const node of [...next.keys()].sort()) if (!state.has(node)) visit(node);
    return found;
  }

  /** The edges along a path ([a, b, c] → the a→b and b→c edge keys), to mark them on the graph. */
  function pathEdges(path) {
    const keys = new Set();
    for (let index = 0; index + 1 < (path || []).length; index += 1) keys.add(path[index] + ">" + path[index + 1]);
    return keys;
  }

  /** Quote a value for a shell command. */
  const quote = (value) => /^[A-Za-z0-9_.\/:@*-]+$/.test(String(value)) ? String(value) : "'" + String(value).replace(/'/g, "'\\''") + "'";

  /**
   * The review workflow a form describes, as the topology 'crane network init --preset review'
   * would draft (editor → reviewer → tester, a bounded revision edge, a bounded failure edge, and a
   * gate that holds the tester until the reviewer passes), and the commands that draft and activate
   * it on a machine.
   */
  function draftFrom(form) {
    const revisions = Math.max(1, Math.min(10, Number(form.revisions) || 2));
    const write = String(form.write || "src/**").split(",").map((item) => item.trim()).filter(Boolean);
    const suite = String(form.suite || "npm test").trim();
    const owner = String(form.owner || "").trim() || "OWNER";
    const providers = form.providers || {};
    const budgets = { max_messages: 20, max_runtime_seconds: 900, max_spend_units: 0 };
    const node = (id, operations, extra) => Object.assign({ id, role: id, provider: providers[id] || "local", owner, operations, read_scopes: ["**"], write_scopes: [], commands: [], subscribes: [], delegation_ceiling: [], budgets, approval_required: [], activation: "hold", result_evidence: [] }, extra);
    const bound = (verdict) => ({ max_iterations: revisions, counts_verdict: verdict, progress: "new_revision", deadline_seconds: 3600, exit: "stop_run" });
    const topology = {
      format: "crane-network-topology/v1", tenant_id: form.tenant || "default", repository_id: form.repository || "", task_id: form.task || null,
      nodes: [
        node("editor", ["message.send", "artifact.read", "flow.context.read", "inspection.request", "work.request", "work.accept", "work.report", "checkout.write"], { write_scopes: write, subscribes: ["inspection.result", "completion", "failure", "progress", "context"] }),
        node("reviewer", ["artifact.read", "flow.context.read", "work.accept", "work.report", "inspection.result"], { subscribes: ["inspection.request", "context", "change.summary", "cancellation"], result_evidence: ["flow_context"] }),
        node("tester", ["artifact.read", "work.accept", "work.report", "suite.run"], { commands: [suite], subscribes: ["work.request", "change.summary", "dependency.ready", "cancellation"], result_evidence: ["suite"] }),
      ],
      edges: [
        { id: "e-inspect", from: "editor", to: "reviewer", intent: "Ask the reviewer to inspect the exact patch", kinds: ["inspection.request", "change.summary", "context"], prerequisite: false },
        { id: "e-revise", from: "reviewer", to: "editor", intent: "Return the finding; a change request sends the patch back for one revision", kinds: ["inspection.result"], prerequisite: false, bound: bound("changes_requested") },
        { id: "e-test", from: "editor", to: "tester", intent: "Hand the approved revision to the tester", kinds: ["work.request", "change.summary"], prerequisite: false },
        { id: "e-report", from: "tester", to: "editor", intent: "Report the suite's outcome; a failure sends the work back for a fix", kinds: ["completion", "failure", "progress"], prerequisite: false, bound: bound("fail") },
      ],
      joins: [{ id: "j-reviewed", node: "tester", mode: "all", from: ["reviewer"], verdict: "pass" }],
      fleets: [],
      limits: { max_hops: Number(form.max_hops) || 24, max_messages_per_thread: 16, deadline_seconds: 14400, max_spend_units: 0 },
    };
    const init = ["crane network init --preset review", form.task ? "--task " + quote(form.task) : null, form.tenant ? "--tenant " + quote(form.tenant) : null, "--write " + quote(write.join(",")), "--suite " + quote(suite), "--revisions " + revisions].filter(Boolean).join(" ");
    return { topology, commands: [init, "crane network diff", "crane network approve --confirm VERSION --reason " + quote("review workflow for " + (form.task || "the task"))] };
  }

  /** The permissions a topology grants, as "+" lines (what activation would add). */
  function grants(topology) {
    const lines = [];
    for (const node of topology.nodes || []) {
      lines.push("+ " + node.id + " (" + node.role + ", " + node.provider + "): " + node.operations.join(", "));
      lines.push("    writes " + (node.write_scopes.length ? node.write_scopes.join(", ") : "nothing") + (node.commands.length ? " · runs " + node.commands.join(", ") : ""));
    }
    for (const edge of topology.edges || []) lines.push("+ " + edge.id + " " + edge.from + " → " + edge.to + ": " + edgeLabel(edge));
    for (const join of topology.joins || []) lines.push("+ gate " + join.id + ": " + join.node + " waits for " + join.mode + " of " + join.from.join(", ") + " (" + join.verdict + ")");
    return lines;
  }

  /**
   * The live picture in a report: per node, the work it holds (run, kind, message, since) and what
   * waits for it; held and busy edges; the snapshot's time. Empty when the report has none.
   */
  function liveOf(report) {
    const live = (report && report.live) || {};
    const active = {}, waiting = {}, inFlight = {}, held = new Set();
    for (const run of live.runs || []) {
      for (const item of run.active || []) if (item.node) (active[item.node] = active[item.node] || []).push({ run: run.id, kind: item.kind, message_id: item.message_id, since: item.since });
      for (const item of run.waiting || []) (waiting[item.to] = waiting[item.to] || []).push({ run: run.id, kind: item.kind, message_id: item.message_id, state: item.state, edge: item.edge, since: item.since });
    }
    for (const edge of live.edges || []) { if (edge.held) held.add(edge.id); if (edge.in_flight) inFlight[edge.id] = edge.in_flight; }
    return { at: live.at || (report && report.generated_at) || null, runs: live.runs || [], active, waiting, held, inFlight };
  }

  /** How old a snapshot is, in words, and whether that is stale. */
  function freshness(at, now) {
    if (!at) return { text: "no live snapshot in this report (the machine runs an older Crane)", stale: true };
    const age = Math.max(0, now - at);
    const text = age < 60000 ? "less than a minute ago" : age < 3600000 ? Math.round(age / 60000) + " min ago" : Math.round(age / 3600000) + " h ago";
    return { text, stale: age > STALE_MS };
  }

  /** The command a person runs on a machine to control one message's delivery or an edge. */
  function deliveryCommand(action, id, extra) {
    const reason = " --reason " + quote((extra && extra.reason) || "...");
    if (action === "redirect") return "crane message redirect " + id + " --to " + ((extra && extra.to) || "NODE") + reason;
    if (action === "edge_hold" || action === "edge_release") return "crane network edge " + action.slice(5) + " " + id + reason;
    return "crane message " + action + " " + id + reason;
  }

  /** The admin command for a control on a node. */
  function controlCommand(action, node, extra) {
    const reason = " --reason " + quote((extra && extra.reason) || "...");
    if (action === "reroute") return "crane agent reroute " + node + " --to " + ((extra && extra.to) || "NODE") + reason;
    if (action === "revoke") return "crane agent revoke " + node + reason + ((extra && extra.confirmed) ? " --yes" : "");
    return "crane agent " + action + " " + node + reason;
  }

  root.FOXX_NETWORK_LIB = { operationOf, membersOf, graphOf, edgeLabel, positionsOf, tableOf, matches, preview, unboundedCycle, pathEdges, draftFrom, grants, controlCommand, liveOf, freshness, deliveryCommand, quote, PRESENCE, OPERATOR };

  // ------------------------------------------------------------------ the pages (browser only)

  if (typeof document === "undefined") return;
  window.FOXX_PAGES = window.FOXX_PAGES || {};

  const CSS = `
.nw { display: grid; gap: 14px; }
.nw-bar { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.nw-bar input[type=search], .nw-bar select, .nw-form input, .nw-form select { padding: 7px 9px; border: 1px solid var(--line-2); border-radius: 8px; background: var(--panel); color: var(--ink); font: inherit; }
.nw-bar input[type=search] { flex: 1; min-width: 200px; }
.nw-split { display: grid; grid-template-columns: minmax(0, 1fr) 340px; gap: 14px; align-items: start; }
.nw-canvas { position: relative; min-height: 420px; border: 1px solid var(--line); border-radius: 12px; background: var(--panel); overflow: auto; }
.nw-canvas svg.edges { position: absolute; inset: 0; pointer-events: none; }
.nw-node { position: absolute; width: 210px; display: grid; gap: 3px; padding: 10px; border: 1px solid var(--line-2); border-radius: 12px; background: var(--panel); color: var(--ink); text-align: left; font: inherit; cursor: pointer; box-shadow: 0 1px 2px rgba(0,0,0,.06); }
.nw-node[aria-pressed="true"] { border-color: var(--accent); box-shadow: 0 0 0 1px var(--accent); }
.nw-node.dim { opacity: .35; }
.nw-node.bad { border-color: var(--bad); }
.nw-node h3 { margin: 0; font-size: 14px; }
.nw-node .meta { font-size: 12px; color: var(--muted); }
.nw-legend { display: flex; flex-wrap: wrap; gap: 10px; font-size: 12px; color: var(--muted); }
.nw-legend span { display: inline-flex; gap: 6px; align-items: center; }
.nw-line { display: inline-block; width: 24px; border-top: 2px solid var(--ink-2); }
.nw-line.bound { border-top-style: dashed; border-color: var(--accent); }
.nw-line.pre { border-top-width: 3px; border-color: var(--info); }
.nw-line.bad { border-color: var(--bad); }
.nw-line.held { border-top-style: dotted; border-color: var(--warn, #b7791f); }
.nw-node.live { border-color: var(--ok, #2f855a); box-shadow: 0 0 0 2px var(--ok, #2f855a); }
.nw-swatch-live { display: inline-block; width: 14px; height: 10px; border-radius: 3px; border: 1px solid var(--ok, #2f855a); box-shadow: 0 0 0 2px var(--ok, #2f855a); }
.nw-node .now { font-size: 12px; font-weight: 600; color: var(--ok, #2f855a); }
.nw-live { display: grid; gap: 6px; padding: 10px 12px; border: 1px solid var(--line); border-radius: 12px; background: var(--panel); font-size: 13px; }
.nw-live ul { margin: 0; padding-left: 18px; }
.nw-drawer { display: grid; gap: 10px; padding: 12px; border: 1px solid var(--line); border-radius: 12px; background: var(--panel); position: sticky; top: 12px; }
.nw-drawer h2 { margin: 0; font-size: 16px; }
.nw-drawer dl { display: grid; grid-template-columns: max-content 1fr; gap: 4px 10px; margin: 0; font-size: 12.5px; }
.nw-drawer dt { color: var(--muted); }
.nw-drawer dd { margin: 0; overflow-wrap: anywhere; }
.nw-command { display: grid; gap: 4px; }
.nw-command code, .nw-pre { display: block; padding: 6px 8px; border-radius: 6px; background: var(--panel-2); border: 1px solid var(--line); font: 12px/1.4 var(--mono); white-space: pre-wrap; overflow-wrap: anywhere; }
.nw-controls { display: flex; flex-wrap: wrap; gap: 6px; }
.nw-table { width: 100%; border-collapse: collapse; font-size: 13px; }
.nw-table th, .nw-table td { text-align: left; padding: 6px 8px; border-bottom: 1px solid var(--line); vertical-align: top; }
.nw-table caption { text-align: left; font-weight: 600; padding: 6px 0; }
.nw-steps { display: grid; gap: 6px; margin: 0; padding: 0; list-style: none; }
.nw-steps li { display: grid; grid-template-columns: 60px 1fr auto; gap: 8px; padding: 8px; border: 1px solid var(--line); border-radius: 10px; background: var(--panel); font-size: 13px; }
.nw-form { display: grid; gap: 10px; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); }
.nw-form label { display: grid; gap: 4px; font-size: 12.5px; color: var(--muted); }
@media (max-width: 960px) { .nw-split { grid-template-columns: 1fr; } .nw-drawer { position: static; } }
`;
  const LIB = root.FOXX_NETWORK_LIB;
  const LAYOUT_KEY = () => "foxx-network-layout:" + (window.FOXX_REPOSITORY_ID ? window.FOXX_REPOSITORY_ID() : "");

  function injectStyle() {
    if (document.getElementById("nw-style")) return;
    document.head.append(h("style", { id: "nw-style" }, CSS));
  }
  const tag = (pair, title) => pair ? h("span", { class: "chip " + (pair[1] || ""), title: title || pair[2] || undefined }, pair[0]) : null;
  const deliveryChip = (state) => h("span", { class: "chip " + (DELIVERY_TONE[state] || "") }, String(state || "—").replace(/_/g, " ").toLowerCase());
  const copyButton = (command, label) => h("button", { class: "btn", type: "button", onclick: async (event) => { try { await navigator.clipboard.writeText(command); event.target.textContent = "Copied"; } catch (error) { event.target.textContent = "Select the command to copy"; } } }, label || "Copy");
  const commandBox = (title, command) => h("div", { class: "nw-command" }, h("span", { class: "muted" }, title), h("code", {}, command), h("div", {}, copyButton(command)));

  /** Load the report; a missing network is a value, not an error. */
  async function load(main) {
    if (needRepository(main)) return null;
    injectStyle();
    try { return await api("/api/network"); }
    catch (error) { if (error.status === 404) { main.append(h("div", { class: "notice" }, error.message)); return null; } throw error; }
  }
  function head(main, title, text, data) {
    main.append(h("div", { class: "page-head" }, h("div", {}, h("h1", {}, title),
      h("p", {}, text + " Reported by " + ((data.reported_by && (data.reported_by.login || data.reported_by.name)) || "a member's machine") + " at " + dt(data.reported_at) + (data.policy_version ? " · policy " + data.policy_version : "") + ". Payloads and code stay on machines; every control runs on a machine with Crane."))));
  }

  // -------------------------------------------------------------- Network

  /**
   * Re-read the report every 30 seconds while the page is open; call update with a newer report.
   * The timer stops once holder leaves the page.
   */
  function refreshing(holder, data, update) {
    const timer = setInterval(async () => {
      if (!document.body.contains(holder)) { clearInterval(timer); return; }
      try {
        const next = await api("/api/network");
        if (next && (next.generated_at !== data.generated_at || next.reported_at !== data.reported_at)) { data = next; update(next); }
      } catch (error) { /* the next tick tries again */ }
    }, 30000);
  }

  /** The live snapshot strip: its age, honestly labeled, and where each run was. */
  function liveStrip(data) {
    const live = LIB.liveOf(data);
    const fresh = LIB.freshness(live.at, Date.now());
    const runs = live.runs.filter((run) => run.state === "RUNNING" || run.state === "PAUSED" || (run.active || []).length || (run.waiting || []).length);
    return h("section", { class: "nw-live", "aria-label": "Live snapshot" },
      h("div", {}, h("b", {}, "As of the last upload"), live.at ? " (" + dt(live.at) + ", " + fresh.text + ")" : " — " + fresh.text, fresh.stale ? h("span", { class: "chip warn", title: "DataSea shows what the machine uploaded; it is not a live connection" }, " stale") : null),
      h("p", { class: "muted" }, "Not a live connection: DataSea shows what a machine uploaded. For live progress run 'crane run watch' on the machine, or open the network live panel in VS Code."),
      runs.length ? h("ul", {}, runs.map((run) => h("li", {}, h("b", {}, run.id), " task " + run.task_id + " ", chip(run.state), " · at " + ((run.at || []).join(", ") || "—") + " · hops " + run.hops_used + "/" + run.max_hops,
        (run.active || []).map((item) => h("div", { class: "muted" }, "working: " + (item.node || "—") + " on " + item.kind + " " + item.message_id + " from " + item.from)),
        (run.waiting || []).map((item) => h("div", { class: "muted" }, "waiting: ", deliveryChip(item.state), " " + item.kind + " " + item.message_id + " → " + item.to, item.state === "HELD" ? [" ", copyButton(LIB.deliveryCommand("release", item.message_id), "Release command"), " ", copyButton(LIB.deliveryCommand("drop", item.message_id), "Drop command")] : null))))) : h("p", { class: "muted" }, "No run was in progress."));
  }

  async function networkView(main) {
    let data = await load(main);
    if (!data) return;
    head(main, "Network", "The agents of " + repositoryName() + ", what each may do, and who may send what to whom.", data);
    const holder = h("div", { class: "nw" });
    main.append(holder);
    if (!data.enabled) { wizard(holder, data); return; }
    let topology = data.topology;
    let agents = data.agents || [];
    refreshing(holder, data, (next) => { data = next; if (!next.enabled) return; topology = next.topology; agents = next.agents || []; draw(); });
    const saved = storage.read(LAYOUT_KEY(), null) || data.layout || {};
    const state = { query: "", filters: {}, selected: "", view: "graph", collapsed: (saved.collapsed || []).slice(), places: null, revoke: false, reroute: "" };
    const invalid = new Set();
    const findings = (data.draft && data.draft.pending && data.draft.findings) || [];
    for (const finding of findings) for (const key of LIB.pathEdges(finding.path)) invalid.add(key);

    function save() {
      const layout = { nodes: state.places, collapsed: state.collapsed };
      storage.save(LAYOUT_KEY(), layout, localStorage);
    }
    function draw() {
      const graph = LIB.graphOf(topology, state.collapsed);
      if (!state.places) state.places = LIB.positionsOf(graph, saved);
      else for (const [id, place] of Object.entries(LIB.positionsOf(graph, { nodes: state.places }))) state.places[id] = state.places[id] || place;
      const byId = new Map(agents.map((agent) => [agent.id, agent]));
      const search = h("input", { type: "search", placeholder: "Search agents, roles, providers, tasks…", "aria-label": "Search agents", value: state.query, oninput: (event) => { state.query = event.target.value; draw(); const again = holder.querySelector("input[type=search]"); if (again) { again.focus(); again.setSelectionRange(again.value.length, again.value.length); } } });
      const select = (name, label, options) => h("select", { "aria-label": label, onchange: (event) => { state.filters[name] = event.target.value; draw(); } },
        h("option", { value: "" }, label + ": any"), options.map(([value, text]) => h("option", { value, selected: state.filters[name] === value }, text)));
      const bar = h("div", { class: "nw-bar" }, search,
        select("presence", "Presence", Object.entries(LIB.PRESENCE).map(([key, value]) => [key, value[0]])),
        select("operator", "State", Object.entries(LIB.OPERATOR).map(([key, value]) => [key, value[0]])),
        select("role", "Role", [...new Set(topology.nodes.map((node) => node.role))].map((role) => [role, role])),
        h("label", { class: "muted" }, h("input", { type: "checkbox", checked: Boolean(state.filters.stale), onchange: (event) => { state.filters.stale = event.target.checked; draw(); } }), " stale heartbeat"),
        h("div", { role: "group", "aria-label": "View" },
          h("button", { class: "btn", type: "button", "aria-pressed": String(state.view === "graph"), onclick: () => { state.view = "graph"; draw(); } }, "Graph"), " ",
          h("button", { class: "btn", type: "button", "aria-pressed": String(state.view === "table"), onclick: () => { state.view = "table"; draw(); } }, "Table")),
        (topology.fleets || []).map((fleet) => h("button", { class: "btn", type: "button", "aria-pressed": String(state.collapsed.includes("fleet:" + fleet.id)), onclick: () => { const key = "fleet:" + fleet.id; state.collapsed = state.collapsed.includes(key) ? state.collapsed.filter((item) => item !== key) : state.collapsed.concat([key]); save(); draw(); } }, (state.collapsed.includes("fleet:" + fleet.id) ? "Expand " : "Collapse ") + "fleet " + fleet.id)));
      const legend = h("div", { class: "nw-legend", "aria-label": "Legend" },
        h("span", {}, h("i", { class: "nw-line" }), "permitted messages"),
        h("span", {}, h("i", { class: "nw-line bound" }), "bounded loop (closes a cycle)"),
        h("span", {}, h("i", { class: "nw-line pre" }), "prerequisite"),
        invalid.size ? h("span", {}, h("i", { class: "nw-line bad" }), "invalid path in the draft") : null,
        h("span", {}, h("i", { class: "nw-line held" }), "held edge (messages wait for a person)"),
        h("span", {}, h("i", { class: "nw-swatch-live" }), "working at the last upload"),
        h("span", {}, "Arrow keys move the selected card; positions stay out of the signed topology"));
      const visible = (id) => { const agent = byId.get(id); return !agent || LIB.matches(agent, state.query, state.filters); };
      const body = state.view === "table" ? tables(graph, byId, visible) : canvas(graph, byId, visible);
      const notices = [];
      if (findings.length) notices.push(h("div", { class: "notice warn", role: "status" }, h("b", {}, "The pending draft does not validate. "), findings.filter((finding) => finding.severity === "error").map((finding) => h("div", {}, finding.code + ": " + finding.message + (finding.path && finding.path.length ? " — path " + finding.path.join(" → ") : "")))));
      if (data.chain_ok === false) notices.push(h("div", { class: "notice error" }, "The decision log's hash chain does not verify on the reporting machine."));
      put(holder, notices, liveStrip(data), bar, legend, h("div", { class: "nw-split" }, body, drawer(byId.get(state.selected))));
    }

    function canvas(graph, byId, visible) {
      const live = LIB.liveOf(data);
      const width = Math.max(...Object.values(state.places).map((place) => place.x)) + 260;
      const height = Math.max(...Object.values(state.places).map((place) => place.y)) + 160;
      const lines = svg("svg", { class: "edges", width, height, "aria-hidden": "true" },
        svg("defs", {}, svg("marker", { id: "nw-arrow", viewBox: "0 0 10 10", refX: "10", refY: "5", markerWidth: "7", markerHeight: "7", orient: "auto-start-reverse" }, svg("path", { d: "M0 0L10 5L0 10z", fill: "currentColor" }))),
        graph.edges.map((edge, index) => {
          const a = state.places[edge.from], b = state.places[edge.to];
          if (!a || !b) return null;
          const back = graph.edges.some((other) => other.from === edge.to && other.to === edge.from);
          const bend = back ? (edge.from < edge.to ? -36 : 36) : 0;
          const x1 = a.x + 105, y1 = a.y + 45, x2 = b.x + 105, y2 = b.y + 45;
          const mx = (x1 + x2) / 2, my = (y1 + y2) / 2 + bend;
          const bad = invalid.has(edge.from + ">" + edge.to);
          const held = live.held.has(edge.id);
          const busy = live.inFlight[edge.id] ? " · " + live.inFlight[edge.id] + " in flight" : "";
          const color = bad ? "var(--bad)" : held ? "var(--warn, #b7791f)" : edge.bound ? "var(--accent)" : edge.prerequisite ? "var(--info)" : "var(--ink-2)";
          return svg("g", { style: { color } },
            svg("path", { d: "M" + x1 + " " + y1 + " Q" + mx + " " + my + " " + x2 + " " + y2, fill: "none", stroke: "currentColor", "stroke-width": edge.prerequisite ? 3 : 1.6, "stroke-dasharray": held ? "2 4" : edge.bound ? "6 4" : null, "marker-end": "url(#nw-arrow)" }),
            svg("text", { x: mx, y: my - 6 + (index % 2) * 0, "text-anchor": "middle", "font-size": "11", fill: "currentColor" }, edge.id + ": " + edge.label + (held ? " · HELD" : "") + busy));
        }));
      const cards = graph.nodes.map((node) => {
        const place = state.places[node.id];
        const agent = byId.get(node.id);
        const working = live.active[node.id] || [];
        const card = h("button", { class: "nw-node" + (working.length ? " live" : "") + (visible(node.id) ? "" : " dim") + (agent && (agent.operator === "revoked" || agent.operator === "expired") ? " bad" : ""), type: "button", "aria-pressed": String(state.selected === node.id), style: { left: place.x + "px", top: place.y + "px" },
          "aria-label": node.id + (agent ? ", " + agent.role + ", " + LIB.PRESENCE[agent.presence][0] + ", " + LIB.OPERATOR[agent.operator][0] : ""),
          onclick: () => { state.selected = state.selected === node.id ? "" : node.id; state.revoke = false; draw(); },
          onkeydown: (event) => {
            const step = { ArrowLeft: [-20, 0], ArrowRight: [20, 0], ArrowUp: [0, -20], ArrowDown: [0, 20] }[event.key];
            if (!step || state.selected !== node.id) return;
            event.preventDefault();
            state.places[node.id] = { x: Math.max(0, place.x + step[0]), y: Math.max(0, place.y + step[1]) };
            save(); draw();
            const again = holder.querySelector('.nw-node[aria-pressed="true"]'); if (again) again.focus();
          } },
          h("h3", {}, node.id),
          working.length ? h("span", { class: "now" }, "working: " + working.map((item) => item.kind + " (" + item.run + ")").join(", ")) : null,
          node.fleet ? h("span", { class: "meta" }, "fleet of " + node.members.join(", ")) : null,
          agent ? [
            h("span", { class: "meta" }, agent.role + " · " + agent.provider),
            h("span", {}, tag(LIB.PRESENCE[agent.presence]), " ", agent.stale_heartbeat ? h("span", { class: "chip warn", title: "Enabled, but its heartbeat stopped: not a pause" }, "stale heartbeat") : tag(LIB.OPERATOR[agent.operator])),
            h("span", { class: "meta" }, "work " + String(agent.work).replace(/_/g, " ") + " · queue " + agent.queue_depth),
            h("span", { class: "meta" }, (agent.current_task ? "task " + agent.current_task + " · " : "") + "last contact " + (agent.last_contact ? dt(agent.last_contact) : "never")),
          ] : null);
        return card;
      });
      return h("div", { class: "nw-canvas", style: { height: height + "px" } }, lines, cards);
    }

    function tables(graph, byId, visible) {
      const rows = LIB.tableOf(graph);
      return h("div", {},
        h("table", { class: "nw-table" }, h("caption", {}, "Agents"),
          h("thead", {}, h("tr", {}, ["Name", "Role", "Provider", "Presence", "State", "Work", "Task", "Queue", "Last contact"].map((name) => h("th", { scope: "col" }, name)))),
          h("tbody", {}, (agents.filter((agent) => visible(agent.id))).map((agent) => h("tr", {},
            h("th", { scope: "row" }, h("button", { class: "btn", type: "button", onclick: () => { state.selected = agent.id; draw(); } }, agent.id)),
            h("td", {}, agent.role), h("td", {}, agent.provider), h("td", {}, LIB.PRESENCE[agent.presence][0]),
            h("td", {}, agent.stale_heartbeat ? "Enabled (stale heartbeat)" : LIB.OPERATOR[agent.operator][0]), h("td", {}, String(agent.work).replace(/_/g, " ")),
            h("td", {}, agent.current_task || "—"), h("td", {}, agent.queue_depth), h("td", {}, agent.last_contact ? dt(agent.last_contact) : "never"))))),
        h("table", { class: "nw-table" }, h("caption", {}, "Connections (the same edges the graph draws)"),
          h("thead", {}, h("tr", {}, ["Edge", "From", "To", "Kinds", "Loop bound", "Prerequisite"].map((name) => h("th", { scope: "col" }, name)))),
          h("tbody", {}, rows.map((row) => h("tr", { class: invalid.has(row.from + ">" + row.to) ? "bad" : "" }, h("th", { scope: "row" }, row.edge), h("td", {}, row.from), h("td", {}, row.to), h("td", {}, row.kinds), h("td", {}, row.bound || "—"), h("td", {}, row.prerequisite || "—"))))));
    }

    function drawer(agent) {
      if (!agent) return h("aside", { class: "nw-drawer", "aria-label": "Agent details" }, h("p", { class: "muted" }, "Select an agent to see its permissions, pending messages, decisions, and controls."));
      const pending = (data.inbox || []).filter((item) => item.to === agent.id);
      const decisions = (data.runs || []).flatMap((run) => run.decisions || []).filter((decision) => decision.node === agent.id).slice(-6).reverse();
      const others = agents.filter((other) => other.id !== agent.id && other.role === agent.role);
      const usage = (data.usage || []).find((row) => row.node === agent.id);
      const advice = (data.recommendations || []).find((row) => row.node === agent.id);
      const heldHere = (LIB.liveOf(data).waiting[agent.id] || []).filter((item) => item.state === "HELD");
      const confirmRevoke = state.revoke
        ? h("div", { class: "notice warn", role: "alert" },
          h("p", {}, "Revoking '" + agent.id + "' fences its leases, dead-letters what is queued to it, cancels work that depends on it, and is final unless an admin reinstates it. First see exactly what it reaches:"),
          commandBox("1. Show the scope (changes nothing, exits 4)", "crane agent revoke " + agent.id + " --reason " + LIB.quote("...")),
          commandBox("2. Confirm after reading the scope", LIB.controlCommand("revoke", agent.id, { confirmed: true })))
        : null;
      return h("aside", { class: "nw-drawer", "aria-label": "Agent " + agent.id },
        h("h2", {}, agent.id),
        h("div", {}, tag(LIB.PRESENCE[agent.presence]), " ", tag(LIB.OPERATOR[agent.operator]), " ", agent.stale_heartbeat ? h("span", { class: "chip warn" }, "stale heartbeat (not paused)") : null),
        agent.operator_reason ? h("p", { class: "muted" }, "Why: " + agent.operator_reason) : null,
        h("dl", {},
          h("dt", {}, "Role"), h("dd", {}, agent.role), h("dt", {}, "Provider"), h("dd", {}, agent.provider + (agent.capabilities ? " · wake " + (agent.capabilities.wake ? (agent.wakeable ? "ready (a wake wrapper is connected)" : "only behind 'crane agent wrap " + agent.id + " --wake'") : "no") + ", resume " + agent.capabilities.resume : "")),
          h("dt", {}, "Owner"), h("dd", {}, agent.owner), h("dt", {}, "Parent"), h("dd", {}, agent.parent || "none"),
          h("dt", {}, "May"), h("dd", {}, (agent.operations || []).join(", ")),
          h("dt", {}, "Writes"), h("dd", {}, (agent.write_scopes || []).join(", ") || "nothing (read-only checkout)"),
          h("dt", {}, "Runs"), h("dd", {}, (agent.commands || []).join(", ") || "no commands"),
          h("dt", {}, "Hears"), h("dd", {}, (agent.subscribes || []).join(", ")),
          h("dt", {}, "Revision"), h("dd", {}, agent.working_revision || "—"),
          h("dt", {}, "Epoch"), h("dd", {}, String(agent.epoch) + (agent.credential ? "" : " · no credential issued"))),
        h("div", {}, h("b", {}, "Model"),
          h("p", {}, (usage && usage.model) || "the provider's default", " · ", usage && usage.sessions ? usage.sessions + " session(s), " + (usage.input_tokens + usage.output_tokens) + " tokens" + (usage.cost_usd != null ? ", $" + Number(usage.cost_usd).toFixed(4) : ", cost not reported") + ", " + usage.seconds + " s" : "no session recorded"),
          advice ? h("div", { class: "notice " + (advice.recommended ? "info" : ""), role: "status" }, h("b", {}, String(advice.action).replace(/_/g, " ")), advice.recommended ? " → " + advice.recommended.model + " (" + (advice.recommended.tag || "untagged") + ")" : null, " · confidence " + advice.confidence,
            h("ul", {}, (advice.why || []).map((line) => h("li", {}, line))),
            advice.estimate && advice.estimate.note ? h("p", { class: "muted" }, advice.estimate.note) : null,
            advice.apply ? commandBox("A recommendation only: a person applies it on a machine", advice.apply) : null) : null),
        heldHere.length ? h("div", {}, h("b", {}, "Held for a person (" + heldHere.length + ")"), heldHere.map((item) => h("div", {}, item.message_id + " " + item.kind + " ", copyButton(LIB.deliveryCommand("release", item.message_id), "Release command"), " ", copyButton(LIB.deliveryCommand("drop", item.message_id), "Drop command")))) : null,
        h("div", {}, h("b", {}, "Pending (" + pending.length + ")"), pending.length ? h("ul", {}, pending.map((item) => h("li", {}, item.message_id + " " + item.kind + " from " + item.from + " ", deliveryChip(item.state)))) : h("p", { class: "muted" }, "Nothing waiting.")),
        h("div", {}, h("b", {}, "Recent decisions"), decisions.length ? h("ul", {}, decisions.map((decision) => h("li", {}, decision.id + " " + decision.operation + " ", chip(decision.decision), " " + (decision.reasons || []).join(", ")))) : h("p", { class: "muted" }, "None recorded.")),
        h("div", {}, h("b", {}, "Controls (run by an admin on a machine)"),
          h("div", { class: "nw-controls" },
            ["pause", "resume", "drain"].map((action) => copyButton(LIB.controlCommand(action, agent.id), action[0].toUpperCase() + action.slice(1) + " command")),
            others.length ? copyButton(LIB.controlCommand("reroute", agent.id, { to: others[0].id }), "Reroute to " + others[0].id) : null,
            h("button", { class: "btn", type: "button", "aria-expanded": String(state.revoke), onclick: () => { state.revoke = !state.revoke; draw(); } }, "Revoke…"))),
        confirmRevoke);
    }
    draw();
  }

  /** The empty state: build a review workflow draft and see it before anything is activated. */
  function wizard(holder, data) {
    const pendingDraft = data.draft && data.draft.topology;
    const form = { task: (pendingDraft && pendingDraft.task_id) || "", tenant: "default", write: "src/**", suite: "npm test", revisions: 2, max_hops: 24, providers: { editor: "local", reviewer: "local", tester: "local" } };
    const out = h("div", { class: "nw" });
    function field(label, name, type) {
      return h("label", {}, label, h("input", { type: type || "text", value: form[name], oninput: (event) => { form[name] = event.target.value; draw(); } }));
    }
    function provider(role) {
      return h("label", {}, "Provider for " + role, h("select", { onchange: (event) => { form.providers[role] = event.target.value; draw(); } },
        ["local", "claude", "codex", "copilot", "gemini"].map((name) => h("option", { value: name, selected: form.providers[role] === name }, name))));
    }
    const simulation = { from: "editor", to: "reviewer", kind: "inspection.request" };
    function draw() {
      const draft = LIB.draftFrom(form);
      const result = LIB.preview(draft.topology, simulation.from, simulation.to, simulation.kind);
      const cycle = LIB.unboundedCycle(draft.topology);
      const nodeIds = draft.topology.nodes.map((node) => node.id);
      const pick = (name, options) => h("select", { "aria-label": "Simulate " + name, onchange: (event) => { simulation[name] = event.target.value; draw(); } }, options.map((value) => h("option", { value, selected: simulation[name] === value }, value)));
      put(out,
        h("div", { class: "nw-form" }, field("Task (repository work item)", "task"), field("Tenant", "tenant"), field("Editor may write (globs, comma-separated)", "write"), field("Tester's approved suite", "suite"), field("Revisions allowed", "revisions", "number"), field("Hop limit per run", "max_hops", "number"), provider("editor"), provider("reviewer"), provider("tester")),
        h("h3", {}, "Roles and connections"),
        h("table", { class: "nw-table" }, h("caption", {}, "editor → reviewer → tester, with bounded edges back to the editor"),
          h("thead", {}, h("tr", {}, ["Edge", "From", "To", "Kinds", "Loop bound"].map((name) => h("th", { scope: "col" }, name)))),
          h("tbody", {}, LIB.tableOf(LIB.graphOf(draft.topology, [])).map((row) => h("tr", {}, h("th", { scope: "row" }, row.edge), h("td", {}, row.from), h("td", {}, row.to), h("td", {}, row.kinds), h("td", {}, row.bound || "—"))))),
        cycle ? h("div", { class: "notice error" }, "Unbounded cycle: " + cycle.join(" → ")) : h("p", { class: "muted" }, "Every cycle is closed by a bounded edge; the tester waits for the reviewer's pass on the current revision."),
        h("h3", {}, "Simulate a message (preview)"),
        h("div", { class: "nw-bar" }, pick("from", nodeIds), " → ", pick("to", nodeIds), pick("kind", ["inspection.request", "inspection.result", "work.request", "completion", "failure", "context"])),
        h("div", { class: "notice " + (result.decision === "ALLOW" ? "ok" : "warn"), role: "status" }, h("b", {}, result.decision + " · " + result.code), h("ul", {}, result.steps.map((step) => h("li", {}, step))),
          h("p", { class: "muted" }, "A preview from the draft alone: the broker also checks budgets, gates, the payload, and the signed policy. On a machine: crane network simulate --draft --from " + simulation.from + " --to " + simulation.to + " --kind " + simulation.kind)),
        h("h3", {}, "Permissions this activation would grant"),
        h("pre", { class: "nw-pre" }, LIB.grants(draft.topology).join("\n")),
        h("h3", {}, "Create it on a machine"),
        h("p", { class: "muted" }, "Drafting changes nothing that is signed. An admin reviews 'crane network diff' and activates it with the exact policy version shown; agents cannot."),
        draft.commands.map((command, index) => commandBox((index + 1) + ".", command)));
    }
    holder.append(
      h("div", { class: "empty" }, h("h3", {}, "No agent network yet"),
        h("p", {}, pendingDraft ? "A draft is waiting on the reporting machine (policy " + data.draft.policy_version + "); an admin activates it with 'crane network approve'." : "Agents in this repository work alone. A review workflow lets an editor ask a reviewer to inspect the exact patch and hand the approved result to a tester, each limited to what its role permits."),
        h("button", { class: "btn primary", type: "button", onclick: (event) => { event.target.closest(".empty").after(out); event.target.remove(); draw(); } }, "Create review workflow")));
    if (data.draft && data.draft.findings && data.draft.findings.length) holder.append(h("div", { class: "notice warn" }, data.draft.findings.map((finding) => h("div", {}, finding.code + ": " + finding.message + (finding.path && finding.path.length ? " — path " + finding.path.join(" → ") : "")))));
  }

  // -------------------------------------------------------------- Inbox

  async function inboxView(main) {
    const data = await load(main);
    if (!data) return;
    head(main, "Inbox", "Messages waiting for each agent of " + repositoryName() + ", and the ones that could not be delivered.", data);
    if (!data.enabled) { main.append(h("div", { class: "empty" }, h("h3", {}, "No agent network yet"), h("p", {}, "Open Agents → Network to create a review workflow."))); return; }
    const state = { agent: "" };
    const holder = h("div", { class: "nw" });
    main.append(holder);
    function draw() {
      const open = (data.inbox || []).filter((item) => !state.agent || item.to === state.agent);
      put(holder,
        h("div", { class: "nw-bar" }, h("select", { "aria-label": "Recipient", onchange: (event) => { state.agent = event.target.value; draw(); } }, h("option", { value: "" }, "Every agent"), (data.agents || []).map((agent) => h("option", { value: agent.id, selected: state.agent === agent.id }, agent.id + " (" + agent.queue_depth + ")")))),
        h("table", { class: "nw-table" }, h("caption", {}, "Open (" + open.length + ")"),
          h("thead", {}, h("tr", {}, ["Message", "Kind", "From", "To", "State", "Run", "Sent", "Expires", "Attempts"].map((name) => h("th", { scope: "col" }, name)))),
          h("tbody", {}, open.length ? open.map((item) => h("tr", {}, h("th", { scope: "row" }, item.message_id), h("td", {}, item.kind), h("td", {}, item.from), h("td", {}, item.to), h("td", {}, deliveryChip(item.state), item.state === "WAITING_FOR_AGENT" ? h("div", { class: "muted" }, "the agent has not connected; it reads this when it does") : null, item.state === "HELD" ? h("div", {}, h("span", { class: "muted" }, "held for a person: "), copyButton(LIB.deliveryCommand("release", item.message_id), "Release command"), " ", copyButton(LIB.deliveryCommand("drop", item.message_id), "Drop command")) : null), h("td", {}, item.run), h("td", {}, dt(item.sent_at)), h("td", {}, dt(item.expires_at)), h("td", {}, item.attempts))) : h("tr", {}, h("td", { colspan: "9", class: "muted" }, "Nothing waiting.")))),
        h("table", { class: "nw-table" }, h("caption", {}, "Not delivered (" + (data.dead_letters || []).length + ")"),
          h("thead", {}, h("tr", {}, ["Message", "Kind", "From", "To", "State", "Why"].map((name) => h("th", { scope: "col" }, name)))),
          h("tbody", {}, (data.dead_letters || []).length ? data.dead_letters.map((item) => h("tr", {}, h("th", { scope: "row" }, item.message_id), h("td", {}, item.kind), h("td", {}, item.from), h("td", {}, item.to), h("td", {}, deliveryChip(item.state)), h("td", {}, item.reason || "—"))) : h("tr", {}, h("td", { colspan: "6", class: "muted" }, "None.")))));
    }
    draw();
  }

  // -------------------------------------------------------------- Runs

  async function runsView(main) {
    const data = await load(main);
    if (!data) return;
    head(main, "Runs", "Each workflow run of " + repositoryName() + ": the complete handoff, its gates and loops, and why every step was allowed or refused.", data);
    if (!data.enabled) { main.append(h("div", { class: "empty" }, h("h3", {}, "No agent network yet"), h("p", {}, "Open Agents → Network to create a review workflow."))); return; }
    const runs = data.runs || [];
    if (!runs.length) { main.append(h("div", { class: "notice" }, "No run yet: a run starts with the first request an agent sends.")); return; }
    const state = { run: runs[0].id };
    const holder = h("div", { class: "nw" });
    main.append(holder);
    function draw() {
      const run = runs.find((item) => item.id === state.run) || runs[0];
      put(holder,
        h("div", { class: "nw-bar" }, h("select", { "aria-label": "Run", onchange: (event) => { state.run = event.target.value; draw(); } }, runs.map((item) => h("option", { value: item.id, selected: item.id === run.id }, item.id + " · " + item.task_id + " · " + item.state))),
          chip(run.state), h("span", { class: "muted" }, "hops " + run.hops_used + "/" + run.max_hops + (run.revision ? " · revision " + run.revision : "") + (run.reason ? " · " + run.reason : "")),
          copyButton("crane run inspect " + run.id, "Copy inspect command"),
          run.state === "RUNNING" ? copyButton("crane run pause " + run.id + " --reason " + LIB.quote("..."), "Copy pause command") : null,
          run.state === "PAUSED" ? copyButton("crane run resume " + run.id + " --reason " + LIB.quote("..."), "Copy resume command") : null),
        h("h3", {}, "Handoff"),
        h("ol", { class: "nw-steps" }, (run.handoff || []).map((step) => h("li", {}, h("code", {}, step.message_id),
          h("div", {}, h("b", {}, step.from + " → " + step.to), " " + step.kind + (step.verdict ? " · " + step.verdict : "") + (step.revision ? " · revision " + step.revision : "") + (step.digest ? " · patch " + step.digest : ""), step.reason ? h("div", { class: "muted" }, step.reason) : null),
          deliveryChip(step.state)))),
        (run.gates || []).length ? h("div", {}, h("h3", {}, "Gates"), run.gates.map((gate) => h("p", {}, gate.join + " for " + gate.node + ": ", chip(gate.satisfied ? "OK" : gate.unsatisfiable ? "FAILED" : "PENDING"), " counted " + ((gate.counted || []).join(", ") || "none") + ((gate.missing || []).length ? " · missing " + gate.missing.join(", ") : "") + ((gate.duplicates || []).length ? " · duplicates ignored " + gate.duplicates.join(", ") : "")))) : null,
        (run.loops || []).length ? h("div", {}, h("h3", {}, "Loops"), run.loops.map((loop) => h("p", {}, loop.edge + " " + loop.from + " → " + loop.to + ": " + loop.used + " of " + loop.max + " " + loop.counts + " (then " + loop.exit + ")"))) : null,
        h("table", { class: "nw-table" }, h("caption", {}, "Decisions"),
          h("thead", {}, h("tr", {}, ["Decision", "Agent", "Operation", "Outcome", "Reasons", "Why"].map((name) => h("th", { scope: "col" }, name)))),
          h("tbody", {}, (run.decisions || []).map((decision) => h("tr", {}, h("th", { scope: "row" }, decision.id), h("td", {}, decision.node), h("td", {}, decision.operation), h("td", {}, chip(decision.decision), decision.assessment ? [" ", chip(decision.assessment)] : null), h("td", {}, (decision.reasons || []).join(", ")), h("td", {}, decision.explanation))))));
    }
    draw();
  }

  window.FOXX_PAGES.network = networkView;
  window.FOXX_PAGES.inbox = inboxView;
  window.FOXX_PAGES.runs = runsView;
})(typeof window !== "undefined" ? window : globalThis);
