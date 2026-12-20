// `pack.mjs <version>` runs electron-builder. Making the uninstaller normally means running a Windows program, so on Linux it would need
// Wine; the builder can also take it out of the installer by itself, but only does so on a Mac. This asks it to.
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const { build, Platform, Arch } = require("electron-builder");
if (process.platform !== "win32") {
  const { UninstallerReader } = require("app-builder-lib/out/targets/nsis/nsisUtil");
  const { NsisTarget } = require("app-builder-lib/out/targets/nsis/NsisTarget");
  const { WineVmManager } = require("app-builder-lib/out/vm/WineVm");
  const make = NsisTarget.prototype.executeMakensis;
  let uninstaller;
  NsisTarget.prototype.executeMakensis = function (defines, ...rest) {
    if ("BUILD_UNINSTALLER" in defines) uninstaller = defines.UNINSTALLER_OUT_FILE.replace(/^Z:/, "").replaceAll("\\", "/");
    return make.call(this, defines, ...rest);
  };
  WineVmManager.prototype.exec = installer => UninstallerReader.exec(installer, uninstaller);
}
await build({ config: { extraMetadata: { version: process.argv[2] } }, targets: Platform.WINDOWS.createTarget("nsis", Arch.x64), publish: "never" });
