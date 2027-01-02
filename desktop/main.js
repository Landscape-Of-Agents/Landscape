const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { app, BrowserWindow, Notification, screen, dialog, ipcMain, safeStorage, shell } = require("electron");
const { pathToFileURL } = require("node:url");
const { Store } = require("./store");
const { discoverModels, FIELDS, MODELS, chat, share } = require("./connections");
const { googleLogin, readClient, geminiCredentials } = require("./oauth");
const { dataDirectory, installBundledCrane } = require("./runtime");
const { updateCrane } = require("./updates");

const TEST_MODE = process.argv.includes("--smoke-test");
const DATA_DIR = TEST_MODE
  ? process.env.LANDSCAPE_SMOKE_TEST_DATA_DIR || path.join(os.tmpdir(), `landscape-electron-smoke-${process.pid}`)
  : dataDirectory();
app.setPath("userData", DATA_DIR);

let store;
let workspace;
const chatRequests = new Map();
function cancelWork() {
  workspace?.cancelAll();
  for (const controller of chatRequests.values()) controller.abort();
}
let window;
let googleClient;
let runtimeVersion = "Checking Crane installation…";
let craneInstalled = false;

const sessionFile = path.join(DATA_DIR, "session.token");
let sessionToken;
let expiryTimer;

function startSession(account) {
  cancelWork();
  sessionToken = store.startSession(account);
  if (!TEST_MODE) {
    const temporary = sessionFile + "." + process.pid + ".tmp";
    fs.writeFileSync(temporary, sessionToken, { mode: 0o600 });
    fs.renameSync(temporary, sessionFile);
  }
  watchExpiry();
  return { account, profile: publicProfile(account) };
}

function watchExpiry() {
  clearTimeout(expiryTimer);
  const session = store.session(sessionToken);
  if (session) expiryTimer = setTimeout(() => { cancelWork(); window?.webContents.send("account:expired"); }, Math.max(1, session.expires - Date.now()));
}

function accountExists(account) {
  if (typeof account !== "string" || store.session(sessionToken)?.account !== account) throw new Error("Sign in to continue.");
}

function publicProfile(account) {
  accountExists(account);
  const profile = store.profile(account);
  return {
    id: profile.id,
    name: profile.name,
    email: profile.email,
    theme: profile.theme,
    instructions: profile.instructions
  };
}

function credentialFile() {
  return path.join(DATA_DIR, "connections.enc");
}

function readCredentials() {
  const filename = credentialFile();
  if (!fs.existsSync(filename)) return {};
  if (!safeStorage.isEncryptionAvailable()) {
    throw new Error("Unlock your system credential store to access saved integrations.");
  }
  const encrypted = fs.readFileSync(filename, "utf8");
  return JSON.parse(safeStorage.decryptString(Buffer.from(encrypted, "base64")));
}

