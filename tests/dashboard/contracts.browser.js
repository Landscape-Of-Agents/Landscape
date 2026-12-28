"use strict";
// The DataSea Flow page's Contracts and Runs tabs in a real headless Chrome, driven over the Chrome
// DevTools Protocol with no extra packages: 'node tests/dashboard/contracts.browser.js'.
//
// A small local server serves the real dashboard files (src/server/dashboard) and answers /api/me
// (one viewer, one repository) and /api/flows. /api/flows is built from what 'crane flow report'
// printed at the end of scripts/demo-contracts.sh, the way the service builds it from an upload
// (src/server/dashboard/data.rs flows()): the flows section, the bricks list, and the contracts
// section. The checked-in copy is tests/fixtures/contracts/dashboard/flow-report.json;
// FLOW_REPORT=FILE uses a fresh one (CI passes the demo's). It holds the signed
// EscalationEligibility contract, a passing run on main that is no longer current, and the current
// blocked run on the fast-track branch (ESC-02 blocking, ESC-10 advisory). That stub stands in for
// the DataSea service only; the pages, the browser, clicks and key presses are real. The
// service's own routes and repository scoping are tested in tests/dashboard.rs (MongoDB).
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
  const read = JSON.parse(fs.readFileSync(process.env.FLOW_REPORT || path.join(ROOT, "tests/fixtures/contracts/dashboard/flow-report.json"), "utf8"));
  return read.command === "flow.report" ? read.data : read;
})();
const ME = { login: "demo", accounts: [{ name: "acme" }], repositories: [{ id: "repo-1", account: "acme", remote: "github.com/acme/tickets" }] };

/**
 * The /api/flows view the service builds from an upload (data.rs flows()).
 * @param report the Flows part of the upload
 * @param contracts the contracts section to serve (null: a Crane without contracts)
 * @returns view
 */
