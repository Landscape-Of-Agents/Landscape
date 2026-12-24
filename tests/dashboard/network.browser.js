"use strict";
// The DataSea Agents pages (Network, Inbox, Runs) in a real headless Chrome, driven over the Chrome
// DevTools Protocol with no extra packages: 'node tests/dashboard/network.browser.js'.
//
// A small local server serves the real dashboard files (src/server/dashboard: app.html, app.js,
// flows.js, anchors.js, network.js) and answers two API calls: /api/me with one signed-in viewer
// and one repository, and /api/network with the report 'crane network report' printed at the end of
// scripts/demo-network.sh (tests/fixtures/network/dashboard/report.json: the MER-184 review run,
// the reviewer paused). That stub stands in for the DataSea service only; the pages, the browser,
// clicks and key presses are real. The service's own routes and scoping are tested in
// tests/dashboard.rs.
//
// Chrome is found through CHROME, then the usual install paths. Without one the test prints
// SKIPPED and exits 0, unless REQUIRE_BROWSER=1 (CI), where a missing browser fails. On CI, Chrome
// runs without its sandbox (the runner forbids the user namespaces it needs); it only loads this
// local page.

const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");

const ROOT = path.join(__dirname, "../..");
const DASHBOARD = path.join(ROOT, "src/server/dashboard");
const REPORT = (() => {
  // NETWORK_REPORT: the file 'REPORT=FILE scripts/demo-network.sh' saved, so CI checks the pages
  // against what this build of Crane reports; otherwise the checked-in fixture
  const read = JSON.parse(fs.readFileSync(process.env.NETWORK_REPORT || path.join(ROOT, "tests/fixtures/network/dashboard/report.json"), "utf8"));
  return read.command === "network.report" ? read.data : read;
})();
// A run in progress (tests/fixtures/network/dashboard/live-report.json): 'crane network report' after a
// pipeline plan -> build -> check where build holds the work, the edge to check is held by a person,
// and build recorded one session on claude-opus-5-5
const LIVE = (() => {
  const read = JSON.parse(fs.readFileSync(path.join(ROOT, "tests/fixtures/network/dashboard/live-report.json"), "utf8"));
  return read.command === "network.report" ? read.data : read;
})();
const ME = { login: "demo", accounts: [{ name: "acme" }], repositories: [{ id: "repo-1", account: "acme", remote: "github.com/acme/merchant" }] };

