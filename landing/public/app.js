"use strict";
// Release data, setup, examples, command reference, and feedback for the static site.

const REPO = "Landscape-Of-Agents/Landscape";
const RELEASES = "https://github.com/" + REPO + "/releases";
// Free, public counter (abacus.jasoncameron.dev): one hit per browser session
const VISITS = "https://abacus.jasoncameron.dev";
const VISITS_KEY = "agent-landscape/visits";

const WORKSPACE = {
  setup: "Connect to origin and verify signed rules. New repositories get a baseline at HEAD. Add --profile to install agent hooks.",
  init: "Connect to origin and create or join signed rules. Checkpoints and agent hooks stay unchanged.",
  rebind: "After a move, point origin to the new repository. Replace OLD_REMOTE with the previous Git URL to verify and reconnect.",
  delete: "Disconnect locally. Keep .crane, keys, history and hooks. Add --profile PROFILE to remove one agent’s hooks too.",
};
const COMMANDS = [
  ...Object.entries(WORKSPACE).map(([action,help])=>["Workspace", "crane workspace " + action + (action==="rebind" ? " OLD_REMOTE" : ""), help]),
  ["Basics", "crane --version", "Print the installed Crane version."],
  ["Basics", "crane help", "Print the full command reference with every option."],
  ["Basics", "crane init", "Create the repository's signed rules and this machine's signing key (owner), or join them after confirming the owner key (teammate)."],
  ["Basics", "crane checkpoint baseline", "Record the current commit as a trusted checkpoint. Selections and later checks are compared against it."],
  ["Checks", "crane validate --json", "Verify integrity, signatures, policy syntax, markers, zones, and flows."],
  ["Checks", "crane test . --json", "Run every preserve and target rule. A policy passes only if all its rules pass."],
  ["Checks", "crane parse file FILE", "Check the syntax of one policy file."],
  ["Zones", "crane governance sign", "Approve .crane/governance.yaml (zones, flows, context packs) with an admin key. Refused while flows form a cycle."],
  ["Zones", "crane governance graph --json", "Zones, flows in stage order, and selections as an acyclic graph, with the agents active in each."],
  ["Repository", "crane repo --https https://github.com/OWNER/REPO", "Connect this clone to its GitHub repository (or --ssh, --gh-cli), with optional privileges."],
  ["Repository", "crane repo status", "Check the live connection: CONNECTED, NOT_CONNECTED, or FAILURE."],
  ["Repository", "crane repo --view", "Show the privileges granted to Crane and the GitHub grant."],
  ["Repository", "crane repo del", "Delete the repository connection."],
  ["Repository", "crane repo rebind OLD_REMOTE", "After a transfer or rename: prove the move and sign the rules again for the new remote."],
  ["Repository", "crane github", "Sign in with gh and grant read access for this terminal session."],
  ["Repository", "crane github days DAYS", "Grant read access through gh for a number of days."],
  ["Repository", "crane data clear", "Permanently clear this repository's hosted data. CODEOWNERS only."],
  ["Sessions", "crane task current", "Show the current task of the most recently active agent session."],
  ["Sessions", "crane task .", "List the tasks of the current session."],
  ["Sessions", "crane session current", "Show the current agent session."],
  ["Sessions", "crane session .", "List every recorded agent session."],
  ["Agents", "crane agent install --profile claude", "Install Crane's hooks for claude, codex, copilot, or gemini."],
  ["Agents", "crane agent uninstall --profile claude", "Remove Crane's hooks for an agent. Refused inside an agent session."],
  ["Agents", "crane agent hooks --profile claude", "Validate an agent's installed hooks."],
  ["Agents", "crane agent link", "Link this machine's upload key to your GitHub account."],
  ["Sessions", "crane session status", "Check the coverage of the configured session protection."],
  ["Sessions", "crane session capabilities", "Show which operations each installed agent can enforce."],
  ["Checks", "crane verify --base main --head HEAD", "Check a candidate revision against the signed base policy."],
  ["Network", "crane network diff", "Review changes to the signed network of agents."],
  ["Network", "crane network validate", "Check the topology and communication rules."],
  ["Agents", "crane agent adapters", "List network adapters and models."],
  ["Crane Flows", "crane flow trace --from FILE:FUNCTION --flow NAME", "Trace the calls from an entry point."],
  ["Crane Flows", "crane flow approve NAME --reason TEXT", "Approve a reviewed revision."],
  ["Crane Flows", "crane flow retrace NAME", "Trace again and compare revisions."],
  ["Pull Request Report", "crane verify --pr --base main --head HEAD --report review.json", "Check the proposed change and save the result."],
  ["Pull Request Report", "crane report render review.json --format markdown", "Read the report as Markdown."],
  ["Pull Request Report", "crane report verify review.json", "Verify a saved report offline."],
  ["Bricks", "crane brick types", "List the fixed Brick types, their settings, and what Crane does with each today."],
  ["Bricks", "crane brick create --type TYPE --name NAME", "Draft a Brick of one fixed type (or --file DRAFT.json). A draft grants nothing."],
  ["Bricks", "crane brick test ID --target flow:ID", "Simulate a Brick on a real Flow and list exactly which files the guard would restrict."],
  ["Bricks", "crane brick activate ID --reason TEXT", "Admin: sign a validated version into .crane/bricks.json. An active version never changes."],
  ["Bricks", "crane brick stack create", "Combine exact Brick versions into a named Stack, such as Production code change."],
  ["Bricks", "crane brick attach ID@N --target flow:ID --context TEXT", "Pin an exact Brick or Stack version to a Flow or Zone, with its Current Context. Takes --dry-run."],
  ["Bricks", "crane brick monitor run", "Run the Monitoring Bricks' checks now (a schedule can call it)."],
].map(([group, command, help]) => ({ group, command, help }));

