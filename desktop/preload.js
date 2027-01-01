const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("landscape", {
  setup: () => ipcRenderer.invoke("app:setup"),
  login: (name, password) => ipcRenderer.invoke("account:login", { name, password }),
  register: (name, password) => ipcRenderer.invoke("account:register", { name, password }),
  googleLogin: () => ipcRenderer.invoke("account:google"),
  profile: (account) => ipcRenderer.invoke("account:profile", account),
  updateProfile: (data) => ipcRenderer.invoke("account:update-profile", data),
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