function writeCredentials(data) {
  if (!safeStorage.isEncryptionAvailable()) {
    throw new Error("The system credential store is unavailable. Unlock it and try again.");
  }
  const encrypted = safeStorage.encryptString(JSON.stringify(data)).toString("base64");
  const filename = credentialFile();
  const temporary = `${filename}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, encrypted, { mode: 0o600 });
  fs.renameSync(temporary, filename);
}

function verifiedConnection(account, service, credentials) {
  const entry = credentials[account]?.[service];
  if(service==="GitHub" && entry?.key && entry.email===store.profile(account)?.email)return entry;
  if (["ChatGPT","Claude","Ollama"].includes(service) && entry?.models?.length && (entry.key || service === "Ollama")) return entry;
  const email = store.profile(account)?.email;
  return service === "Gemini" && email && entry?.email?.toLowerCase() === email.toLowerCase() && entry.refreshToken ? entry : null;
}

async function getCredentials(account, service) {
  accountExists(account);
  const entry = verifiedConnection(account, service, readCredentials());
  if (!entry) throw new Error(`A verified ${service} connection is required. Open Integrations in your profile.`);
  return service === "Gemini" ? geminiCredentials(googleClient, entry) : [entry.key];
}

function modelCatalog(account) {
  const catalog = {...MODELS};
  const credentials = readCredentials();
  for (const service of ["ChatGPT","Claude","Ollama"]) {
    const entry = verifiedConnection(account,service,credentials);
    if (entry) catalog[service] = entry.models;
  }
  return catalog;
}

function setCredentials(account, service, values) {
  const credentials = readCredentials();
  credentials[account] ||= {};
  if (values) credentials[account][service] = values;
  else delete credentials[account][service];
  if (Object.keys(credentials[account]).length === 0) delete credentials[account];
  writeCredentials(credentials);
}

function requireValues(value, description) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`Invalid ${description}.`);
  }
}

function registerHandlers() {
  ipcMain.handle("app:setup", () => ({
    googleAvailable: Boolean(googleClient),
    isolatedEditPlatform:process.platform === "linux",
    providers: MODELS,
    crane: runtimeVersion
  }));
  ipcMain.handle("models:default",(_event,d)=>{
    accountExists(d.account);
    if(d.project)store.projects.get(d.account,d.project);
    if(d.save) {
      if(!modelCatalog(d.account)[d.provider]?.includes(d.model))throw new Error("Select an available provider model.");
      if(d.project)store.db.prepare("INSERT OR REPLACE INTO project_model VALUES(?,?,?)").run(d.project,d.provider,d.model);
      else store.db.prepare("INSERT INTO account_preferences(account,provider,model) VALUES(?,?,?) ON CONFLICT(account) DO UPDATE SET provider=excluded.provider,model=excluded.model").run(d.account,d.provider,d.model);
    }
    const project=d.project && store.db.prepare("SELECT provider,model FROM project_model WHERE project=?").get(d.project);
    return project || store.db.prepare("SELECT provider,model FROM account_preferences WHERE account=?").get(d.account) || null;
  });
  ipcMain.handle("models:list", (_event, account) => {
    accountExists(account);
    return modelCatalog(account);
  });
  ipcMain.handle("account:restore", () => {
    const session = store.session(sessionToken);
    return session ? { account: session.account, profile: publicProfile(session.account) } : null;
  });
  ipcMain.handle("account:logout", () => {
    cancelWork();
    store.endSession();
    sessionToken = null;
    clearTimeout(expiryTimer);
    fs.rmSync(sessionFile, { force: true });
  });
  ipcMain.handle("account:login", (_event, data) => {
    requireValues(data, "sign-in request");
    const account = store.password(data.name, data.password);
    return startSession(account);
  });
  ipcMain.handle("account:register", (_event, data) => {
    requireValues(data, "account request");
    const account = store.password(data.name, data.password, true);
    return startSession(account);
  });
  ipcMain.handle("account:google", async () => {
    const info = await googleLogin(googleClient, (url) => shell.openExternal(url));
    const account = store.google(info);
    return startSession(account);
  });
  ipcMain.handle("account:profile", (_event, account) => publicProfile(account));
  ipcMain.handle("account:update-profile", (_event, data) => {
    requireValues(data, "profile");
    accountExists(data.account);
    store.updateProfile(data.account, data.name, data.theme, data.instructions);
    return publicProfile(data.account);
  });
  ipcMain.handle("agents:list", (_event, account) => {
    accountExists(account);
    return store.agents(account);
  });
  ipcMain.handle("agents:save", (_event, data) => {
    accountExists(data.account);
    if (!data.name?.trim() || !data.instructions?.trim() || !modelCatalog(data.account)[data.provider]?.includes(data.model)) throw new Error("Enter a name, instructions and model.");
    store.saveAgent(data);
  });
  ipcMain.handle("tasks:list", (_event, account) => {
    accountExists(account);
    return store.recent(account);
  });
  ipcMain.handle("tasks:messages", (_event, data) => {
    requireValues(data, "task request");
    accountExists(data.account);
    return store.messages(data.account, data.task);
  });
  ipcMain.handle("chat:private",async (_event,d) => {
    accountExists(d.account);
    if (!/^[a-f0-9-]{36}$/.test(d.id) || !modelCatalog(d.account)[d.provider]?.includes(d.model)) throw new Error("Select a configured model.");
    if (!Array.isArray(d.history) || d.history.length > 100 || !d.history.length ||
      d.history.some(m=>!["user","assistant"].includes(m.role) || typeof m.body !== "string") ||
      d.history.reduce((total,m)=>total+m.body.length,0)>100000) throw new Error("Start a new temporary conversation.");
    const key = "private-" + d.account + "-" + d.id;
    if (chatRequests.size >= 4 || chatRequests.has(key)) throw new Error("A request is in progress. Try again shortly.");
    const token = sessionToken;
    const controller = new AbortController();
    chatRequests.set(key,controller);
    try {
      const answer = await chat(d.account,d.provider,d.model,d.history,"",getCredentials,DATA_DIR,controller.signal,modelCatalog(d.account));
      accountExists(d.account);
      if (sessionToken !== token || controller.signal.aborted) throw new Error("Conversation closed.");
      if (!answer?.trim()) throw new Error("The provider returned no text.");
      return answer;
    } finally {chatRequests.delete(key);}
  });
  ipcMain.handle("chat:end-private",(_event,d) => {
    accountExists(d.account);
    chatRequests.get("private-"+d.account+"-"+d.id)?.abort();
  });
  ipcMain.handle("chat:cancel", (_event,data) => {
    accountExists(data.account);
    if (store.db.prepare("SELECT id FROM task WHERE account=? AND id=?").get(data.account,data.task)) chatRequests.get(data.task)?.abort();
  });
  ipcMain.handle("chat:send", async (event, data) => {
    requireValues(data, "chat request");
    accountExists(data.account);
    if (typeof data.body !== "string" || !data.body.trim() || data.body.length > 100_000) {
      throw new Error("Write a message before sending.");
    }
    if (!modelCatalog(data.account)[data.provider]?.includes(data.model)) throw new Error("Choose a supported provider and model.");
    if (chatRequests.size >= 4) throw new Error("Four chats are in progress. Wait for a reply or cancel one in Activity.");
    if (data.task && chatRequests.has(data.task)) throw new Error("This conversation already has a reply in progress.");
    if(data.retry) {
      const prior=store.db.prepare("SELECT status FROM chat_run WHERE account=? AND task=? ORDER BY id DESC LIMIT 1").get(data.account,data.task);
      const last=store.messages(data.account,data.task).findLast(m=>m.role==="user");
      if(!prior || !["Failed","Cancelled","Interrupted"].includes(prior.status) || last?.body!==data.body)throw new Error("This request can no longer be retried.");
    }
    const tokenAtStart = sessionToken;
    const {task,run} = store.db.transaction(() => {
      const id = data.retry ? data.task : store.append(data.account, data.task ?? null, "user", data.body.trim(), data.provider, data.model);
      if (data.task == null && data.project) workspace.projects.attachTask(data.account,data.project,id);
      if (data.task == null && data.agent) {
        const agent = store.agents(data.account).find(item => item.id === data.agent);
        if (!agent || agent.archived) throw new Error("Agent is unavailable.");
        store.db.prepare("INSERT INTO task_assignee(task,agent) VALUES(?,?)").run(id,agent.id);
        store.db.prepare("INSERT INTO task_agent VALUES(?,?)").run(id, agent.instructions);
      }
      const run = store.db.prepare("INSERT INTO chat_run(account,task,provider,model,status) VALUES(?,?,?,?,?)")
        .run(data.account,id,data.provider,data.model,"Running").lastInsertRowid;
      return {task:id,run};
    })();
    const history = store.messages(data.account, task);
    const profile = store.profile(data.account);
    const controller = new AbortController();
    chatRequests.set(task,controller);
    event.sender.send("chat:started",{task,clientId:data.clientId});
    try {
      const projectContext = workspace.projects.contextDetails(data.account,task);
      const agentInstructions = store.db.prepare("SELECT instructions FROM task_agent WHERE task=?").get(task)?.instructions;
      const selectedMemories = store.memory.selectDetailed(data.account,task,data.body);
      const sources = [
        ...(profile.instructions ? [{kind:"instruction",label:"Personal instructions",content:profile.instructions}] : []),
        ...projectContext.sources,
        ...(agentInstructions ? [{kind:"instruction",label:"Agent instructions",content:agentInstructions}] : []),
        ...selectedMemories
      ];
      const instructions = [profile.instructions,projectContext.text,agentInstructions,
        selectedMemories.map(note=>note.content).join("\n\n")].filter(Boolean).join("\n");
      const messages = [];
      let size = 0;
      for (const item of history.slice().reverse()) {
        if (!["user","assistant"].includes(item.role)) continue;
        if (size + item.body.length > 120000) break;
        size += item.body.length;
        messages.push(item);
      }
      messages.reverse();
      store.db.prepare("INSERT INTO request_context(run,instructions,message_ids,sources) VALUES(?,?,?,?)")
        .run(run,instructions,JSON.stringify(messages.map(m=>m.id)),JSON.stringify(sources));
      const answer = await chat(data.account,data.provider,data.model,messages,instructions,getCredentials,DATA_DIR,controller.signal,modelCatalog(data.account),(input,output)=>{
        if ([input,output].every(value=>Number.isSafeInteger(value) && value>=0))
          store.db.prepare("INSERT OR REPLACE INTO run_usage VALUES(?,?,?)").run(run,input,output);
      });
      accountExists(data.account);
      if (sessionToken !== tokenAtStart) throw new Error("Sign-in changed.");
      controller.signal.throwIfAborted();
      if (!answer?.trim()) throw new Error("The provider returned no text. Check the model and retry.");
      store.db.transaction(() => {
        store.append(data.account,task,"assistant",answer,data.provider,data.model);
        store.db.prepare("UPDATE chat_run SET status='Completed' WHERE id=?").run(run);
      })();
      return { task, error: null };
    } catch (error) {
      const message = error instanceof Error ? error.message : "The request failed.";
      const status = controller.signal.aborted ? "Cancelled" : "Failed";
      store.db.transaction(() => {
        store.append(data.account,task,"error",status === "Cancelled" ? "Request cancelled." : message,data.provider,data.model);
        store.db.prepare("UPDATE chat_run SET status=? WHERE id=?").run(status,run);
      })();
      return { task, error: message };
    } finally {
      chatRequests.delete(task);
      if (store.session(sessionToken)?.account === data.account) window?.webContents.send("workspace:changed","updated");
    }
  });
  ipcMain.handle("github:project",async (_event,d)=>{
    accountExists(d.account);
    store.projects.get(d.account,d.id);
    const token=sessionToken;
    const list=()=>store.db.prepare("SELECT name FROM project_repo WHERE project=? ORDER BY name").all(d.id);
    if(d.action==="list")return list();
    const github=require("./github");
    const name=github.repoName(d.name);
    if(d.action==="remove"){
      store.db.prepare("DELETE FROM project_repo WHERE project=? AND name=?").run(d.id,name);
      return;
    }
    const grant=verifiedConnection(d.account,"GitHub",readCredentials());
    if(!grant)throw new Error("Connect GitHub in Connections first.");
    const attached=list().some(r=>r.name.toLowerCase()===name.toLowerCase());
    if(d.action!=="attach" && (!attached || d.action!=="pulls"))throw new Error("Repository unavailable.");
    const result=d.action==="attach"?await github.repoAccess(grant.key,name):await github.pullPage(grant.key,name,d.number,d.page);
    accountExists(d.account);store.projects.get(d.account,d.id);
    if(token!==sessionToken || verifiedConnection(d.account,"GitHub",readCredentials())?.key!==grant.key)throw new Error("Authorization changed.");
    if(d.action==="attach")store.db.prepare("INSERT OR IGNORE INTO project_repo VALUES(?,?)").run(d.id,result);
    else if(list().some(r=>r.name.toLowerCase()===name.toLowerCase()))return result;
  });
  ipcMain.handle("connections:list", (_event, account) => {
    accountExists(account);
    const credentials = readCredentials();
    return Object.fromEntries(["GitHub",...Object.keys(MODELS), ...Object.keys(FIELDS)
      .filter((name) => !Object.hasOwn(MODELS, name) && name !== "Copilot")]
      .map((service) => [service, Boolean(verifiedConnection(account, service, credentials))]));
  });
  ipcMain.handle("connections:save", async (_event, data) => {
    requireValues(data, "integration");
    accountExists(data.account);
    const profile = publicProfile(data.account);
    if(data.service==="GitHub"){
      const token=sessionToken;
      await require("./github").verifyEmail(data.key,profile.email);
      accountExists(data.account);
      if(token!==sessionToken)throw new Error("Session changed.");
      setCredentials(data.account,"GitHub",{email:profile.email,key:data.key,checked:new Date().toISOString()});
      return;
    }
    if (["ChatGPT","Claude","Ollama"].includes(data.service)) {
      const token = sessionToken;
      const key = typeof data.key === "string" ? data.key.trim() : "";
      if (data.service !== "Ollama" && (!key || key.length > 4096)) throw new Error("Enter a valid provider API key.");
      const models = await discoverModels(data.service,key);
      accountExists(data.account);
      if (sessionToken !== token) throw new Error("Sign-in changed.");
      setCredentials(data.account,data.service,{key,models,checked:new Date().toISOString()});
      return;
    }
    if (data.service !== "Gemini") throw new Error("Verified browser authorization is unavailable for this provider.");
    if (!profile.email || !profile.id.startsWith("google:")) throw new Error("Sign in to Landscape with Google to connect Gemini.");
    const currentToken = sessionToken;
    const connection = await googleLogin(googleClient, url => shell.openExternal(url), profile);
    accountExists(data.account);
    if (currentToken !== sessionToken) throw new Error("Your sign-in changed. Connect again.");
    setCredentials(data.account, data.service, connection);
  });
  ipcMain.handle("connections:disconnect", (_event, data) => {
    requireValues(data, "integration");
    accountExists(data.account);
    if (!Object.hasOwn(FIELDS,data.service) && !["GitHub","Ollama"].includes(data.service)) throw new Error("Choose a supported integration.");
    setCredentials(data.account, data.service, null);
  });
  ipcMain.handle("connections:share-reply", async (_event, data) => {
    requireValues(data, "share request");
    accountExists(data.account);
    const history = store.messages(data.account, data.task);
    const answer = [...history].reverse().find((message) => message.role === "assistant");
    if (!answer) throw new Error("There is no reply to share yet.");
    await share(data.account, data.service, answer.body, getCredentials);
  });
  ipcMain.handle("app:open-link", async (_event, name) => {
    const links = {
      ChatGPT: "https://platform.openai.com/api-keys", Claude: "https://console.anthropic.com/settings/keys",
      Gemini: "https://aistudio.google.com/apikey", Grok: "https://console.x.ai/",
      Copilot: "https://github.com/settings/personal-access-tokens/new", Slack: "https://api.slack.com/apps",
      "Microsoft Teams": "https://teams.microsoft.com/", WhatsApp: "https://developers.facebook.com/apps/",
      extension: "https://marketplace.visualstudio.com/_apis/public/gallery/publishers/agentscript/vsextensions/foxx/latest/vspackage",
      vscode: "vscode:extension/agentscript.foxx"
    };
    if (!Object.hasOwn(links, name)) throw new Error("That link is not available.");
    await shell.openExternal(links[name]);
  });
}

function createWindow() {
  const layoutFile = path.join(DATA_DIR,"window.json");
  let bounds = {width:1360,height:900};
  if (!TEST_MODE && fs.existsSync(layoutFile)) {
    try {
      const saved = JSON.parse(fs.readFileSync(layoutFile,"utf8"));
      if (["x","y","width","height"].every(k => Number.isSafeInteger(saved[k])) && saved.width >= 850 && saved.height >= 620) {
        const area = screen.getDisplayMatching(saved).workArea;
        if (saved.x < area.x+area.width && saved.x+saved.width > area.x && saved.y >= area.y && saved.y < area.y+area.height-40) {
          bounds = {x:saved.x,y:saved.y,width:Math.min(saved.width,area.width),height:Math.min(saved.height,area.height)};
        }
      }
    } catch { /* Use the default window when saved layout cannot be restored. */ }
  }
  window = new BrowserWindow({
    icon: path.join(__dirname, "logo.png"),
    ...bounds,
    minWidth: 850,
    minHeight: 620,
    title: "Landscape",
    backgroundColor: "#f5f7fb",
    show: !TEST_MODE,
    autoHideMenuBar: true,
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true
    }
  });
  if (!TEST_MODE) window.on("close",() => {
    try {fs.writeFileSync(layoutFile,JSON.stringify(window.getNormalBounds()),{mode:0o600});} catch { /* Layout storage is optional. */ }
  });
  window.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
  const rendererUrl = pathToFileURL(path.join(__dirname, "index.html")).href;
  window.webContents.on("will-navigate", (event, url) => {
    if (url !== rendererUrl) event.preventDefault();
  });
  const loaded = window.loadFile(path.join(__dirname, "index.html"));
  if (!TEST_MODE) window.show();
  return loaded;
}

async function runSmokeTest() {
  const ready = await window.webContents.executeJavaScript(`new Promise((resolve) => {
    const mounted = () => Boolean(document.querySelector("#auth-form"));
    if (mounted()) return resolve(true);
    const observer = new MutationObserver(() => {
      if (mounted()) {
        observer.disconnect();
        resolve(true);
      }
    });
    observer.observe(document.querySelector("#app"), { childList: true, subtree: true });
    setTimeout(() => {
      observer.disconnect();
      resolve(false);
    }, 10000);
  })`);
  if (!ready) throw new Error("Electron did not render the account screen.");
  const workspace = await window.webContents.executeJavaScript(`new Promise((resolve) => {
    const form = document.querySelector("#auth-form");
    form.elements.namedItem("name").value = "smoke";
    form.elements.namedItem("password").value = "a one-time smoke password";
    form.requestSubmit();
    const mounted = () => {
      const send = document.querySelector("#send-button");
      return Boolean(document.querySelector(".workspace") && send && !send.disabled
        && document.querySelector("#message-input"));
    };
    if (mounted()) return resolve(true);
    const observer = new MutationObserver(() => {
      if (mounted()) {
        observer.disconnect();
        resolve(true);
      }
    });
    observer.observe(document.querySelector("#app"), { childList: true, subtree: true });
    setTimeout(() => {
      observer.disconnect();
      resolve(false);
    }, 10000);
  })`);
  if (!workspace) throw new Error("Electron could not sign in and render the workspace.");
  const profile = await window.webContents.executeJavaScript(`new Promise((resolve) => {
    document.querySelector("#theme-toggle").click();
    const changed = () => document.documentElement.dataset.theme === "dark";
    if (changed()) return resolve(true);
    const observer = new MutationObserver(() => {
      if (changed()) {
        observer.disconnect();
        resolve(true);
      }
    });
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    setTimeout(() => {
      observer.disconnect();
      resolve(false);
    }, 10000);
  })`);
  if (!profile) throw new Error("Electron theme preference did not update.");
  for (let attempt = 0; attempt < 100 && store.profile("local:smoke").theme !== "Dark"; attempt += 1) {
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  if (store.profile("local:smoke").theme !== "Dark") throw new Error("Electron did not persist the theme preference.");
  await window.webContents.executeJavaScript(`document.querySelector("#profile-open").click()`);
  const profileOpened = await window.webContents.executeJavaScript(`new Promise((resolve) => {
    const mounted = () => Boolean(document.querySelector("#profile-form"));
    if (mounted()) return resolve(true);
    const observer = new MutationObserver(() => {
      if (mounted()) {
        observer.disconnect();
        resolve(true);
      }
    });
    observer.observe(document.querySelector("#app"), { childList: true, subtree: true });
    setTimeout(() => {
      observer.disconnect();
      resolve(false);
    }, 10000);
  })`);
  if (!profileOpened) throw new Error("Electron could not open the profile screen.");
  await window.webContents.executeJavaScript(`(async () => {
    const until = async predicate => {
      for (let i = 0; i < 100; i++) { if (predicate()) return; await new Promise(resolve=>setTimeout(resolve,30)); }
      throw new Error("Workspace smoke test timed out waiting for " + predicate.toString());
    };
    document.querySelector("#modal-close").click();
    document.querySelector("#projects-open").click();
    const button = label => [...document.querySelectorAll("dialog[open] button")].find(b => b.textContent === label);
    await until(() => button("Create project"));
    button("Create project").click();
    const form = document.querySelector(".project-form");
    form.elements.name.value = "Smoke workspace";
    form.elements.instructions.value = "Explain the evidence.";
    form.requestSubmit();
    await until(() => button("Start project task"));
    button("Start project task").click();
    await until(() => document.querySelector(".project-context")?.textContent.includes("Explain the evidence."));
    document.querySelector("#attach-project-document").click();
    await until(() => document.querySelector("dialog[open]")?.textContent.includes("Connect a project folder"));
    document.querySelector("dialog[open]").close();
    await until(() => !document.querySelector("dialog[open]"));
    document.querySelector("#find-command").click();
    await until(() => document.querySelector('input[aria-label="Search commands and tasks"]'));
    document.querySelector("dialog[open]").close();
    await until(() => !document.querySelector("dialog[open]"));
    document.querySelector("#activity-open").click();
    await until(() => document.querySelector('dialog[open] select[aria-label="Event type"]'));
    document.querySelector("dialog[open]").close();
    await until(() => !document.querySelector("dialog[open]"));
    document.querySelector("#memory-open").click();
    await until(() => button("Add memory"));
    button("Add memory").click();
    await until(() => document.querySelector('dialog input[name="title"]'));
    const memoryForm = document.querySelector("dialog form");
    memoryForm.elements.title.value = "Release process";
    memoryForm.elements.body.value = "Review the tests.";
    memoryForm.requestSubmit();
    await until(() => document.querySelector("dialog[open] summary")?.textContent.includes("Release process"));
    document.querySelector("dialog[open]").close();
    await until(() => !document.querySelector("dialog[open]"));
    document.querySelector("#approvals-open").click();
    await until(() => document.querySelector("dialog[open]")?.textContent.includes("Project tool requests"));
  })()`);
  app.quit();
}

app.whenReady().then(async () => {
  if (!app.requestSingleInstanceLock()) return app.quit();
  fs.mkdirSync(DATA_DIR, { recursive: true });
  store = new Store(TEST_MODE ? ":memory:" : path.join(DATA_DIR, "desktop.sqlite3"));
  const clientPath = process.env.LANDSCAPE_GOOGLE_CLIENT_FILE
    || path.join(app.isPackaged ? process.resourcesPath : __dirname, "google-client.json");
  googleClient = readClient(clientPath);
  if (!TEST_MODE && fs.existsSync(sessionFile)) sessionToken = fs.readFileSync(sessionFile, "utf8");
  store.db.prepare("UPDATE chat_run SET status='Interrupted' WHERE status='Running'").run();
  watchExpiry();
  workspace = require("./workspace").registerWorkspace({
    store, ipcMain, dialog, parent: () => window, crane: path.join(DATA_DIR,"bin",process.platform === "win32" ? "crane.exe" : "crane"),
    cancelTaskChat(account,task) {
      if(store.db.prepare("SELECT id FROM task WHERE account=? AND id=?").get(account,task))chatRequests.get(Number(task))?.abort();
    },
    notify(account,status) {
      if (store.session(sessionToken)?.account === account) {
        window?.webContents.send("workspace:changed",status);
        if (!TEST_MODE && window && !window.isFocused() && Notification.isSupported()) {
          new Notification({title:"Landscape",body:"Project assessment " + status.toLowerCase() + "."}).show();
        }
      }
    },
    authorize(account) {
      accountExists(account);
      const token = sessionToken;
      return () => {
        accountExists(account);
        if (sessionToken !== token) throw new Error("Sign-in changed.");
      };
    }
  });
  registerHandlers();
  if (!TEST_MODE) {
    const scheduleTimer = setInterval(() => {
      workspace.tick(store.session(sessionToken)?.account).catch(() => {
        window?.webContents.send("workspace:changed","schedule unavailable");
      });
    },30000);
    scheduleTimer.unref();
    app.once("before-quit",() => {clearInterval(scheduleTimer);cancelWork();});
  }
  if (!TEST_MODE) {
    try {
      runtimeVersion = `Crane ${await installBundledCrane(process.resourcesPath, DATA_DIR)} · checking for updates`;
      craneInstalled = true;
    } catch (error) {
      runtimeVersion = error.message;
    }
  } else {
    store.password("smoke", "a one-time smoke password", true);
    store.append("local:smoke", null, "user", "Smoke test", "ChatGPT", MODELS.ChatGPT[0]);
  }
  await createWindow();
  if (TEST_MODE) {
    await runSmokeTest();
  } else if (craneInstalled) {
    const installedVersion = runtimeVersion.replace(/^Crane /, "").split(" ·")[0];
    updateCrane(installedVersion, DATA_DIR)
      .then((version) => {
        runtimeVersion = `Crane ${version} · up to date`;
        window?.webContents.send("app:runtime-status", runtimeVersion);
      })
      .catch(() => {
        runtimeVersion = `${runtimeVersion.split(" ·")[0]} · update check unavailable`;
        window?.webContents.send("app:runtime-status", runtimeVersion);
      });
  }
}).catch((error) => {
  console.error("Landscape startup failed:", error);
  if (TEST_MODE) return app.exit(1);
  else if (app.isReady()) dialog.showErrorBox("Landscape couldn’t start", error.message);
  app.quit();
});

app.on("window-all-closed", () => app.quit());