const $ = (selector, root) => (root || document).querySelector(selector);
const $$ = (selector, root) => [...(root || document).querySelectorAll(selector)];
/** Create an element with attributes and children. */
const make = (tag, attributes, ...children) => {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attributes || {})) {
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (value !== false && value != null) node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.filter((child) => child != null));
  return node;
};
/** Storage that reads and writes JSON and ignores blocked storage. */
const store = (kind) => ({
  get(key) { try { return JSON.parse(window[kind].getItem(key)); } catch { return null; } },
  set(key, value) { try { window[kind].setItem(key, JSON.stringify(value)); } catch { /* blocked storage */ } },
});
const session = store("sessionStorage");
const COPY_ICON = '<svg viewBox="0 0 24 24" class="h-4 w-4" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg>';
const CHECK_ICON = '<svg viewBox="0 0 24 24" class="h-4 w-4" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="m5 12 5 5L20 7"/></svg>';

// ------------------------------------------------------------------ toast and copy
let toastTimer;
function toast(text) {
  const node = $("#toast");
  node.textContent = text;
  node.classList.remove("opacity-0", "translate-y-4");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.classList.add("opacity-0", "translate-y-4"), 1600);
}
/** Copy text to the clipboard and show it on the button. */
async function copy(text, button) {
  try { await navigator.clipboard.writeText(text); } catch {
    const area = make("textarea", { class: "fixed opacity-0", "aria-hidden": "true" });
    area.value = text;
    document.body.append(area);
    area.select();
    let copied = false;
    try { copied = document.execCommand("copy"); } catch { /* clipboard unavailable */ }
    area.remove();
    if (!copied) return toast("Select the command and copy it manually.");
  }
  toast("Copied");
  if (button && !button.dataset.copied) {
    const before = button.innerHTML;
    button.dataset.copied = "true";
    button.innerHTML = CHECK_ICON;
    setTimeout(() => { button.innerHTML = before; delete button.dataset.copied; }, 1200);
  }
}
for (const button of $$("[data-copy]")) button.addEventListener("click", () => copy(document.getElementById(button.dataset.copy).textContent, button));

