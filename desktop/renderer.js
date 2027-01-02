const app = document.querySelector("#app");
const toastRegion = document.querySelector("#toast-region");
const api = window.landscape;

const state = {
  setup: null,
  account: null,
  profile: null,
  tasks: [],
  messages: [],
  attachments: [],
  task: null,
  theme: localStorage.getItem("landscape-theme") || "Light",
  register: false,
  project: null,
  provider: "Gemini",
  model: "gemini-2.5-flash",
  modal: null,
  integrations: {},
  crane: "Checking Crane installation…",
  busy: false,
  requestId: 0
};

const escapeHtml = (value) => String(value ?? "").replace(/[&<>"']/g, (character) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"
})[character]);

const brand = () => `<div class="brand"><img src="logo.svg" width="38" height="38" alt=""><span>Landscape</span></div>`;

function setTheme(theme) {
  state.theme = theme === "System" ? (matchMedia("(prefers-color-scheme: dark)").matches ? "Dark" : "Light") : theme === "Dark" ? "Dark" : "Light";
  document.documentElement.dataset.theme = state.theme.toLowerCase();
  localStorage.setItem("landscape-theme", state.theme);
}

function notify(message, type = "error") {
  const toast = document.createElement("div");
  toast.className = `toast ${type}`;
  toast.setAttribute("role", type === "error" ? "alert" : "status");
  toast.textContent = message;
  toastRegion.append(toast);
  setTimeout(() => toast.remove(), 4800);
}

function toggleTheme() {
  const theme = state.theme === "Light" ? "Dark" : "Light";
  setTheme(theme);
  if (state.account) {
    const account = state.account;
    const requestId = state.requestId;
    api.updateProfile({
      account,
      name: state.profile.name,
      theme,
      instructions: state.profile.instructions
    }).then((profile) => {
      if (state.account !== account || state.requestId !== requestId) return;
      state.profile = profile;
      renderWorkspace();
    }).catch((error) => {
      if (state.account === account && state.requestId === requestId) notify(error.message);
    });
  } else {
    renderLogin();
  }
}

function renderLogin() {
  setTheme(state.theme);
  app.innerHTML = `
    <section class="auth-layout">
      <button class="login-help btn btn-quiet" type="button" id="login-help" aria-label="Help about Landscape">?</button>
      <aside class="auth-aside">
        ${brand()}
        <div class="aside-copy">

          <h1>Landscape Desktop</h1>
          <p>Bring your models, conversations, and project context together in a private desktop workspace.</p>
        </div>
        <div class="aside-foot">Your profile and task history stay on this device.</div>
      </aside>
      <section class="auth-main">
        <button class="btn btn-quiet small-toggle auth-theme" id="theme-toggle" type="button">
          ${state.theme === "Light" ? "☾ &nbsp; Dark mode" : "☀ &nbsp; Light mode"}
        </button>
        <form class="auth-card" id="auth-form">
          <h2>${state.register ? "Create your account" : "Welcome back"}</h2>
          <p>${state.register
            ? "Create a local account to keep your conversations and preferences on this device."
            : "Sign in to pick up where you left off."}</p>
          ${state.setup?.googleAvailable ? `
            <button class="btn btn-wide" id="google-login" type="button">
              <span class="google-mark" aria-hidden="true">G</span> Continue with Google
            </button>
            <div class="auth-divider">or continue with a local account</div>
          ` : ""}
          <div class="field">
            <label for="auth-name">Name</label>
            <input id="auth-name" name="name" autocomplete="username" required maxlength="80"
              placeholder="Your name" autofocus>
          </div>
          <div class="field">
            <label for="auth-password">Password</label>
            <input id="auth-password" name="password" type="password"
              autocomplete="${state.register ? "new-password" : "current-password"}" required minlength="${state.register ? "12" : "1"}">
            ${state.register ? '<span class="hint">Use at least 12 characters.</span>' : ""}
          </div>
          <div class="auth-actions">
            <button class="btn btn-primary btn-wide" type="submit" ${state.busy ? "disabled" : ""}>
              ${state.busy ? "Please wait…" : state.register ? "Create account" : "Sign in"}
            </button>
          </div>
          <div class="switch-auth">
            ${state.register ? "Already have an account?" : "New to Landscape?"}
            <button id="switch-auth" type="button">${state.register ? "Sign in" : "Create an account"}</button>
          </div>
        </form>
      </section>
    </section>`;

  document.querySelector("#theme-toggle").addEventListener("click", toggleTheme);
  document.querySelector("#login-help").onclick = openWorkspaceHelp;
  document.querySelector("#switch-auth").addEventListener("click", () => {
    state.register = !state.register;
    renderLogin();
    document.querySelector("#auth-name").focus();
  });
  document.querySelector("#auth-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const form = new FormData(event.currentTarget);
    state.busy = true;
    renderLogin();
    try {
      const method = state.register ? api.register : api.login;
      const result = await method(form.get("name"), form.get("password"));
      await enterAccount(result);
    } catch (error) {
      state.busy = false;
      renderLogin();
      notify(error.message);
    }
  });
  document.querySelector("#google-login")?.addEventListener("click", async (event) => {
    const button = event.currentTarget;
    button.disabled = true;
    try {
      await enterAccount(await api.googleLogin());
    } catch (error) {
      button.disabled = false;
      notify(error.message);
    }
  });
}

