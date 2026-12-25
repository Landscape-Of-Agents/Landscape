// The Session protection panel: what the agent may do now and why, from 'crane session status'.
//   Coverage     the six layers (session administration, pre-tool evaluation, sandboxed execution,
//                post-execution verification, independent CI verification, evidence), each with its
//                state in words, a one-line reason, and the fix.
//   Blocked      blocked actions grouped by rule and tool, each answering "What was attempted?",
//                "Which rule applied?", and "What can I do next?".
//   Approvals    operations waiting for an owner. Approve and Deny ask for the reason and type the
//                exact 'crane session approve|deny OP' into a terminal; the person presses Enter.
//                An agent cannot approve: Crane refuses it whatever the editor does.
//   Quarantine   isolated patches held back before promotion: View diff, Discard isolated changes,
//                and Request review (each runs Crane with the reason the person gives).
// Pause, Resume, and Revoke run Crane at once (they only take authority away) after asking for the
// reason Crane records. Crane is the authority for every answer; this panel grants nothing.

import { explain, Notice, ProtectionStatus, validId } from "./core/protection";
import { succeeded } from "./core/bricks";
import { call, CANCELLED, PanelDeps, refused, showMarkdown, WorkbenchHost, WorkbenchPage } from "./workbench";

/** The panel's view type. */
export const PROTECTION_PANEL = "foxx.protectionPanel";

/** What the panel needs besides Crane. */
export interface ProtectionPanelDeps extends PanelDeps {
  /** Type a Crane command line (after the executable) into a terminal the person sees; with run, also press Enter. */
  terminal(line: string, run: boolean): void;
  /** Tell the status item to read the status again. */
  changed(): void;
}

/**
 * Quote a reason for the terminal (single quotes, which the reason may not contain).
 * @param value text
 * @returns quoted
 */
function quote(value: string): string {
  return `'${value.replace(/'/g, "")}'`;
}

/**
 * The extension side of the Session protection panel.
 * @param deps the rest of Landscape
 * @returns host
 */
export function protectionHost(deps: ProtectionPanelDeps): WorkbenchHost {
  return {
    async state() {
      const status = await call<ProtectionStatus>(deps, ["session", "status"]);
      const data = status.envelope?.data;
      return {
        problem: !status.envelope ? status.error : undefined,
        status: data ?? null,
        explained: (data?.notices ?? []).map((notice: Notice) => explain(notice)),
      };
    },

    async run(op, values, progress, dialogs) {
      switch (op) {
        case "control": {
          const verb = String(values.verb);
          const id = values.session;
          if (!["pause", "resume", "revoke"].includes(verb) || !validId("ses", id)) return { ok: false, message: "Pick a session." };
          const reason = await dialogs.reason(`Why ${verb} ${id}?`);
          if (!reason) return CANCELLED;
          progress(`Asking Crane to ${verb} ${id}`);
          const result = await call(deps, ["session", verb, id, "--reason", reason]);
          deps.changed();
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          if (!succeeded(result.envelope.status)) return refused(result.envelope);
          deps.record("FOXX_SESSION_CONTROL", { command: result.envelope.command, status: result.envelope.status.toUpperCase(), statement: result.envelope.summary });
          return { ok: true, message: result.envelope.summary };
        }
        case "decide": {
          const id = values.op;
          const approve = values.approve === true;
          if (!validId("op", id)) return { ok: false, message: "Pick an operation." };
          const reason = await dialogs.reason(approve ? `Why may the agent run ${id} once?` : `Why deny ${id}?`);
          if (!reason) return CANCELLED;
          deps.terminal(`session ${approve ? "approve" : "deny"} ${id} --reason ${quote(reason)}`, false);
          return { ok: true, message: `'crane session ${approve ? "approve" : "deny"} ${id}' is typed in the terminal: press Enter there to decide. It covers this exact operation once.` };
        }
        case "diff": {
          const id = values.quarantine;
          if (!validId("q", id)) return { ok: false, message: "Pick a quarantined patch." };
          const result = await deps.crane(["session", "quarantine", "show", id, "--diff", "--format", "text"]);
          if (!result) return { ok: false, message: "Crane is not set up in this folder." };
          await showMarkdown([`# Quarantined patch ${id}`, "", "Held back before promotion; nothing reached your files.", "", "```diff", (result.stdout || result.stderr).trim(), "```"].join("\n"));
          return { ok: true, message: "Opened the patch beside the panel." };
        }
        case "discard":
        case "review": {
          const id = values.quarantine;
          if (!validId("q", id)) return { ok: false, message: "Pick a quarantined patch." };
          const reason = await dialogs.reason(op === "discard" ? `Why discard the isolated changes of ${id}?` : `What should the reviewer look at in ${id}?`);
          if (!reason) return CANCELLED;
          const result = await call(deps, ["session", "quarantine", op, id, "--reason", reason]);
          deps.changed();
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          return succeeded(result.envelope.status) ? { ok: true, message: result.envelope.summary } : refused(result.envelope);
        }
        case "doctor": {
          deps.terminal("doctor", true);
          return { ok: true, message: "Running 'crane doctor' in the terminal: it tests isolation on an inert fixture. Refresh when it finishes." };
        }
        default:
          return { ok: false, message: `Unknown action ${op}.` };
      }
    },
  };
}

