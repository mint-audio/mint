const { AndroidConfig, withAndroidManifest, withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs");
const path = require("node:path");

/** Lists the widget for the launcher, and the invisible screen behind its buttons. */
function manifest(modResults) {
  const app = AndroidConfig.Manifest.getMainApplicationOrThrow(modResults);
  const put = (kind, name, entry) => {
    app[kind] = [...(app[kind] ?? []).filter(item => item.$["android:name"] !== name), { ...entry, $: { "android:name": name, ...entry.$ } }];
  };
  put("receiver", "expo.modules.audio.MintWidget", {
    $: { "android:exported": "false", "android:label": "Mint" },
    "intent-filter": [{ action: [{ $: { "android:name": "android.appwidget.action.APPWIDGET_UPDATE" } }] }],
    "meta-data": [{ $: { "android:name": "android.appwidget.provider", "android:resource": "@xml/mint_widget" } }],
  });
  put("activity", "expo.modules.audio.MintWidgetButton", {
    $: { "android:exported": "false", "android:theme": "@android:style/Theme.NoDisplay", "android:taskAffinity": "", "android:excludeFromRecents": "true" },
  });
  return modResults;
}

// The home screen widget (see plugins/widget). It shows what the lock screen shows and shares its buttons,
// so it goes after withMintRemote: before it in app.json, because Expo runs the last plugin first. Reapplied on every Android prebuild; fails loudly if Expo Audio 55.0.18 moves.
module.exports = config => withAndroidManifest(withDangerousMod(config, ["android", mod => {
  const audio = require.resolve("expo-audio/package.json", { paths: [mod.modRequest.projectRoot] });
  const main = path.join(path.dirname(audio), "android/src/main"), src = path.join(main, "java/expo/modules/audio");
  function patch(name, before, after) {
    const file = path.join(src, name);
    const source = fs.readFileSync(file, "utf8");
    if (source.includes(after)) return;
    if (source.split(before).length !== 2) throw new Error(`Review Mint widget hook in expo-audio/${name}`);
    fs.writeFileSync(file, source.replace(before, after));
  }
  fs.copyFileSync(path.join(__dirname, "widget/MintWidget.kt"), path.join(src, "MintWidget.kt"));
  fs.cpSync(path.join(__dirname, "widget/res"), path.join(main, "res"), { recursive: true });

  patch("AudioModule.kt", `
    Function("setMintLiked")`, `
    Function("mintWidgetClear") { appContext.reactContext?.let { MintWidget.clear(it) } }
    Function("mintWidgetResume") { MintWidget.takeResume() }
    Function("setMintLiked")`);
  const svc = "service/AudioControlsService.kt";
  patch(svc, `    val notification = buildNotification() ?: return
`, `    currentPlayer?.let {
      expo.modules.audio.MintWidget.show(this, currentMetadata?.title, currentMetadata?.artist, currentArtwork, it.ref.playWhenReady)
    }
    val notification = buildNotification() ?: return
`);
  patch(svc, `  private fun clearSessionInternal() {
`, `  private fun clearSessionInternal() {
    expo.modules.audio.MintWidget.stop(this)
`);
  patch(svc, `  override fun onDestroy() {
    super.onDestroy()
`, `  override fun onDestroy() {
    super.onDestroy()
    expo.modules.audio.MintWidget.stop(this)
`);
  return mod;
}]), mod => {
  mod.modResults = manifest(mod.modResults);
  return mod;
});
module.exports.manifest = manifest;
