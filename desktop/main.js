const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { app, BrowserWindow, dialog, ipcMain, safeStorage, shell } = require("electron");
const { pathToFileURL } = require("node:url");
const { Store } = require("./store");
const { FIELDS, MODELS, chat, share, validateConnection } = require("./connections");
const { googleLogin, readClient } = require("./oauth");
const { dataDirectory, installBundledCrane } = require("./runtime");
const { updateCrane } = require("./updates");

const TEST_MODE = process.argv.includes("--smoke-test");
const DATA_DIR = TEST_MODE
  ? process.env.LANDSCAPE_SMOKE_TEST_DATA_DIR || path.join(os.tmpdir(), `landscape-electron-smoke-${process.pid}`)
  : dataDirectory();
app.setPath("userData", DATA_DIR);

let store;
let window;
let googleClient;
let runtimeVersion = "Checking Crane installation…";
let craneInstalled = false;

function accountExists(account) {
  if (typeof account !== "string" || !store.profile(account)) throw new Error("Sign in to continue.");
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

function getCredentials(account, service) {
  return readCredentials()[account]?.[service] || [];
}

function setCredentials(account, service, values) {
  const credentials = readCredentials();
  credentials[account] ||= {};
  if (values.length) credentials[account][service] = values;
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
    providers: MODELS,
    crane: runtimeVersion
  }));
  ipcMain.handle("account:login", (_event, data) => {
    requireValues(data, "sign-in request");
    const account = store.password(data.name, data.password);
    return { account, profile: publicProfile(account) };
  });
  ipcMain.handle("account:register", (_event, data) => {
    requireValues(data, "account request");
    const account = store.password(data.name, data.password, true);
    return { account, profile: publicProfile(account) };
  });
  ipcMain.handle("account:google", async () => {
    const info = await googleLogin(googleClient, (url) => shell.openExternal(url));
    const account = store.google(info);
    return { account, profile: publicProfile(account) };
  });
  ipcMain.handle("account:profile", (_event, account) => publicProfile(account));
  ipcMain.handle("account:update-profile", (_event, data) => {
    requireValues(data, "profile");
    accountExists(data.account);
    store.updateProfile(data.account, data.name, data.theme, data.instructions);
    return publicProfile(data.account);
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
  ipcMain.handle("chat:send", async (_event, data) => {
    requireValues(data, "chat request");
    accountExists(data.account);
    if (typeof data.body !== "string" || !data.body.trim() || data.body.length > 100_000) {
      throw new Error("Write a message before sending.");
    }
    if (!MODELS[data.provider]?.includes(data.model)) throw new Error("Choose a supported provider and model.");
    const task = store.append(data.account, data.task ?? null, "user", data.body.trim(), data.provider, data.model);
    const history = store.messages(data.account, task);
    const profile = store.profile(data.account);
    try {
      const answer = await chat(data.account, data.provider, data.model, history, profile.instructions, getCredentials);
      store.append(data.account, task, "assistant", answer || "The provider returned no text.", data.provider, data.model);
      return { task, error: null };
    } catch (error) {
      const message = error instanceof Error ? error.message : "The request failed.";
      store.append(data.account, task, "error", message, data.provider, data.model);
      return { task, error: message };
    }
  });
  ipcMain.handle("connections:list", (_event, account) => {
    accountExists(account);
    const credentials = readCredentials()[account] || {};
    return Object.fromEntries([...Object.keys(MODELS), ...Object.keys(FIELDS)
      .filter((name) => !Object.hasOwn(MODELS, name) && name !== "Copilot")]
      .map((service) => [service, Boolean(credentials[service]?.length)]));
  });
  ipcMain.handle("connections:save", (_event, data) => {
    requireValues(data, "integration");
    accountExists(data.account);
    validateConnection(data.service, data.values);
    if (data.service === "Copilot") throw new Error("Copilot uses the signed-in GitHub Copilot CLI.");
    setCredentials(data.account, data.service, data.values.map((value) => String(value).trim()));
  });
  ipcMain.handle("connections:disconnect", (_event, data) => {
    requireValues(data, "integration");
    accountExists(data.account);
    if (!FIELDS[data.service]) throw new Error("Choose a supported integration.");
    setCredentials(data.account, data.service, []);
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
      extension: "https://marketplace.visualstudio.com/_apis/public/gallery/publishers/agentscript/vsextensions/foxx/latest/vspackage",
      vscode: "vscode:extension/agentscript.foxx"
    };
    if (!Object.hasOwn(links, name)) throw new Error("That link is not available.");
    await shell.openExternal(links[name]);
  });
}

function createWindow() {
  window = new BrowserWindow({
    width: 1360,
    height: 900,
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
  app.quit();
}

app.whenReady().then(async () => {
  fs.mkdirSync(DATA_DIR, { recursive: true });
  store = new Store(TEST_MODE ? ":memory:" : path.join(DATA_DIR, "desktop.sqlite3"));
  const clientPath = process.env.LANDSCAPE_GOOGLE_CLIENT_FILE
    || path.join(process.resourcesPath, "google-client.json");
  googleClient = readClient(clientPath);
  registerHandlers();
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
  if (TEST_MODE) process.exitCode = 1;
  else if (app.isReady()) dialog.showErrorBox("Landscape couldn’t start", error.message);
  app.quit();
});

app.on("window-all-closed", () => app.quit());
