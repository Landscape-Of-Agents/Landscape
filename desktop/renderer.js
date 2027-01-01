const app = document.querySelector("#app");
const toastRegion = document.querySelector("#toast-region");
const api = window.landscape;

const state = {
  setup: null,
  account: null,
  profile: null,
  tasks: [],
  messages: [],
  task: null,
  theme: localStorage.getItem("landscape-theme") || "Light",
  register: false,
  provider: "ChatGPT",
  model: "gpt-4.1",
  modal: null,
  integrations: {},
  crane: "Checking Crane installation…",
  busy: false,
  requestId: 0
};

const escapeHtml = (value) => String(value ?? "").replace(/[&<>"']/g, (character) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"
})[character]);

const brand = (small = false) => `
  <div class="brand">
    <span class="brand-mark" aria-hidden="true">
      <svg viewBox="0 0 24 24" fill="none">
        <path d="M4.2 17.8 9.5 6.4l2.4 5.2 2.2-4.7 5.7 10.9h-3.1l-2.7-5.2-2.2 4.7-2.4-5.1-2.2 5.6H4.2Z" fill="currentColor"/>
        <path d="M3.3 20.2h17.4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" opacity=".7"/>
      </svg>
    </span>
    <span>${small ? "Landscape" : "Landscape"}</span>
  </div>`;

function setTheme(theme) {
  state.theme = theme === "Dark" ? "Dark" : "Light";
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
      <aside class="auth-aside">
        ${brand()}
        <div class="aside-copy">
          <div class="eyebrow">A calmer workspace for AI</div>
          <h1>Keep your thinking in one place.</h1>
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
    event.currentTarget.disabled = true;
    try {
      await enterAccount(await api.googleLogin());
    } catch (error) {
      event.currentTarget.disabled = false;
      notify(error.message);
    }
  });
}

async function enterAccount(result) {
  const tasks = await api.tasks(result.account);
  state.requestId += 1;
  state.account = result.account;
  state.profile = result.profile;
  setTheme(state.profile.theme);
  state.task = null;
  state.modal = null;
  state.busy = false;
  state.tasks = tasks;
  state.messages = [];
  renderWorkspace();
}

async function selectTask(task) {
  const account = state.account;
  const selected = task === null ? null : Number(task);
  state.task = selected;
  state.messages = [];
  renderWorkspace();
  if (selected === null) return;
  try {
    const messages = await api.messages(account, selected);
    if (state.account === account && state.task === selected) {
      state.messages = messages;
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
  const title = state.tasks.find((task) => Number(task.id) === Number(state.task))?.title || "New conversation";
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
        <p>Start a conversation with your chosen model. Your task history is saved locally on this device.</p>
      </div>`;
  const tasks = state.tasks.map((task) => `
    <button class="task-item ${Number(task.id) === Number(state.task) ? "active" : ""}" type="button" data-task="${task.id}" title="${escapeHtml(task.title)}">
      <span class="task-dot" aria-hidden="true"></span><span>${escapeHtml(task.title)}</span>
    </button>`).join("");
  const providers = Object.keys(state.setup.providers);
  const models = state.setup.providers[state.provider] || [];
  const model = models.includes(state.model) ? state.model : models[0];
  state.model = model;
  const latestReply = [...state.messages].reverse().find((message) => message.role === "assistant");

  app.innerHTML = `
    <section class="workspace">
      <aside class="sidebar">
        ${brand(true)}
        <button class="btn btn-primary btn-wide" id="new-task" type="button">＋ &nbsp; New task</button>
        <div class="sidebar-label">Recent tasks</div>
        <nav class="task-list" aria-label="Recent tasks">
          ${tasks || '<div class="runtime-label">Your conversations will appear here.</div>'}
        </nav>
        <div class="sidebar-bottom">
          <div class="runtime-label" id="runtime-label">${escapeHtml(state.crane)}</div>
          <button class="user-button" id="profile-open" type="button">
            <span class="avatar">${escapeHtml((state.profile.name || "L").slice(0, 1).toUpperCase())}</span>
            <span class="user-details"><strong>${escapeHtml(state.profile.name)}</strong><small>${escapeHtml(state.profile.email || "Local account")}</small></span>
          </button>
        </div>
      </aside>
      <section class="main-area">
        <header class="topbar">
          <div class="topbar-title"><strong>Landscape workspace</strong><span>Thoughtful tools for your AI workflow</span></div>
          <div class="topbar-actions">
            ${latestReply ? '<button class="btn" id="share-toggle" type="button">Share reply</button>' : ""}
            <button class="btn" id="extension-open" type="button">Get VS Code extension ↗</button>
            <button class="btn" id="vscode-open" type="button">Open in VS Code</button>
            <button class="btn" id="theme-toggle" type="button">${state.profile.theme === "Light" ? "☾" : "☀"}</button>
          </div>
        </header>
        <section class="chat-wrap">
          <h1 class="chat-title">${escapeHtml(title)}</h1>
          <div class="messages" id="messages">${history}</div>
          <form class="composer" id="composer">
            <textarea name="body" id="message-input" placeholder="Message your model…" aria-label="Message your model" maxlength="100000"></textarea>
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
    state.provider = event.target.value;
    state.model = state.setup.providers[state.provider][0];
    renderWorkspace();
    document.querySelector("#message-input").focus();
  });
  document.querySelector("#model-select").addEventListener("change", (event) => {
    state.model = event.target.value;
  });
  document.querySelector("#composer").addEventListener("submit", sendMessage);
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
  if (state.modal) bindModal();
}

