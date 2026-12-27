// The screen every station shares: the product as people see it at work. A code editor with a file
// list, a terminal below it, and a status bar; or, in place of the editor, one of Landscape's views
// (a graph or a panel). It is plain HTML, so its text stays sharp: world.js lays it exactly over the
// monitor of the open station. sessions.js plays what happens on it, through the methods below.
//
// Two people use the terminal, never at once: the coding agent ("Claude Code") and you ("Terminal").
// On a phone the screen is smaller and shows one part at a time: the editor, or the terminal.

const escape = (text) => String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const WORDS = "from|import|def|return|for|in|if|not|class|const|let|function|export|private|constructor|new|async|await|else|raise|policy|preserve|target|true|false|this|self";
const TOKENS = new RegExp(`(//.*$|#.*$)|("[^"]*"|'[^']*'|\`[^\`]*\`)|\\b(${WORDS})\\b|\\b(\\d+(?:\\.\\d+)?)\\b|([A-Za-z_]\\w*)(?=\\()`, "g");
const CLASSES = ["c", "s", "k", "d", "f"];
/** One line of code as HTML, coloured the way an editor colours it. */
function paint(line) {
  let html = "", last = 0;
  for (const match of line.matchAll(TOKENS)) {
    const kind = CLASSES[match.slice(1).findIndex((group) => group !== undefined)];
    html += `${escape(line.slice(last, match.index))}<i class="${kind}">${escape(match[0])}</i>`;
    last = match.index + match[0].length;
  }
  return html + escape(line.slice(last));
}

/** Build the screen in host. wait(seconds) uses the world's clock. look(x, y) is told,
    in the screen's own pixels, where the guide should point. */
