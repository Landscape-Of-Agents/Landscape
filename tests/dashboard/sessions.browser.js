"use strict";
// The DataSea Sessions page in a real headless Chrome, driven over the Chrome DevTools Protocol with
// no extra packages: 'node tests/dashboard/sessions.browser.js'.
//
// A small local server serves the real dashboard files (src/server/dashboard) and answers two API
// calls: /api/me with one signed-in viewer and one repository, and /api/sessions with the report
// 'crane session report' printed after scripts/demo-protection.sh ran on Linux with bubblewrap
// (tests/fixtures/protection/session-report.json), as the service wraps it. That stub stands in for
// the DataSea service only; the page, the browser, clicks and key presses are real. The service's
// own routes and scoping are tested in tests/dashboard.rs (with a database).
//
// SESSION_REPORT: a file 'crane session report --format json' saved, so CI checks the page against
// what this build of Crane reports; otherwise the checked-in fixture. Chrome is found through
// CHROME, then the usual install paths. Without one the test prints SKIPPED and exits 0, unless
// REQUIRE_BROWSER=1 (CI), where a missing browser fails.

const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { connect, findChrome } = require("./cdp");

const ROOT = path.join(__dirname, "../..");
const DASHBOARD = path.join(ROOT, "src/server/dashboard");
const REPORT = (() => {
  const read = JSON.parse(fs.readFileSync(process.env.SESSION_REPORT || path.join(ROOT, "tests/fixtures/protection/session-report.json"), "utf8"));
  return read.command === "session.report" ? read.data : read;
})();
const ME = { login: "demo", accounts: [{ name: "acme" }], repositories: [{ id: "repo-1", account: "acme", remote: "github.com/acme/merchant" }] };

/** What the service answers for /api/sessions: the machine's report with who sent it */
function answer(enabled) {
  if (!enabled) return { enabled: false, sessions: [], machines: 1, reported_by: { actor: "demo" }, reported_at: Date.now() };
  const sessions = REPORT.sessions.map((session) => Object.assign({ reported_by: { actor: "Demo", short: "abcd1234" }, reported_at: Date.now() }, session));
  return Object.assign({}, REPORT, { sessions, errors: [], machines: 1, reported_by: { actor: "Demo" }, reported_at: Date.now() });
}