function flowsView(report, contracts) {
  const view = JSON.parse(JSON.stringify(report.flows));
  view.bricks = ((report.bricks || {}).bricks || []).map((row) => ({ ref: row.ref, name: row.name, type: row.type, state: row.state, intent: row.intent }));
  view.assignments = (report.bricks || {}).assignments || [];
  view.contracts = contracts;
  view.reported_by = { login: "demo" };
  view.reported_at = report.collected_at;
  view.requests = [];
  view.operations = [];
  const checkout = view.flows.find(f=>f.id==="TicketEscalation");
  checkout.activity = [{actor:"Maya",action:"context.add",at:1700000000000,item:"guide"}];
  view.zones.push({id:"payments",key:"zone:payments",status:"active",parent:"app",ceiling:"assisted",criticality:"critical",files:1,anchors:["A-22"],reviews:[{session:"s1",agent:"agent-a",at:1700000000000,review:{verdict:"concern",calls:2,changes:0,grievances:2,failures:0,coverage_gaps:0,suggestion:"Ask before retrying",targets:["zone:payments"]}}],recent:[{at:1700000000000,agent:"agent-a",operation:"write",verdict:"concern",grievances:2}]});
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
  const files = { "/": "app.html", "/app.js": "app.js", "/flows.js": "flows.js", "/contracts.js": "contracts.js", "/anchors.js": "anchors.js", "/network.js": "network.js", "/favicon.png": "favicon.png", "/logo.png": "logo.png" };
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
  const server = await serve(() => (mode === "reported" ? flowsView(REPORT, REPORT.contracts) : flowsView(REPORT, null)), calls);
  const base = "http://127.0.0.1:" + server.address().port + "/";
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "datasea-browser-"));
  const browser = await connect(chrome, profile);
  const text = (selector) => browser.eval(`[...document.querySelectorAll(${JSON.stringify(selector)})].map((el) => el.textContent.trim())`);
  /** Press a chip of the inspector by its label */
  const chip = async (label) => {
    await browser.eval(`(() => { const chip = [...document.querySelectorAll(".fx-inspect .fx-chip")].find((b) => b.textContent.startsWith(${JSON.stringify(label)})); chip.setAttribute("data-test", "chip"); })()`);
    await browser.click('[data-test="chip"]');
    // The inspector redraws its chips after a click; a marker left on an old chip goes with it
    await browser.eval(`document.querySelectorAll('[data-test="chip"]').forEach((el) => el.removeAttribute("data-test"))`);
  };
  console.log("DataSea Flow contracts in " + path.basename(chrome) + " (" + base + ")");
  try {
    await browser.open(base + "#/engineering/flows");
    await browser.until(`document.querySelector('.fx-node[data-key="flow:TicketEscalation"]')`, "the TicketEscalation node");

    await step("zone history, links and admin request forms", async () => {
      const press = label => browser.eval(`[...document.querySelectorAll("button")].find(b => b.textContent.trim() === ${JSON.stringify(label)}).click()`);
      await press("Add zone");
      check(await browser.eval("!!document.querySelector('#fx-pattern')"),"new zone has a path selector");
      await press("Cancel");
      await browser.eval(`document.querySelector('.fx-node[data-key="zone:payments"]').focus()`);
      await browser.key("Enter", 13);
      await browser.until("document.querySelector('.fx-pane')?.textContent.includes('2 grievances')", "last changes");
      check(await browser.eval("document.querySelector('.fx-pane').textContent.includes('A-22')"),"anchor ID");
      await press("Review guidance");
      check(await browser.eval("document.querySelector('#fx-lesson').value === 'Ask before retrying'"),"editable suggestion");
      await press("Cancel");
      await press("Reject guidance");
      check(await browser.eval("!document.querySelector('#fx-lesson')"),"reject without guidance");
      await press("Cancel");
      await press("Edit zone");
      check(await browser.eval("document.querySelector('#fx-parent').value === 'app' && document.querySelector('#fx-ceiling').value === 'assisted'"), "zone baseline");
      await press("Cancel");
    });

    await step("the flow is picked with the keyboard and its inspector shows Contracts and Runs with counts", async () => {
      await browser.eval(`document.querySelector('.fx-node[data-key="flow:TicketEscalation"]').focus()`);
      await browser.key("Enter", 13);
      await browser.until(`[...document.querySelectorAll(".fx-inspect .fx-chip")].some((b) => b.textContent.startsWith("Contracts"))`, "the Contracts chip");
      const chips = await text(".fx-inspect .fx-chip");
      check(chips.includes("Contracts1"), "Contracts chip with 1 contract: " + chips.join(" | "));
      check(chips.includes("Runs" + REPORT.contracts.runs.length), "Runs chip with " + REPORT.contracts.runs.length + " runs: " + chips.join(" | "));
    });

    await step("Flow activity and required document controls",async()=>{
      await chip("Context");
      await browser.until("document.querySelector('.fx-pane')?.textContent.includes('Maya')","audit actor");
      await browser.eval("[...document.querySelectorAll('.fx-pane button')].find(b=>b.textContent.startsWith('Add context')).click()");
      check(await browser.eval("!!document.querySelector('#fx-excerpt') && document.querySelector('#fx-required').checked"),"required passage");
      await browser.eval("[...document.querySelectorAll('button')].find(b=>b.textContent==='Cancel').click()");
    });

    await step("Contracts shows the signed contract with version, owner, gate and every rule's severity", async () => {
      await chip("Contracts");
      await browser.until(`document.querySelector(".fx-pane h3") && document.querySelector(".fx-pane h3").textContent.includes("EscalationEligibility")`, "the contract");
      const head = (await text(".fx-pane h3"))[0];
      check(head.includes("v1 active"), "heading " + head);
      const pane = await browser.eval(`document.querySelector(".fx-pane").textContent`);
      check(pane.includes("support-platform") && pane.includes("merge") && /cv_[0-9a-f]{16}/.test(pane), "owner, gate and policy version");
      const rules = await text(".fx-pane .fx-item strong");
      check(rules.length === 10 && rules[1] === "ESC-02 · eligibility" && rules[9] === "ESC-10 · no legacy writes", "rules " + rules.join(" | "));
      const esc10 = await browser.eval(`[...document.querySelectorAll(".fx-pane .fx-item")][9].querySelector(".fx-item-side").textContent`);
      check(esc10.startsWith("advisory"), "ESC-10 is advisory in words: " + esc10);
      check(pane.includes("crane flow contract verify EscalationEligibility"), "the commands to run on a machine");
    });

    await step("Runs: the current run is blocked, ESC-02 first, with the path list beside the highlighted graph", async () => {
      await chip("Runs");
      await browser.until(`document.querySelector(".fx-pane .fx-contract-result")`, "the runs");
      const headings = await text(".fx-pane h3");
      check(/^Run of [0-9a-f]{12} merge Blocked at merge on [0-9a-f]{12}: a blocking rule is violated$/.test(headings[0]), "current run " + headings[0]);
      const first = await browser.eval(`(() => { const run = document.querySelector(".fx-pane .fx-section"); const item = run.querySelector(".fx-contract-result"); return { headline: item.querySelector("strong").textContent, side: item.querySelector(".fx-item-side").textContent, tone: item.querySelector(".fx-item-side .fx-pill").className, steps: [...item.querySelectorAll(".fx-contract-steps li")].map((li) => li.textContent), svg: item.querySelector("svg.fx-contract-path").getAttribute("aria-label") }; })()`);
      check(first.headline === "ESC-02 Required eligibility check missing", "first result " + first.headline);
      check(first.side.startsWith("violation") && first.tone.includes("bad"), "outcome in words, with its tone: " + first.side + " / " + first.tone);
      check(first.steps.length === 6 && first.steps[5].startsWith("src/tickets/handlers.js:23") && first.steps[5].includes("calls unlockLevel(ticketId, level)"), "path list " + first.steps.join(" | "));
      check(first.svg === "Witness path: callback at src/tickets/routes.js:6 to fastTrackEscalation", "graph label " + first.svg);
      const advisory = await browser.eval(`[...document.querySelector(".fx-pane .fx-section").querySelectorAll(".fx-contract-result")].find((item) => item.querySelector("strong").textContent.startsWith("ESC-10")).querySelector(".fx-item-side").textContent`);
      check(advisory.includes("advisory · not enforced here"), "ESC-10 says it is not enforced: " + advisory);
    });

    await step("an older passing run says it is not current, in words and without a pass color", async () => {
      const old = await browser.eval(`(() => { const runs = [...document.querySelectorAll(".fx-pane > .fx-section, .fx-pane .fx-section")].filter((s) => s.querySelector("h3") && s.querySelector("h3").textContent.startsWith("Run of")); const last = runs[runs.length - 1]; return { head: last.querySelector("h3").textContent, note: last.textContent.includes("Shown for history only"), tones: [...last.querySelectorAll(".fx-contract-result .fx-item-side .fx-pill:first-child")].map((p) => p.className) }; })()`);
      check(old.head.includes("Not current:") && old.head.includes("It says nothing about the current code."), "older run heading " + old.head);
      check(old.note, "the history note");
      check(old.tones.length > 0 && old.tones.every((tone) => tone === "fx-pill"), "no outcome tone on an old run: " + old.tones.join(","));
    });

    await step("a machine whose Crane predates contracts gets a note, not an empty pass", async () => {
      mode = "old-crane";
      // A hash change keeps the document: the old graph stays until the new view arrives, so the
      // old nodes are marked and only an unmarked node (drawn from the new view) is used
      await browser.eval(`document.querySelectorAll(".fx-node").forEach((el) => el.setAttribute("data-stale", "1"))`);
      await browser.open(base + "#/");
      await browser.open(base + "#/engineering/flows");
      await browser.until(`(() => { const el = document.querySelector('.fx-node[data-key="flow:TicketEscalation"]:not([data-stale])'); if (!el) return false; el.focus(); return document.activeElement === el; })()`, "the node from the new view");
      await browser.key("Enter", 13);
      await browser.until(`[...document.querySelectorAll(".fx-inspect .fx-chip")].some((b) => b.textContent.startsWith("Runs"))`, "the chips");
      await chip("Runs");
      await browser.until(`document.querySelector(".fx-pane .fx-note")`, "the note");
      const note = (await text(".fx-pane .fx-note"))[0];
      check(note.includes("runs a Crane without flow contracts"), "note " + note);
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