async function enterAccount(result) {
  const tasks = await api.tasks(result.account);
  state.setup.providers = await api.models(result.account);
  const preferred = await api.defaultModel({account:result.account});
  state.provider = preferred && state.setup.providers[preferred.provider]?.includes(preferred.model) ? preferred.provider : "Gemini";
  state.model = state.provider === preferred?.provider ? preferred.model : state.setup.providers.Gemini[0];
  state.project = null;
  state.report = null;
  state.requestId += 1;
  state.agent = null;
  state.account = result.account;
  state.profile = result.profile;
  setTheme(state.profile.theme);
  state.task = null;
  state.modal = null;
  state.busy = false;
  state.tasks = tasks;
  state.messages = [];
  state.attachments = [];
  renderWorkspace();
}

async function selectTask(task) {
  const account = state.account;
  const selected = task === null ? null : Number(task);
  state.agent = null;
  state.project = null;
  state.report = null;
  draftGeneration += 1;
  state.busy = selected !== null && [...pendingChats.values()].some(r => r.task === selected && r.account === account);
  state.task = selected;
  state.messages = [];
  state.attachments = [];
  renderWorkspace();
  if (selected === null) return;
  try {
    const messages = await api.messages(account, selected);
    const report = await workspaceCall("report",{task:selected});
    const attachments = await workspaceCall("attachments",{task:selected});
    const projectId = state.tasks.find(t => t.id === selected)?.project;
    const project = projectId ? (await workspaceCall("details",{id:projectId})).project : null;
    if (state.account === account && state.task === selected) {
      state.messages = messages;
      state.attachments = attachments;
      const latest = [...messages].reverse().find(m => state.setup.providers[m.provider]?.includes(m.model));
      if (latest) {state.provider = latest.provider;state.model = latest.model;}
      state.report = report;
      state.project = project;
      renderWorkspace();
    }
  } catch (error) {
    if (state.account === account && state.task === selected) notify(error.message);
  }
}

function messageMarkup(message) {
  const author = message.role === "user" ? "You"
    : message.role === "error" ? "Delivery issue" : message.provider;
  const initials = message.role === "user" ? "Y"
    : message.role === "error" ? "!" : "L";
  const metadata = message.role === "user" ? "Your message"
    : `${escapeHtml(message.model)}${message.created ? ` · ${escapeHtml(message.created)} UTC` : ""}`;
  return `
    <article class="message ${escapeHtml(message.role)}">
      <div class="message-avatar" aria-hidden="true">${initials}</div>
      <div class="message-content">
        <div class="message-meta"><strong>${escapeHtml(author)}</strong><span>${metadata}</span></div>
        <div class="message-body">${escapeHtml(message.body)}</div>
      </div>
    </article>`;
}

