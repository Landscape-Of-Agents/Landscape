"use strict";
// The DataSea Sessions section, under Engineering: the protected agent sessions of a repository
// (crane session), as every member's machine reported them. Filters by agent, task, mode, status,
// and outcome narrow the list; each row shows the agent, task, mode, state, time left, operations,
// and counts by outcome: prevented, observed (would have been prevented in observe mode),
// quarantined, applied, failed, and unverified, each named in words, never by color alone.
// Expanding a row shows its correlated timeline in five stages: policy, intended change, actual
// delta, evidence, and CI result, keyed by the same op IDs and verdicts the CLI and VS Code show.
// Nothing is changed from here: pausing, resuming, revoking, and approving are commands a person
// runs on a machine, which require a human and record the actor and the reason in the evidence.
// Data: GET /api/sessions (the last status each member's machine reported).
// The pure functions are in window.FOXX_SESSIONS_LIB so they can be tested without a browser.

(function (root) {
  // ------------------------------------------------------------------ pure functions

  /** The outcome classes, in the order the page shows them: id, label, tone, help */
  const OUTCOMES = [
    ["prevented", "Prevented", "bad", "Stopped before it ran"],
    ["observed", "Observed", "warn", "Would have been stopped; observe mode let it run"],
    ["quarantined", "Quarantined", "warn", "An isolated change held back before promotion"],
    ["applied", "Applied", "ok", "Ran, or was promoted, and was checked"],
    ["failed", "Failed", "bad", "The tool or the promotion failed"],
    ["unverified", "Unverified", "info", "The outcome is unknown: no callback, or not recorded"],
  ];
  /** Session states: id, label, tone */
  const STATES = {
    active: ["Active", "ok"], paused: ["Paused", "warn"], revoked: ["Revoked", "bad"], expired: ["Expired", ""],
    replaced: ["Replaced", ""], closed: ["Closed", "info"],
  };
  /** Timeline stages: id, label */
  const STAGES = [["policy", "Policy"], ["intended", "Intended change"], ["actual", "Actual delta"], ["evidence", "Evidence"], ["ci", "CI result"]];
  /** Assessments: id, tone */
  const ASSESSMENT_TONE = { COMPLIANT: "ok", VIOLATION: "bad", SUSPICIOUS: "warn", UNRESOLVED: "info" };

  /** The label of a session state */
  const stateLabel = (state) => (STATES[state] || [String(state || "unknown")])[0];
  /** The tone of a session state */
  const stateTone = (state) => (STATES[state] || ["", ""])[1];

  /** The distinct values of a field across sessions, sorted, for a filter */
  function valuesOf(sessions, field) {
    return Array.from(new Set(sessions.map((session) => session[field]).filter((value) => value !== undefined && value !== null && value !== ""))).sort();
  }

  /** Sessions matching the filters ({agent, task, mode, state, outcome, search}); empty filters match all */
  function filterSessions(sessions, filters) {
    const query = String(filters.search || "").trim().toLowerCase();
    return sessions.filter((session) => (!filters.agent || session.agent === filters.agent)
      && (!filters.task || session.task === filters.task)
      && (!filters.mode || session.mode === filters.mode)
      && (!filters.state || session.state === filters.state)
      && (!filters.outcome || ((session.counts || {})[filters.outcome] || 0) > 0)
      && (!query || JSON.stringify([session.id, session.agent, session.task, session.mode, session.state, session.assessment]).toLowerCase().includes(query)));
  }

  /** Totals by outcome over sessions */
  function totals(sessions) {
    const sum = {};
    for (const [id] of OUTCOMES) sum[id] = sessions.reduce((total, session) => total + ((session.counts || {})[id] || 0), 0);
    return sum;
  }

  /** The five timeline stages of a session: its events by stage, plus the evidence check and the
   * CI verdict (which the machine reports for the repository, linked when it covered this session) */
  function stagesOf(session, evidence) {
    const stages = { policy: [], intended: [], actual: [], evidence: [], ci: [] };
    for (const event of session.timeline || []) {
      const stage = stages[event.stage] ? event.stage : "policy";
      stages[stage].push(event);
    }
    if (evidence) stages.evidence.push({ event: "evidence.check", ok: evidence.ok, entries: evidence.entries, anchored: evidence.anchored, findings: evidence.findings || [] });
    if (session.ci) stages.ci.push({ event: "independently_assessed", assessment: session.ci.assessment, head: session.ci.head, base: session.ci.base });
    return stages;
  }

  /** One timeline event in words */
  function describe(event) {
    const op = event.op ? event.op + " " : "";
    switch (event.event) {
      case "session.admitted": return "Admitted under " + (event.policy_version || "the signed policy");
      case "operation.decided": return op + (event.tool || "") + ": " + (event.outcome === "prevented" ? "prevented by " + (event.rule || "a rule") : event.outcome === "observed" ? "would be prevented by " + (event.rule || "a rule") : "allowed");
      case "operation.approval_requested": return op + "waits for an owner's approval";
      case "operation.approved": return op + "approved by an owner (single use)";
      case "operation.denied": return op + "denied by an owner";
      case "operation.approval_used": return op + "used its approval";
      case "operation.observed": return op + "ran: " + String(event.execution || "UNKNOWN").toLowerCase();
      case "operation.reconciled": return op + "reconciled: " + String(event.execution || "UNKNOWN").toLowerCase();
      case "operation.dispatched": return "Worker started in isolation";
      case "worker.ended": return "Worker ended: " + String(event.execution || "UNKNOWN").toLowerCase();
      case "session.contained": return "Worker stopped by Crane";
      case "promotion.applied": return "Isolated change promoted";
      case "promotion.quarantined": return "Isolated change quarantined before promotion";
      case "promotion.failed": return "Promotion failed";
      case "session.assessed": return "Delta assessed " + (event.assessment || "") + ((event.files || []).length ? ": " + event.files.map((file) => file.status + " " + file.path + " (" + file.attribution + ")").join(", ") : "");
      case "evidence.check": return event.ok ? event.entries + " entries; chain and checkpoint verify (anchored " + event.anchored + ")" : "Evidence does not verify: " + event.findings.join(", ");
      case "independently_assessed": return "Crane verify " + event.assessment + " for " + String(event.base || "").slice(0, 7) + "…" + String(event.head || "").slice(0, 7);
      default: return String(event.event || "").replace(/[._]/g, " ");
    }
  }

  /** The commands a person runs on a machine for a session (never run from the page) */
  function commandsFor(session) {
    const id = session.id;
    if (session.state === "active") return ["crane session status " + id, "crane session pause " + id + " --reason \"...\"", "crane session revoke " + id + " --reason \"...\""];
    if (session.state === "paused") return ["crane session resume " + id + " --reason \"...\"", "crane session revoke " + id + " --reason \"...\""];
    if (session.state === "closed") return ["crane evidence export --session " + id + " --out evidence.json", "crane verify --base main --head HEAD --evidence evidence.json"];
    return ["crane session status " + id];
  }

  root.FOXX_SESSIONS_LIB = { OUTCOMES, STAGES, valuesOf, filterSessions, totals, stagesOf, describe, commandsFor, stateLabel };

  // ------------------------------------------------------------------ the page

  if (typeof document === "undefined") return;
  root.FOXX_PAGES = root.FOXX_PAGES || {};

  const CSS = `
.ss { display: grid; gap: 14px; }
.ss-kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(118px, 1fr)); gap: 10px; }
.ss-kpi { display: grid; gap: 2px; padding: 10px 12px; border: 1px solid var(--line); border-radius: 12px; background: var(--panel); text-align: left; font: inherit; color: var(--ink); cursor: pointer; }
.ss-kpi b { font: 700 22px/1.1 var(--mono); }
.ss-kpi span { font-size: 12.5px; color: var(--muted); }
.ss-kpi[aria-pressed="true"] { border-color: var(--accent); box-shadow: 0 0 0 1px var(--accent); }
.ss-bar { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.ss-bar select, .ss-bar input { padding: 7px 9px; border: 1px solid var(--line-2); border-radius: 8px; background: var(--panel); color: var(--ink); font: inherit; }
.ss-bar input { flex: 1; min-width: 200px; }
.ss-table { width: 100%; border-collapse: collapse; font-size: 13px; }
.ss-table th, .ss-table td { padding: 8px 10px; border-bottom: 1px solid var(--line); text-align: left; vertical-align: top; }
.ss-table th { font-size: 11.5px; text-transform: uppercase; letter-spacing: .04em; color: var(--muted); }
.ss-row { cursor: pointer; }
.ss-row:focus-visible, .ss-kpi:focus-visible, .ss-copy:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.ss-row[aria-expanded="true"] td { background: var(--panel-2); }
.ss-counts { display: flex; flex-wrap: wrap; gap: 4px; }
.ss-detail td { background: var(--panel-2); }
.ss-stages { display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 10px; }
.ss-stage { border: 1px solid var(--line); border-radius: 10px; padding: 10px; background: var(--panel); }
.ss-stage h4 { margin: 0 0 6px; font-size: 12px; text-transform: uppercase; letter-spacing: .04em; color: var(--muted); }
.ss-stage ol { margin: 0; padding-left: 18px; display: grid; gap: 4px; font-size: 12.5px; }
.ss-stage code { font: 11.5px var(--mono); }
.ss-command { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; margin-top: 8px; }
.ss-command code { padding: 5px 8px; border-radius: 6px; background: var(--panel); border: 1px solid var(--line); font: 12px var(--mono); }
.ss-copy { font: 600 12px inherit; padding: 5px 9px; border-radius: 8px; border: 1px solid var(--line-2); background: var(--panel); color: var(--ink); cursor: pointer; }
`;

  function injectStyle() {
    if (document.getElementById("ss-style")) return;
    document.head.append(h("style", { id: "ss-style" }, CSS));
  }

  /** A chip for an outcome count, named in words */
  const countChip = (id, count) => {
    const found = OUTCOMES.find((item) => item[0] === id);
    return h("span", { class: "chip " + found[2], title: found[3] }, count + " " + found[1].toLowerCase());
  };

  /** A copyable command */
  const command = (text) => h("div", { class: "ss-command" }, h("code", {}, text),
    h("button", { class: "ss-copy", type: "button", onclick: async (event) => { try { await navigator.clipboard.writeText(text); event.target.textContent = "Copied"; } catch (error) { event.target.textContent = "Copy failed: select the command"; } } }, "Copy"));

  async function sessionsView(main) {
    if (needRepository(main)) return;
    injectStyle();
    let data;
    try { data = await api("/api/sessions"); } catch (error) { if (error.status === 404) { main.append(h("div", { class: "notice" }, error.message)); return; } throw error; }
    const sessions = data.sessions || [];
    const filters = { agent: "", task: "", mode: "", state: "", outcome: "", search: "" };
    let open = "";
    const holder = h("div", { class: "ss" });
    const by = (data.reported_by && (data.reported_by.login || data.reported_by.actor)) || "a member's machine";
    main.append(
      h("div", { class: "page-head" }, h("div", {},
        h("h1", {}, "Sessions"),
        h("p", {}, "Protected agent sessions in " + repositoryName() + ", from " + data.machines + " machine(s); newest report by " + by + " at " + dt(data.reported_at) + ". Policy " + ((data.policy && data.policy.policy_version) || "not active") + ". Code, prompts, and command text stay on machines."))),
      holder);
    if (!data.enabled) {
      holder.append(h("div", { class: "empty" }, h("h3", {}, "Session protection is not enabled"), h("p", {}, "An owner runs 'crane session policy init', reviews it with 'crane session policy diff', and signs it with 'crane session policy approve --confirm VERSION --reason TEXT'. Sessions appear here with the next upload.")));
      return;
    }

    function select(name, label, values, render) {
      return h("select", { "aria-label": label, onchange: (event) => { filters[name] = event.target.value; draw(); } },
        h("option", { value: "" }, label + ": all"), values.map((value) => h("option", { value, selected: filters[name] === value ? "" : undefined }, render ? render(value) : value)));
    }

    function draw() {
      const shown = filterSessions(sessions, filters);
      const sum = totals(sessions);
      const kpis = h("div", { class: "ss-kpis", role: "group", "aria-label": "Filter by outcome" },
        h("button", { class: "ss-kpi", type: "button", "aria-pressed": String(!filters.outcome), onclick: () => { filters.outcome = ""; draw(); } }, h("b", {}, sessions.length), h("span", {}, "Sessions")),
        OUTCOMES.map(([id, name, , help]) => h("button", { class: "ss-kpi", type: "button", title: help, "aria-pressed": String(filters.outcome === id), onclick: () => { filters.outcome = filters.outcome === id ? "" : id; draw(); } },
          h("b", {}, sum[id]), h("span", {}, name))));
      const bar = h("div", { class: "ss-bar" },
        select("agent", "Agent", valuesOf(sessions, "agent")),
        select("task", "Task", valuesOf(sessions, "task")),
        select("mode", "Mode", valuesOf(sessions, "mode")),
        select("state", "Status", valuesOf(sessions, "state"), stateLabel),
        h("input", { type: "search", placeholder: "Search session, agent, task…", "aria-label": "Search sessions", value: filters.search, oninput: (event) => { filters.search = event.target.value; draw(); const again = holder.querySelector("input[type=search]"); if (again) { again.focus(); again.setSelectionRange(again.value.length, again.value.length); } } }),
        h("span", { class: "muted" }, shown.length + " of " + sessions.length + " shown"));
      const rows = [];
      for (const session of shown) {
        const expanded = open === session.id;
        const toggle = () => { open = expanded ? "" : session.id; draw(); };
        rows.push(h("tr", { class: "ss-row", tabindex: "0", "aria-expanded": String(expanded), onclick: toggle, onkeydown: (event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); toggle(); } } },
          h("td", {}, h("code", {}, session.id), h("div", { class: "muted" }, "generation " + session.generation)),
          h("td", {}, session.agent), h("td", {}, session.task), h("td", {}, session.mode),
          h("td", {}, h("span", { class: "chip " + stateTone(session.state) }, stateLabel(session.state)), session.assessment ? [" ", h("span", { class: "chip " + (ASSESSMENT_TONE[session.assessment] || "") }, session.assessment)] : null),
          h("td", {}, (session.operations ? session.operations.used + " / " + session.operations.max : "—")),
          h("td", {}, h("div", { class: "ss-counts" }, OUTCOMES.filter(([id]) => (session.counts || {})[id]).map(([id]) => countChip(id, session.counts[id])))),
          h("td", { class: "muted" }, (session.reported_by && session.reported_by.actor) || "")));
        if (expanded) {
          const stages = stagesOf(session, data.evidence);
          rows.push(h("tr", { class: "ss-detail" }, h("td", { colspan: "8" },
            h("div", { class: "ss-stages" }, STAGES.map(([id, label]) => h("div", { class: "ss-stage" }, h("h4", {}, label),
              stages[id].length ? h("ol", {}, stages[id].map((event) => h("li", {}, event.outcome ? [countChip(event.outcome, "1"), " "] : null, describe(event)))) : h("p", { class: "muted" }, id === "ci" ? "No verdict covering this session was reported." : "Nothing recorded.")))),
            h("p", { class: "muted" }, "On a machine (a person; Crane records the actor and the reason):"),
            commandsFor(session).map(command))));
        }
      }
      const table = shown.length ? h("table", { class: "ss-table" },
        h("thead", {}, h("tr", {}, ["Session", "Agent", "Task", "Mode", "Status", "Operations", "Outcomes", "Person"].map((name) => h("th", { scope: "col" }, name)))),
        h("tbody", {}, rows)) : h("div", { class: "notice" }, "No session matches.");
      put(holder, kpis, bar, (data.errors || []).map((item) => h("div", { class: "notice warn" }, "A machine could not report its sessions: " + item.error)), table);
    }
    draw();
  }

  root.FOXX_PAGES.sessions = sessionsView;
})(typeof window !== "undefined" ? window : globalThis);