export function createScreen(host, { wait, compact, look, tween }) {
  host.className = compact ? "small" : "";
  host.innerHTML = `
    <div class="s-title"><i></i><i></i><i></i><span></span></div>
    <div class="s-body">
      <div class="s-tree"></div>
      <div class="s-main"><div class="s-tab"></div><div class="s-area"></div></div>
    </div>
    <div class="s-term"><div class="s-tab"><b data-who="agent">Claude Code</b><b data-who="you">Terminal</b></div><div class="s-log"></div></div>
    <div class="s-bar"><span>main</span><span class="s-state"></span></div>`;
  const $ = (selector) => host.querySelector(selector);
  const area = $(".s-area"), log = $(".s-log"), tab = $(".s-main .s-tab");
  let who = "";
  const pane = (name) => { host.dataset.pane = name; };
  /** Send the agent to the end of an element's text, or to its top right corner. */
  function follow(node, corner = false) {
    if (!node || !host.clientWidth) return;
    let x = node.offsetWidth;
    let y = corner ? 0 : node.offsetHeight / 2;
    if (!node.offsetParent) return;
    for (let at = node; at && at !== host; at = at.offsetParent) { x += at.offsetLeft; y += at.offsetTop; }
    // Only subtract scroll from descendants of a scrolling pane.
    if (log.contains(node)) y -= log.scrollTop;
    const reach = compact ? 32 : 52;
    look(Math.min(x + (corner ? 4 : reach), host.clientWidth - reach), Math.min(y, host.clientHeight - reach / 2));
  }
  const words = (node) => node.querySelector("span");
  const row = (number) => area.querySelector(`[data-n="${number}"]`);

  const s = {
    /** Open a window. files: names, indented by two spaces per level, folders end in "/". term: false hides the terminal. */
    open({ project = "merchant", files, term = true }) {
      host.classList.remove("dashboard");
      $(".s-title span").textContent = project;
      $(".s-tree").innerHTML = files ? files.map((name) => `<div class="${name.endsWith("/") ? "dir" : ""}" style="padding-left:${12 + (name.search(/\S/) / 2) * 14}px" data-file="${escape(name.trim())}">${escape(name.trim().replace(/\/$/, ""))}</div>`).join("") : "";
      host.classList.toggle("wide", !files);
      host.classList.toggle("solo", !term);
      log.innerHTML = "";
      who = "";
      for (const item of host.querySelectorAll("[data-who]")) item.className = "";
      s.state("Landscape: rules pass");
      pane("edit");
    },
    /** The word Landscape shows in the editor's status bar. */
    state(text, tone = "ok") { const node = $(".s-state"); node.textContent = text; node.dataset.tone = tone; },
    /** Show a file. */
    code(path, lines, first = 1) {
      tab.innerHTML = `<b class="on">${escape(path.split("/").pop())}</b><span>${escape(path)}</span>`;
      for (const node of host.querySelectorAll("[data-file]")) node.classList.toggle("on", node.dataset.file === path.split("/").pop());
      area.className = "s-area s-code";
      area.innerHTML = lines.map((line, index) => `<div class="s-row" data-n="${first + index}"><u>${first + index}</u><span>${paint(line)}</span></div>`).join("");
      pane("edit");
    },
    point(number) { pane("edit"); follow(words(row(number))); },
    /** Mark lines with a coloured edge and a label on the first of them. */
    mark(from, to, tone, label = "") {
      for (let number = from; number <= to; number++) { const node = row(number); node.dataset.mark = tone; node.querySelector("em")?.remove(); }
      if (label) row(from).insertAdjacentHTML("beforeend", `<em>${escape(label)}</em>`);
      pane("edit");
      follow(words(row(from)));
    },
    unmark() { for (const node of area.querySelectorAll("[data-mark]")) { delete node.dataset.mark; node.querySelector("em")?.remove(); } },
    /** Propose a change: the old line in red, the new one typed below it in green. from null adds a line. */
    async change(number, text, { insert = false } = {}) {
      pane("edit");
      if (!insert) row(number).dataset.diff = "old";
      const node = document.createElement("div");
      node.className = "s-row";
      node.dataset.diff = "new";
      node.innerHTML = "<u>+</u><span></span>";
      row(number).after(node);
      for (let end = 3; end < text.length + 3; end += 3) { node.lastChild.innerHTML = paint(text.slice(0, end)); follow(node.lastChild); await wait(0.035); }
      return node;
    },
    /** The proposed lines are thrown away: the file never had them. */
    async refuse(label = "not written") {
      for (const node of area.querySelectorAll('[data-diff="new"]')) { node.dataset.diff = "refused"; node.insertAdjacentHTML("beforeend", `<em>${label}</em>`); }
      await wait(0.5);
      for (const node of area.querySelectorAll('[data-diff="old"]')) delete node.dataset.diff;
    },
    /** The proposed lines become the file. */
    async accept() {
      for (const node of area.querySelectorAll('[data-diff="old"], [data-diff="refused"]')) node.remove();
      for (const node of area.querySelectorAll('[data-diff="new"]')) node.dataset.diff = "done";
      s.renumber();
      await wait(0.5);
    },
    renumber() { const rows = [...area.querySelectorAll(".s-row")], first = Number(rows.find((node) => node.dataset.n)?.dataset.n || 1); rows.forEach((node, index) => { node.dataset.n = first + index; node.firstChild.textContent = first + index; }); },
    /** Show one of Landscape's own views in place of the editor. */
    view(title, html, note = "") {
      tab.innerHTML = `<b class="on">${escape(title)}</b><span>${escape(note)}</span>`;
      for (const node of host.querySelectorAll("[data-file]")) node.classList.remove("on");
      area.className = "s-area s-view";
      area.innerHTML = html;
      pane("edit");
    },
    // A dashboard uses the full monitor. Traces run on the same cancellable
    // clock as speech, questions, reduced motion and the camera.
    dashboard(svg) {
      s.open({term:false});
      s.view("",svg);
      host.classList.add("dashboard");
      return area.querySelector("svg");
    },
    aim(x,y) { look(x*host.clientWidth,y*host.clientHeight); },
    animate(seconds,update) { return tween(seconds,update,t=>t*t*(3-2*t)); },
    /** Set the state of a part of a view: anything with data-part. */
    part(id, tone = "", text) { const node = area.querySelector(`[data-part="${id}"]`); node.dataset.tone = tone; if (text !== undefined) node.querySelector("[data-text]").textContent = text; pane("edit"); follow(node, true); },

    /** At the result, a phone's screen goes back to the graph or panel, which shows it best. */
    result() { if (area.classList.contains("s-view")) pane("edit"); },

    // ---- the terminal
    turn(next) {
      if (who !== next) { log.innerHTML = ""; for (const item of host.querySelectorAll("[data-who]")) item.className = item.dataset.who === next ? "on" : ""; }
      who = next;
      pane("term");
    },
    line(html, tone = "") { log.insertAdjacentHTML("beforeend", `<p class="${tone}">${html}</p>`); log.scrollTop = log.scrollHeight; const text = log.lastChild.lastElementChild; if (text?.tagName === "SPAN") follow(text); },
    async typed(prefix, text, tone) {
      s.line(`<i>${prefix}</i> <span></span>`, tone);
      const node = log.lastChild.lastChild, step = text.length > 90 ? 3 : 2;
      for (let end = step; end < text.length + step; end += step) { node.textContent = text.slice(0, end); log.scrollTop = log.scrollHeight; follow(node); await wait(0.035); }
      await wait(0.35);
    },
    /** You type a command. */
    async you(command) { s.turn("you"); await s.typed("$", command, "cmd"); },
    /** You ask the agent for something. */
    async ask(text) { s.turn("agent"); await s.typed("›", text, "cmd"); },
    /** The agent says something, or uses a tool. */
    async agent(text) { s.turn("agent"); s.line(`<i>●</i> <span>${escape(text)}</span>`); await wait(0.6); },
    /** What comes back: lines of text, or [tone, text]. */
    async print(...lines) { pane("term"); for (const line of lines) { const [tone, text] = Array.isArray(line) ? line : ["", line]; s.line(`<span>${escape(text) || "&nbsp;"}</span>`, tone); await wait(0.22); } },
    /** What Crane answers to the agent's tool call. */
    async crane(tone, text) { pane("term"); s.line(`<i>⎿</i> <span>${escape(text)}</span>`, `hook ${tone}`); await wait(0.5); },
  };
  return s;
}
