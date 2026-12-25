"use strict";
// The DataSea Flow page's Impact tab in a real headless Chrome, driven over the Chrome DevTools
// Protocol with no extra packages: 'node tests/dashboard/impact.browser.js'.
//
// A small local server serves the real dashboard files (src/server/dashboard) and answers /api/me
// (one viewer, one repository) and /api/flows. /api/flows is built from what 'crane flow report'
// printed at the end of scripts/demo-impact.sh, the way the service builds it from an upload
// (src/server/dashboard/data.rs flows()): the flows section, the bricks list, the contracts section,
// and the impact section. The checked-in copy is tests/fixtures/impact/dashboard/flow-report.json;
// FLOW_REPORT=FILE uses a fresh one (CI passes the demo's). That stub stands in for the DataSea
// service only; the pages, the browser, clicks and key presses are real. The service's routes and
// repository scoping are tested in tests/dashboard.rs (MongoDB).
//
// Without Chrome or Edge it prints SKIPPED and exits 0, unless REQUIRE_BROWSER=1 (CI).

const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { connect, findChrome } = require("./cdp");

const ROOT = path.join(__dirname, "../..");
const DASHBOARD = path.join(ROOT, "src/server/dashboard");
const REPORT = (() => {
  const read = JSON.parse(fs.readFileSync(process.env.FLOW_REPORT || path.join(ROOT, "tests/fixtures/impact/dashboard/flow-report.json"), "utf8"));
  return read.command === "flow.report" ? read.data : read;
})();
const ME = { login: "demo", accounts: [{ name: "acme" }], repositories: [{ id: "repo-1", account: "acme", remote: "github.com/acme/merchant" }] };

/**
 * The /api/flows view the service builds from an upload (data.rs flows()).
 * @param report the Flows part of the upload
 * @param impact the impact section to serve (null: a Crane without change impact)
 * @returns view
 */
function flowsView(report, impact) {
  const view = JSON.parse(JSON.stringify(report.flows));
  view.bricks = ((report.bricks || {}).bricks || []).map((row) => ({ ref: row.ref, name: row.name, type: row.type, state: row.state, intent: row.intent }));
  view.assignments = (report.bricks || {}).assignments || [];
  view.contracts = report.contracts;
  view.impact = impact;
  view.reported_by = { login: "demo" };
  view.reported_at = report.collected_at;
  view.requests = [];
  view.operations = [];
  return view;
}

/**
 * Serve the dashboard files and the two stubbed API calls; every API call is recorded.
 * @param current what /api/flows answers now
 * @param calls recorded calls
 * @returns server
 */
