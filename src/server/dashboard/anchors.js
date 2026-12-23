"use strict";
// The DataSea Anchors section, under Engineering: the review queue of what engineers wrote about
// specific code (crane anchor), as the latest member's machine reported it. A search box and the
// status filters (current, stale, ambiguous, missing, pending) narrow the list; each row shows its
// status in words, its owner and mode, and the reviewed and current definitions side by side
// (kind, name, file, and lines: source code never leaves a machine). Selecting a row shows its
// meaning, the reasons Crane gave, and the exact command a person runs on a machine to review it.
// Nothing is changed from here: reviews are signed on a machine with Crane.
// Data: GET /api/anchors (the last status a member's machine reported).

window.FOXX_PAGES = window.FOXX_PAGES || {};

(function () {
  const CSS = `
.an { display: grid; gap: 14px; }
.an-kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(120px, 1fr)); gap: 10px; }
.an-kpi { display: grid; gap: 2px; padding: 10px 12px; border: 1px solid var(--line); border-radius: 12px; background: var(--panel); text-align: left; font: inherit; color: var(--ink); cursor: pointer; }
.an-kpi b { font: 700 22px/1.1 var(--mono); }
.an-kpi span { font-size: 12.5px; color: var(--muted); }
.an-kpi[aria-pressed="true"] { border-color: var(--accent); box-shadow: 0 0 0 1px var(--accent); }
.an-kpi:focus-visible, .an-row:focus-visible, .an-copy:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.an-bar { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.an-bar input { flex: 1; min-width: 220px; padding: 8px 10px; border: 1px solid var(--line-2); border-radius: 8px; background: var(--panel); color: var(--ink); font: inherit; }
.an-list { display: grid; gap: 8px; }
.an-row { display: grid; grid-template-columns: minmax(180px, 1.2fr) minmax(220px, 1fr) minmax(220px, 1fr); gap: 10px; align-items: start; padding: 12px; border: 1px solid var(--line); border-radius: 12px; background: var(--panel); text-align: left; font: inherit; color: var(--ink); cursor: pointer; }
.an-row[aria-expanded="true"] { border-color: var(--accent); }
.an-row h3 { margin: 0 0 4px; font-size: 14.5px; }
.an-side { display: grid; gap: 2px; font: 12px/1.35 var(--mono); color: var(--ink-2); overflow-wrap: anywhere; }
.an-side .label { font: 600 11px/1.2 inherit; text-transform: uppercase; letter-spacing: .04em; color: var(--muted); font-family: inherit; }
.an-side.changed .fp { color: var(--warn); }
.an-detail { grid-column: 1 / -1; display: grid; gap: 8px; padding-top: 8px; border-top: 1px dashed var(--line-2); }
.an-detail p { margin: 0; }
.an-detail code { font: 12px var(--mono); }
.an-command { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
.an-command code { padding: 6px 8px; border-radius: 6px; background: var(--panel-2); border: 1px solid var(--line); }
.an-copy { font: 600 12px inherit; padding: 6px 10px; border-radius: 8px; border: 1px solid var(--line-2); background: var(--panel); color: var(--ink); cursor: pointer; }
@media (max-width: 820px) { .an-row { grid-template-columns: 1fr; } }
`;
  const STATUSES = [
    ["current", "Current", "ok", "Reviewed and still true of the code"],
    ["stale", "Stale", "warn", "The code changed since the review"],
    ["ambiguous", "Ambiguous", "bad", "More than one place matches; a person rebinds it"],
    ["missing", "Missing", "bad", "The code was not found"],
    ["pending", "Pending", "info", "A draft waits for a reviewer"],
  ];
  const label = (status) => (STATUSES.find((item) => item[0] === status) || [status, String(status || "").replace(/_/g, " ")])[1];
  const tone = (status) => (STATUSES.find((item) => item[0] === status) || [])[2] || "";
  const text = (shared) => (shared && shared.withheld ? "(withheld: looks like it holds a secret)" : shared && shared.text) || "";

  function injectStyle() {
    if (document.getElementById("an-style")) return;
    document.head.append(h("style", { id: "an-style" }, CSS));
  }

  /** One side of the comparison: the reviewed or the current definition. */
  function side(title, value, other) {
    if (!value) return h("div", { class: "an-side" }, h("span", { class: "label" }, title), h("span", { class: "muted" }, title === "Reviewed" ? "not reviewed yet" : "not found in the code"));
    const changed = other && other.fingerprint && value.fingerprint && other.fingerprint !== value.fingerprint;
    return h("div", { class: "an-side" + (changed ? " changed" : "") },
      h("span", { class: "label" }, title),
      h("span", {}, value.kind + " " + value.qualified),
      h("span", {}, value.path + ":" + value.line + (value.end_line && value.end_line !== value.line ? "–" + value.end_line : "")),
      h("span", { class: "fp" }, "fingerprint " + (value.fingerprint || "—") + (changed ? " (differs)" : "")));
  }

  /** The command a person runs on a machine for a row. */
  function commandOf(row) {
    if (row.status === "pending" || row.pending_draft) return "crane anchor diff " + row.anchor_id + " && crane anchor review " + row.anchor_id + " approve --reason \"...\"";
    if (row.status === "ambiguous" || row.status === "missing") return "crane anchor rebind " + row.anchor_id + " --to PATH:LINE --reason \"...\"";
    if (row.status === "stale") return "crane anchor show " + row.anchor_id + " && crane anchor add --id " + row.anchor_id + " --at " + (row.now ? row.now.path + ":" + row.now.line : "PATH:LINE");
    return "crane anchor show " + row.anchor_id;
  }

  async function anchorsView(main) {
    if (needRepository(main)) return;
    injectStyle();
    let data;
    try { data = await api("/api/anchors"); } catch (error) { if (error.status === 404) { main.append(h("div", { class: "notice" }, error.message)); return; } throw error; }
    const rows = data.rows || [];
    const state = { filter: "", search: "", open: "" };
    const holder = h("div", { class: "an" });
    main.append(
      h("div", { class: "page-head" }, h("div", {},
        h("h1", {}, "Anchors"),
        h("p", {}, "What engineers wrote about specific code in " + repositoryName() + ", and whether it still holds. Reported by " + ((data.reported_by && (data.reported_by.login || data.reported_by.name)) || "a member's machine") + " at " + dt(data.reported_at) + (data.revision ? " (revision " + String(data.revision).replace(/^worktree:/, "").slice(0, 12) + ")" : "") + ". Source code stays on machines."))),
      holder);
    if (!data.enabled) {
      holder.append(h("div", { class: "empty" }, h("h3", {}, "No anchors yet"), h("p", {}, "Select code in VS Code and choose Landscape → Attach meaning, or run 'crane anchor add --at PATH:LINE --meaning TEXT'. Reviewed anchors appear here with the next upload.")));
      return;
    }
    const counts = data.counts || {};
    const pendingCount = rows.filter((row) => row.status === "pending" || row.pending_draft).length;

    function draw() {
      const query = state.search.trim().toLowerCase();
      const shown = rows.filter((row) => (!state.filter || row.status === state.filter || (state.filter === "pending" && row.pending_draft)) && (!query || JSON.stringify(row).toLowerCase().includes(query)));
      const kpis = h("div", { class: "an-kpis", role: "group", "aria-label": "Filter by status" },
        h("button", { class: "an-kpi", type: "button", "aria-pressed": String(!state.filter), onclick: () => { state.filter = ""; draw(); } }, h("b", {}, rows.length), h("span", {}, "All")),
        STATUSES.map(([id, name, , help]) => h("button", { class: "an-kpi", type: "button", title: help, "aria-pressed": String(state.filter === id), onclick: () => { state.filter = state.filter === id ? "" : id; draw(); } },
          h("b", {}, id === "pending" ? pendingCount : counts[id] || 0), h("span", {}, name))));
      const search = h("input", { type: "search", placeholder: "Search titles, owners, files, symbols, reasons…", "aria-label": "Search anchors", value: state.search, oninput: (event) => { state.search = event.target.value; draw(); const again = holder.querySelector("input[type=search]"); if (again) { again.focus(); again.setSelectionRange(again.value.length, again.value.length); } } });
      const list = h("div", { class: "an-list" }, shown.length ? shown.map((row) => {
        const open = state.open === row.anchor_id;
        const card = h("div", { class: "an-row", role: "button", tabindex: "0", "aria-expanded": String(open),
          onclick: (event) => { if (event.target.closest(".an-copy")) return; state.open = open ? "" : row.anchor_id; draw(); },
          onkeydown: (event) => { if ((event.key === "Enter" || event.key === " ") && !event.target.closest(".an-copy")) { event.preventDefault(); state.open = open ? "" : row.anchor_id; draw(); } } },
          h("div", {},
            h("h3", {}, row.anchor_id + " · " + (text(row.title) || "(untitled)")),
            h("span", { class: "chip " + tone(row.status) }, label(row.status)), " ",
            row.mode && row.mode !== "guidance" ? h("span", { class: "chip" }, row.mode) : null, " ",
            row.pending_draft && row.status !== "pending" ? h("span", { class: "chip info" }, "draft waiting") : null,
            h("div", { class: "muted", style: { marginTop: "6px", fontSize: "12.5px" } }, [row.owner ? "Owner " + row.owner : "No owner", row.flow ? "Flow " + row.flow : null, row.zone ? "Zone " + row.zone : null].filter(Boolean).join(" · "))),
          side("Reviewed", row.reviewed, row.now),
          side("Now", row.now, row.reviewed),
          open ? h("div", { class: "an-detail" },
            h("p", {}, h("b", {}, "Meaning: "), text(row.meaning) || "—"),
            row.reasons && row.reasons.length ? h("p", {}, h("b", {}, "Why: "), row.reasons.map((reason) => reason.code + (reason.message ? " — " + reason.message : "")).join("; ")) : null,
            row.candidates && row.candidates.length ? h("p", {}, h("b", {}, "Candidates (never chosen automatically): "), row.candidates.map((candidate) => candidate.qualified + " at " + candidate.path + ":" + candidate.line).join("; ")) : null,
            h("p", { class: "muted" }, row.reviewer ? "Reviewed by " + row.reviewer + " at " + dt(row.reviewed_at) : row.proposed_by ? "Proposed by " + row.proposed_by : ""),
            h("div", { class: "an-command" }, h("span", {}, "On a machine:"), h("code", {}, commandOf(row)),
              h("button", { class: "an-copy", type: "button", onclick: async (event) => { try { await navigator.clipboard.writeText(commandOf(row)); event.target.textContent = "Copied"; } catch (error) { event.target.textContent = "Copy failed: select the command"; } } }, "Copy command"))) : null);
        return card;
      }) : h("div", { class: "notice" }, "No anchor matches."));
      put(holder, kpis, h("div", { class: "an-bar" }, search, h("span", { class: "muted" }, shown.length + " of " + rows.length + " shown")), data.pending_files ? h("div", { class: "notice warn" }, data.pending_files + " file(s) were not indexed in time on the reporting machine; their anchors may show as stale until the next upload.") : null, list);
    }
    draw();
  }

  window.FOXX_PAGES.anchors = anchorsView;
})();