/** The first Chrome or Edge found, or null */
function findChrome() {
  const candidates = [process.env.CHROME,
    "C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe",
    "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
    "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/chromium-browser",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"];
  return candidates.find((candidate) => candidate && fs.existsSync(candidate)) || null;
}

/** Serve the dashboard files and the two stubbed API calls; every API call is recorded */
function serve(report, calls) {
  const types = { ".html": "text/html", ".js": "text/javascript", ".png": "image/png" };
  const files = { "/": "app.html", "/app.js": "app.js", "/flows.js": "flows.js", "/anchors.js": "anchors.js", "/network.js": "network.js", "/favicon.png": "favicon.png", "/logo.png": "logo.png" };
  const server = http.createServer((request, response) => {
    const url = new URL(request.url, "http://localhost");
    const json = (status, body) => { response.writeHead(status, { "Content-Type": "application/json" }); response.end(JSON.stringify(body)); };
    if (url.pathname.startsWith("/api/")) {
      calls.push(url.pathname + url.search);
      if (url.pathname === "/api/me") return json(200, ME);
      if (url.pathname === "/api/network") {
        if (url.searchParams.get("repository") !== "repo-1") return json(403, { error: "not a repository of this viewer" });
        return json(200, Object.assign({ reported_by: { login: "demo" }, reported_at: Date.now() }, report()));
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

/** A minimal DevTools Protocol client over the browser's WebSocket, on one page session */
async function connect(chrome, profile) {
  const child = spawn(chrome, ["--headless=new", "--remote-debugging-port=0", "--user-data-dir=" + profile, "--no-first-run", "--no-default-browser-check", "--disable-gpu", "--window-size=1400,1000"].concat(process.env.CI ? ["--no-sandbox"] : []).concat(["about:blank"]), { stdio: "ignore" });
  const portFile = path.join(profile, "DevToolsActivePort");
  const started = Date.now();
  while (!fs.existsSync(portFile) || !fs.readFileSync(portFile, "utf8").includes("\n")) {
    if (Date.now() - started > 30000) { child.kill(); throw new Error("Chrome did not start"); }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const [port, route] = fs.readFileSync(portFile, "utf8").trim().split("\n");
  const socket = new WebSocket("ws://127.0.0.1:" + port + route);
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  let next = 0;
  const waiting = new Map();
  const errors = [];
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data);
    if (message.id && waiting.has(message.id)) {
      const { resolve, reject } = waiting.get(message.id);
      waiting.delete(message.id);
      if (message.error) reject(new Error(message.error.message)); else resolve(message.result);
    } else if (message.method === "Runtime.exceptionThrown") {
      errors.push(message.params.exceptionDetails.exception ? message.params.exceptionDetails.exception.description : message.params.exceptionDetails.text);
    } else if (message.method === "Runtime.consoleAPICalled" && message.params.type === "error") {
      errors.push(message.params.args.map((arg) => arg.value || arg.description).join(" "));
    }
  };
  const send = (method, params, sessionId) => new Promise((resolve, reject) => {
    const id = ++next;
    waiting.set(id, { resolve, reject });
    socket.send(JSON.stringify({ id, method, params: params || {}, sessionId }));
  });
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => send(method, params, sessionId);
  await page("Runtime.enable");
  await page("Page.enable");
  return {
    errors,
    page,
    /** Evaluate an expression in the page and return its value */
    async eval(expression) {
      const result = await page("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
      if (result.exceptionDetails) throw new Error(expression + " threw " + (result.exceptionDetails.exception ? result.exceptionDetails.exception.description : result.exceptionDetails.text));
      return result.result.value;
    },
    /** Wait until an expression is truthy */
    async until(expression, what) {
      const begin = Date.now();
      for (;;) {
        const value = await this.eval(expression).catch(() => null);
        if (value) return value;
        if (Date.now() - begin > 10000) throw new Error("timed out waiting for " + what + " (" + expression + ")" + (errors.length ? "; page errors: " + errors.join(" | ") : ""));
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
    },
    /** Click the centre of the first element matching a selector with a real mouse event */
    async click(selector) {
      const box = await this.eval(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (!el) return null; el.scrollIntoView({ block: "center" }); const r = el.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
      if (!box) throw new Error("nothing matches " + selector);
      for (const type of ["mousePressed", "mouseReleased"]) await page("Input.dispatchMouseEvent", { type, x: box.x, y: box.y, button: "left", clickCount: 1 });
    },
    /** Press a key on the focused element with a real keyboard event */
    async key(name, code) {
      for (const type of ["keyDown", "keyUp"]) await page("Input.dispatchKeyEvent", { type, key: name, code: name, windowsVirtualKeyCode: code, nativeVirtualKeyCode: code });
    },
    async open(url) { await page("Page.navigate", { url }); },
    close() { socket.close(); child.kill(); },
  };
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
  let mode = "active";
  const calls = [];
  const server = await serve(() => mode === "active" ? REPORT : mode === "live" ? LIVE : { contract: REPORT.contract, enabled: false, draft: null }, calls);
  const base = "http://127.0.0.1:" + server.address().port + "/";
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "datasea-browser-"));
  const browser = await connect(chrome, profile);
  const topology = REPORT.topology;
  console.log("DataSea Agents pages in " + path.basename(chrome) + " (" + base + ")");
  try {
    await browser.open(base + "#/agents/network");
    await browser.until(`document.querySelectorAll(".nw-node").length === ${topology.nodes.length}`, "the graph");

    await step("the graph draws every node and edge of the reported topology", async () => {
      const nodes = await browser.eval(`[...document.querySelectorAll(".nw-node h3")].map((el) => el.textContent)`);
      check(JSON.stringify(nodes) === JSON.stringify(topology.nodes.map((node) => node.id)), "nodes " + nodes);
      const edges = await browser.eval(`[...document.querySelectorAll("svg.edges g text")].map((el) => el.textContent.split(":")[0])`);
      check(JSON.stringify(edges) === JSON.stringify(topology.edges.map((edge) => edge.id)), "edges " + edges);
      const label = await browser.eval(`document.querySelector('.nw-node[aria-label^="reviewer"]').getAttribute("aria-label")`);
      check(/reviewer, reviewer, .*paused/i.test(label), "the reviewer's accessible name says it is paused: " + label);
    });

    await step("the table lists the same edges in the same order as the graph", async () => {
      await browser.click('button[aria-pressed="false"]:not(.nw-node)');
      await browser.until(`document.querySelectorAll("table.nw-table").length === 2`, "the tables");
      const rows = await browser.eval(`[...document.querySelectorAll("table.nw-table")[1].querySelectorAll("tbody tr")].map((tr) => [...tr.children].slice(0, 3).map((cell) => cell.textContent))`);
      check(JSON.stringify(rows) === JSON.stringify(topology.edges.map((edge) => [edge.id, edge.from, edge.to])), "rows " + JSON.stringify(rows));
      const agents = await browser.eval(`[...document.querySelectorAll("table.nw-table")[0].querySelectorAll("tbody th")].map((th) => th.textContent)`);
      check(JSON.stringify(agents) === JSON.stringify(REPORT.agents.map((agent) => agent.id)), "agents " + agents);
      const pressed = await browser.eval(`[...document.querySelectorAll('[role=group][aria-label=View] button')].map((b) => b.textContent + "=" + b.getAttribute("aria-pressed")).join(",")`);
      check(pressed === "Graph=false,Table=true", "view buttons " + pressed);
      await browser.click('[role=group][aria-label=View] button:first-child');
      await browser.until(`document.querySelectorAll(".nw-node").length === ${topology.nodes.length}`, "the graph again");
    });

    await step("search dims the agents that do not match", async () => {
      await browser.eval(`(() => { const input = document.querySelector('input[aria-label="Search agents"]'); input.value = "tester"; input.dispatchEvent(new Event("input")); })()`);
      await browser.until(`document.querySelectorAll(".nw-node.dim").length === ${topology.nodes.length - 1}`, "dimmed nodes");
      check(await browser.eval(`!document.querySelector('.nw-node[aria-label^="tester"]').classList.contains("dim")`), "the tester stays bright");
      await browser.eval(`(() => { const input = document.querySelector('input[aria-label="Search agents"]'); input.value = ""; input.dispatchEvent(new Event("input")); })()`);
      await browser.until(`document.querySelectorAll(".nw-node.dim").length === 0`, "no dimmed nodes");
    });

    await step("selecting an agent opens its drawer with why it is paused and its permissions", async () => {
      await browser.click('.nw-node[aria-label^="reviewer"]');
      await browser.until(`document.querySelector('aside[aria-label="Agent reviewer"]')`, "the reviewer's drawer");
      const text = await browser.eval(`document.querySelector('aside[aria-label="Agent reviewer"]').innerText`);
      check(text.includes("Why: PAUSED: demo: hold the reviewer"), "the reason: " + text);
      check(text.includes("nothing (read-only checkout)"), "the reviewer writes nothing: " + text);
      check(text.includes("artifact.read") && text.includes("flow.context.read"), "operations listed");
      check(await browser.eval(`document.querySelector('.nw-node[aria-label^="reviewer"]').getAttribute("aria-pressed")`) === "true", "the node is marked selected");
    });

    await step("arrow keys move the selected node and the layout is kept", async () => {
      const before = await browser.eval(`document.querySelector('.nw-node[aria-pressed="true"]').style.left`);
      await browser.eval(`document.querySelector('.nw-node[aria-pressed="true"]').focus()`);
      await browser.key("ArrowRight", 39);
      await browser.key("ArrowRight", 39);
      const after = await browser.eval(`document.querySelector('.nw-node[aria-pressed="true"]').style.left`);
      check(parseInt(after, 10) === parseInt(before, 10) + 40, "moved from " + before + " to " + after);
      check(await browser.eval(`document.activeElement && document.activeElement.classList.contains("nw-node")`), "focus stays on the node");
      const saved = await browser.eval(`Object.keys(localStorage).filter((key) => key.includes("network")).map((key) => localStorage.getItem(key)).join("")`);
      check(saved.includes('"reviewer"'), "the moved layout is saved locally: " + saved);
    });

    await step("revoking asks to see the scope first and never revokes from the browser", async () => {
      const before = calls.length;
      const revoke = await browser.eval(`[...document.querySelectorAll('aside[aria-label="Agent reviewer"] button')].findIndex((b) => b.textContent === "Revoke…")`);
      check(revoke >= 0, "a Revoke… button");
      await browser.eval(`[...document.querySelectorAll('aside[aria-label="Agent reviewer"] button')].find((b) => b.textContent === "Revoke…").setAttribute("data-test", "revoke")`);
      await browser.click('[data-test="revoke"]');
      await browser.until(`document.querySelector('aside[aria-label="Agent reviewer"] [role=alert]')`, "the confirmation");
      const text = await browser.eval(`document.querySelector('aside[aria-label="Agent reviewer"] [role=alert]').innerText`);
      check(text.includes("crane agent revoke reviewer --reason") && text.includes("exits 4"), "the scope command first: " + text);
      check(await browser.eval(`document.querySelector('aside[aria-label="Agent reviewer"] button[aria-expanded]').getAttribute("aria-expanded")`) === "true", "the button says it is expanded");
      check(calls.slice(before).every((call) => !call.startsWith("/api/network") || call.includes("repository=repo-1")) && calls.slice(before).length === 0, "the browser wrote nothing: " + calls.slice(before));
    });

    await step("Inbox lists what waits and what was not delivered", async () => {
      await browser.open(base + "#/agents/inbox");
      await browser.until(`[...document.querySelectorAll("caption")].some((c) => c.textContent.startsWith("Open ("))`, "the inbox");
      const captions = await browser.eval(`[...document.querySelectorAll("caption")].map((c) => c.textContent)`);
      check(captions.includes("Open (" + (REPORT.inbox || []).length + ")"), "open count " + captions);
      check(captions.includes("Not delivered (" + (REPORT.dead_letters || []).length + ")"), "dead letters " + captions);
      const options = await browser.eval(`[...document.querySelectorAll('select[aria-label="Recipient"] option')].map((o) => o.textContent)`);
      check(options.length === REPORT.agents.length + 1, "one recipient option per agent: " + options);
    });

    await step("Runs shows the ordered handoff with the decision behind it", async () => {
      await browser.open(base + "#/agents/runs");
      await browser.until(`document.querySelectorAll(".nw-steps li").length > 0`, "the handoff");
      const run = REPORT.runs[0];
      const steps = await browser.eval(`[...document.querySelectorAll(".nw-steps li code")].map((c) => c.textContent)`);
      check(JSON.stringify(steps) === JSON.stringify(run.handoff.map((item) => item.message_id)), "handoff order " + steps);
      const text = await browser.eval(`document.querySelector("main").innerText`);
      check(text.includes("editor → reviewer") && text.includes("changes_requested") && text.includes("reviewer → editor"), "who handed what to whom");
      check(text.includes("COMPLETED"), "the run state");
      check(text.includes("NETWORK_ROLE_READ_ONLY"), "why the reviewer could read but not edit");
      check(!/cnt\.[a-z]+\.[0-9a-f]{16}/.test(text), "no credential is shown");
    });

    await step("the live snapshot shows where the run is, labeled as of the upload", async () => {
      mode = "live";
      await browser.open(base + "#/agents/inbox");
      await browser.open(base + "#/agents/network");
      await browser.until(`document.querySelector('.nw-node[aria-label^="build"]')`, "the pipeline graph");
      const strip = await browser.eval(`document.querySelector('section[aria-label="Live snapshot"]').innerText`);
      check(strip.includes("As of the last upload") && strip.includes("Not a live connection"), "the snapshot says how fresh it is: " + strip);
      check(strip.includes("run-1") && strip.includes("at build") && /waiting: held work.request m-2/i.test(strip), "where the run is and what is held: " + strip);
      check(await browser.eval(`document.querySelector('.nw-node[aria-label^="build"]').classList.contains("live")`), "the working node is highlighted");
      check(await browser.eval(`!document.querySelector('.nw-node[aria-label^="check"]').classList.contains("live")`), "a node with nothing leased is not");
      const held = await browser.eval(`[...document.querySelectorAll("svg.edges g text")].map((el) => el.textContent).find((text) => text.startsWith("e-build-check"))`);
      check(/HELD/.test(held) && /1 in flight/.test(held), "the held edge is marked: " + held);
      const columns = await browser.eval(`["plan", "build", "check"].map((id) => parseInt(document.querySelector('.nw-node[aria-label^="' + id + '"]').style.left, 10))`);
      check(columns[0] < columns[1] && columns[1] < columns[2], "the pipeline reads left to right: " + columns);
      await browser.click('.nw-node[aria-label^="build"]');
      await browser.until(`document.querySelector('aside[aria-label="Agent build"]')`, "build's drawer");
      const build = await browser.eval(`document.querySelector('aside[aria-label="Agent build"]').innerText`);
      check(build.includes("claude-opus-5-5") && build.includes("1 session(s)") && build.includes("cost not reported"), "the model and its usage: " + build);
      check(build.includes("wait for first run"), "the recommendation waits for a finished run: " + build);
      await browser.click('.nw-node[aria-label^="check"]');
      await browser.until(`document.querySelector('aside[aria-label="Agent check"]')`, "check's drawer");
      const check_ = await browser.eval(`document.querySelector('aside[aria-label="Agent check"]').innerText`);
      check(check_.includes("Held for a person (1)") && check_.includes("Release command"), "the held message and its command: " + check_);
      check(!(await browser.eval(`document.querySelector("main").innerText`)).includes("run the tests"), "no message text left the machine");
    });

    await step("a repository without a network gets the wizard, and its preview matches the broker's rules", async () => {
      mode = "empty";
      await browser.open(base + "#/agents/inbox");
      await browser.open(base + "#/agents/network");
      await browser.until(`[...document.querySelectorAll("button")].some((b) => b.textContent === "Create review workflow")`, "the wizard button");
      await browser.eval(`[...document.querySelectorAll("button")].find((b) => b.textContent === "Create review workflow").setAttribute("data-test", "create")`);
      await browser.click('[data-test="create"]');
      await browser.until(`document.querySelector(".nw-form")`, "the wizard form");
      const edges = await browser.eval(`[...document.querySelectorAll("table.nw-table tbody th")].map((th) => th.textContent)`);
      check(JSON.stringify(edges) === JSON.stringify(["e-inspect", "e-revise", "e-test", "e-report"]), "edges " + edges);
      let status = await browser.eval(`document.querySelector('.notice[role=status] b').textContent`);
      check(status.startsWith("ALLOW"), "editor → reviewer inspection.request is allowed: " + status);
      await browser.eval(`(() => { const select = document.querySelector('select[aria-label="Simulate from"]'); select.value = "reviewer"; select.dispatchEvent(new Event("change")); })()`);
      await browser.eval(`(() => { const select = document.querySelector('select[aria-label="Simulate to"]'); select.value = "tester"; select.dispatchEvent(new Event("change")); })()`);
      status = await browser.eval(`document.querySelector('.notice[role=status] b').textContent`);
      check(status.startsWith("DENY"), "reviewer → tester has no edge: " + status);
      const commands = await browser.eval(`[...document.querySelectorAll(".nw-command code")].map((c) => c.textContent)`);
      check(commands[0].startsWith("crane network init --preset review"), "the commands to run on a machine: " + commands);
      const grants = await browser.eval(`document.querySelector(".nw-pre").textContent`);
      check(grants.includes("reviewer") && grants.includes("tester"), "the grants it would make");
    });

    await step("every API call was scoped to the chosen repository", async () => {
      const network = calls.filter((call) => call.startsWith("/api/network"));
      check(network.length > 0 && network.every((call) => call.includes("repository=repo-1")), "calls " + network);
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