async function sendMessage(event) {
  event.preventDefault();
  if (state.busy) return;
  const input = document.querySelector("#message-input");
  const body = input.value.trim();
  if (!body) return;
  const account = state.account;
  const taskAtSend = state.task;
  const requestId = state.requestId;
  const isCurrentRequest = () => state.account === account && state.requestId === requestId;
  input.value = "";
  state.busy = true;
  document.querySelector("#send-button").disabled = true;
  try {
    const result = await api.sendMessage({
      account,
      task: taskAtSend,
      provider: state.provider,
      model: state.model,
      body
    });
    const tasks = await api.tasks(account);
    if (!isCurrentRequest()) return;
    state.tasks = tasks;
    if (state.task === taskAtSend) {
      const messages = await api.messages(account, result.task);
      if (!isCurrentRequest() || state.task !== taskAtSend) return;
      state.task = Number(result.task);
      state.messages = messages;
    }
    if (!isCurrentRequest()) return;
    state.busy = false;
    const draft = document.querySelector("#message-input")?.value || "";
    renderWorkspace();
    const currentInput = document.querySelector("#message-input");
    if (currentInput) currentInput.value = draft;
    if (result.error) notify(result.error);
  } catch (error) {
    if (isCurrentRequest()) {
      state.busy = false;
      renderWorkspace();
      notify(error.message);
    }
  }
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
  ["ChatGPT", "OpenAI API", "API key"],
  ["Claude", "Anthropic API", "API key"],
  ["Grok", "xAI API", "API key"],
  ["Gemini", "Google AI API", "API key"],
  ["Copilot", "GitHub Copilot CLI", "Uses your local CLI sign-in"],
  ["Slack", "Slack messaging", "Incoming webhook URL"],
  ["Microsoft Teams", "Teams messaging", "Workflow webhook URL"],
  ["WhatsApp", "WhatsApp Business", "Cloud API credentials"]
];

