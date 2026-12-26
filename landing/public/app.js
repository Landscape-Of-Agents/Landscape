"use strict";
// Release data, setup, examples, command reference, and feedback for the static site.

const REPO = "Landscape-Of-Agents/Landscape";
const RELEASES = "https://github.com/" + REPO + "/releases";
// Free, public counter (abacus.jasoncameron.dev): one hit per browser session
const VISITS = "https://abacus.jasoncameron.dev";
const VISITS_KEY = "agent-landscape/visits";

const COMMANDS = [
  ["Basics", "crane --version", "Print the installed Crane version."],
  ["Basics", "crane help", "Print the full command reference with every option."],
  ["Basics", "crane init", "Create the repository's signed rules and this machine's signing key (owner), or join them after confirming the owner key (teammate)."],
  ["Basics", "crane checkpoint baseline", "Record the current commit as a trusted checkpoint. Selections and later checks are compared against it."],
  ["Selections", "crane protect FILE start-line N end-line N context TEXT", "Preserve lines: agents may not change them. Crane inserts anchor comments, signs the selection, and adds it to the policy. Options: policy NAME, checkpoint NAME, name LABEL."],
  ["Selections", "crane target FILE start-line N end-line N change_type logical_bn context TEXT", "Target lines: the task passes only once the agent changes them, optionally by kind: logical_bn, logical_cn, logical_sn, or semantic."],
  ["Selections", "crane --set default policy NAME", "Use this policy for new selections when none is given."],
  ["Selections", "crane --set default checkpoint NAME", "Use this checkpoint for new selections when none is given."],
  ["Checks", "crane validate --json", "Verify integrity, signatures, policy syntax, markers, zones, and flows."],
  ["Checks", "crane test . --json", "Run every preserve and target rule. A policy passes only if all its rules pass."],
  ["Checks", "crane parse file FILE", "Check the syntax of one policy file."],
  ["Policies", "crane create policy NAME FILENAME", "Create a policy in .crane/policies/FILENAME.crane."],
  ["Policies", "crane add policy NAME marker MARKER", "Move a selection's rule into another policy."],
  ["Policies", "crane policy NAME status", "Run one policy end to end, with an enforcement self-test and a check of the hooks and CI."],
  ["Policies", "crane add policy-context file FILE policy NAME", "Attach a text file as guidance agents receive with the policy."],
  ["Policies", "crane policy-context NAME --view", "Show the context files bound to a policy."],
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
  ["Admins", "crane admin register", "Owner: ask a GitHub admin to confirm the owner key on the dashboard."],
  ["Admins", "crane admin list", "Show the owner, the admins, and this machine's role."],
  ["Admins", "crane admin add PUBLIC_KEY name NAME", "Owner: let another key sign governance changes."],
  ["Admins", "crane admin del PUBLIC_KEY", "Owner: revoke an admin key."],
  ["Alerts", "crane integrate slack", "Set up an integration: jira, whatsapp, slack, or github."],
  ["Alerts", "crane alert add NAME metric METRIC above N window 15m", "Add an alert rule on a metric, with channels, severity, cooldown, and filters."],
  ["Alerts", "crane alert list --json", "List the alert rules with their state."],
  ["Alerts", "crane alert check --json", "Evaluate every rule now and deliver new notifications."],
  ["Alerts", "crane alert test NAME", "Send a test notification (also remove, enable, or disable NAME)."],
  ["Alerts", "crane alert log --json", "Show the history of firings, resolutions, and deliveries."],
  ["Alerts", "crane alert metrics", "List the metrics an alert rule can use."],
  ["Scope", "crane scope inspect", "Inspect the effective boundaries in this repository."],
  ["Scope", "crane scope audit", "Audit tool decisions, coverage gaps, and changes outside recorded calls."],
  ["Scope", "crane scope explain TOOL_CALL_ID", "Show which rules applied to a tool call."],
  ["Impact", "crane impact --staged", "See affected callers, dependencies, risks, and suggested tests for the staged diff."],
  ["Impact", "crane impact --base main --head HEAD", "Compare committed revisions."],
  ["Impact", "crane impact --at PATH:LINE", "Preview the potential effects of editing a symbol."],
  ["Contracts", "crane flow contract verify --base main --head HEAD", "Check the branch against the base revision’s flow contracts."],
  ["Contracts", "crane flow contract diff NAME", "Review rules, paths, and signature changes before approval."],
  ["Sessions", "crane session status", "Check the coverage of the configured session protection."],
  ["Sessions", "crane session capabilities", "Show which operations each installed agent can enforce."],
  ["Checks", "crane verify --base main --head HEAD", "Check a candidate revision against the signed base policy."],
  ["Network", "crane network diff", "Review changes to the signed network of agents."],
  ["Network", "crane network validate", "Check the topology and communication rules."],
  ["Agents", "crane agent adapters", "List network adapters and models."],
  ["Anchors", "crane anchor diff ID", "Compare the draft guidance with the approved version."],
  ["Bricks", "crane brick types", "List the fixed Brick types, their settings, and what Crane does with each today."],
  ["Bricks", "crane brick create --type TYPE --name NAME", "Draft a Brick of one fixed type (or --file DRAFT.json). A draft grants nothing."],
  ["Bricks", "crane brick test ID --target flow:ID", "Simulate a Brick on a real Flow and list exactly which files the guard would restrict."],
  ["Bricks", "crane brick activate ID --reason TEXT", "Admin: sign a validated version into .crane/bricks.json. An active version never changes."],
  ["Bricks", "crane brick stack create", "Combine exact Brick versions into a named Stack, such as Production code change."],
  ["Bricks", "crane brick attach ID@N --target flow:ID --context TEXT", "Pin an exact Brick or Stack version to a Flow, Zone, or Runbook, with its Current Context. Takes --dry-run."],
  ["Bricks", "crane brick assign AGENT --targets flow:ID", "Assign an agent to Flows and Zones: the signed authority resident agents act under."],
  ["Bricks", "crane brick monitor run", "Run the Monitoring Bricks' checks now (a schedule can call it)."],
  ["Residents", "crane resident catalog", "Show the step types and trigger sources, and which can run today."],
  ["Residents", "crane resident definition save --file DEFINITION.json", "Save an immutable definition version: its mission, triggers, allowed steps, and limits."],
  ["Residents", "crane resident create --file ASSIGNMENT.json --dry-run", "Draft an assignment of one definition to one Flow, Zone, or Runbook, for 1 to 90 days."],
  ["Residents", "crane resident test ID --event EVENT.json", "Plan only: would the trigger match, the context, the RCA path, the plan, and Crane's decision per step. Nothing runs."],
  ["Residents", "crane resident activate ID --reason TEXT", "Admin: validate again and turn it on. It then sits ACTIVE_IDLE at zero model cost."],
  ["Residents", "crane resident trigger --file EVENT.json", "Deliver a ci or webhook event, then run a tick."],
  ["Residents", "crane resident status", "Ticks, idle ticks, model calls while idle, triggers, queue depth, cache, and outcomes."],
  ["Residents", "crane resident activation ACTIVATION", "One activation's timeline: trigger, context, causes, plan, decisions, approvals, and verification."],
  ["Residents", "crane resident approve ACTIVATION --step STEP --reason TEXT", "Admin: approve a waiting step (or --deny). Bound to the plan digest and the signed state."],
  ["Residents", "crane resident pause ID --reason TEXT", "Pause an assignment (also resume or revoke). Making things stricter never needs an admin."],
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

// The two outcomes of the payments policy
const edits = $$(".edits button");
for (const edit of edits) {
  edit.addEventListener("click", () => {
    for (const choice of edits) {
      choice.setAttribute("aria-pressed", String(choice === edit));
      document.getElementById(choice.getAttribute("aria-controls")).hidden = choice !== edit;
    }
  });
}
$("#profile").addEventListener("change", (event) => {
  $("#agent-profile").textContent = event.target.value;
});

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
  windows: (tag) => `# PowerShell
Invoke-WebRequest ${RELEASES}/download/${tag}/crane-${plain(tag)}-windows.zip -OutFile crane.zip
Expand-Archive crane.zip -DestinationPath "$env:LOCALAPPDATA\\Crane"
$bin = "$env:LOCALAPPDATA\\Crane\\crane-${plain(tag)}-windows"
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
[Environment]::SetEnvironmentVariable("Path", "$userPath;$bin", "User")
$env:Path += ";$bin"
crane --version`,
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
  const tag = latest ? latest.tag_name : $(".release-link span").textContent;
  $("#installation").setAttribute("aria-labelledby", "tab-" + os);
  $("#install-code").textContent = INSTALL[os](tag);
  $("#install-caption").textContent = os === "macos" ? "Install on macOS · Apple silicon" : "Install on " + NAMES[os];
  const asset = latest && latest.assets.find((item) => item.name.startsWith("crane-") && TARGETS[os].some((part) => item.name.includes(part)) && !isChecksum(item.name));
  const button = $("#download-button");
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
  if (!Number.isFinite(value)) return;
  const node = $(`[data-stat="${name}"]`);
  node.textContent = value.toLocaleString();
  node.parentElement.hidden = false;
}

