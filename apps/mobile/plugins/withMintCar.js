const { AndroidConfig, withAndroidManifest, withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs");
const path = require("node:path");

const SERVICE = "expo.modules.audio.service.MintCarService";
const DEVICE = "expo.modules.audio.service.MintDeviceService";
const ART = "expo.modules.audio.service.MintCarArt";
const PLAY = "expo.modules.audio.service.MintPlayButton";

/** Declares the services: the lock screen for another device, private to Mint, and the car. Exported because the car is another app; the service checks who asks. */
function manifest(modResults, packageName) {
  const app = AndroidConfig.Manifest.getMainApplicationOrThrow(modResults);
  const put = (kind, name, entry) => {
    app[kind] = [...(app[kind] ?? []).filter(item => item.$["android:name"] !== name), { ...entry, $: { "android:name": name, ...entry.$ } }];
  };
  put("service", SERVICE, {
    $: { "android:exported": "true", "android:foregroundServiceType": "mediaPlayback" },
    // Only this action: with Media3's own one, headset buttons would start the car instead of the lock screen's service.
    "intent-filter": [{ action: [{ $: { "android:name": "android.media.browse.MediaBrowserService" } }] }],
  });
  put("service", DEVICE, { $: { "android:exported": "false", "android:foregroundServiceType": "mediaPlayback" } });
  // Only Android itself presses it: Media3 finds it here and leaves its address with Android for when Mint is closed.
  put("receiver", PLAY, {
    $: { "android:exported": "false" },
    "intent-filter": [{ action: [{ $: { "android:name": "android.intent.action.MEDIA_BUTTON" } }] }],
  });
  put("provider", ART, { $: { "android:authorities": `${packageName}.carart`, "android:exported": "true" } });
  put("meta-data", "com.google.android.gms.car.application", { $: { "android:resource": "@xml/mint_car" } });
  return modResults;
}

// Android Auto, and the Browse and play buttons of cars on plain Bluetooth: puts Mint's library on the car screen (see plugins/car and src/features/car).
// The same silent player puts another device's song on the lock screen (MintDevice, src/features/devices/lockScreen.ts).
// Reapplied on every Android prebuild; fails loudly if Expo Audio 55.0.18 moves.
module.exports = config => withAndroidManifest(withDangerousMod(config, ["android", mod => {
  const audio = require.resolve("expo-audio/package.json", { paths: [mod.modRequest.projectRoot] });
  const android = path.join(path.dirname(audio), "android"), src = path.join(android, "src/main/java/expo/modules/audio");
  function patch(name, before, after, file = path.join(src, name)) {
    const source = fs.readFileSync(file, "utf8");
    if (source.includes(after)) return;
    if (source.split(before).length !== 2) throw new Error(`Review Mint car hook in expo-audio/${name}`);
    fs.writeFileSync(file, source.replace(before, after));
  }
  for (const name of ["MintCar.kt", "MintCarLists.kt", "MintDevice.kt"]) fs.copyFileSync(path.join(__dirname, "car", name), path.join(src, name));
  for (const name of ["MintCarArt.kt", "MintCarPlayer.kt", "MintCarService.kt", "MintDeviceService.kt", "MintPlayButton.kt"]) {
    fs.copyFileSync(path.join(__dirname, "car", name), path.join(src, "service", name));
  }
  const xml = path.join(mod.modRequest.platformProjectRoot, "app/src/main/res/xml");
  fs.mkdirSync(xml, { recursive: true });
  fs.copyFileSync(path.join(__dirname, "car/mint_car.xml"), path.join(xml, "mint_car.xml"));

  // MintCar.kt starts JS, so this library needs React Native too.
  patch("build.gradle", `  implementation 'androidx.core:core-ktx:1.15.0'
`, `  implementation 'androidx.core:core-ktx:1.15.0'
  implementation 'com.facebook.react:react-android'
`, path.join(android, "build.gradle"));

  // A module lists its events once, so a copy patched before there were more is brought up to date.
  const module = path.join(src, "AudioModule.kt");
  fs.writeFileSync(module, fs.readFileSync(module, "utf8").replace(/Events\("mintCar"(, "mintDevice")?\)/, `Events("mintCar", "mintDevice", "mintCast")`));
  if (!fs.readFileSync(module, "utf8").includes('Function("mintCarReady")')) patch("AudioModule.kt", `    Name("ExpoAudio")
`, `    Name("ExpoAudio")

    Events("mintCar", "mintDevice", "mintCast")
    Function("mintCarReady") { MintCar.ready { event -> sendEvent("mintCar", event) } }
    Function("mintCarAnswer") { id: Int, rows: String?, error: String?, signedOut: Boolean -> MintCar.answer(id, rows, error, signedOut) }
    Function("mintCarState") { state: String -> MintCar.state(state) }
    Function("mintCarNotice") { text: String -> MintCar.notice(text) }
    Function("mintCarChanged") { -> MintCar.changed() }
`);
  patch("AudioModule.kt", `    Function("mintCarChanged") { -> MintCar.changed() }
`, `    Function("mintCarChanged") { -> MintCar.changed() }
    Function("mintDevice") { state: String? -> MintDevice.show(context, state) { event -> sendEvent("mintDevice", event) } }
`);
  // Once only: the speaker plugin adds its own lines behind mintDevice.
  if (!fs.readFileSync(module, "utf8").includes('Function("mintCarSave")')) patch("AudioModule.kt", `    Function("mintCarReady") {`, `    Function("mintCarSave") { list: String, rows: String -> MintCarLists.save(context, list, rows) }
    Function("mintCarBrowsed") { -> MintCarLists.browsed(context) }
    Function("mintCarReady") {`);
  // Swiping the app away stops the music, unless a car is still playing it.
  patch("service/AudioControlsService.kt", `  override fun onBind(intent: Intent?): IBinder {`, `  override fun onTaskRemoved(rootIntent: Intent?) {
    if (expo.modules.audio.MintCar.screen == null) super.onTaskRemoved(rootIntent)
  }

  override fun onBind(intent: Intent?): IBinder {`);
  // With the app closed Android may refuse to start the service; binding still creates it.
  patch("service/BaseServiceConnection.kt", `        startService(intent)
`, `        try {
          startService(intent)
        } catch (e: IllegalStateException) {
          Log.w(TAG, "Playing without a started service: \${e.message}")
        }
`);
  return mod;
}]), mod => {
  mod.modResults = manifest(mod.modResults, mod.android.package);
  return mod;
});
module.exports.manifest = manifest;
