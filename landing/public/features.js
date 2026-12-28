import { stories } from "./stories.js?v=62";
// Shared by the city map, workflow panels and walkthroughs.
export const CHAPTERS = [
  { id: "rules", name: "Set the rules", line: "Apply reusable rules to specific areas of code." },
  { id: "work", name: "Coordinate agents", line: "Control communication and limit access during a task." },
  { id: "knowledge", name: "Share context", line: "Map knowledge to code regions and flows." },
  { id: "review", name: "Review outcomes", line: "Inspect pull requests and compare agents." },
];

export const FEATURES = [
  { id: "bricks", chapter: "rules", name: "Bricks", line: "Attach reusable instructions to the code they govern." },
  { id: "zones", chapter: "rules", name: "Zones", line: "Different parts of your workspace deserve different levels of trust." },
  { id: "network", chapter: "work", name: "Agent Networks", line: "Give editors and reviewers distinct roles and permissions." },
  { id: "sessions", chapter: "work", name: "Session Protection", line: "Limit agent access by task, file and time." },
  { id: "flows", chapter: "knowledge", name: "Crane Flows", line: "Connect the files. Keep the context with the work." },
  { id: "anchors", chapter: "knowledge", name: "Semantic Anchors", line: "Keep critical knowledge attached to the code." },
  { id: "evaluation", chapter: "review", name: "Agent Evaluation", line: "Choose agents based on how they work." },
  { id: "report", chapter: "review", name: "Pull Request Report", line: "See which checks failed and where to fix them." },
];

export const byId = new Map(FEATURES.map(feature=>[feature.id,feature]));
for(const f of FEATURES) f.tries=stories[f.id].map(step=>step.tab);
export const examples=Object.fromEntries(FEATURES.map(({id})=>[id,{step:0,request:stories[id][0].heading,result:stories[id].at(-1).speech,tone:stories[id].at(-1).tone}]));

const escape = (text) => text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const row = (feature) => `<li><a href="#${feature.id}"><b>${feature.name}</b><span>${feature.line}</span></a></li>`;

export const hasChapters=id=>byId.has(id);
export function explainStep(id,index) {
  const panel = document.getElementById("feature-page");
  for (const button of panel.querySelectorAll("[data-try]")) {
    const active = Number(button.dataset.try) === index;
    button.setAttribute("aria-pressed", String(active));
    button.parentElement.classList.toggle("active", active);
  }
  const current = stories[id][index];
  panel.querySelector("[role=status]").textContent = current.heading + ". " + current.detail;
}

function page(feature) {
  const index = FEATURES.indexOf(feature), previous = FEATURES[index - 1], next = FEATURES[index + 1];
  return `
    <h2 id="feature-name" tabindex="-1">${feature.line}</h2>
    <ol class="step-list zone-steps" aria-label="Workflow steps">
      ${stories[feature.id].map(({heading,detail,command},order)=>`
        <li>
          <button type="button" data-try="${order}" aria-pressed="false">
            ${escape(heading)}<span>${escape(detail)}</span>
          </button>
          ${command ? `<code aria-label="CLI example">${escape(command)}</code>` : ""}
        </li>`).join("")}
    </ol>
    <div class="sr-only" role="status" aria-atomic="true"></div>
    <div class="zone-controls">
      <button type="button" data-enlarge>Enlarge</button><button type="button" data-playback>▶ Play</button>
    </div>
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
  if (feature) node.prepend(document.querySelector("#flyover-card .travel").cloneNode(true));
  if(hasChapters(id)) explainStep(id,0);
}
