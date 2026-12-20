const { AndroidConfig, withAndroidManifest, withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs");
const path = require("node:path");

/** Names the options Google Cast starts with, and the service that keeps Mint awake while a speaker plays. */
function manifest(modResults) {
  const app = AndroidConfig.Manifest.getMainApplicationOrThrow(modResults);
  const put = (kind, name, entry) => {
    app[kind] = [...(app[kind] ?? []).filter(item => item.$["android:name"] !== name), { $: { "android:name": name, ...entry } }];
  };
  put("meta-data", "com.google.android.gms.cast.framework.OPTIONS_PROVIDER_CLASS_NAME", { "android:value": "expo.modules.audio.MintCastOptions" });
  put("service", "expo.modules.audio.MintCastService", { "android:exported": "false", "android:foregroundServiceType": "mediaPlayback" });
  return modResults;
}

// Google Cast speakers and TVs (see plugins/cast and src/features/devices/cast.ts). In app.json it stands
// before withMintCar, because Expo runs the last plugin first: that one adds the line this builds on, and names its event. Reapplied on every Android prebuild; fails loudly if Expo Audio 55.0.18 moves.
module.exports = config => withAndroidManifest(withDangerousMod(config, ["android", mod => {
  const audio = require.resolve("expo-audio/package.json", { paths: [mod.modRequest.projectRoot] });
  const android = path.join(path.dirname(audio), "android"), src = path.join(android, "src/main/java/expo/modules/audio");
  function patch(file, before, after) {
    const source = fs.readFileSync(file, "utf8");
    if (source.includes(after)) return;
    if (source.split(before).length !== 2) throw new Error(`Review Mint speaker hook in expo-audio/${path.basename(file)}`);
    fs.writeFileSync(file, source.replace(before, after));
  }
  fs.copyFileSync(path.join(__dirname, "cast/MintCast.kt"), path.join(src, "MintCast.kt"));
  patch(path.join(android, "build.gradle"), `  implementation 'androidx.appcompat:appcompat:1.7.1'
`, `  implementation 'androidx.appcompat:appcompat:1.7.1'
  implementation 'com.google.android.gms:play-services-cast-framework:22.0.0'
  implementation 'androidx.mediarouter:mediarouter:1.7.0'
`);
  patch(path.join(src, "AudioModule.kt"), `    Function("mintDevice") { state: String? -> MintDevice.show(context, state) { event -> sendEvent("mintDevice", event) } }
`, `    Function("mintDevice") { state: String? -> MintDevice.show(context, state) { event -> sendEvent("mintDevice", event) } }
    Function("mintCastSearch") { on: Boolean ->
      appContext.reactContext?.let { MintCast.search(it, on) { event -> sendEvent("mintCast", event) } }
    }
    Function("mintCastConnect") { id: String -> MintCast.connect(id) }
    Function("mintCastDisconnect") { -> MintCast.disconnect() }
    Function("mintCastLoad") { song: String -> MintCast.load(song) }
    Function("mintCastPlay") { -> MintCast.play() }
    Function("mintCastPause") { -> MintCast.pause() }
    Function("mintCastSeek") { seconds: Double -> MintCast.seek(seconds) }
    Function("mintCastVolume") { level: Double -> MintCast.volume(level) }
`);
  return mod;
}]), mod => {
  mod.modResults = manifest(mod.modResults);
  return mod;
});
module.exports.manifest = manifest;
