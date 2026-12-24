// The Agent Network panel: build the network's draft as a graph and watch it work.
//   Build    start from a shape (pipeline, ring, fan-out, blank, or the review preset), add and
//            change nodes (role, provider, what each may do, read, write, what it hears), connect
//            them with edges (kinds, loop bound, delivery auto or hold), gate a node behind a join,
//            and set the run limits. Every edit runs 'crane network node|edge|join|limits', which
//            saves the draft and validates it; the findings show at once. Simulate asks Crane
//            whether one message would pass, and Diff shows what activation would grant.
//            Approving signs the draft with the admin key, so it runs in a terminal where the
//            admin types the passphrase; this panel never signs anything.
//   Live     'crane run live' every two seconds while the panel is visible: which node holds each
//            run's work and since when, what waits where, held edges and messages, and what each
//            wrapper is running. Held messages can be released, dropped, redirected or retried;
//            those are admin actions too, so they also run in the terminal.
//   Models   each node's adapter (the provider CLI it wraps and its model), its sessions, and the
//            recommended model with why and what it would save; Apply runs 'crane agent switch'.
//            Nothing switches by itself.
// Crane is the authority for every step; refusals show in plain words with their reasons.

import { DELIVERY_ACTIONS, deliveryLine, edgeArgs, idProblem, joinArgs, limitsArgs, LiveSnapshot, nodeArgs, presetArgs, switchArgs, Topology } from "./core/networkEditor";
import { succeeded } from "./core/bricks";
import { call, CANCELLED, OpResult, PanelDeps, refused, showMarkdown, WorkbenchHost, WorkbenchPage } from "./workbench";

/** The panel's view type. */
export const NETWORK_PANEL = "foxx.networkPanel";

/** What 'crane network show' reports. */
interface ShowData {
  policy_version?: string;
  label?: string;
  topology?: Topology;
}

/** What 'crane network validate' reports. */
interface ValidateData {
  valid?: boolean;
  findings?: { code: string; severity: string; message: string; path?: string[] }[];
}

/** One node's adapter, as 'crane agent adapters' reports it. */
interface AdapterRow {
  node: string;
  provider: string;
  model?: string | null;
  switches?: { at: number; from?: string | null; to?: string | null; reason: string }[];
}

/**
 * Read a text value the page sent.
 * @param value value
 * @returns text ("" when absent)
 */
const text = (value: unknown): string => (typeof value === "string" ? value.trim() : "");

/**
 * The extension side of the Agent Network panel.
 * @param deps the rest of Landscape
 * @param terminal run a Crane command line (after the executable) in a terminal the person sees
 * @returns host
 */
