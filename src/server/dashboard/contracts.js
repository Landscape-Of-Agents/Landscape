"use strict";
// Flow contracts on the DataSea Flow page: the pure functions behind its Contracts and Runs tabs.
//   Contracts  the signed contracts of the selected flow: version, policy version, owner, gate, the
//              protected operation, each rule's ID, template, severity, and AgentScript, and the
//              exceptions in force. Contracts are authored and signed on a machine ('crane flow
//              contract add | diff | approve'); nothing is changed from here.
//   Runs       the recent verification runs the reporting machine made, each linked to its revision
//              and the contract versions it applied, with every result's outcome in words, the
//              witness as a path list, and the same path as a highlighted graph. A run that is not
//              for the current commit and signed policy says so in text: an old run, or a green
//              color, never stands for a pass of today's code.
// The pure functions are in window.FOXX_CONTRACTS_LIB so they can be tested without a browser
// (tests/dashboard/contracts.test.js); flows.js draws them.

(function (root) {
  /** Outcome names in words */
  const OUTCOME = {
    SATISFIED: "satisfied",
    VIOLATION: "violation",
    UNRESOLVED: "unresolved",
    PENDING_EVIDENCE: "pending evidence",
    NOT_APPLICABLE: "not applicable",
    EXCEPTION_APPLIED: "exception applied (not a pass)",
  };

  /** The words of an outcome */
  function outcomeText(outcome) {
    return OUTCOME[outcome] || String(outcome || "unknown").toLowerCase();
  }

  /** The tone class of an outcome (always shown with its words, never alone) */
  function outcomeTone(outcome) {
    if (outcome === "VIOLATION") return "bad";
    if (outcome === "UNRESOLVED" || outcome === "PENDING_EVIDENCE" || outcome === "EXCEPTION_APPLIED") return "accent";
    if (outcome === "SATISFIED") return "ok";
    return "";
  }

  /** The signed contracts of a flow, in name order */
  function contractsOf(report, flowId) {
    if (!report || !Array.isArray(report.contracts)) return [];
    return report.contracts.filter((contract) => contract.flow === flowId).slice().sort((a, b) => String(a.name).localeCompare(String(b.name)));
  }

  /** The verdict of a run in words: current runs say whether they pass, others say they are not current */
  function verdict(run, head) {
    const revision = String(run.revision || "").slice(0, 12);
    if (!run.current) {
      const why = run.worktree ? "it evaluated uncommitted changes" : "it evaluated " + revision + (head ? ", the checkout is at " + String(head).slice(0, 12) : "") + " or the signed policy changed since";
      return { text: "Not current: " + why + ". It says nothing about the current code.", tone: "", current: false };
    }
    if (run.passes) return { text: "Passes at " + run.stage + " on " + revision, tone: "ok", current: true };
    if (run.authorization === "DENY") return { text: "Blocked at " + run.stage + " on " + revision + ": a blocking rule is violated", tone: "bad", current: true };
    if (run.authorization === "REQUIRE_APPROVAL") return { text: "Does not pass at " + run.stage + " on " + revision + ": evidence is missing or unresolved", tone: "accent", current: true };
    return { text: "Not enforced at " + run.stage + " on " + revision + " (" + outcomeText(run.outcome) + ")", tone: "", current: true };
  }

  /** The runs that applied a contract of a flow, newest first, each with only that flow's results */
  function runsOf(report, flowId) {
    if (!report || !Array.isArray(report.runs)) return [];
    return report.runs
      .filter((run) => (run.flows || []).includes(flowId))
      .map((run) => Object.assign({}, run, { results: (run.results || []).filter((result) => result.flow === flowId), verdict: verdict(run, report.head) }));
  }

  /** The results of a run that need attention first (violations, then gaps), then the rest */
  function ordered(results) {
    const rank = { VIOLATION: 0, UNRESOLVED: 1, PENDING_EVIDENCE: 2, EXCEPTION_APPLIED: 3, SATISFIED: 4, NOT_APPLICABLE: 5 };
    return results
      .map((result, index) => [result, index])
      .sort((a, b) => (rank[a[0].outcome] ?? 9) - (rank[b[0].outcome] ?? 9) || a[1] - b[1])
      .map(([result]) => result);
  }

  /** The witness as a graph: one node per function in order of first appearance, an edge per hop,
   * the last node (where the protected operation is called, or the last event) highlighted */
  function pathGraph(witness) {
    const nodes = [];
    const edges = [];
    let previous = null;
    for (const step of witness || []) {
      const id = (step.symbol || step.file) + "@" + step.file;
      let node = nodes.find((candidate) => candidate.id === id);
      if (!node) {
        node = { id, label: step.symbol || step.file, file: step.file, line: step.line, highlight: false };
        nodes.push(node);
      }
      if (previous && previous !== id && !edges.some((edge) => edge.from === previous && edge.to === id)) edges.push({ from: previous, to: id });
      previous = id;
    }
    if (nodes.length) nodes.find((node) => node.id === previous).highlight = true;
    return { nodes, edges };
  }

  /** One witness step as a line of the path list */
  function stepLine(step) {
    return step.file + ":" + step.line + "  " + (step.symbol ? step.symbol + "  " : "") + (step.note || "");
  }

  /** The commands a machine runs for this flow's contracts (shown as text; nothing runs from here) */
  function commandsFor(contract) {
    return [
      "crane flow contract verify " + contract.name,
      "crane flow contract show " + contract.name + (contract.version ? " --version " + contract.version : " --draft"),
      "crane flow contract history " + contract.name,
    ];
  }

  root.FOXX_CONTRACTS_LIB = { outcomeText, outcomeTone, contractsOf, runsOf, verdict, ordered, pathGraph, stepLine, commandsFor, OUTCOME };
})(typeof window !== "undefined" ? window : globalThis);
