// What the page may ask of this computer. It is the only way out of the page.
const { contextBridge, ipcRenderer } = require("electron");

const begin = ipcRenderer.sendSync("start");
const hear = channel => listen => {
  const call = (_event, value) => listen(value);
  ipcRenderer.on(channel, call);
  return () => ipcRenderer.removeListener(channel, call);
};
const now = (name, ...args) => {
  const { value, error } = ipcRenderer.sendSync("files-now", name, ...args);
  if (error) throw new Error(error);
  return value;
};
contextBridge.exposeInMainWorld("mintDesktop", {
  ...begin,
  saveRecords: changes => ipcRenderer.send("records", changes),
  secret: (name, value) => ipcRenderer.invoke("secret", name, value),
  fileNow: now,
  file: (name, ...args) => ipcRenderer.invoke("files", name, ...args),
  saveAs: (uri, name) => ipcRenderer.invoke("save-as", uri, name),
  player: state => ipcRenderer.send("player", state),
  change: settings => ipcRenderer.send("settings", settings),
  window: what => ipcRenderer.send("window", what),
  update: server => ipcRenderer.invoke("update", server),
  onCommand: hear("command"), onLink: hear("link"), onSmall: hear("small"),
});
