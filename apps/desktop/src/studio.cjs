// Runs beside the mix studio, a page of the listener's server: it may tell the app things, and nothing else.
const { contextBridge, ipcRenderer } = require("electron");
contextBridge.exposeInMainWorld("ReactNativeWebView", { postMessage: text => ipcRenderer.sendToHost("told", String(text)) });