// Reuse the same controls for the 3D monitor and the accessible flat page.
const workspaceButtons = $$(".workspace-picker button");
const agents = $$("#get [data-agent]");
function showWorkspace(action,profile) {
  for (const button of workspaceButtons) button.setAttribute("aria-pressed", String(button.dataset.action === action));
  for (const button of agents) button.setAttribute("aria-pressed", String(button.dataset.agent === profile));
  $("#get .agents").hidden = action !== "setup";
  const suffix = action === "setup" ? " --profile " + profile : action === "rebind" ? " OLD_REMOTE" : "";
  $("#setup-code").replaceChildren("crane workspace " + action, make("span", {}, suffix));
  $("#workspace-note").textContent = action === "setup"
    ? "Connect to origin, verify signed rules and install hooks. Only new repositories get a baseline at HEAD."
    : WORKSPACE[action];
  $("#get").dispatchEvent(new Event("workspace-change"));
}
for (const button of workspaceButtons) button.addEventListener("click", () => showWorkspace(button.dataset.action, $('#get [data-agent][aria-pressed="true"]').dataset.agent));
for (const button of agents) button.addEventListener("click", () => showWorkspace("setup",button.dataset.agent));
showWorkspace("setup","claude");

// ------------------------------------------------------------------ download and install
// Downloads are named by platform (crane-0.5.10-windows.zip); releases before 0.5.11 used Rust's
// target names, which the second entry still finds
const TARGETS = { linux: ["-linux.", "x86_64-unknown-linux-gnu"], macos: ["-macos-apple-silicon.", "aarch64-apple-darwin"], windows: ["-windows.", "x86_64-pc-windows-msvc"] };
/** A version tag without its leading v. */
const plain = (tag) => tag.replace(/^v/, "");
const INSTALL = {
  linux: (tag) => `curl -LO ${RELEASES}/download/${tag}/crane-${plain(tag)}-linux.tar.gz
tar -xzf crane-${plain(tag)}-linux.tar.gz
sudo mv crane-${plain(tag)}-linux/crane /usr/local/bin/
crane --version`,
  macos: (tag) => `# Apple silicon. For Intel, choose the macos-intel archive.
curl -LO ${RELEASES}/download/${tag}/crane-${plain(tag)}-macos-apple-silicon.tar.gz
tar -xzf crane-${plain(tag)}-macos-apple-silicon.tar.gz
sudo mv crane-${plain(tag)}-macos-apple-silicon/crane /usr/local/bin/
crane --version`,
  windows: (tag, hash) => `& {
$ErrorActionPreference = "Stop"
$zip = Join-Path $env:TEMP "crane-$(New-Guid).zip"
Invoke-WebRequest ${RELEASES}/download/${tag}/crane-${plain(tag)}-windows.zip -OutFile $zip
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne "${hash}") { throw "Crane checksum mismatch" }
Expand-Archive $zip -DestinationPath "$env:LOCALAPPDATA\\Crane"
Remove-Item -LiteralPath $zip
$bin = "$env:LOCALAPPDATA\\Crane\\crane-${plain(tag)}-windows"
& "$bin\\crane.exe" --version
if ($LASTEXITCODE -ne 0) { throw "Crane version check failed" }
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
[Environment]::SetEnvironmentVariable("Path", "$userPath;$bin", "User")
$env:Path += ";$bin"
}`,
};
// Checksums are not downloads
const isChecksum = (name) => name.endsWith(".sha256") || name === "checksums.txt";
const NAMES = { linux: "Linux", macos: "macOS", windows: "Windows" };
let latest = null;
function detect() {
  const agent = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || navigator.userAgent || "";
  return /win/i.test(agent) ? "windows" : /mac|iphone|ipad/i.test(agent) ? "macos" : "linux";
}
let os = detect();
function formatSize(bytes) { return bytes >= 1048576 ? (bytes / 1048576).toFixed(1) + " MB" : Math.max(1, Math.round(bytes / 1024)) + " KB"; }
function showOs(next) {
  os = next;
  for (const tab of $$("#os-tabs [role=tab]")) { const on = tab.dataset.os === os; tab.setAttribute("aria-selected", String(on)); tab.tabIndex = on ? 0 : -1; }
  const tag = latest ? latest.tag_name : "v0.6.2";
  $("#installation").setAttribute("aria-labelledby", "tab-" + os);
  $("#install-caption").textContent = os === "macos" ? "Install on macOS · Apple silicon" : "Install on " + NAMES[os];
  const asset = latest && latest.assets.find((item) => item.name.startsWith("crane-") && TARGETS[os].some((part) => item.name.includes(part)) && !isChecksum(item.name));
  const button = $("#download-button");
  const status = $("#download-status");
  const hash = asset?.digest?.match(/^sha256:([a-f0-9]{64})$/i)?.[1];
  const paused = os === "windows" && plain(tag) === "0.6.3";
  const unavailable = os === "windows" && (paused || !hash || asset.name !== `crane-${plain(tag)}-windows.zip`);
  status.hidden = !unavailable;
  $("#installation").hidden = unavailable;
  $("#install-code").textContent = unavailable ? "" : INSTALL[os](tag, hash);
  button.setAttribute("aria-disabled", String(unavailable));
  if (unavailable) {
    button.removeAttribute("href");
    $("#download-label").textContent = "Windows download unavailable";
    status.textContent = paused
      ? "Microsoft Defender flagged Crane 0.6.3 for Windows as Trojan:Win32/Cloxer. Do not run this version."
      : "Windows installation requires a release with a published SHA-256 checksum.";
    return;
  }
  button.href = asset ? asset.browser_download_url : RELEASES + "/latest";
  $("#download-label").textContent = "Download for " + NAMES[os] + (asset ? " · " + formatSize(asset.size) : "");
}
$$("#os-tabs [role=tab]").forEach((tab, index, tabs) => {
  tab.addEventListener("click", () => showOs(tab.dataset.os));
  tab.addEventListener("keydown", (event) => {
    const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    const next = tabs[(index + step + tabs.length) % tabs.length];
    showOs(next.dataset.os);
    next.focus();
  });
});
showOs(os);