export function networkHost(deps: PanelDeps, terminal: (line: string) => void): WorkbenchHost {
  let topology: Topology | undefined;

  /**
   * Run one draft edit and report what Crane said, with the draft's findings.
   * @param args arguments
   * @param done what to say when it worked
   * @returns result
   */
  const edit = async (args: string[], done: string): Promise<OpResult> => {
    const result = await call<ValidateData & { findings?: ValidateData["findings"] }>(deps, args);
    if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
    if (!succeeded(result.envelope.status)) return refused(result.envelope);
    const errors = (result.envelope.data?.findings ?? []).filter((finding) => finding.severity === "error");
    deps.record("FOXX_NETWORK_EDIT", { command: result.envelope.command, status: result.envelope.status.toUpperCase(), statement: result.envelope.summary });
    return errors.length
      ? { ok: true, message: `${done}. The draft does not validate yet:`, problems: errors.map((finding) => `${finding.code}: ${finding.message}`) }
      : { ok: true, message: `${done}. The draft validates.` };
  };

  return {
    async state() {
      const draft = await call<ShowData>(deps, ["network", "show", "--draft"]);
      const draftOk = draft.envelope && succeeded(draft.envelope.status) && draft.envelope.data?.topology;
      const active = await call<ShowData>(deps, ["network", "show"]);
      const activeOk = active.envelope && succeeded(active.envelope.status) && active.envelope.data?.topology;
      const shown = draftOk ? draft.envelope!.data! : activeOk ? active.envelope!.data! : undefined;
      topology = shown?.topology;
      const validation = draftOk ? await call<ValidateData>(deps, ["network", "validate", "--draft"]) : undefined;
      const live = activeOk ? await call<LiveSnapshot>(deps, ["run", "live"]) : undefined;
      const adapters = activeOk ? await call<{ nodes?: AdapterRow[] }>(deps, ["agent", "adapters"]) : undefined;
      const advice = activeOk ? await call<{ recommendations?: unknown[] }>(deps, ["agent", "recommend"]) : undefined;
      const models = await call<{ models?: { provider: string; model: string; tag?: string | null; available?: boolean }[] }>(deps, ["flow", "models", "list"]);
      return {
        problem: !shown && (draft.error || active.error) ? (draft.error || active.error) : undefined,
        source: draftOk ? "draft" : activeOk ? "active" : "none",
        topology: topology ?? null,
        policy_version: shown?.policy_version ?? null,
        active_version: activeOk ? active.envelope!.data!.policy_version : null,
        findings: validation?.envelope?.data?.findings ?? [],
        live: live?.envelope && succeeded(live.envelope.status) ? live.envelope.data : null,
        adapters: adapters?.envelope?.data?.nodes ?? [],
        recommendations: advice?.envelope && succeeded(advice.envelope.status) ? advice.envelope.data?.recommendations ?? [] : [],
        models: models.envelope?.data?.models ?? [],
      };
    },

    async run(op, values, progress, dialogs) {
      const nodes = (topology?.nodes ?? []).map((node) => node.id);
      const edges = (topology?.edges ?? []).map((edge) => edge.id);
      switch (op) {
        case "load:live": {
          const live = await call<LiveSnapshot>(deps, ["run", "live"]);
          if (!live.envelope) return { ok: false, message: live.error ?? "Crane printed no result." };
          return succeeded(live.envelope.status) ? { ok: true, message: live.envelope.summary, data: live.envelope.data } : refused(live.envelope);
        }
        case "preset": {
          const built = presetArgs({ ...values, force: Boolean(topology) });
          if (!built.args) return { ok: false, message: built.problem ?? "Check the form.", fields: { shape: built.problem ?? "" } };
          if (topology && !(await dialogs.confirm("Replace the draft?", "Starting from a shape replaces the draft on this machine. The active (signed) network does not change until an admin approves a new draft.", "Replace the draft", "danger"))) return CANCELLED;
          progress(`Drafting a ${text(values.shape)} network`);
          return edit(built.args, `Drafted a ${text(values.shape)} network`);
        }
        case "node.add": {
          const id = text(values.id) || (await dialogs.input({ title: "Add a node", prompt: "Name of the new node", placeholder: "reviewer-2", validate: (value) => idProblem(value, nodes) }));
          if (!id) return CANCELLED;
          const problem = idProblem(id, nodes);
          if (problem) return { ok: false, message: problem, fields: { id: problem } };
          return edit(nodeArgs("add", id, values), `Added node ${id}`);
        }
        case "node.set": {
          const id = text(values.id);
          const before = topology?.nodes.find((node) => node.id === id);
          if (!before) return { ok: false, message: `'${id}' is not a node of the draft.` };
          const args = nodeArgs("set", id, values, before);
          if (args.length === 4) return { ok: true, message: "Nothing changed." };
          return edit(args, `Changed node ${id}`);
        }
        case "node.remove": {
          const id = text(values.id);
          if (!(await dialogs.confirm(`Remove node ${id}?`, "Its edges and joins are removed from the draft too. The active network does not change until an admin approves.", "Remove", "danger"))) return CANCELLED;
          return edit(nodeArgs("remove", id), `Removed node ${id}`);
        }
        case "edge.add": {
          const id = text(values.id) || `e-${text(values.from)}-${text(values.to)}`;
          const problem = idProblem(id, edges);
          if (problem) return { ok: false, message: problem, fields: { "edge-id": problem } };
          const built = edgeArgs("add", id, values);
          if (!built.args) return { ok: false, message: built.problem ?? "Check the form." };
          return edit(built.args, `Connected ${text(values.from)} → ${text(values.to)} (${id})`);
        }
        case "edge.set": {
          const id = text(values.id);
          const before = topology?.edges.find((edge) => edge.id === id);
          if (!before) return { ok: false, message: `'${id}' is not an edge of the draft.` };
          const built = edgeArgs("set", id, values, before);
          if (!built.args) return { ok: false, message: built.problem ?? "Check the form." };
          if (built.args.length === 4) return { ok: true, message: "Nothing changed." };
          return edit(built.args, `Changed edge ${id}`);
        }
        case "edge.remove": {
          const id = text(values.id);
          if (!(await dialogs.confirm(`Remove edge ${id}?`, "Messages it carried are no longer permitted once an admin approves the draft.", "Remove", "danger"))) return CANCELLED;
          return edit(edgeArgs("remove", id).args!, `Removed edge ${id}`);
        }
        case "join.add": {
          const id = text(values.id) || `j-${text(values.node)}`;
          return edit(joinArgs("add", id, values), `Added join ${id}`);
        }
        case "join.remove":
          return edit(joinArgs("remove", text(values.id)), `Removed join ${text(values.id)}`);
        case "limits": {
          const built = limitsArgs(values);
          if (!built.args) return { ok: false, message: built.problem ?? "Check the form." };
          return edit(built.args, "Changed the limits");
        }
        case "simulate": {
          const result = await call<{ decision?: string; steps?: string[] }>(deps, ["network", "simulate", "--draft", "--from", text(values.from), "--to", text(values.to), "--kind", text(values.kind)]);
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          const lines = result.envelope.data?.steps ?? result.envelope.reason_codes.map((code) => `Reason: ${code}`);
          return { ok: succeeded(result.envelope.status), message: `Simulated: ${result.envelope.summary}`, problems: lines };
        }
        case "diff": {
          const result = await deps.crane(["network", "diff"]);
          if (!result) return { ok: false, message: "Crane is not set up in this folder." };
          await showMarkdown(["# What activating the draft would change", "", "```", (result.stdout || result.stderr).trim(), "```"].join("\n"));
          return { ok: true, message: "Opened the diff beside the panel." };
        }
        case "approve": {
          const diff = await call<{ policy_version?: string; findings?: ValidateData["findings"] }>(deps, ["network", "diff"]);
          if (!diff.envelope) return { ok: false, message: diff.error ?? "Crane printed no result." };
          const version = diff.envelope.data?.policy_version;
          if (!version) return refused(diff.envelope);
          const errors = (diff.envelope.data?.findings ?? []).filter((finding) => finding.severity === "error");
          if (errors.length) return { ok: false, message: "The draft does not validate; fix it before approving.", problems: errors.map((finding) => `${finding.code}: ${finding.message}`) };
          const reason = await dialogs.reason(`Why activate policy ${version}?`);
          if (!reason) return CANCELLED;
          terminal(`network approve --confirm ${version} --reason ${quote(reason)}`);
          return { ok: true, message: `'crane network approve --confirm ${version}' is typed in the terminal: an admin presses Enter there and gives the key's passphrase. This panel signs nothing.` };
        }
        case "switch": {
          const node = text(values.node);
          const reason = text(values.reason) || (await dialogs.reason(`Why switch ${node} to ${text(values.model) || "the provider's default"}?`));
          if (!reason) return CANCELLED;
          const result = await call(deps, switchArgs(node, text(values.model), reason, text(values.provider) || undefined));
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          if (!succeeded(result.envelope.status)) return refused(result.envelope);
          deps.record("FOXX_NETWORK_SWITCH", { command: result.envelope.command, status: result.envelope.status.toUpperCase(), statement: result.envelope.summary });
          return { ok: true, message: result.envelope.summary };
        }
        case "delivery": {
          const action = text(values.action);
          if (![...DELIVERY_ACTIONS, "edge_hold", "edge_release"].includes(action)) return { ok: false, message: `Unknown action '${action}'.` };
          let to: string | undefined;
          if (action === "redirect") {
            to = await dialogs.pick({ title: `Redirect ${text(values.id)} to`, items: nodes.map((node) => ({ label: node, value: node })) });
            if (!to) return CANCELLED;
          }
          const reason = await dialogs.reason(`Why ${action.replace("_", " ")} ${text(values.id)}?`);
          if (!reason) return CANCELLED;
          terminal(deliveryLine(action, text(values.id), reason, to));
          return { ok: true, message: "The command is typed in the terminal: it is an admin action, so an admin presses Enter there and it is signed with the admin key." };
        }
        default:
          return { ok: false, message: `Unknown operation '${op}'.` };
      }
    },
  };
}