function renderWorkspace() {
  if (!state.account || !state.profile) return renderLogin();
  setTheme(state.profile.theme);
  const title = state.tasks.find((task) => Number(task.id) === Number(state.task))?.title || state.agent?.name || "New conversation";
  const history = state.messages.length
    ? state.messages.map(messageMarkup).join("")
    : `<div class="empty-state">
        <div class="empty-symbol" aria-hidden="true">
          <svg viewBox="0 0 24 24" fill="none">
            <path d="M5 5.8A2.8 2.8 0 0 1 7.8 3h8.4A2.8 2.8 0 0 1 19 5.8v6.4a2.8 2.8 0 0 1-2.8 2.8H10l-4.5 3.2v-6.2A2.8 2.8 0 0 1 5 9.8V5.8Z" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>
            <path d="M8.5 8h7M8.5 11h4" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>
          </svg>
        </div>
        <h2>What would you like to work on?</h2>
        <p>${state.project ? "Describe the task. Your project instructions and approved memory will accompany the message." : "Ask a question or inspect a folder on this computer."}</p>
        <div><button class="btn" id="starter-project">Open projects</button> <button class="btn" id="starter-connect">Connect a model</button></div>
      </div>`;
  const tasks = state.tasks.map((task) => `
    <button class="task-item ${Number(task.id) === Number(state.task) ? "active" : ""}" type="button" data-task="${task.id}" title="${escapeHtml(task.title)}">
      <span class="task-dot" aria-hidden="true"></span><span>${escapeHtml(task.title)}</span>
    </button>`).join("");
  const providers = Object.keys(state.setup.providers).filter(name => ["ChatGPT","Claude","Gemini","Ollama"].includes(name) && state.setup.providers[name].length);
  const models = state.setup.providers[state.provider] || [];
  const model = models.includes(state.model) ? state.model : models[0];
  state.model = model;
  const latestReply = [...state.messages].reverse().find((message) => message.role === "assistant");

  app.innerHTML = `
    <section class="workspace ${localStorage.getItem("sidebar-collapsed") === "1" ? "sidebar-collapsed" : ""}">
      <aside class="sidebar">
        ${brand(true)}
        <button class="btn btn-primary btn-wide" id="new-task" type="button">＋ &nbsp; New task</button>
        <button class="task-item" id="projects-open">Projects</button>
        <button class="task-item" id="connections-open">Connections</button>
        <button class="task-item" id="activity-open">Activity</button>
        <button class="task-item" id="memory-open">Memory</button>
        <button class="task-item" id="approvals-open">Approvals</button>
        <button class="task-item" type="button" id="agent-library">Agent library</button>
        <div class="sidebar-label">Recent tasks</div>
        <nav class="task-list" aria-label="Recent tasks">
          ${tasks || '<div class="runtime-label">Your conversations will appear here.</div>'}
        </nav>
        <div class="sidebar-bottom"><button class="task-item" type="button" id="workspace-help" aria-label="Help about Landscape">? &nbsp; Help</button>
          <div class="runtime-label" id="runtime-label">${escapeHtml(state.crane)}</div>
          <button class="user-button" id="profile-open" type="button">
            <span class="avatar">${escapeHtml((state.profile.name || "L").slice(0, 1).toUpperCase())}</span>
            <span class="user-details"><strong>${escapeHtml(state.profile.name)}</strong><small>${escapeHtml(state.profile.email || "Local account")}</small></span>
          </button>
        </div>
      </aside>
      <section class="main-area">
        <header class="topbar">
          <button class="btn" id="sidebar-toggle" aria-label="Toggle sidebar" aria-expanded="${localStorage.getItem("sidebar-collapsed") !== "1"}">&#9776;</button><div class="topbar-title"><strong>Landscape workspace</strong><span>One workspace for your AI agents.</span></div>
          <div class="topbar-actions"><button class="btn" id="find-command" aria-label="Search commands and tasks">Search</button>
            ${latestReply ? '<button class="btn" id="share-toggle" type="button">Share reply</button>' : ""}
            <button class="btn" id="extension-open" type="button">Get VS Code extension ↗</button>
            <button class="btn" id="vscode-open" type="button">Open in VS Code</button>
            <button class="btn" id="theme-toggle" type="button">${state.profile.theme === "Light" ? "☾" : "☀"}</button>
          </div>
        </header>
        <section class="chat-wrap">
          <h1 class="chat-title">${escapeHtml(title)}</h1>
          ${state.task ? '<button class="inline-link" id="contexts-open">Inspect model requests</button>' : ""}
          ${state.project ? `<details class="project-context"><summary>${escapeHtml(state.project.name)} &middot; Included context</summary><pre>${escapeHtml([state.project.name,state.project.instructions,state.project.memory].filter(Boolean).join("\n"))}</pre></details>` : ""}
          ${state.report ? `<details class="project-context" open><summary>Assessment &middot; ${escapeHtml(state.report.status)}</summary><pre>${escapeHtml(state.report.result || "Inspection in progress.")}</pre><button class="btn" id="view-assessment">Review in Activity</button></details>` : ""}
          <div class="messages" id="messages">${history}</div>
          ${state.task && !state.busy && state.messages.at(-1)?.role==="error"?'<button class="btn" id="retry-message">Retry last model request</button>':""}
          <form class="composer" id="composer">
            <textarea name="body" id="message-input" placeholder="Message your model…" aria-label="Message your model" maxlength="100000"></textarea>
            ${state.project ? '<button class="btn" id="attach-project-document" type="button">Attach project document</button>' : ""}
            ${state.attachments.length ? `<div class="attachment-list" aria-label="Project documents included in future messages">
              <span class="attachment-disclosure">These documents will be included in future messages to ${escapeHtml(state.provider)}. Removing one cancels an active request when possible but cannot recall content already sent.</span>
              ${state.attachments.map(item=>`<div class="attachment-row"><span>${escapeHtml(item.filename)} · Crane read approved</span><button class="inline-link" type="button" data-remove-attachment="${item.id}" aria-label="Remove ${escapeHtml(item.filename)}">Remove</button></div>`).join("")}
            </div>` : ""}
            <div class="composer-bar">
              <div class="composer-selects">
                <select id="provider-select" aria-label="Model provider">
                  ${providers.map((provider) => `<option ${provider === state.provider ? "selected" : ""}>${escapeHtml(provider)}</option>`).join("")}
                </select>
                <select id="model-select" aria-label="Model">
                  ${models.map((item) => `<option ${item === model ? "selected" : ""}>${escapeHtml(item)}</option>`).join("")}
                </select>
              </div>
              <button class="btn btn-primary" id="send-button" type="submit" ${state.busy ? "disabled" : ""}>Send <span aria-hidden="true">↑</span></button>
            </div>
          </form>
          <div class="send-hint">Press <kbd>Ctrl</kbd> + <kbd>Enter</kbd> to send · Provider credentials are managed in your <button class="inline-link" id="integration-open" type="button">integrations</button></div>
        </section>
      </section>
      ${state.modal ? renderModal() : ""}
    </section>`;

  document.querySelector("#sidebar-toggle").onclick = event => {
    const hidden = document.querySelector(".workspace").classList.toggle("sidebar-collapsed");
    localStorage.setItem("sidebar-collapsed",hidden ? "1" : "0");
    event.currentTarget.setAttribute("aria-expanded",String(!hidden));
  };
  document.querySelector("#new-task").addEventListener("click", () => selectTask(null));
  document.querySelectorAll("[data-task]").forEach((button) => {
    button.addEventListener("click", () => selectTask(button.dataset.task));
  });
  document.querySelector("#profile-open").addEventListener("click", () => openProfile("profile"));
  document.querySelector("#integration-open").addEventListener("click", () => openProfile("integrations"));
  document.querySelector("#theme-toggle").addEventListener("click", toggleTheme);
  document.querySelector("#extension-open").addEventListener("click", () => openLink("extension"));
  document.querySelector("#vscode-open").addEventListener("click", () => openLink("vscode"));
  document.querySelector("#provider-select").addEventListener("change", (event) => {
    if (state.messages.length && !window.confirm("Send this conversation and its included context to " + event.target.value + " with your next message?")) {event.target.value = state.provider;return;}
    state.provider = event.target.value;
    state.model = state.setup.providers[state.provider][0];
    renderWorkspace();
    document.querySelector("#message-input").focus();
  });
  document.querySelector("#model-select").addEventListener("change", (event) => {
    state.model = event.target.value;
  });
  document.querySelector("#retry-message")?.addEventListener("click",event=>sendMessage(event,true));
  document.querySelector("#composer").addEventListener("submit", sendMessage);
  document.querySelector("#attach-project-document")?.addEventListener("click",()=>attachProjectDocument().catch(error=>notify(error.message)));
  document.querySelectorAll("[data-remove-attachment]").forEach(button=>button.addEventListener("click",async()=>{
    const body=document.querySelector("#message-input").value;
    try {
      await workspaceCall("removeAttachment",{task:state.task,attachment:Number(button.dataset.removeAttachment)});
      state.attachments=await workspaceCall("attachments",{task:state.task});
      renderWorkspace();
      document.querySelector("#message-input").value=body;
      document.querySelector("#message-input").focus();
    } catch(error) {notify(error.message);}
  }));
  document.querySelector("#message-input").addEventListener("keydown", (event) => {
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
      event.preventDefault();
      document.querySelector("#composer").requestSubmit();
    }
  });
  document.querySelector("#share-toggle")?.addEventListener("click", openShareDialog);
  document.querySelector("#message-input").focus();
  const messagePane = document.querySelector("#messages");
  messagePane.scrollTop = messagePane.scrollHeight;
  document.querySelector("#view-assessment")?.addEventListener("click",() => activityView(state.report.id));
  document.querySelector("#starter-project")?.addEventListener("click",projectLibrary);
  document.querySelector("#starter-connect")?.addEventListener("click",() => openProfile("integrations"));
  document.querySelector("#projects-open").onclick = projectLibrary;
  document.querySelector("#memory-open").onclick = memoryLibrary;
  document.querySelector("#contexts-open")?.addEventListener("click",() => requestContexts().catch(error=>notify(error.message)));
  document.querySelector("#approvals-open").onclick = approvalCenter;
  document.querySelector("#activity-open").onclick = () => activityView();
  document.querySelector("#connections-open").onclick = () => openProfile("integrations");
  document.querySelector("#find-command").onclick = commandPalette;
  document.querySelector("#agent-library").onclick = () => openAgents();
  document.querySelector("#workspace-help").onclick = () => openWorkspaceHelp();
  if (state.modal) bindModal();
}