// Only show counters when data is available.
function setStat(name, value) {
  if (!Number.isSafeInteger(value) || value < 0) return;
  for (const node of $$(`[data-stat="${name}"]`)) {
    node.textContent = value.toLocaleString();
    node.parentElement.hidden = false;
  }
}

/** Load the GitHub releases (cached for ten minutes per tab) and fill the release list and download count. */
async function loadReleases() {
  // The cache is per repository, so a move to another repository never shows the old releases
  const CACHE_KEY = "releases-with-digests:" + REPO;
  const cached = session.get(CACHE_KEY);
  let releases = cached && Date.now() - cached.at < 10 * 60 * 1000 ? cached.releases : null;
  if (!releases) {
    try {
      const response = await fetch("https://api.github.com/repos/" + REPO + "/releases?per_page=100", { headers: { Accept: "application/vnd.github+json" } });
      if (!response.ok) throw new Error(String(response.status));
      // Keep only what the page uses, so the cache stays small
      releases = (await response.json()).map((release) => ({
        tag_name: release.tag_name, html_url: release.html_url, published_at: release.published_at, draft: release.draft, prerelease: release.prerelease,
        assets: release.assets.map((asset) => ({ name: asset.name, digest: asset.digest, size: asset.size, download_count: asset.download_count, browser_download_url: asset.browser_download_url })),
      }));
      session.set(CACHE_KEY, { at: Date.now(), releases });
    } catch {
      releases = cached && cached.releases;
    }
  }
  if (!releases || !releases.length) { $("#release-meta").textContent = "Showing downloads for Crane v0.6.2. See GitHub for the latest build."; return; }
  const published = releases.filter((release) => !release.draft);
  setStat("releases", published.length);
  setStat("downloads", published.reduce((sum, release) => sum + release.assets.filter((asset) => !isChecksum(asset.name)).reduce((total, asset) => total + asset.download_count, 0), 0));
  // The newest stable release that carries binaries (a release whose build failed has none)
  const stable = releases.filter((release) => !release.draft && !release.prerelease);
  latest = stable.find((release) => /^v?\d+\.\d+\.\d+$/.test(release.tag_name) &&
    release.assets.some((asset) => /^crane-.*\.(tar\.gz|zip)$/.test(asset.name)));
  if (!latest) return;
  const date = latest.published_at ? new Date(latest.published_at).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" }) : "";
  $("#release-meta").textContent = "Crane " + latest.tag_name + (date ? " · released " + date : "");
  $("#release-page").href = latest.html_url;
  showOs(os);
}
/** Count this visit once per browser session and show the total visits. */
async function loadVisits() {
  // A visit counts once per browser session on the production domain.
  const production = /^(www\.)?agentslandscape\.cloud$/.test(location.hostname);
  const countVisit = production && !session.get("visit-counted");
  try {
    const response = await fetch(VISITS + (countVisit ? "/hit/" : "/get/") + VISITS_KEY);
    // The counter does not exist until the first visit is counted
    if (!response.ok) return;
    const { value } = await response.json();
    if (countVisit) session.set("visit-counted", true);
    setStat("visits", value);
  } catch { /* The visit count is optional. */ }
}
loadReleases();
loadVisits();