/** Load the GitHub releases (cached for ten minutes per tab) and fill the release list and download count. */
async function loadReleases() {
  // The cache is per repository, so a move to another repository never shows the old releases
  const CACHE_KEY = "releases:" + REPO;
  const cached = session.get(CACHE_KEY);
  let releases = cached && Date.now() - cached.at < 10 * 60 * 1000 ? cached.releases : null;
  if (!releases) {
    try {
      const response = await fetch("https://api.github.com/repos/" + REPO + "/releases?per_page=100", { headers: { Accept: "application/vnd.github+json" } });
      if (!response.ok) throw new Error(String(response.status));
      // Keep only what the page uses, so the cache stays small
      releases = (await response.json()).map((release) => ({
        tag_name: release.tag_name, html_url: release.html_url, published_at: release.published_at, draft: release.draft, prerelease: release.prerelease,
        assets: release.assets.map((asset) => ({ name: asset.name, size: asset.size, download_count: asset.download_count, browser_download_url: asset.browser_download_url })),
      }));
      session.set(CACHE_KEY, { at: Date.now(), releases });
    } catch {
      releases = cached && cached.releases;
    }
  }
  if (!releases || !releases.length) { $("#release-meta").textContent = "Showing setup commands for Crane v0.6.2. See GitHub for the latest build."; return; }
  // The newest stable release that carries binaries (a release whose build failed has none)
  const stable = releases.filter((release) => !release.draft && !release.prerelease);
  latest = stable.find((release) => /^v?\d+\.\d+\.\d+$/.test(release.tag_name) &&
    release.assets.some((asset) => /^crane-.*\.(tar\.gz|zip)$/.test(asset.name)));
  if (!latest) return;
  const date = latest.published_at ? new Date(latest.published_at).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" }) : "";
  $("#release-meta").textContent = "Crane " + latest.tag_name + (date ? " · released " + date : "");
  $("#release-page").href = latest.html_url;
  const releaseLink = $(".release-link");
  if (plain(latest.tag_name) !== plain($("span", releaseLink).textContent)) {
    $("span", releaseLink).textContent = latest.tag_name;
    releaseLink.href = latest.html_url;
  }
  showOs(os);
  const published = releases.filter((release) => !release.draft);
  setStat("releases", published.length);
  setStat("downloads", published.reduce((sum, release) => sum + release.assets.filter((asset) => !isChecksum(asset.name)).reduce((total, asset) => total + asset.download_count, 0), 0));
}
/** Count this visit once per browser session and show the total visits. */
async function loadVisits() {
  // A visit counts once per browser session on the production domain.
  if (!/^(www\.)?agentslandscape\.cloud$/.test(location.hostname)) return;
  const counted = session.get("visit-counted");
  try {
    const response = await fetch(VISITS + (counted ? "/get/" : "/hit/") + VISITS_KEY);
    // The counter does not exist until the first visit is counted
    if (!response.ok) return;
    const { value } = await response.json();
    session.set("visit-counted", true);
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
let group = "Basics";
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