/**
 * Quote a reason for the terminal.
 * @param value text
 * @returns quoted
 */
function quote(value: string): string {
  return `'${value.replace(/'/g, "")}'`;
}

/** The page of the Agent Network panel. */
export const NETWORK_PAGE: WorkbenchPage = {
  viewType: NETWORK_PANEL,
  title: "Landscape Agent Network",
  styles: `
.graph .edge.bound { stroke: var(--fox); stroke-dasharray: 6 4; }
.graph .edge.held { stroke: var(--warn); stroke-dasharray: 2 4; stroke-width: 2.2; }
.graph .edge.busy { stroke: var(--busy); stroke-width: 2.4; }
.kv { display: grid; grid-template-columns: max-content 1fr; gap: 3px 10px; font-size: 12px; }
.kv dt { color: var(--muted); }
.kv dd { margin: 0; overflow-wrap: anywhere; }
table.list { width: 100%; border-collapse: collapse; font-size: 12px; }
table.list th, table.list td { text-align: left; padding: 4px 6px; border-bottom: 1px solid var(--line); vertical-align: top; }
.live-run { border: 1px solid var(--line); border-radius: 8px; padding: 8px 10px; margin-bottom: 8px; background: var(--bg); }
.live-run .line { font-size: 12px; margin-top: 3px; }
`,
  body: `<div class="shell">
<header class="top"><span class="mark" aria-hidden="true">⇄</span><div class="grow"><b>Agent network</b><div class="muted small" id="summary">Loading…</div></div>
<button class="btn" id="diff" title="What activating the draft would grant">Diff</button>
<button class="btn primary" id="approve" title="Runs 'crane network approve' in a terminal with the admin key">Approve…</button>
<button class="btn" id="refresh" title="Ask Crane again">Refresh</button></header>
<div id="notice" aria-live="polite"></div>
<div id="problem"></div>
<div id="findings"></div>
<div class="layout">
  <section class="card"><div class="head"><b class="grow">Graph</b><span class="muted small">Click a node to change it</span></div><div class="graph" id="graph" data-item="Node" data-glyph="●" data-empty-text="<div><b>No network yet</b>Start from a shape under Build.</div>"></div></section>
  <section class="card"><div class="head"><b class="grow" id="selected-title">Network</b></div><div class="body" id="selected"></div></section>
</div>
<section class="card">
  <div class="tabs" role="tablist">
    <button data-tab="build" role="tab" aria-selected="true">Build</button>
    <button data-tab="edges" role="tab">Edges<span class="count" id="count-edges"></span></button>
    <button data-tab="live" role="tab">Live<span class="count" id="count-live"></span></button>
    <button data-tab="models" role="tab">Models</button>
  </div>
  <div class="body">
    <div data-panel="build">
      <form id="preset-form" novalidate>
        <div class="grid2">
          <div class="field" data-field="shape"><label for="p-shape">Start from a shape</label><select id="p-shape"><option value="pipeline">Pipeline (a → b → c, results flow back)</option><option value="ring">Ring (a → b → … → a, bounded laps)</option><option value="fanout">Fan-out (a lead, workers, a collector)</option><option value="blank">Blank (nodes only)</option><option value="review">Review (editor, reviewer, tester)</option></select></div>
          <div class="field" data-field="nodes"><label for="p-nodes">Nodes</label><input type="text" id="p-nodes" placeholder="plan, build, check" spellcheck="false"><div class="help">Comma-separated, in order (fan-out: lead first, collector last).</div></div>
          <div class="field" data-field="provider"><label for="p-provider">Provider</label><select id="p-provider"><option>local</option><option>claude</option><option>codex</option><option>gemini</option><option>copilot</option></select></div>
          <div class="field" data-field="laps"><label for="p-laps">Laps (ring)</label><input type="number" id="p-laps" min="1" max="99" value="2"></div>
        </div>
        <div class="row"><button class="btn primary" type="submit">Draft it</button><span class="muted small">Only the draft changes; an admin approves it.</span></div>
      </form>
      <hr style="border:0;border-top:1px solid var(--line);margin:14px 0">
      <div class="row"><button class="btn" id="add-node">Add node…</button><span class="muted small">Then click it in the graph to set its role, provider and permissions.</span></div>
      <form id="edge-form" novalidate style="margin-top:12px">
        <div class="grid2">
          <div class="field" data-field="from"><label for="e-from">From</label><select id="e-from" data-nodes></select></div>
          <div class="field" data-field="to"><label for="e-to">To</label><select id="e-to" data-nodes></select></div>
          <div class="field" data-field="kinds"><label for="e-kinds">Kinds</label><input type="text" id="e-kinds" value="work.request, context" spellcheck="false"></div>
          <div class="field" data-field="edge-id"><label for="e-id">Edge id</label><input type="text" id="e-id" placeholder="e-from-to" spellcheck="false"></div>
          <div class="field" data-field="bound"><label for="e-bound">Loop bound (messages)</label><input type="number" id="e-bound" min="1" placeholder="none"><div class="help">Required on an edge that closes a cycle.</div></div>
          <div class="field" data-field="delivery"><label for="e-delivery">Delivery</label><select id="e-delivery"><option value="auto">Automatic</option><option value="hold">Hold for a person</option></select></div>
        </div>
        <label class="check"><input type="checkbox" id="e-results" checked><span class="grow">Also let the recipient report back<small>Adds the result edge (completion, failure, progress) in the other direction.</small></span></label>
        <div class="row" style="margin-top:10px"><button class="btn primary" type="submit">Connect</button></div>
      </form>
      <hr style="border:0;border-top:1px solid var(--line);margin:14px 0">
      <form id="limits-form" novalidate>
        <div class="grid2">
          <div class="field"><label for="l-hops">Hop limit per run</label><input type="number" id="l-hops" min="1"></div>
          <div class="field"><label for="l-deadline">Deadline (seconds)</label><input type="number" id="l-deadline" min="1"></div>
          <div class="field"><label for="l-thread">Messages per thread</label><input type="number" id="l-thread" min="1"></div>
          <div class="field"><label for="l-completes">A run completes when these pass</label><input type="text" id="l-completes" placeholder="any" spellcheck="false"></div>
        </div>
        <div class="row"><button class="btn" type="submit">Save limits</button></div>
      </form>
      <hr style="border:0;border-top:1px solid var(--line);margin:14px 0">
      <form id="sim-form" class="row" novalidate><b>Simulate</b><select id="s-from" data-nodes style="width:auto"></select>→<select id="s-to" data-nodes style="width:auto"></select><input type="text" id="s-kind" value="work.request" style="width:160px"><button class="btn" type="submit">Would it pass?</button></form>
    </div>
    <div data-panel="edges" hidden><div id="edges"></div></div>
    <div data-panel="live" hidden>
      <label class="check" style="margin-bottom:8px"><input type="checkbox" id="live-on" checked><span class="grow">Refresh every 2 seconds while this panel is visible<small>Reads 'crane run live' on this machine; nothing is sent anywhere.</small></span></label>
      <div id="live"></div>
    </div>
    <div data-panel="models" hidden><div id="models"></div></div>
  </div>
</section>
</div>`,
  script: `
let S = { topology: null, findings: [], live: null, adapters: [], recommendations: [], models: [], source: "none" };
let selected = null;
const graph = Graph($("graph"), (node) => { selected = node ? node.id : null; renderSelected(); });
$("graph").querySelector(".legend").innerHTML = '<span><i style="background:var(--ok)"></i>idle</span><span><i style="background:var(--busy)"></i>working</span><span><i style="background:var(--warn)"></i>held</span><span><i style="background:var(--off)"></i>paused or revoked</span>';
const human = (word) => String(word || "").replace(/_/g, " ").toLowerCase();
const ago = (at, now) => at ? Math.max(0, Math.round(((now || Date.now()) - at) / 1000)) + "s" : "—";
const nodeOf = (id) => (S.topology ? S.topology.nodes : []).find((node) => node.id === id);
const modelOf = (id) => { const row = S.adapters.find((item) => item.node === id); return row ? row.model : null; };

/** The drawing of the topology with its live state (mirrors core/networkEditor drawing()). */
function drawing() {
  const topology = S.topology || { nodes: [], edges: [] };
  const live = S.live || { nodes: [], edges: [] };
  const nodeState = new Map(live.nodes.map((node) => [node.id, node]));
  const edgeState = new Map(live.edges.map((edge) => [edge.id, edge]));
  const nodes = topology.nodes.map((node) => {
    const state = nodeState.get(node.id);
    const tone = !state ? "ok" : state.operator !== "enabled" ? "off" : state.held ? "attention" : state.working ? "busy" : "ok";
    const doing = state && state.working ? "working" + (state.running ? " · running" : "") : state && state.queued ? state.queued + " queued" : state && state.held ? state.held + " held" : state ? state.presence : "";
    return { id: node.id, kind: "item", name: node.id, sub: [node.provider + (modelOf(node.id) ? "/" + modelOf(node.id) : ""), doing].filter(Boolean).join(" · "), tone };
  });
  const edges = topology.edges.filter((edge) => !String(edge.to).startsWith("fleet:")).map((edge) => {
    const state = edgeState.get(edge.id);
    return { from: edge.from, to: edge.to, kind: (state && state.held) || edge.delivery === "hold" ? "held" : state && state.in_flight ? "busy" : edge.bound ? "bound" : "plain" };
  });
  return { nodes, edges };
}

function onState(state) {
  S = Object.assign({ findings: [], adapters: [], recommendations: [], models: [] }, state);
  $("problem").innerHTML = S.problem ? '<div class="banner"><span class="icon">⚠</span><div class="grow">' + esc(S.problem) + "</div></div>" : "";
  const pending = S.source === "draft" && S.policy_version !== S.active_version;
  $("summary").textContent = S.source === "none" ? "No network in this repository yet" : (S.source === "draft" ? "Draft " + S.policy_version + (S.active_version ? " · active " + S.active_version : " · not active yet") : "Active " + S.policy_version) + " · " + S.topology.nodes.length + " node(s), " + S.topology.edges.length + " edge(s)";
  $("approve").disabled = !pending;
  $("diff").disabled = S.source !== "draft";
  const errors = S.findings.filter((finding) => finding.severity === "error");
  $("findings").innerHTML = errors.length ? '<div class="banner"><span class="icon">⚠</span><div class="grow"><b>The draft does not validate</b><ul>' + errors.map((finding) => "<li>" + esc(finding.code + ": " + finding.message + (finding.path && finding.path.length ? " (" + finding.path.join(" → ") + ")" : "")) + "</li>").join("") + "</ul></div></div>" : "";
  for (const select of document.querySelectorAll("[data-nodes]")) { const value = select.value; select.innerHTML = (S.topology ? S.topology.nodes : []).map((node) => "<option>" + esc(node.id) + "</option>").join(""); if (value) select.value = value; }
  if (S.topology && S.topology.limits) { $("l-hops").placeholder = S.topology.limits.max_hops; $("l-deadline").placeholder = S.topology.limits.deadline_seconds; $("l-thread").placeholder = S.topology.limits.max_messages_per_thread; $("l-completes").placeholder = (S.topology.completes_on || []).join(", ") || "any"; }
  graph.set(drawing());
  if (selected) graph.pick(selected, true);
  renderSelected(); renderEdges(); renderLive(); renderModels();
}

function renderSelected() {
  const node = selected && nodeOf(selected);
  if (!node) {
    $("selected-title").textContent = "Network";
    $("selected").innerHTML = S.topology ? '<dl class="kv"><dt>Showing</dt><dd>' + esc(S.source === "draft" ? "the draft (edits go here)" : "the active network (an edit starts a draft)") + "</dd><dt>Task</dt><dd>" + esc(S.topology.task_id || "—") + "</dd><dt>Completes on</dt><dd>" + esc((S.topology.completes_on || []).join(", ") || "any passing completion") + "</dd><dt>Limits</dt><dd>" + esc(JSON.stringify(S.topology.limits || {})) + "</dd></dl>" : '<p class="muted">Start from a shape under Build.</p>';
    return;
  }
  $("selected-title").textContent = "Node " + node.id;
  const live = S.live ? S.live.nodes.find((item) => item.id === node.id) : null;
  const work = S.live ? S.live.runs.flatMap((run) => run.active.filter((item) => item.node === node.id).map((item) => Object.assign({ run: run.id }, item))) : [];
  const advice = S.recommendations.find((row) => row.node === node.id);
  $("selected").innerHTML =
    (live ? '<p class="small">' + esc(human(live.presence)) + " · " + esc(live.operator) + " · " + live.working + " working, " + live.queued + " queued, " + live.held + " held" + (live.running ? " · running " + esc(clip(live.running, 60)) + " for " + ago(live.running_since, S.live.at) : "") + "</p>" : "") +
    work.map((item) => '<p class="small"><span class="tag busy">working</span> ' + esc(item.kind + " " + item.message_id + " (" + item.run + ") from " + item.from + " for " + ago(item.since, S.live.at)) + (item.text ? '<br><span class="muted">' + esc(item.text) + "</span>" : "") + "</p>").join("") +
    '<form id="n-form" novalidate>' +
    '<div class="grid2"><div class="field"><label for="n-role">Role</label><input type="text" id="n-role" value="' + esc(node.role) + '"></div>' +
    '<div class="field"><label for="n-provider">Provider</label><select id="n-provider">' + ["local", "claude", "codex", "gemini", "copilot"].map((name) => "<option" + (name === node.provider ? " selected" : "") + ">" + name + "</option>").join("") + "</select></div></div>" +
    '<div class="field"><label for="n-ops">May</label><input type="text" id="n-ops" value="' + esc(node.operations.join(", ")) + '" spellcheck="false"></div>' +
    '<div class="field"><label for="n-read">Reads</label><input type="text" id="n-read" value="' + esc(node.read_scopes.join(", ")) + '" spellcheck="false"></div>' +
    '<div class="field"><label for="n-write">Writes</label><input type="text" id="n-write" value="' + esc(node.write_scopes.join(", ")) + '" placeholder="nothing (read-only checkout)" spellcheck="false"></div>' +
    '<div class="field"><label for="n-subscribes">Hears</label><input type="text" id="n-subscribes" value="' + esc(node.subscribes.join(", ")) + '" spellcheck="false"></div>' +
    '<div class="field"><label for="n-activation">When a message arrives</label><select id="n-activation"><option value="hold"' + (node.activation === "hold" ? " selected" : "") + '>It waits until the agent reads its inbox</option><option value="wake"' + (node.activation === "wake" ? " selected" : "") + ">A wake wrapper starts the agent</option></select></div>" +
    '<div class="row"><button class="btn primary" type="submit">Save to draft</button><button class="btn danger" type="button" id="n-remove">Remove</button></div></form>' +
    '<hr style="border:0;border-top:1px solid var(--line);margin:12px 0"><div class="small"><b>Model</b> ' + esc(modelOf(node.id) || "the provider's default") + ' <button class="chip-btn" id="n-switch"><span aria-hidden="true">⇄</span>Switch model</button></div>' +
    (advice ? '<div class="small" style="margin-top:6px"><span class="tag fox">' + esc(human(advice.action)) + "</span> " + esc(advice.recommended ? advice.recommended.model : "") + " · confidence " + esc(advice.confidence) + "<ul>" + (advice.why || []).map((line) => "<li>" + esc(line) + "</li>").join("") + "</ul></div>" : "");
  $("n-form").addEventListener("submit", (event) => { event.preventDefault(); perform(event.submitter, "node.set", { id: node.id, role: $("n-role").value, provider: $("n-provider").value, ops: $("n-ops").value, read: $("n-read").value, write: $("n-write").value, subscribes: $("n-subscribes").value, activation: $("n-activation").value }); });
  $("n-remove").addEventListener("click", (event) => perform(event.target, "node.remove", { id: node.id }, () => { selected = null; }));
  $("n-switch").addEventListener("click", (event) => switchModel(event.target, node));
}

/** Pick a model of the organization's list for a node, then switch it (a reason is asked). */
function switchModel(button, node) {
  const models = S.models.filter((entry) => entry.provider === node.provider && entry.available !== false);
  const pick = document.createElement("div");
  pick.className = "row";
  pick.innerHTML = '<select id="n-model" style="width:auto"><option value="">The provider\\'s default</option>' + models.map((entry) => "<option" + (entry.model === modelOf(node.id) ? " selected" : "") + ' value="' + esc(entry.model) + '">' + esc(entry.model + (entry.tag ? " (" + entry.tag + ")" : "")) + "</option>").join("") + '</select><button class="btn small" id="n-model-go">Switch</button>' + (models.length ? "" : '<span class="muted small">No models are listed for ' + esc(node.provider) + " ('crane flow models add'); only the default is offered.</span>");
  button.replaceWith(pick);
  $("n-model-go").addEventListener("click", (event) => perform(event.target, "switch", { node: node.id, model: $("n-model").value }));
}

function renderEdges() {
  const edges = S.topology ? S.topology.edges : [];
  $("count-edges").textContent = edges.length || "";
  const live = new Map((S.live ? S.live.edges : []).map((edge) => [edge.id, edge]));
  $("edges").innerHTML = edges.length ? '<table class="list"><thead><tr><th>Edge</th><th>From → to</th><th>Kinds</th><th>Bound</th><th>Delivery</th><th>Now</th><th></th></tr></thead><tbody>' + edges.map((edge) => {
    const state = live.get(edge.id);
    return '<tr data-edge="' + esc(edge.id) + '"><th>' + esc(edge.id) + "</th><td>" + esc(edge.from + " → " + edge.to) + "</td><td>" + esc(edge.kinds.join(", ")) + "</td><td>" + (edge.bound ? esc(edge.bound.max_iterations + "× " + edge.bound.counts_verdict) : "—") +
      '</td><td><select data-delivery style="width:auto"><option value="auto"' + (edge.delivery !== "hold" ? " selected" : "") + '>auto</option><option value="hold"' + (edge.delivery === "hold" ? " selected" : "") + ">hold</option></select></td><td>" + (state ? (state.held ? '<span class="tag warn">held</span> ' : "") + state.in_flight + " in flight" : "—") +
      '</td><td class="row"><button class="btn small" data-op="bound">Bound…</button>' + (S.live ? '<button class="btn small" data-op="' + (state && state.held ? "edge_release" : "edge_hold") + '">' + (state && state.held ? "Release" : "Pause") + "</button>" : "") + '<button class="btn small danger" data-op="remove">Remove</button></td></tr>';
  }).join("") + "</tbody></table>" : '<p class="muted">No edges yet.</p>';
}
$("edges").addEventListener("change", (event) => { const row = event.target.closest("[data-edge]"); if (row && event.target.matches("[data-delivery]")) perform(null, "edge.set", { id: row.dataset.edge, delivery: event.target.value }); });
$("edges").addEventListener("click", (event) => {
  const button = event.target.closest("[data-op]"); const row = event.target.closest("[data-edge]");
  if (!button || !row) return;
  const id = row.dataset.edge, op = button.dataset.op;
  if (op === "remove") perform(button, "edge.remove", { id });
  else if (op === "bound") { const edge = S.topology.edges.find((item) => item.id === id); const input = document.createElement("span"); input.className = "row"; input.innerHTML = '<input type="number" min="1" style="width:70px" value="' + (edge.bound ? edge.bound.max_iterations : "") + '" placeholder="none"><input type="text" style="width:120px" value="' + esc(edge.bound ? edge.bound.counts_verdict : "*") + '" title="Which messages count: a verdict, or * for every message"><button class="btn small">Save</button>'; button.replaceWith(input); input.querySelector("button").addEventListener("click", (click) => perform(click.target, "edge.set", { id, bound: input.querySelectorAll("input")[0].value, counts: input.querySelectorAll("input")[1].value })); }
  else perform(button, "delivery", { action: op, id });
});

function renderLive() {
  const live = S.live;
  const held = live ? live.held : 0;
  $("count-live").textContent = live && live.runs.length ? live.runs.length : "";
  if (!live) { $("live").innerHTML = '<p class="muted">' + (S.source === "active" || S.active_version ? "No live state could be read." : "The network is not active yet: approve the draft, then runs show here.") + "</p>"; return; }
  $("live").innerHTML = '<p class="muted small">As of ' + new Date(live.at).toLocaleTimeString() + " · " + held + " message(s) held</p>" + (live.runs.length ? live.runs.map((run) =>
    '<div class="live-run"><div class="title"><b>' + esc(run.id) + "</b> " + esc(run.task_id) + ' <span class="tag ' + (run.state === "RUNNING" ? "busy" : run.state === "COMPLETED" ? "ok" : run.state === "PAUSED" ? "warn" : "bad") + '">' + esc(human(run.state)) + "</span> at " + esc(run.at.join(", ") || "—") + " · hops " + run.hops_used + "/" + run.max_hops + " · " + ago(run.started_at, live.at) + "</div>" +
    run.active.map((item) => '<div class="line"><span class="tag busy">working</span> ' + esc((item.node || "—") + " on " + item.kind + " " + item.message_id + " from " + item.from + " for " + ago(item.since, live.at)) + (item.text ? ' <span class="muted">' + esc(clip(item.text, 120)) + "</span>" : "") + "</div>").join("") +
    run.waiting.map((item) => '<div class="line" data-message="' + esc(item.message_id) + '"><span class="tag ' + (item.state === "HELD" ? "warn" : "") + '">' + esc(human(item.state)) + "</span> " + esc(item.kind + " " + item.message_id + " → " + item.to + " for " + ago(item.since, live.at)) + (item.text ? ' <span class="muted">' + esc(clip(item.text, 120)) + "</span>" : "") +
      (item.state === "HELD" ? ' <button class="btn small" data-act="release">Release</button><button class="btn small" data-act="redirect">Redirect…</button><button class="btn small danger" data-act="drop">Drop</button>' : ' <button class="btn small" data-act="hold">Hold</button>') + "</div>").join("") +
    ((run.events || []).length ? '<details class="more" style="margin:6px 0 0"><summary class="small">Recent events</summary><div class="small">' + run.events.map((event) => esc(new Date(event.at).toLocaleTimeString() + " " + event.message_id + " " + event.kind + " " + event.from + " → " + event.to + " " + human(event.state) + (event.reason ? " · " + event.reason : ""))).join("<br>") + "</div></details>" : "") + "</div>").join("") : '<p class="muted">No run is in progress.</p>');
}
$("live").addEventListener("click", (event) => { const button = event.target.closest("[data-act]"); const line = event.target.closest("[data-message]"); if (button && line) perform(button, "delivery", { action: button.dataset.act, id: line.dataset.message }); });

function renderModels() {
  const rows = S.topology ? S.topology.nodes : [];
  $("models").innerHTML = rows.length ? '<table class="list"><thead><tr><th>Node</th><th>Provider</th><th>Model</th><th>Recommendation</th><th></th></tr></thead><tbody>' + rows.map((node) => {
    const advice = S.recommendations.find((row) => row.node === node.id);
    const estimate = advice && advice.estimate ? (advice.estimate.saving_per_session_usd != null ? "saves $" + Number(advice.estimate.saving_per_session_usd).toFixed(4) + "/session" : advice.estimate.note || "") : "";
    return '<tr data-node="' + esc(node.id) + '"><th>' + esc(node.id) + "</th><td>" + esc(node.provider) + "</td><td>" + esc(modelOf(node.id) || "default") + "</td><td>" + (advice ? '<span class="tag fox">' + esc(human(advice.action)) + "</span> " + esc(advice.recommended ? advice.recommended.model : "") + " · " + esc(advice.confidence) + '<div class="muted">' + esc((advice.why || []).join(" ")) + (estimate ? " · " + esc(estimate) : "") + "</div>" : '<span class="muted">' + (S.source === "draft" && !S.active_version ? "after activation and a first run" : "—") + "</span>") +
      "</td><td>" + (advice && advice.recommended ? '<button class="btn small" data-apply="' + esc(advice.recommended.model) + '">Apply</button>' : "") + "</td></tr>";
  }).join("") + '</tbody></table><p class="muted small">A recommendation only: Apply runs \\'crane agent switch\\' with your reason; nothing switches by itself. Adapters wrap each provider\\'s own CLI; their command forms and usage parsing are not verified against every CLI version.</p>' : '<p class="muted">No nodes yet.</p>';
}
$("models").addEventListener("click", (event) => { const button = event.target.closest("[data-apply]"); const row = event.target.closest("[data-node]"); if (button && row) perform(button, "switch", { node: row.dataset.node, model: button.dataset.apply }); });

$("preset-form").addEventListener("submit", (event) => { event.preventDefault(); clearErrors(event.target); perform(event.submitter, "preset", { shape: $("p-shape").value, nodes: $("p-nodes").value, provider: $("p-provider").value, laps: $("p-laps").value }); });
$("add-node").addEventListener("click", (event) => perform(event.target, "node.add", {}));
$("edge-form").addEventListener("submit", (event) => { event.preventDefault(); clearErrors(event.target); perform(event.submitter, "edge.add", { id: $("e-id").value, from: $("e-from").value, to: $("e-to").value, kinds: $("e-kinds").value, bound: $("e-bound").value, counts: $("e-bound").value ? "*" : "", delivery: $("e-delivery").value === "hold" ? "hold" : "", withResults: $("e-results").checked }); });
$("limits-form").addEventListener("submit", (event) => { event.preventDefault(); perform(event.submitter, "limits", { maxHops: $("l-hops").value, deadline: $("l-deadline").value, maxPerThread: $("l-thread").value, completesOn: $("l-completes").value }); });
$("sim-form").addEventListener("submit", (event) => { event.preventDefault(); perform(event.submitter, "simulate", { from: $("s-from").value, to: $("s-to").value, kind: $("s-kind").value }); });
$("diff").addEventListener("click", (event) => perform(event.target, "diff", {}));
$("approve").addEventListener("click", (event) => perform(event.target, "approve", {}));
$("refresh").addEventListener("click", () => vscode.postMessage({ type: "refresh" }));

// The live view: 'crane run live' every two seconds while the panel is visible and the box is on
setInterval(async () => {
  if (document.hidden || !$("live-on").checked || !S.active_version) return;
  const result = await ask("load:live", {});
  if (!result.ok || !result.data) return;
  S.live = result.data;
  graph.set(drawing());
  if (selected) graph.pick(selected, true);
  renderLive(); renderEdges();
  if (!document.activeElement || !document.activeElement.closest("#n-form")) renderSelected();
}, 2000);
vscode.postMessage({ type: "ready" });
`,
};
