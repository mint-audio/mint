const path = require("node:path");
const { getDefaultConfig } = require("expo/metro-config");

const config = getDefaultConfig(__dirname);
// Share the web's pure modules (DJ engine, catalog API, import pipeline), not its React instance or bundle.
config.watchFolders.push(path.resolve(__dirname, "../web/src/lib"), path.resolve(__dirname, "../web/src/browser"), path.resolve(__dirname, "../web/public/looks"), path.resolve(__dirname, "../../packages"));
config.resolver.nodeModulesPaths = [path.resolve(__dirname, "node_modules")];
config.resolver.extraNodeModules = { "@mint/client": path.resolve(__dirname, "../../packages/client"), zod: path.resolve(__dirname, "node_modules/zod") };

// In the browser, which is the preview (`npm run web`) and the Windows app (apps/desktop), these stand in for
// native storage, files and sharing. Native bundles never resolve them.
const webShims = {
  "expo-secure-store": "secure-store.ts",
  "expo-sqlite": "sqlite.ts",
  "expo-haptics": "haptics.ts",
  "expo-file-system": "files.ts",
  "expo-file-system/legacy": "files-legacy.ts",
  "expo-sharing": "sharing.ts",
  "react-native-webview": "webview.tsx",
};
const resolve = config.resolver.resolveRequest;
config.resolver.resolveRequest = (context, name, platform) => {
  if (platform === "web" && webShims[name] && !context.originModulePath.includes("node_modules")) {
    return { type: "sourceFile", filePath: path.resolve(__dirname, "scripts/web", webShims[name]) };
  }
  return (resolve ?? context.resolveRequest)(context, name, platform);
};
module.exports = config;