const pendingChats = new Map();
let draftGeneration = 0;
api.onChatStarted(async ({task,clientId}) => {
  const request = pendingChats.get(clientId);
  if (!request || state.account !== request.account) return;
  request.task = task;
  if (request.generation === draftGeneration && (state.task === null || state.task === task)) {
    state.task = task;
    if(!request.retry)state.messages = [...state.messages,{role:"user",body:request.body,provider:request.provider,model:request.model}];
    state.busy = true;
    renderWorkspace();
  }
  const tasks = await api.tasks(request.account).catch(() => null);
  if (tasks && state.account === request.account) {state.tasks = tasks;refreshTaskList();}
});

function refreshTaskList() {
  const list = document.querySelector(".task-list");
  if (!list) return;
  list.replaceChildren();
  for (const task of state.tasks) {
    const button = document.createElement("button");
    button.className = "task-item" + (task.id === state.task ? " active" : "");
    button.textContent = task.title;
    button.onclick = () => selectTask(task.id);
    list.append(button);
  }
}

async function sendMessage(event,retry=false) {
  event.preventDefault();
  if (state.busy) return;
  const input = document.querySelector("#message-input");
  const body = retry ? state.messages.findLast(m=>m.role==="user")?.body : input.value.trim();
  if (!body) return;
  const account = state.account;
  const taskAtSend = state.task;
  const clientId = crypto.randomUUID();
  const request = {account,retry,task:taskAtSend,generation:draftGeneration,body,provider:state.provider,model:state.model};
  pendingChats.set(clientId,request);
  const requestId = state.requestId;
  const isCurrentRequest = () => state.account === account && state.requestId === requestId;
  input.value = "";
  state.busy = true;
  document.querySelector("#send-button").disabled = true;
  try {
    const result = await api.sendMessage({
      account,
      clientId,retry,
      task: taskAtSend,
      project: state.project?.id,
      agent: state.agent?.id,
      provider: state.provider,
      model: state.model,
      body
    });
    const tasks = await api.tasks(account);
    if (!isCurrentRequest()) return;
    state.tasks = tasks;
    if (state.task === result.task || (state.task === taskAtSend && draftGeneration === request.generation)) {
      const messages = await api.messages(account, result.task);
      if (!isCurrentRequest() || (state.task !== result.task && draftGeneration !== request.generation)) return;
      state.task = Number(result.task);
      state.messages = messages;
    }
    if (!isCurrentRequest()) return;
    pendingChats.delete(clientId);
    state.busy = [...pendingChats.values()].some(r => r.task === state.task && r.account === account);
    const draft = document.querySelector("#message-input")?.value || "";
    renderWorkspace();
    const currentInput = document.querySelector("#message-input");
    if (currentInput) currentInput.value = draft;
    if (result.error) notify(result.error);
  } catch (error) {
    if (isCurrentRequest()) {
      pendingChats.delete(clientId);
      state.busy = [...pendingChats.values()].some(r => r.task === state.task && r.account === account);
      renderWorkspace();
      notify(error.message);
    }
  } finally { pendingChats.delete(clientId); }
}

