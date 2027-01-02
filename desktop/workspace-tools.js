function toolDialog(title) {
  const dialog = document.createElement("dialog");
  dialog.className = "workspace-tool";
  dialog.innerHTML = `<header><h2>${escapeHtml(title)}</h2><button class="btn btn-quiet" aria-label="Close">×</button></header><section></section>`;
  document.body.append(dialog);
  dialog.querySelector("button").onclick = () => dialog.close();
  dialog.onclose = () => dialog.remove();
  dialog.showModal();
  return dialog;
}

function openWorkspaceHelp() {
  const panel = toolDialog("Landscape help").querySelector("section");
  const topics = [
    ["How do I start a task?", "Choose New task, select a provider and model, then send a message. Recent tasks keeps your conversation history."],
    ["How do I connect an account?", "Open your profile and choose Integrations. Use Google authorization for Gemini, a provider API key for OpenAI or Anthropic, or discover models installed in local Ollama."],
    ["What is an agent?", "An agent combines instructions with a preferred model. In Agent library, define its role, save it, then select Start to use it in a new task."],
    ["How do I inspect a project?", "Open Projects, create a project and add a folder. Choose Inspect structure, review the folder and approve once. In Activity, inspect the report, add it to project memory or save the assessment as a workflow."],
    ["How do I discover project context?", "Choose Discover project context for a connected folder. Landscape scans a bounded directory listing and root package manifests, without reading source or instruction contents or running project code. Review the local report before adding anything to project memory."],
    ["How do I include a project document?", "Open a project conversation and choose Attach project document. Select a root-level Markdown, reStructuredText or text file in a connected folder. Landscape verifies read access with Crane and asks before saving a snapshot that will be sent with future messages. Remove the attachment from the composer to stop including it."],
    ["How do I find my work?", "Press Ctrl+K or Command+K to search conversations and workspace commands."],
    ["Where is my data stored?", "Profiles, agent definitions and conversations stay on this computer. Sending a message shares the conversation with the selected provider."]
  ];
  panel.innerHTML = '<input class="btn" aria-label="Search help" placeholder="Search help">' +
    topics.map(([q,a]) => `<details><summary>${q}</summary><p>${a}</p></details>`).join("");
  panel.querySelector("input").oninput = event => {
    for (const topic of panel.querySelectorAll("details")) topic.hidden = !topic.textContent.toLowerCase().includes(event.target.value.trim().toLowerCase());
  };
}

async function openAgents() {
  try {
    const account = state.account;
    const agents = await api.agents(account);
    if (state.account !== account) return;
    const dialog = toolDialog("Agent library");
    const panel = dialog.querySelector("section");
    panel.innerHTML = '<button class="btn btn-primary" id="define-agent">Create agent</button><button class="btn" id="import-agent">Import agent</button>' +
      agents.map((a,i) => `<div class="agent-row"><strong>${escapeHtml(a.name)}</strong><small>${escapeHtml(a.model)}${a.archived ? " (archived)" : ""}</small><button class="btn" data-edit="${i}">Edit</button>${a.archived ? "" : `<button class="btn" data-start="${i}">Start</button>`}</div>`).join("");
    panel.onclick = async event => {
      const el = event.target;
      if (el.dataset.start !== undefined) {
        const agent = agents[el.dataset.start];
        dialog.close();
        const project = state.project;
        await selectTask(null);
        state.project = project;
        Object.assign(state, {agent, provider:agent.provider, model:agent.model});
        renderWorkspace();
      } else if (el.id === "import-agent") {
        try {
          const imported = await workspaceCall("agentImport");
          if (imported) editAgent(panel,dialog,imported);
        } catch(error) {notify(error.message);}
      } else if (el.id === "define-agent" || el.dataset.edit !== undefined) {
        editAgent(panel, dialog, agents[el.dataset.edit]);
      }
    };
  } catch (error) { notify(error.message); }
}

function editAgent(panel, dialog, agent = {}) {
  panel.onclick = null;
  panel.innerHTML = `<form><label class="field">Start from a template<select name="template"><option value="">Custom agent</option></select></label><label class="field">Name<input name="name" maxlength="80" required></label>
    <label class="field">Instructions<textarea name="instructions" rows="5" maxlength="12000" required></textarea></label>
    <label class="field">Provider<select name="provider"></select></label><label class="field">Model<select name="model"></select></label>
    <button class="btn btn-primary">Save agent</button></form>`;
  const form = panel.querySelector("form"), fields = form.elements;
  const templates = {
    "General Assistant":"Answer the question and identify assumptions and next steps.",
    "Software Engineer":"Propose an implementation with dependencies, alternatives and a test plan.",
    "Code Reviewer":"Review supplied changes. Group findings by severity and cite the relevant lines.",
    "Repository Analyst":"Explain the architecture using approved project notes. Identify missing evidence.",
    "Release Readiness Reviewer":"Assess supplied release evidence. List blockers, verified checks and unknowns.",
    "Documentation Writer":"Write step-by-step documentation for the stated audience using supplied examples.",
    "Research Analyst":"Compare supplied sources, cite each claim and flag unanswered questions.",
    "Product Manager":"Turn the user goal into prioritized requirements and measurable acceptance criteria.",
    "Data Analyst":"Describe the supplied data, calculate supported metrics and state sampling limitations.",
    "Personal Assistant":"Organize the supplied commitments into a practical schedule and list decisions."
  };
  for (const name of Object.keys(templates)) fields.template.add(new Option(name,name));
  fields.template.onchange = () => {
    if (fields.template.value) {fields.name.value = fields.template.value;fields.instructions.value = templates[fields.template.value];}
  };
  fields.name.value = agent.name || "";
  fields.instructions.value = agent.instructions || "";
  for (const [provider,models] of Object.entries(state.setup.providers)) if (models.length) fields.provider.add(new Option(provider));
  fields.provider.value = agent.provider || state.provider;
  if (!fields.provider.value) fields.provider.selectedIndex = 0;
  function models() {
    fields.model.replaceChildren(...state.setup.providers[fields.provider.value].map(m => new Option(m)));
  }
  models();
  if (state.setup.providers[fields.provider.value]?.includes(agent.model)) fields.model.value = agent.model;
  fields.provider.onchange = models;
  if (agent.id) {
    action(panel,"Execution mode",()=>executionMode("agent",agent.id));
    action(panel,"Export agent",() => workspaceCall("agentExport",{id:agent.id}));
    action(panel,"Duplicate",() => editAgent(panel,dialog,{...agent,id:null,name:agent.name + " copy"}));
    action(panel,agent.archived ? "Restore agent" : "Archive",async () => {
      await workspaceCall("agentArchive",{id:agent.id});dialog.close();await openAgents();
    });
    action(panel,"Previous versions",async () => {
      const revisions = await workspaceCall("agentRevisions",{id:agent.id});
      for (const r of revisions) action(panel,r.created + " UTC ? " + r.name,() => editAgent(panel,dialog,{...r,id:agent.id}));
    });
    action(panel,"Delete",async () => {await workspaceCall("agentDelete",{id:agent.id});dialog.close();await openAgents();});
  }
  form.onsubmit = async event => {
    event.preventDefault();
    try {
      await api.saveAgent({account:state.account, id:agent.id, ...Object.fromEntries(new FormData(form))});
      dialog.close();
      openAgents();
    } catch (error) { notify(error.message); }
  };
}
