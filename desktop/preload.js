const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("landscape", {
  workspace: (name,data) => {
    const allowed = ["projects","details","save","archive","duplicate","delete","attach","detach","activity","run","cancel","workflow","report","export","move","chats","agentExport","agentImport","agentArchive","agentRevisions","agentDelete","schedule","workflowRemove","projectExport","branch","accountExport","permissions","setPermission","approvals","decision","notes","noteSave","noteRemove","contexts","workflowEdit","workflowVersions","steps","monitors","monitor","edits","proposeEdit","reviewEdit","workflowCreate","workflowImport","workflowExport","workflowCopy","exportPatch","mode","setMode","summary","preferences","retention","clearHistory","teams","teamCreate","teamInvite","teamMember","teamDetails","teamShare","attachments","attachDocument","removeAttachment","schedules"];
    if (!allowed.includes(name)) throw new Error("Unknown workspace command.");
    return ipcRenderer.invoke("workspace:" + name,data);
  },
  onWorkspaceChange: callback => ipcRenderer.on("workspace:changed", (_event,status) => callback(status)),
  privateChat: data => ipcRenderer.invoke("chat:private",data),
  endPrivate: data => ipcRenderer.invoke("chat:end-private",data),
  cancelChat: data => ipcRenderer.invoke("chat:cancel",data),
  onChatStarted: callback => ipcRenderer.on("chat:started",(_event,data) => callback(data)),
  defaultModel: data => ipcRenderer.invoke("models:default",data),
  github: data=>ipcRenderer.invoke("github:project",data),
  models: account => ipcRenderer.invoke("models:list",account),
  setup: () => ipcRenderer.invoke("app:setup"),
  login: (name, password) => ipcRenderer.invoke("account:login", { name, password }),
  register: (name, password) => ipcRenderer.invoke("account:register", { name, password }),
  restore: () => ipcRenderer.invoke("account:restore"),
  logout: () => ipcRenderer.invoke("account:logout"),
  onExpired: callback => ipcRenderer.on("account:expired", () => callback()),
  googleLogin: () => ipcRenderer.invoke("account:google"),
  profile: (account) => ipcRenderer.invoke("account:profile", account),
  updateProfile: (data) => ipcRenderer.invoke("account:update-profile", data),
  agents: account => ipcRenderer.invoke("agents:list", account),
  saveAgent: data => ipcRenderer.invoke("agents:save", data),
  tasks: (account) => ipcRenderer.invoke("tasks:list", account),
  messages: (account, task) => ipcRenderer.invoke("tasks:messages", { account, task }),
  sendMessage: (data) => ipcRenderer.invoke("chat:send", data),
  connections: (account) => ipcRenderer.invoke("connections:list", account),
  saveConnection: (data) => ipcRenderer.invoke("connections:save", data),
  disconnect: (data) => ipcRenderer.invoke("connections:disconnect", data),
  shareReply: (data) => ipcRenderer.invoke("connections:share-reply", data),
  openLink: (name) => ipcRenderer.invoke("app:open-link", name),
  onRuntimeStatus: (callback) => {
    const listener = (_event, status) => callback(status);
    ipcRenderer.on("app:runtime-status", listener);
    return () => ipcRenderer.removeListener("app:runtime-status", listener);
  }
});