async function openProfile(tab = "profile") {
  const account = state.account;
  const requestId = state.requestId;
  try {
    const profile = await api.profile(account);
    const integrations = await api.connections(account);
    if (state.account !== account || state.requestId !== requestId) return;
    state.profile = profile;
    state.integrations = integrations;
    state.modal = { tab, editing: null };
    renderWorkspace();
  } catch (error) {
    notify(error.message);
  }
}

async function openShareDialog() {
  try {
    state.integrations = await api.connections(state.account);
    state.modal = { tab: "share", editing: null };
    renderWorkspace();
  } catch (error) {
    notify(error.message);
  }
}

const integrationNames = [
  ["ChatGPT", "OpenAI"], ["Claude", "Anthropic"], ["Ollama","Models on this computer"], ["Grok", "xAI"], ["Gemini", "Google"],
  ["GitHub","Repository pull requests"], ["Copilot", "GitHub"], ["Slack", "Slack messaging"], ["Microsoft Teams", "Teams messaging"],
  ["WhatsApp", "WhatsApp Business"]
];

function renderIntegrations() {
  if (state.modal.editing) return renderIntegrationForm(state.modal.editing);
  const email = state.profile.email;
  return `<p class="hint">${email ? `Connect using ${escapeHtml(email)}.` : "Sign in to Landscape with Google to connect a verified email account."}</p>
    ${integrationNames.map(([name, description]) => {
      const available = ["ChatGPT","Claude","Ollama"].includes(name) || name==="GitHub" && email || name === "Gemini" && email && state.setup.googleAvailable;
      const connected = Boolean(state.integrations[name]);
      return `<div class="integration-row">
        <div class="integration-copy"><strong>${escapeHtml(name)}</strong>
          <span>${escapeHtml(description)} &middot; ${connected ? "Configured" : available ? "Ready to configure" : "Unavailable"}</span>
        </div>
        <button class="btn" type="button" data-connect="${escapeHtml(name)}" ${available || connected ? "" : "disabled"}>${connected ? "Manage" : "Connect"}</button>
      </div>`;
    }).join("")}`;
}

