"use strict";
// A Chrome DevTools Protocol client with no extra packages, shared by the DataSea browser tests
// (network.browser.js, contracts.browser.js): find Chrome or Edge, start it headless on one page,
// evaluate expressions, wait for conditions, and send real mouse and keyboard events. Script errors
// and console errors on the page are collected in 'errors'.

const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");

/** The first Chrome or Edge found, or null */
function findChrome() {
  const candidates = [process.env.CHROME,
    "C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe",
    "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
    "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/chromium-browser",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"];
  return candidates.find((candidate) => candidate && fs.existsSync(candidate)) || null;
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

module.exports = { connect, findChrome };
