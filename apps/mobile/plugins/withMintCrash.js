const { withDangerousMod, withMainApplication } = require("expo/config-plugins");
const fs = require("node:fs");
const path = require("node:path");

// Records hard crashes (see crash/MintCrash.kt) so services/health.tsx can report them on the next start.
module.exports = config => withMainApplication(withDangerousMod(config, ["android", mod => {
  const dir = path.join(mod.modRequest.platformProjectRoot, "app/src/main/java", ...mod.android.package.split("."));
  fs.mkdirSync(dir, { recursive: true });
  fs.copyFileSync(path.join(__dirname, "crash", "MintCrash.kt"), path.join(dir, "MintCrash.kt"));
  return mod;
}]), mod => {
  const at = "    super.onCreate()\n", hook = "    MintCrash.install(this)\n";
  if (!mod.modResults.contents.includes(hook)) {
    if (!mod.modResults.contents.includes(at)) throw new Error("Review the Mint crash hook in MainApplication");
    // First, so a crash while starting up is caught too.
    mod.modResults.contents = mod.modResults.contents.replace(at, at + hook);
  }
  return mod;
});
