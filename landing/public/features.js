import { stories } from "./stories.js?v=57";
// Shared by the city map, workflow panels and walkthroughs.
export const CHAPTERS = [
  { id: "rules", name: "Set the rules", line: "Apply reusable rules to specific areas of code." },
  { id: "work", name: "Coordinate agents", line: "Control communication and limit access during a task." },
  { id: "knowledge", name: "Share context", line: "Map knowledge to code regions and flows." },
  { id: "review", name: "Review outcomes", line: "Inspect pull requests and compare agents." },
];

export const FEATURES = [
  { id: "bricks", chapter: "rules", name: "Bricks", line: "Attach reusable instructions to the code they govern.",
    points: ["Test a draft before activation", "Pin a signed version to a zone or flow"],
    command: "crane brick test approve-push --target zone:payments" },
  { id: "zones", chapter: "rules", name: "Zones", line: "Different parts of your workspace deserve different levels of trust.",
    points: ["Create zones in VS Code or request changes from the dashboard.", "An admin applies and signs dashboard changes locally."],
    command: "crane governance sign" },
  { id: "network", chapter: "work", name: "Agent Networks", line: "Give editors and reviewers distinct roles and permissions.",
    points: ["Choose which agents can exchange messages", "A message never grants extra access"],
    command: "crane network init --preset review" },
  { id: "sessions", chapter: "work", name: "Session Protection", line: "Limit agent access by task, file and time.",
    points: ["Set a time limit and allowed files", "Compare the finished work with the task"],
    command: "crane session start --agent claude --task MER-184 --scope 'src/tickets/**' --ttl 30m" },
  { id: "flows", chapter: "knowledge", name: "Crane Flows", line: "Connect the files. Keep the context with the work.",
    points: ["Start from a function and follow its calls", "Compare each revision with the approved flow"],
    command: "crane flow trace --from app/pay.py:CheckoutService.submit --flow checkout" },
  { id: "anchors", chapter: "knowledge", name: "Semantic Anchors", line: "Keep critical knowledge attached to the code.", points: ["Bind a note to one region", "Review changes to its meaning"] },
  { id: "evaluation", chapter: "review", name: "Agent Evaluation", line: "Choose agents based on how they work.", points: ["Review task history", "Compare outcomes and unnecessary calls"] },
  { id: "report", chapter: "review", name: "Pull Request Report", line: "See which checks failed and where to fix them.",
    points: ["Compare the proposed change with its base", "Save the report and verify it offline"],
    command: "crane verify --pr --base main --head HEAD --report review.json" },
];

export const byId = new Map(FEATURES.map(feature=>[feature.id,feature]));
for(const f of FEATURES) f.tries=stories[f.id].map(step=>step.tab);
export const examples=Object.fromEntries(FEATURES.map(({id})=>[id,{step:0,request:stories[id][0].heading,result:stories[id].at(-1).speech,tone:stories[id].at(-1).tone}]));

const escape = (text) => text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const row = (feature) => `<li><a href="#${feature.id}"><b>${feature.name}</b><span>${feature.line}</span></a></li>`;

export const hasChapters=id=>byId.has(id);
export function explainStep(id,index) {
  const lesson=document.querySelector(".zone-lesson");
  if(!lesson) return;
  const {heading,detail}=stories[id][index];
  lesson.querySelector("h3").textContent=heading;
  lesson.querySelector("p").textContent=detail;
}

/** A feature's page as HTML: one sentence, its stories, and the rest folded away. */
function page(feature) {
  const index = FEATURES.indexOf(feature), previous = FEATURES[index - 1], next = FEATURES[index + 1];
  return `
    <nav class="travel" aria-label="Landscape navigation">
      <a href="#home">← Central plaza</a>
      <button type="button" data-exit>Exit landscape ↑</button>
    </nav>
    <h2 id="feature-name" tabindex="-1">${feature.line}</h2>
    <div class="zone-lesson" aria-live="polite" aria-atomic="true">
      <h3></h3><p></p>
    </div>
    <div class="zone-controls">
      <button type="button" data-enlarge>Enlarge</button><button type="button" data-playback>▶ Play</button>
    </div>
    <div class="tries zone-steps" role="group" aria-label="Watch it work">
      ${feature.tries.map((label, order) => `<button type="button" data-try="${order}" aria-pressed="false"><span>0${order+1}</span>${label}</button>`).join("")}
    </div>

    <details class="more"><summary>Details</summary>
      <ul class="facts">${feature.points.map((point) => `<li>${point}</li>`).join("")}</ul>
      ${feature.command ? `<code class="command">${escape(feature.command)}</code>` : ""}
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
  if(hasChapters(id)) explainStep(id,0);
}