function renderIntegrationForm(service) {
  const keyBased = ["ChatGPT","Claude","GitHub"].includes(service);
  return `<p class="hint">${service==="GitHub" ? "Use a fine-grained GitHub token with read access to email addresses and pull requests on the repositories you choose." : keyBased ? "Use a provider API key with model access. The key is saved for this Landscape profile after a successful model check." : service === "Ollama" ? "Discover models served by Ollama on this computer." : `Continue with ${escapeHtml(state.profile.email)} in your browser.`}</p>
    <form id="integration-form" data-service="${escapeHtml(service)}">
      ${keyBased ? '<label class="field">Provider API key<input name="key" type="password" autocomplete="off" required></label>' : ""}
      <div class="form-actions">
        <button class="btn" id="integration-back" type="button">Back</button>
        ${state.integrations[service] ? '<button class="btn btn-danger" id="integration-disconnect" type="button">Disconnect</button>' : ""}
        <button class="btn btn-primary" type="submit">${service === "Gemini" ? "Continue with Google" : "Test and connect"}</button>
      </div>
    </form>`;
}

function renderModal() {
  const editing = state.modal.editing;
  const title = editing ? `Connect ${editing}`
    : state.modal.tab === "share" ? "Share latest reply"
      : state.modal.tab === "integrations" ? "Integrations" : "Profile";
  return `<div class="modal-backdrop" id="modal-backdrop">
    <section class="modal" role="dialog" aria-modal="true" aria-labelledby="modal-title">
      <header class="modal-head"><h2 id="modal-title">${escapeHtml(title)}</h2>
        <button class="btn btn-quiet" type="button" id="modal-close" aria-label="Close">✕</button>
      </header>
      <div class="modal-body">
        ${state.modal.tab === "share" ? `
          <p class="hint">Choose a messaging service for the latest reply.</p>
          ${["Slack", "Microsoft Teams", "WhatsApp"].map((service) => `
            <div class="integration-row">
              <div class="integration-copy"><strong>${escapeHtml(service)}</strong>
                <span>${state.integrations[service] ? "Ready to receive this reply." : "Connect this service in Profile → Integrations."}</span></div>
              <button class="btn" type="button" data-share="${escapeHtml(service)}" ${state.integrations[service] ? "" : "disabled"}>Share</button>
            </div>`).join("")}
        ` : editing ? renderIntegrations() : `
          <div class="modal-tabs" role="tablist">
            <button type="button" data-tab="profile" class="${state.modal.tab === "profile" ? "active" : ""}">Profile</button>
            <button type="button" data-tab="integrations" class="${state.modal.tab === "integrations" ? "active" : ""}">Integrations</button>
          </div>
          ${state.modal.tab === "integrations" ? renderIntegrations() : `
            <form id="profile-form">
              <p class="hint">${escapeHtml(state.profile.email || "Local account")}</p>
              <div class="field"><label for="display-name">Display name</label>
                <input id="display-name" name="name" required maxlength="80" value="${escapeHtml(state.profile.name)}"></div>
              <div class="field"><label for="theme-select">Appearance</label>
                <select id="theme-select" name="theme">
                  <option ${state.profile.theme === "Light" ? "selected" : ""}>Light</option>
                  <option ${state.profile.theme === "System" ? "selected" : ""}>System</option>
                  <option ${state.profile.theme === "Dark" ? "selected" : ""}>Dark</option>
                </select></div>
              <div class="field"><label for="instructions">Instructions for your model</label>
                <textarea id="instructions" name="instructions" maxlength="10000" placeholder="Add preferences that should apply to your conversations">${escapeHtml(state.profile.instructions)}</textarea>
                <span class="hint">These instructions are sent to the provider you select.</span></div>
              <div class="form-actions">
                <button class="btn" type="button" id="export-account">Export workspace</button><button type="button" class="btn" id="history-settings">History settings</button><button type="button" class="btn" id="preferred-model">Default model</button>
                <button class="btn btn-danger" id="sign-out" type="button">Sign out</button>
                <button class="btn btn-primary" type="submit">Save changes</button>
              </div>
            </form>`}`}
      </div>
    </section>
  </div>`;
}