/** Serve the dashboard files and the stubbed API calls; every API call is recorded */
function serve(enabled, calls) {
  const types = { ".html": "text/html", ".js": "text/javascript", ".png": "image/png" };
  const files = { "/": "app.html", "/app.js": "app.js", "/flows.js": "flows.js", "/contracts.js": "contracts.js", "/anchors.js": "anchors.js", "/network.js": "network.js", "/sessions.js": "sessions.js", "/favicon.png": "favicon.png", "/logo.png": "logo.png" };
  const server = http.createServer((request, response) => {
    const url = new URL(request.url, "http://localhost");
    const json = (status, body) => { response.writeHead(status, { "Content-Type": "application/json" }); response.end(JSON.stringify(body)); };
    if (url.pathname.startsWith("/api/")) {
      calls.push(url.pathname + url.search);
      if (url.pathname === "/api/me") return json(200, ME);
      if (url.pathname === "/api/sessions") {
        if (url.searchParams.get("repository") !== "repo-1") return json(403, { error: "not a repository of this viewer" });
        return json(200, answer(enabled()));
      }
      return json(404, { error: "not stubbed in this test" });
    }
    const file = files[url.pathname];
    if (!file) { response.writeHead(404); return response.end(); }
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
  let enabled = true;
  const calls = [];
  const server = await serve(() => enabled, calls);
  const base = "http://127.0.0.1:" + server.address().port + "/";
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "datasea-sessions-"));
  const browser = await connect(chrome, profile);
  const sessions = REPORT.sessions;
  console.log("DataSea Sessions page in " + path.basename(chrome) + " (" + base + ")");
  try {
    await browser.open(base + "#/engineering/sessions");
    await browser.until(`document.querySelectorAll("tr.ss-row").length === ${sessions.length}`, "the session rows");

    await step("every reported session is a row with its agent, task, mode, and status in words", async () => {
      const rows = await browser.eval(`[...document.querySelectorAll("tr.ss-row")].map((tr) => [...tr.children].slice(0, 5).map((cell) => cell.textContent))`);
      check(rows.length === sessions.length, "rows " + rows.length);
      check(rows.every((row, index) => row[0].startsWith(sessions[index].id) && row[1] === sessions[index].agent && row[2] === sessions[index].task && row[3] === sessions[index].mode), JSON.stringify(rows));
      check(rows.some((row) => row[4].includes("Closed") && row[4].includes("COMPLIANT")), "the closed session shows its assessment: " + JSON.stringify(rows));
      check(rows.some((row) => row[4].includes("Revoked")), "revoked sessions are named");
    });

    await step("the outcome tiles count prevented, observed, quarantined, applied, failed, and unverified", async () => {
      const tiles = await browser.eval(`[...document.querySelectorAll(".ss-kpi")].map((b) => b.querySelector("span").textContent + "=" + b.querySelector("b").textContent)`);
      const expect = ["Prevented", "Observed", "Quarantined", "Applied", "Failed", "Unverified"].map((name) => name + "=" + sessions.reduce((sum, session) => sum + session.counts[name.toLowerCase()], 0));
      check(JSON.stringify(tiles.slice(1)) === JSON.stringify(expect), "tiles " + tiles);
    });

    await step("filters narrow by mode, status, and outcome", async () => {
      await browser.eval(`(() => { const select = document.querySelector('select[aria-label="Mode"]'); select.value = "isolated"; select.dispatchEvent(new Event("change")); })()`);
      await browser.until(`document.querySelectorAll("tr.ss-row").length === 1`, "one isolated session");
      await browser.eval(`(() => { const select = document.querySelector('select[aria-label="Mode"]'); select.value = ""; select.dispatchEvent(new Event("change")); })()`);
      await browser.eval(`(() => { const select = document.querySelector('select[aria-label="Status"]'); select.value = "closed"; select.dispatchEvent(new Event("change")); })()`);
      await browser.until(`document.querySelectorAll("tr.ss-row").length === 1`, "one closed session");
      await browser.eval(`(() => { const select = document.querySelector('select[aria-label="Status"]'); select.value = ""; select.dispatchEvent(new Event("change")); })()`);
      await browser.click('.ss-kpi[title^="An isolated change held back"]');
      await browser.until(`document.querySelectorAll("tr.ss-row").length === 1`, "one session with a quarantine");
      check(await browser.eval(`document.querySelector('.ss-kpi[title^="An isolated change held back"]').getAttribute("aria-pressed")`) === "true", "the tile is pressed");
      await browser.click('.ss-kpi[title^="An isolated change held back"]');
      await browser.until(`document.querySelectorAll("tr.ss-row").length === ${sessions.length}`, "all sessions again");
    });

    await step("expanding a row shows the five-stage timeline through the CI verdict, keyed by op IDs", async () => {
      const closed = sessions.find((session) => session.state === "closed");
      await browser.eval(`[...document.querySelectorAll("tr.ss-row")].find((tr) => tr.textContent.startsWith(${JSON.stringify(closed.id)})).focus()`);
      await browser.key("Enter", 13);
      await browser.until(`document.querySelector("tr.ss-detail")`, "the timeline");
      const stages = await browser.eval(`[...document.querySelectorAll(".ss-stage h4")].map((el) => el.textContent)`);
      check(JSON.stringify(stages) === JSON.stringify(["Policy", "Intended change", "Actual delta", "Evidence", "CI result"]), "stages " + stages);
      const text = await browser.eval(`document.querySelector("tr.ss-detail").innerText`);
      const approved = closed.timeline.find((event) => event.event === "operation.approved");
      check(text.includes(approved.op + " approved by an owner"), "the approved op: " + text);
      check(text.includes("Delta assessed COMPLIANT") && text.includes("src/tickets/TicketCard.ts (" + approved.op + ")"), "the actual delta names the op: " + text);
      check(text.includes("chain and checkpoint verify"), "the evidence check");
      check(text.includes("Crane verify " + REPORT.last_verdict.assessment), "the CI verdict: " + text);
      check(text.includes("crane verify --base main --head HEAD --evidence evidence.json"), "the command to run on a machine");
      check(await browser.eval(`document.querySelector('tr.ss-row[aria-expanded="true"]') !== null`), "the row is marked expanded");
    });

    await step("no control acts from the browser: actions are copyable commands", async () => {
      const buttons = await browser.eval(`[...document.querySelectorAll("tr.ss-detail button")].map((b) => b.textContent)`);
      check(buttons.length > 0 && buttons.every((label) => label === "Copy"), "buttons " + buttons);
      const forms = await browser.eval(`document.querySelectorAll("main form").length`);
      check(forms === 0, "no form posts anything");
    });

    await step("a repository without session protection says how an owner enables it", async () => {
      enabled = false;
      await browser.open(base + "?again=1#/engineering/sessions");
      await browser.until(`document.querySelector(".empty h3")`, "the empty state");
      const text = await browser.eval(`document.querySelector(".empty").innerText`);
      check(text.includes("not enabled") && text.includes("crane session policy approve --confirm VERSION"), text);
      enabled = true;
    });

    await step("every API call was scoped to the chosen repository", async () => {
      const own = calls.filter((call) => call.startsWith("/api/sessions"));
      check(own.length > 0 && own.every((call) => call.includes("repository=repo-1")), "calls " + own);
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
