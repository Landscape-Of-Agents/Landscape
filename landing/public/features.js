// Shared by the city map, workflow panels and walkthroughs.
export const CHAPTERS = [
  { id: "rules", name: "Set the rules", line: "Apply reusable rules to specific areas of code." },
  { id: "work", name: "Coordinate agents", line: "Control communication and limit access during a task." },
  { id: "review", name: "Trace and review", line: "Follow code paths and verify pull requests." },
];

export const FEATURES = [
  { id: "bricks", chapter: "rules", name: "Bricks", line: "Reuse tested approval rules and tool limits.",
    tries: ["Activate a Brick", "Require approval", "Enforce a limit"], points: ["Test a draft before activation", "Pin a signed version to a zone or flow"],
    command: "crane brick test approve-push --target zone:payments" },
  { id: "zones", chapter: "rules", name: "Zones", line: "Follow a payment edit from VS Code to review.",
    tries: ["VS Code", "Checkout workflow", "Zone decisions", "Action report"], points: ["Each child must tighten its parent’s ceiling", "Review the last five changes and approve feedback"],
    command: "crane governance sign" },
  { id: "network", chapter: "work", name: "Agent Networks", line: "Route work without sharing an agent’s permissions.",
    tries: ["Run a review", "Block an unauthorized message"], points: ["Choose which agents can exchange messages", "A message never grants extra access"],
    command: "crane network init --preset review" },
  { id: "sessions", chapter: "work", name: "Session Protection", line: "Limit agent access by task, file and time.",
    tries: ["Start a timed session", "Refuse an unrelated edit", "Close and verify"], points: ["Set a time limit and allowed files", "Compare the finished work with the task"],
    command: "crane session start --agent claude --task MER-184 --scope 'src/tickets/**' --ttl 30m" },
  { id: "flows", chapter: "review", name: "Crane Flows", line: "Compare new calls with an approved code path.",
    tries: ["Trace and approve checkout", "Review a changed path", "Retrieve anchors and Bricks"], points: ["Start from a function and follow its calls", "Compare each revision with the approved flow"],
    command: "crane flow trace --from app/pay.py:CheckoutService.submit --flow checkout" },
  { id: "report", chapter: "review", name: "Pull Request Report", line: "See which checks failed and where to fix them.",
    tries: ["Find a violation", "Fix and verify"], points: ["Compare the proposed change with its base", "Save the report and verify it offline"],
    command: "crane verify --pr --base main --head HEAD --report review.json" },
];

export const byId = new Map(FEATURES.map(feature=>[feature.id,feature]));
// Each flyover links to a matching step in walkthroughs.js.
export const examples = {
  bricks: { step: 2, request: "The agent tries to edit app/pay.py on call 51.", trace: "Call 51  →  Update(app/pay.py)", result: "Call blocked. The file stays unchanged.", tone: "bad" },
  zones: { step: 0, tone: "bad", request: "Add a payment retry without changing the keys.", trace: "VS Code → Checkout → Action report", result: "Payment approved. Two blocked writes flagged." },
  network: { step: 1, request: "A reviewer tries to assign a test.", trace: "reviewer  →  tester", result: "No permitted route. Message blocked.", tone: "bad" },
  sessions: { step: 1, request: "MER-184 allows edits in src/tickets/ only.", trace: "src/escalation/EscalationService.ts", result: "Write blocked outside the task scope.", tone: "bad" },
  flows: { step: 1, tone: "warn", request: "Checkout now calls a discount function.", trace: "price  →  promo_discount", result: "One new call flagged for review." },
  report: { step: 1, tone: "ok", request: "Recheck MER-184 after a failed test.", trace: "2 tests passed  ·  5 checks passed", result: "The corrected pull request is verified." },
};

const escape = (text) => text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const row = (feature) => `<li><a href="#${feature.id}"><b>${feature.name}</b><span>${feature.line}</span></a></li>`;

/** A feature's page as HTML: one sentence, its stories, and the rest folded away. */
function page(feature) {
  const index = FEATURES.indexOf(feature), previous = FEATURES[index - 1], next = FEATURES[index + 1];
  return `
    <a class="back" href="#features">← All workflows</a>
    <h2 id="feature-name" tabindex="-1">${feature.name}</h2>
    <p class="lede">${feature.line}</p>
    ${feature.id==="zones" ? `<div class="zone-controls">
      <span>Payment retry</span><button type="button" data-playback>▶ Play</button>
    </div>` : `<button class="run-workflow" type="button" data-tour="${feature.id}">▶ Play full workflow</button>`}
    <div class="tries${feature.id==="zones"?" zone-steps":""}" role="group" aria-label="Watch it work">
      ${feature.tries.map((label, order) => `<button type="button" data-try="${order}" aria-pressed="false">${feature.id==="zones"?`<span>0${order+1}</span>`:""}${label}</button>`).join("")}
    </div>
    ${feature.id==="flows"?'<a class="text-link" href="#zones">VS Code to action report →</a>':""}
    <details class="more"><summary>Details</summary>
      <ul class="facts">${feature.points.map((point) => `<li>${point}</li>`).join("")}</ul>
      <code class="command">${escape(feature.command)}</code>
    </details>
    <div class="station-nav">
      <a href="#${previous ? previous.id : "features"}" class="btn-ghost" aria-label="Previous: ${previous ? previous.name : "Features"}">←</a>
      <a href="#${next ? next.id : "products"}" class="btn-ghost">${next ? next.name : "Platform"} →</a>
    </div>`;
}

/** Fill the workflow directory. */
export function renderPanels() {
  document.getElementById("feature-list").innerHTML = CHAPTERS.map((chapter) => `
    <section data-chapter="${chapter.id}">
      <header><h3>${chapter.name}</h3><button type="button" data-tour="${chapter.id}" aria-label="Watch ${chapter.name}">▶ Watch</button></header>
      <ul class="directory">${FEATURES.filter((feature) => feature.chapter === chapter.id).map(row).join("")}</ul>
    </section>`).join("");
}
/** Show one feature's page in the Features panel, or the list when id is null. */
export function showFeature(id) {
  const feature = byId.get(id);
  document.getElementById("feature-index").hidden = Boolean(feature);
  const node = document.getElementById("feature-page");
  node.hidden = !feature;
  node.innerHTML = feature ? page(feature) : "";
}