function bindModal() {
  document.querySelector("#modal-close").addEventListener("click", closeModal);
  document.querySelector("#modal-backdrop").addEventListener("click", (event) => {
    if (event.target.id === "modal-backdrop") closeModal();
  });
  document.querySelectorAll("[data-tab]").forEach((button) => {
    button.addEventListener("click", () => openProfile(button.dataset.tab));
  });
  document.querySelectorAll("[data-connect]").forEach((button) => {
    button.addEventListener("click", () => {
      state.modal.editing = button.dataset.connect;
      renderWorkspace();
    });
    document.querySelectorAll("[data-share]").forEach((button) => {
      button.addEventListener("click", async () => {
        button.disabled = true;
        try {
          await api.shareReply({
            account: state.account,
            task: state.task,
            service: button.dataset.share
          });
          closeModal();
          notify("Reply shared.", "success");
        } catch (error) {
          button.disabled = false;
          notify(error.message);
        }
      });
    });
  });
  document.querySelector("#integration-back")?.addEventListener("click", () => {
    state.modal.editing = null;
    renderWorkspace();
  });
  document.querySelector("#integration-form")?.addEventListener("submit", async (event) => {
    event.preventDefault();
    const submit = event.currentTarget.querySelector('[type="submit"]');
    submit.disabled = true;
    const account = state.account;
    const requestId = state.requestId;
    try {
      await api.saveConnection({
        account,
        key: event.currentTarget.elements.key?.value,
        service: event.currentTarget.dataset.service
      });
      if (state.account !== account || state.requestId !== requestId) return;
      state.setup.providers = await api.models(account);
      notify("Account connected.", "success");
      await openProfile("integrations");
    } catch (error) {
      submit.disabled = false;
      if (state.account === account && state.requestId === requestId) notify(error.message);
    }
  });
  document.querySelector("#integration-disconnect")?.addEventListener("click", async () => {
    const account = state.account;
    const requestId = state.requestId;
    try {
      await api.disconnect({ account, service: state.modal.editing });
      if (state.account !== account || state.requestId !== requestId) return;
      state.setup.providers = await api.models(account);
      notify("Connection removed.", "success");
      await openProfile("integrations");
    } catch (error) {
      if (state.account === account && state.requestId === requestId) notify(error.message);
    }
  });
  document.querySelector("#profile-form")?.addEventListener("submit", async (event) => {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const account = state.account;
    const requestId = state.requestId;
    try {
      const profile = await api.updateProfile({
        account,
        name: data.get("name"),
        theme: data.get("theme"),
        instructions: data.get("instructions")
      });
      if (state.account !== account || state.requestId !== requestId) return;
      state.profile = profile;
      setTheme(profile.theme);
      state.modal = null;
      renderWorkspace();
      notify("Profile changes saved.", "success");
    } catch (error) {
      if (state.account === account && state.requestId === requestId) notify(error.message);
    }
  });
  document.querySelector("#preferred-model")?.addEventListener("click",()=>modelPreference(null).catch(error=>notify(error.message)));
  document.querySelector("#history-settings")?.addEventListener("click",()=>historySettings().catch(error=>notify(error.message)));
  document.querySelector("#export-account")?.addEventListener("click",() => workspaceCall("accountExport").catch(error => notify(error.message)));
  document.querySelector("#sign-out")?.addEventListener("click", async () => {
    try {
      await api.logout();
      leaveAccount();
    } catch (error) {
      notify(error.message);
    }
  });
}