// ------------------------------------------------------------------ commands
const tooltip = $("#tooltip");
let tipOwner = null;
function showTip(button, item) {
  tooltip.replaceChildren(make("b", { class: "mb-1 block break-all font-mono text-xs font-normal text-ink" }, item.command), document.createTextNode(item.help));
  tooltip.hidden = false;
  const box = button.getBoundingClientRect();
  const left = Math.min(window.innerWidth - tooltip.offsetWidth - 12, Math.max(12, box.right - tooltip.offsetWidth));
  const top = box.top - tooltip.offsetHeight - 8 < 8 ? box.bottom + 8 : box.top - tooltip.offsetHeight - 8;
  tooltip.style.left = left + "px";
  tooltip.style.top = top + "px";
  if (tipOwner && tipOwner !== button) tipOwner.setAttribute("aria-expanded", "false");
  tipOwner = button;
  button.setAttribute("aria-expanded", "true");
}
function hideTip() { tooltip.hidden = true; if (tipOwner) tipOwner.setAttribute("aria-expanded", "false"); tipOwner = null; }
document.addEventListener("keydown", (event) => { if (event.key === "Escape") hideTip(); });
window.addEventListener("scroll", hideTip, { passive: true });

const GROUPS = [...new Set(COMMANDS.map((item) => item.group))];
let group = "Workspace";
function renderGroups() {
  $("#command-groups").replaceChildren(...GROUPS.map((name) => make("button", {
    type: "button",
    "aria-pressed": String(name === group),
    class: "command-group",
    onclick: () => { group = name; $("#command-search").value = ""; renderCommands(); },
  }, name)));
}
function renderCommands() {
  const query = $("#command-search").value.trim().toLowerCase();
  // Searching looks through every area; otherwise one area is shown
  const shown = COMMANDS.filter((item) => (query ? (item.command + " " + item.help).toLowerCase().includes(query) : item.group === group));
  for (const button of $$("#command-groups button")) {
    button.setAttribute("aria-pressed", String(!query && button.textContent === group));
  }
  $("#command-list").replaceChildren(...(shown.length ? shown.map((item) => {
    const help = make("button", { type: "button", class: "icon-btn font-medium", "aria-label": "What " + item.command + " does", "aria-expanded": "false", "aria-describedby": "tooltip" }, "?");
    help.addEventListener("mouseenter", () => showTip(help, item));
    help.addEventListener("focus", () => showTip(help, item));
    help.addEventListener("click", () => showTip(help, item));
    help.addEventListener("mouseleave", () => { if (document.activeElement !== help) hideTip(); });
    help.addEventListener("blur", hideTip);
    const button = make("button", { type: "button", class: "icon-btn", "aria-label": "Copy " + item.command });
    button.innerHTML = COPY_ICON;
    button.addEventListener("click", () => copy(item.command, button));
    return make("li", { class: "flex items-center gap-1 rounded-lg px-2.5 py-1.5 transition hover:bg-white/[0.03]" },
      make("code", { class: "min-w-0 flex-1 break-words text-[13px] text-ink" }, item.command), help, button);
  }) : [make("li", { class: "px-3 py-6 text-center text-sm text-ink-2" }, "No command matches.")]));
}
$("#command-search").addEventListener("input", renderCommands);
$("#command-search").placeholder = "Search " + COMMANDS.length + " commands";
renderGroups();
renderCommands();