function renderIntegrations() {
  if (state.modal.editing) return renderIntegrationForm(state.modal.editing);
  return `
    <p class="hint">Connections are encrypted with your operating system’s credential protection and are never sent to Landscape.</p>
    ${integrationNames.map(([name, description, detail]) => {
      const connected = Boolean(state.integrations[name]);
      return `<div class="integration-row">
        <div class="integration-copy">
          <strong>${escapeHtml(name)} <span class="status-pill ${connected ? "connected" : ""}">${connected ? "Connected" : "Not connected"}</span></strong>
          <span>${escapeHtml(description)} · ${escapeHtml(detail)}</span>
        </div>
        <button class="btn" type="button" data-connect="${escapeHtml(name)}">${name === "Copilot" ? "Setup" : connected ? "Manage" : "Connect"}</button>
      </div>`;
    }).join("")}`;
}

function renderIntegrationForm(service) {
  if (service === "Copilot") {
    return `<p class="hint">Landscape runs the GitHub Copilot CLI using your existing local sign-in. Install the CLI, then run <code>copilot login</code> in a terminal.</p>
      <div class="form-actions"><button class="btn" type="button" id="integration-back">Back to integrations</button></div>`;
  }
  const fields = {
    ChatGPT: ["API key"],
    Claude: ["API key"],
    Grok: ["API key"],
    Gemini: ["API key"],
    Slack: ["Incoming webhook URL"],
    "Microsoft Teams": ["Workflow webhook URL"],
    WhatsApp: ["Access token", "Phone number ID", "Recipient with country code", "Graph API version"]
  }[service];
  return `<p class="hint">Credentials are stored locally using your operating system’s credential protection. Existing values are not displayed.</p>
    <form id="integration-form" data-service="${escapeHtml(service)}">
      ${fields.map((field, index) => `<div class="field">
        <label for="integration-${index}">${escapeHtml(field)}</label>
        <input id="integration-${index}" name="value" ${service === "WhatsApp" && index > 0 ? "" : 'type="password"'}
          autocomplete="off" required placeholder="${escapeHtml(field)}">
      </div>`).join("")}
      <div class="form-actions">
        <button class="btn" id="integration-back" type="button">Back</button>
        ${state.integrations[service] ? '<button class="btn btn-danger" id="integration-disconnect" type="button">Disconnect</button>' : ""}
        <button class="btn btn-primary" type="submit">Save connection</button>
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
                  <option ${state.profile.theme === "Dark" ? "selected" : ""}>Dark</option>
                </select></div>
              <div class="field"><label for="instructions">Instructions for your model</label>
                <textarea id="instructions" name="instructions" maxlength="10000" placeholder="Add preferences that should apply to your conversations">${escapeHtml(state.profile.instructions)}</textarea>
                <span class="hint">These instructions are sent to the provider you select.</span></div>
              <div class="form-actions">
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
    const values = [...new FormData(event.currentTarget).getAll("value")];
    const account = state.account;
    const requestId = state.requestId;
    try {
      await api.saveConnection({
        account,
        service: event.currentTarget.dataset.service,
        values
      });
      if (state.account !== account || state.requestId !== requestId) return;
      notify("Connection saved.", "success");
      await openProfile("integrations");
    } catch (error) {
      if (state.account === account && state.requestId === requestId) notify(error.message);
    }
  });
  document.querySelector("#integration-disconnect")?.addEventListener("click", async () => {
    const account = state.account;
    const requestId = state.requestId;
    try {
      await api.disconnect({ account, service: state.modal.editing });
      if (state.account !== account || state.requestId !== requestId) return;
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
  document.querySelector("#sign-out")?.addEventListener("click", () => {
    state.requestId += 1;
    state.busy = false;
    state.account = null;
    state.profile = null;
    state.modal = null;
    state.register = false;
    renderLogin();
  });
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
    renderLogin();
  } catch (error) {
    app.innerHTML = `<section class="auth-layout"><section class="auth-main"><div class="auth-card"><h2>Landscape couldn’t start</h2><p>${escapeHtml(error.message)}</p></div></section></section>`;
  }
}

api.onRuntimeStatus((status) => {
  state.crane = status;
  document.querySelector("#runtime-label")?.replaceChildren(document.createTextNode(status));
});

initialize();