function serve(current, calls) {
  const types = { ".html": "text/html", ".js": "text/javascript", ".png": "image/png" };
  const files = { "/": "app.html", "/app.js": "app.js", "/flows.js": "flows.js", "/contracts.js": "contracts.js", "/impact.js": "impact.js", "/anchors.js": "anchors.js", "/network.js": "network.js", "/sessions.js": "sessions.js", "/favicon.png": "favicon.png", "/logo.png": "logo.png" };
  const server = http.createServer((request, response) => {
    const url = new URL(request.url, "http://localhost");
    const json = (status, body) => { response.writeHead(status, { "Content-Type": "application/json" }); response.end(JSON.stringify(body)); };
    if (url.pathname.startsWith("/api/")) {
      calls.push(url.pathname + url.search);
      if (url.pathname === "/api/me") return json(200, ME);
      if (url.pathname === "/api/flows") {
        if (url.searchParams.get("repository") !== "repo-1") return json(403, { error: "not a repository of this viewer" });
        return json(200, current());
      }
      return json(404, { error: "not stubbed in this test" });
    }
    const file = files[url.pathname];
    if (!file || !fs.existsSync(path.join(DASHBOARD, file))) { response.writeHead(404); return response.end(); }
    response.writeHead(200, { "Content-Type": types[path.extname(file)] });
    response.end(fs.readFileSync(path.join(DASHBOARD, file)));
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

/** Fail with a message unless the condition holds */
function check(condition, message) { if (!condition) throw new Error(message); }

let failures = 0;
/** Run one named check, recording a failure instead of stopping */
async function step(name, body) {
  try { await body(); console.log("  ✓ " + name); }
  catch (error) { failures += 1; console.log("  ✗ " + name + "\n      " + error.message); }
}

(async () => {
  if (typeof WebSocket === "undefined") { console.error("this Node has no WebSocket client; use Node 22 or later"); process.exit(1); }
  const chrome = findChrome();
  if (!chrome) {
    if (process.env.REQUIRE_BROWSER === "1") { console.error("no Chrome found (set CHROME)"); process.exit(1); }
    console.log("SKIPPED: no Chrome or Edge found; set CHROME to run the browser test");
    return;
  }
  let mode = "reported";
  const calls = [];
  const server = await serve(() => flowsView(REPORT, mode === "reported" ? REPORT.impact : null), calls);
  const base = "http://127.0.0.1:" + server.address().port + "/";
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "datasea-browser-"));
  const browser = await connect(chrome, profile);
  const text = (selector) => browser.eval(`[...document.querySelectorAll(${JSON.stringify(selector)})].map((el) => el.textContent.trim())`);
  /** Mark and click the first element matching a selector whose text starts with a label */
  const press = async (selector, label) => {
    await browser.eval(`(() => { const el = [...document.querySelectorAll(${JSON.stringify(selector)})].find((b) => b.textContent.trim().startsWith(${JSON.stringify(label)})); el.setAttribute("data-test", "press"); })()`);
    await browser.click('[data-test="press"]');
    await browser.eval(`document.querySelectorAll('[data-test="press"]').forEach((el) => el.removeAttribute("data-test"))`);
  };
  const openFlow = async () => {
    // Find and focus in one step, so a redraw between the two cannot leave nothing to focus
    await browser.until(`(() => { const el = document.querySelector('.fx-node[data-key="flow:TicketEscalation"]'); if (!el) return false; el.focus(); return document.activeElement === el; })()`, "the TicketEscalation node");
    await browser.key("Enter", 13);
    await browser.until(`[...document.querySelectorAll(".fx-inspect .fx-chip")].some((b) => b.textContent.startsWith("Impact"))`, "the Impact chip");
  };
  const reports = (REPORT.impact.reports || []).filter((report) => (report.subject.flows || []).includes("TicketEscalation"));
  console.log("DataSea change impact in " + path.basename(chrome) + " (" + base + ")");
  try {
    await browser.open(base + "#/engineering/flows");
    await openFlow();

    await step("the flow's inspector has an Impact chip with the number of reports", async () => {
      const chips = await text(".fx-inspect .fx-chip");
      check(chips.includes("Impact" + reports.length), "Impact chip with " + reports.length + " reports: " + chips.join(" | "));
    });

    await step("Impact shows the newest report's lines with state, coverage, and evidence places", async () => {
      await press(".fx-inspect .fx-chip", "Impact");
      await browser.until(`document.querySelector(".fx-pane h3") && document.querySelector(".fx-pane h3").textContent.startsWith("Summary")`, "the summary");
      const pane = await browser.eval(`document.querySelector(".fx-pane").textContent`);
      check(pane.includes("coverage complete"), "coverage in words");
      check(!pane.includes("EscalationWorker") && !pane.includes("src/jobs/"), "the Restricted zone is absent");
      check(pane.includes("nothing here runs a test"), "the read-only note");
    });

    await step("picking the staged clock change shows its five lines and Why? with three entries and the rest counted", async () => {
      const staged = reports.find((report) => report.subject.kind === "staged");
      await browser.eval(`(() => { const select = document.querySelector('.fx-pane select[aria-label="Report"]'); select.value = ${JSON.stringify(staged.id)}; select.dispatchEvent(new Event("change")); })()`);
      await browser.until(`document.querySelector(".fx-pane").textContent.includes("canEscalate now reads updatedAt instead of createdAt.")`, "the clock change");
      const labels = await text(".fx-pane .fx-section:nth-of-type(1) .fx-label, .fx-pane dl .fx-label");
      check(["Changed", "Upstream", "Downstream", "Risk", "Verify"].every((label) => labels.includes(label)), "labels " + labels.join(" | "));
      const groups = await text(".fx-pane h4");
      check(groups.some((heading) => heading.startsWith("Callers and consumers (")) && groups.some((heading) => heading.startsWith("Coverage gaps (")), "groups " + groups.join(" | "));
      const effects = await browser.eval(`(() => { const head = [...document.querySelectorAll(".fx-pane h4")].find((h) => h.textContent.startsWith("Dependencies")); const box = head.parentElement; return { shown: box.querySelectorAll(".fx-item").length, more: [...box.querySelectorAll("button")].map((b) => b.textContent).filter((t) => t.endsWith("more")) }; })()`);
      check(effects.shown === 3 && effects.more.length === 1, "three effects and a remainder: " + JSON.stringify(effects));
      await press(".fx-pane button", effects.more[0]);
      const all = await browser.eval(`[...document.querySelectorAll(".fx-pane h4")].find((h) => h.textContent.startsWith("Dependencies")).parentElement.querySelectorAll(".fx-item").length`);
      check(all === staged.downstream.length, "all effects after 'more': " + all);
    });

    await step("a path opens as a list from the change outward", async () => {
      await press(".fx-pane .fx-item-side button", "Path");
      await browser.until(`document.querySelector(".fx-pane .fx-impact-path li")`, "the path list");
      const lines = await text(".fx-pane .fx-impact-path li");
      check(lines[0] === "EscalationService.canEscalate: the change", "first line " + lines[0]);
      check(lines.length >= 2 && lines[1].startsWith("is called by "), "second line " + lines[1]);
    });

    await step("comparing two revisions lists what became and stopped being affected", async () => {
      const range = reports.find((report) => report.subject.kind === "range");
      await browser.eval(`(() => { const select = document.querySelector('.fx-pane select[aria-label="Compare with"]'); select.value = ${JSON.stringify(range.id)}; select.dispatchEvent(new Event("change")); })()`);
      await browser.until(`[...document.querySelectorAll(".fx-pane h3")].some((h) => h.textContent.startsWith("Compared:"))`, "the comparison");
      const pane = await browser.eval(`document.querySelector(".fx-pane").textContent`);
      check(pane.includes("Newly affected") && pane.includes("No longer affected"), "comparison fields");
      check(pane.includes("TicketList") && pane.includes("TicketController.escalate"), "both sides' findings named");
      check(pane.includes("Reachability is not breakage"), "the caveat");
    });

    await step("a machine whose Crane predates change impact gets a note, not an empty result", async () => {
      mode = "old-crane";
      await browser.open(base + "#/");
      await browser.open(base + "#/engineering/flows");
      await openFlow();
      await press(".fx-inspect .fx-chip", "Impact");
      await browser.until(`document.querySelector(".fx-pane .fx-note")`, "the note");
      const note = (await text(".fx-pane .fx-note"))[0];
      check(note.includes("without change impact"), "note " + note);
    });

    await step("every API call was scoped to the chosen repository", async () => {
      const flows = calls.filter((call) => call.startsWith("/api/flows"));
      check(flows.length > 0 && flows.every((call) => call.includes("repository=repo-1")), "calls " + flows);
    });

    await step("no script error or console error on any page", async () => {
      check(browser.errors.length === 0, browser.errors.join("\n"));
    });
  } finally {
    browser.close();
    server.close();
    try { fs.rmSync(profile, { recursive: true, force: true }); } catch (error) { /* Chrome may still hold files */ }
  }
  if (failures) { console.log(failures + " check(s) failed"); process.exit(1); }
  console.log("all browser checks passed");
})().catch((error) => { console.error(error); process.exit(1); });