/** The Session protection page. */
export const PROTECTION_PAGE: WorkbenchPage = {
  viewType: PROTECTION_PANEL,
  title: "Session protection",
  styles: `
table.cov { width: 100%; border-collapse: collapse; font-size: 12px; }
table.cov th, table.cov td { text-align: left; padding: 5px 6px; border-bottom: 1px solid var(--line); vertical-align: top; }
.state { display: inline-block; padding: 0 6px; border-radius: 6px; font-size: 11px; border: 1px solid var(--line); white-space: nowrap; }
.state.ok { color: var(--ok); border-color: var(--ok); }
.state.warn { color: var(--warn); border-color: var(--warn); }
.state.bad { color: var(--bad); border-color: var(--bad); }
.state.muted { color: var(--muted); }
.qa { border: 1px solid var(--line); border-radius: 8px; padding: 8px 10px; margin-bottom: 8px; background: var(--bg); }
.qa dt { font-weight: 600; font-size: 11.5px; color: var(--muted); margin-top: 4px; }
.qa dd { margin: 0 0 2px 0; font-size: 12px; }
.fix { font-size: 11.5px; color: var(--muted); }
`,
  body: `<div class="shell">
<header class="top"><span class="mark" aria-hidden="true">⛨</span><div class="grow"><b>Session protection</b><div class="muted small" id="summary">Loading…</div></div>
<span id="controls"></span>
<button class="btn" id="refresh" title="Ask Crane again">Refresh</button></header>
<div id="notice" aria-live="polite"></div>
<div id="problem"></div>
<section class="card"><div class="body"><h3 class="small">Coverage</h3><div id="coverage"></div></div></section>
<section class="card"><div class="body"><h3 class="small">Blocked actions</h3><div id="blocked"></div></div></section>
<section class="card"><div class="body"><h3 class="small">Waiting for an owner</h3><div id="approvals"></div></div></section>
<section class="card"><div class="body"><h3 class="small">Quarantined patches</h3><div id="quarantine"></div></div></section>
</div>`,
  script: `
const TONE = { active: ["Active", "✓", "ok"], observing: ["Observing only", "◐", "warn"], degraded: ["Degraded", "!", "warn"], blocked: ["Blocked", "✕", "bad"], missing: ["Missing", "✕", "bad"], unavailable: ["Unavailable", "✕", "bad"], off: ["Off", "–", "muted"], not_run: ["Not run", "–", "muted"] };
const stateChip = (status) => { const found = TONE[status] || [String(status), "?", "muted"]; return '<span class="state ' + found[2] + '"><span aria-hidden="true">' + found[1] + "</span> " + esc(found[0]) + "</span>"; };

function onState(state) {
  const status = state.status;
  $("problem").innerHTML = state.problem ? '<div class="banner bad" role="alert"><span class="icon" aria-hidden="true">⚠</span><div class="grow"><b>' + esc(state.problem) + "</b></div></div>" : "";
  if (!status) { $("summary").textContent = "No status from Crane."; return; }
  const session = status.session;
  if (!status.enabled) $("summary").textContent = "Session protection is not enabled in this repository; agents work as before.";
  else if (session) $("summary").textContent = session.id + " · " + session.state + " · " + session.mode + " · " + session.agent + " · " + session.task + " · operations " + session.operations.used + "/" + session.operations.max;
  else $("summary").textContent = "Policy " + ((status.policy && status.policy.policy_version) || "") + " · no session: agents cannot change files until a person starts one.";
  const controls = [];
  if (session && session.state === "active") controls.push('<button class="btn" data-control="pause">Pause</button>', '<button class="btn danger" data-control="revoke">Revoke</button>');
  if (session && session.state === "paused") controls.push('<button class="btn" data-control="resume">Resume</button>', '<button class="btn danger" data-control="revoke">Revoke</button>');
  $("controls").innerHTML = controls.join(" ");
  $("controls").dataset.session = session ? session.id : "";
  const rows = status.coverage || [];
  $("coverage").innerHTML = rows.length ? '<table class="cov"><thead><tr><th>Layer</th><th>State</th><th>Why</th></tr></thead><tbody>' + rows.map((row) =>
    "<tr><td>" + esc(row.layer + ". " + row.name) + "</td><td>" + stateChip(row.status) + "</td><td>" + esc(row.reason) + (row.fix ? '<div class="fix">Fix: ' + esc(row.fix) + "</div>" : "") + (row.layer === 3 && row.status !== "active" ? ' <button class="btn" data-doctor="1">Run crane doctor</button>' : "") + "</td></tr>").join("") + "</tbody></table>" : '<p class="empty-note">No coverage reported.</p>';
  const explained = state.explained || [];
  $("blocked").innerHTML = explained.length ? explained.map((item) => '<dl class="qa"><dt>What was attempted?</dt><dd>' + esc(item.attempted) + "</dd><dt>Which rule applied?</dt><dd>" + esc(item.rule) + "</dd><dt>What can I do next?</dt><dd>" + esc(item.next) + '</dd><dd class="muted small">' + esc(item.ops.join(", ")) + "</dd></dl>").join("") : '<p class="empty-note">Nothing was blocked in this session.</p>';
  const pending = status.pending_approvals || [];
  $("approvals").innerHTML = pending.length ? pending.map((item) => '<div class="qa"><div class="row"><b class="grow mono">' + esc(item.op) + "</b>" +
    '<button class="btn" data-decide="' + esc(item.op) + '" data-approve="true">Approve once…</button> <button class="btn" data-decide="' + esc(item.op) + '" data-approve="false">Deny…</button></div><div class="small">' + esc((item.tool || "") + " " + ((item.resources || []).map((resource) => resource.path).filter(Boolean).join(", "))) + "</div></div>").join("") : '<p class="empty-note">No operation is waiting.</p>';
  const held = (status.quarantine || []).filter((item) => item.state === "quarantined" || item.state === "review_requested");
  $("quarantine").innerHTML = held.length ? held.map((item) => '<div class="qa"><div class="row"><b class="grow mono">' + esc(item.id) + "</b>" + '<span class="state warn">' + esc(item.state.replace(/_/g, " ")) + "</span></div>" +
    '<div class="small">' + esc((item.files || []).join(", ")) + (item.rules && item.rules.length ? " · " + esc(item.rules.join(", ")) : "") + "</div>" +
    '<div class="row" style="margin-top:6px"><button class="btn" data-diff="' + esc(item.id) + '">View diff</button> <button class="btn danger" data-discard="' + esc(item.id) + '">Discard isolated changes</button> <button class="btn" data-review="' + esc(item.id) + '">Request review</button></div></div>').join("") : '<p class="empty-note">No patch is held.</p>';
}

$("refresh").addEventListener("click", () => vscode.postMessage({ type: "refresh" }));
document.addEventListener("click", (event) => {
  const control = event.target.closest("[data-control]");
  if (control) { perform(control, "control", { verb: control.dataset.control, session: $("controls").dataset.session }); return; }
  const decide = event.target.closest("[data-decide]");
  if (decide) { perform(decide, "decide", { op: decide.dataset.decide, approve: decide.dataset.approve === "true" }); return; }
  const diff = event.target.closest("[data-diff]");
  if (diff) { perform(diff, "diff", { quarantine: diff.dataset.diff }); return; }
  const discard = event.target.closest("[data-discard]");
  if (discard) { perform(discard, "discard", { quarantine: discard.dataset.discard }); return; }
  const review = event.target.closest("[data-review]");
  if (review) { perform(review, "review", { quarantine: review.dataset.review }); return; }
  if (event.target.closest("[data-doctor]")) perform(null, "doctor", {});
});
vscode.postMessage({ type: "ready" });
`,
};