// ------------------------------------------------------------------ feedback
// The form posts to FormSubmit, which emails it with the images attached, then returns here
const MAX_IMAGES_BYTES = 5 * 1024 * 1024;
const form = $("#feedback-form");
$("#feedback-next").value = location.origin + location.pathname + "?sent=1#feedback";
if (new URLSearchParams(location.search).get("sent") === "1") {
  $("#feedback-sent").hidden = false;
  history.replaceState(null, "", location.pathname + "#feedback");
}
form.addEventListener("submit", (event) => {
  const error = $("#feedback-error");
  /** Stop the form and show the error. */
  const fail = (text) => { event.preventDefault(); error.textContent = text; error.hidden = false; };
  error.hidden = true;
  const images = [...$("#feedback-images").files];
  if (images.some((file) => !file.type.startsWith("image/"))) return fail("Only images can be attached.");
  if (images.reduce((sum, file) => sum + file.size, 0) > MAX_IMAGES_BYTES) return fail("The images are over 5 MB in total. Attach fewer or smaller ones.");
  const links = form.elements.links.value.split(/\s+/).filter(Boolean);
  const bad = links.find((link) => { try { return !/^https?:$/.test(new URL(link).protocol); } catch { return true; } });
  if (bad) return fail("This is not a web link: " + bad);
  const button = $("button[type=submit]", form);
  button.disabled = true;
  button.textContent = "Sending…";
});

// Navigation and links to collapsed resources
const menu = $("#menu");
const nav = $("#links");
function setMenu(open) {
  nav.classList.toggle("open", open);
  menu.setAttribute("aria-expanded", String(open));
  menu.setAttribute("aria-label", open ? "Close menu" : "Open menu");
  if (open) $("a", nav).focus({ preventScroll: true });
}
menu.addEventListener("click", () => setMenu(!nav.classList.contains("open")));
document.addEventListener("click", (event) => {
  if (!menu.contains(event.target)) setMenu(false);
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && nav.classList.contains("open")) {
    setMenu(false);
    menu.focus();
  }
});
document.addEventListener("focusin", (event) => {
  if (nav.classList.contains("open") && !event.target.closest(".header")) setMenu(false);
});

function openResource(id) {
  const target = document.getElementById(id);
  if (target?.matches("details.resource")) target.open = true;
}
for (const link of $$('a[href^="#"]')) {
  link.addEventListener("click", () => openResource(link.hash.slice(1)));
}
window.addEventListener("hashchange", () => openResource(location.hash.slice(1)));
openResource(location.hash.slice(1));
$("#year").textContent = String(new Date().getFullYear());

// Allow time for the local 3D modules to start, with a readable fallback.
setTimeout(() => {
  if (document.body.classList.contains("booting")) {
    document.body.classList.replace("booting", "flat");
  }
}, 9000);
