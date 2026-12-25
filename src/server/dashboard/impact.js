"use strict";
// Change impact on the DataSea Flow page: the pure functions behind its Impact tab.
//   Reports   the change impact reports (crane-impact/v1) a machine uploaded that touch the
//             selected flow, newest first: the five-line summary, the state (staged, committed,
//             candidate patch), the base and candidate revisions, and the coverage. A partial
//             analysis says so beside the summary.
//   Why?      the four groups (callers and consumers, dependencies and effects, contracts and
//             tests, coverage gaps) with three entries each and the count of the rest.
//   Paths     a finding's path as a list from the change outward, a collapsed cycle said once.
//   Compare   two reports of the flow side by side: what became affected, what stopped being
//             affected, and how coverage moved. It compares structured findings, not prose.
// Uploads hold only reports a person asked for, with Restricted zones already removed on the
// machine (src/impact/store.rs collect); nothing here runs a test or marks one as passed. The pure
// functions are in window.FOXX_IMPACT_LIB so they can be tested without a browser
// (tests/dashboard/impact.test.js); flows.js draws them.

(function (root) {
  /** Entries shown per group before "N more" */
  const PREVIEW = 3;

  /** The reports of an upload that touch a flow, newest first */
  function reportsOf(section, flowId) {
    const reports = (section && section.reports) || [];
    return reports
      .filter((report) => ((report.subject && report.subject.flows) || []).includes(flowId))
      .slice()
      .sort((left, right) => (right.requested_at || 0) - (left.requested_at || 0));
  }

  /** The state of the analyzed code in words */
  function stateLabel(report) {
    if (report.subject && report.subject.hypothetical) return "Hypothetical (no change)";
    return { index: "Staged", commit: "Committed", worktree: "Saved, not staged", unsaved: "Unsaved", patch: "Candidate patch" }[report.candidate.kind] || report.candidate.kind;
  }

  /** A revision shortened for display */
  function short(revision) {
    return String(revision || "").replace(/^[a-z]+:/, "").slice(0, 10);
  }

  /** The line beside the summary */
  function headline(report) {
    const gaps = (report.coverage.gaps || []).filter((gap) => gap.relevant).length;
    return stateLabel(report) + " · " + short(report.base.revision) + " → " + short(report.candidate.revision) + " · " + (report.coverage.status === "complete" ? "coverage complete" : "coverage partial (" + gaps + " gap(s))");
  }

  /** A finding as a group entry */
  function entryOf(finding) {
    const parts = [finding.distance === 1 ? "direct" : finding.distance + " hops", finding.certainty, finding.severity];
    if (finding.alternatives) parts.push(finding.alternatives + 1 + " paths");
    return { id: finding.id, title: finding.relation, detail: parts.concat(finding.gaps || []).join(" · "), location: finding.location, finding };
  }

  /** The four Why? groups with up to `preview` entries each and the rest counted */
  function groups(report, preview) {
    const limit = preview === undefined ? PREVIEW : preview;
    const cut = (title, all) => ({ title, total: all.length, entries: all.slice(0, limit), remainder: Math.max(0, all.length - limit) });
    const contracts = (report.contracts || []).map(entryOf).concat((report.tests || []).map((test) => ({ id: test.id, title: "Test " + test.name, detail: String(test.source).replace(/_/g, " ") + " · " + test.reason + " · not run", location: test.location })));
    const gaps = (report.coverage.gaps || []).filter((gap) => gap.relevant).map((gap, index) => ({ id: "gap-" + index, title: gap.code, detail: gap.message, location: gap.location }));
    return [cut("Callers and consumers", (report.upstream || []).map(entryOf)), cut("Dependencies and effects", (report.downstream || []).map(entryOf)), cut("Contracts and tests", contracts), cut("Coverage gaps", gaps)];
  }

  /** A finding's path from the change outward (each step's relation describes the edge to the next) */
  function pathList(finding) {
    const steps = (finding.path || []).slice().reverse();
    const at = (location) => (location ? " at " + location.path + ":" + location.start_line : "");
    const lines = steps.map((step, index) => (index === 0 ? step.entity + ": the change" : (steps[index - 1].relation || "reaches") + " " + step.entity + at(steps[index - 1].location)));
    if ((finding.gaps || []).some((gap) => gap.includes("cycle"))) lines.push("A cycle continues from here; it is shown once.");
    if (finding.alternatives > 0) lines.push(finding.alternatives + " other path(s) reach it; the shortest is shown.");
    return lines;
  }

  /** Every finding of a report keyed by group and entity */
  function keyed(report) {
    const map = new Map();
    for (const group of ["upstream", "downstream", "contracts"]) for (const finding of report[group] || []) map.set(group + ":" + finding.entity, finding);
    return map;
  }

  /**
   * Compare an older and a newer report of the same flow: findings that appeared, that went away,
   * and whose severity changed; changed entities on each side; coverage on each side
   */
  function compare(older, newer) {
    const before = keyed(older);
    const after = keyed(newer);
    const added = [...after.entries()].filter(([key]) => !before.has(key)).map(([, finding]) => finding);
    const removed = [...before.entries()].filter(([key]) => !after.has(key)).map(([, finding]) => finding);
    const changed = [...after.entries()].filter(([key, finding]) => before.has(key) && before.get(key).severity !== finding.severity).map(([key, finding]) => ({ entity: finding.entity, before: before.get(key).severity, after: finding.severity }));
    return {
      revisions: [short(older.candidate.revision), short(newer.candidate.revision)],
      changed: [(older.changed || []).map((entry) => entry.qualified), (newer.changed || []).map((entry) => entry.qualified)],
      added,
      removed,
      severity: changed,
      coverage: [older.coverage.status, newer.coverage.status],
      tests: [(older.tests || []).map((test) => test.name), (newer.tests || []).map((test) => test.name)],
    };
  }

  /** The evidence entries behind a line or finding */
  function evidenceOf(report, ids) {
    return (ids || []).map((id) => (report.evidence || []).find((entry) => entry.id === id)).filter(Boolean);
  }

  root.FOXX_IMPACT_LIB = { PREVIEW, reportsOf, stateLabel, headline, groups, pathList, compare, evidenceOf, short };
})(typeof window !== "undefined" ? window : globalThis);