function leaveAccount() {
  pendingChats.clear();
  for (const dialog of document.querySelectorAll("dialog")) dialog.close();
  state.project = null;
  state.report = null;
  state.requestId += 1;
  Object.assign(state, { busy: false, account: null, profile: null, modal: null,
    register: false, agent: null, task: null, tasks: [], messages: [], integrations: {} });
  renderLogin();
}

function closeModal() {
  state.modal = null;
  renderWorkspace();
}

async function openLink(name) {
  try {
    await api.openLink(name);
  } catch (error) {
    notify(error.message);
  }
}

async function initialize() {
  try {
    state.setup = await api.setup();
    state.crane = state.setup.crane;
    const session = await api.restore();
    if (session) await enterAccount(session);
    else renderLogin();
  } catch (error) {
    app.innerHTML = `<section class="auth-layout"><section class="auth-main"><div class="auth-card"><h2>Landscape couldn’t start</h2><p>${escapeHtml(error.message)}</p></div></section></section>`;
  }
}

api.onRuntimeStatus((status) => {
  state.crane = status;
  document.querySelector("#runtime-label")?.replaceChildren(document.createTextNode(status));
});

api.onWorkspaceChange(status => {
  if (state.account) {document.dispatchEvent(new Event("assessment-update"));if(status !== "updated") notify("Assessment " + status.toLowerCase());}
});
matchMedia("(prefers-color-scheme: dark)").addEventListener("change",() => {if (state.profile?.theme === "System") setTheme("System");});
api.onExpired(leaveAccount);
initialize();
