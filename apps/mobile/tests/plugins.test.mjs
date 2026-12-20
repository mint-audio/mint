import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const require = createRequire(import.meta.url);

/** Runs Mint's plugins as Expo does: those in app.json, in the order Expo picks, which starts with the last. */
async function prebuild(projectRoot, platform) {
  const own = require("../app.json").plugins.filter(name => typeof name === "string" && name.startsWith("./"));
  const config = own.reduce((config, name) => require(path.join("..", name))(config), { name: "Mint", slug: "mint", android: { package: "app.example" } });
  await config.mods[platform].dangerous({ ...config, modResults: {}, modRequest: { projectRoot, platformProjectRoot: path.join(projectRoot, platform), platform, modName: "dangerous" } });
}

// Works on a copy: prebuild patches the installed expo-audio in place.
test("the Android plugins still fit expo-audio, and applying them twice changes nothing more", async () => {
  const projectRoot = mkdtempSync(path.join(tmpdir(), "mint-plugins-"));
  try {
    const installed = path.dirname(require.resolve("expo-audio/package.json"));
    const audio = path.join(projectRoot, "node_modules/expo-audio"), src = path.join(audio, "android/src");
    cpSync(path.join(installed, "package.json"), path.join(audio, "package.json"));
    cpSync(path.join(installed, "android/build.gradle"), path.join(audio, "android/build.gradle"));
    cpSync(path.join(installed, "android/src"), src, { recursive: true });
    const read = name => readFileSync(path.join(src, "main/java/expo/modules/audio", name), "utf8");
    const apply = async () => {
      await prebuild(projectRoot, "android");
      return ["AudioPlayer.kt", "AudioUtils.kt", "AudioModule.kt", "service/AudioMediaSessionCallback.kt", "service/AudioControlsService.kt", "service/BaseServiceConnection.kt", "../../../../../../build.gradle"].map(read);
    };
    const once = await apply();
    assert.match(once[0], /setHandleAudioBecomingNoisy\(true\)/);
    assert.match(once[1], /setCallback\(expo\.modules\.audio\.service\.AudioMediaSessionCallback\(\)\)/);
    assert.match(once[3], /KEYCODE_MEDIA_NEXT -> "next"/);
    assert.match(once[3], /playerCommand != Player\.COMMAND_STOP/);
    assert.match(once[0], /MEDIA_ITEM_TRANSITION_REASON_AUTO/);
    assert.match(once[2], /Function\("setMintNext"\)/);
    assert.match(once[2], /Events\("mintCar", "mintDevice", "mintCast"\)/);
    assert.match(once[6], /react-android/);
    assert.match(once[6], /play-services-cast-framework/);
    // Above the player class, or the module JS asks doesn't have them.
    const [module] = once[2].split("Class(AudioPlayer::class)");
    for (const name of ["setMintLiked", "mintOutput", "mintWidgetClear", "mintWidgetResume", "mintCastSearch", "mintCastLoad"]) assert.ok(module.includes(`Function("${name}")`), name);
    assert.match(once[4], /MintWidget\.show\(/);
    assert.equal(once[4].split("MintWidget.stop(this)").length, 3);
    // A car reads the song from the player, also after its sound is swapped, and finds no player without one.
    assert.equal(once[0].split("mintDescribe()").length, 4);
    assert.ok(!once[0].includes("= buildBasicMediaSession("));
    for (const name of ["mintCarSave", "mintCarBrowsed"]) assert.ok(module.includes(`Function("${name}")`), name);
    assert.deepEqual(await apply(), once);
  } finally { rmSync(projectRoot, { recursive: true, force: true }); }
});

test("the iPhone plugins still fit expo-audio, and applying them twice changes nothing more", async () => {
  const projectRoot = mkdtempSync(path.join(tmpdir(), "mint-plugins-"));
  try {
    const installed = path.dirname(require.resolve("expo-audio/package.json"));
    const audio = path.join(projectRoot, "node_modules/expo-audio");
    cpSync(path.join(installed, "package.json"), path.join(audio, "package.json"));
    cpSync(path.join(installed, "ios"), path.join(audio, "ios"), { recursive: true });
    const apply = async () => {
      await prebuild(projectRoot, "ios");
      return ["AudioPlayer.swift", "AudioModule.swift", "MediaController.swift", "MintTap.m", "MintDsp.m"].map(name => readFileSync(path.join(audio, "ios", name), "utf8"));
    };
    const once = await apply();
    assert.match(once[0], /mintTap\.attach\(to: self\.ref\.currentItem\)/);
    assert.equal(once[0].split("for: \\.currentItem?.status").length, 3);
    // Inside the player class, where the Sound and Sing screens look for them.
    const [own, player] = once[1].split("Class(AudioPlayer.self)");
    assert.match(own, /Function\("mintOutput"\)/);
    for (const name of ["setMintDsp", "setMintVoice", "setMintScreenOn"]) assert.ok(player.split("Class(AudioPlaylist.self)")[0].includes(`Function("${name}")`), name);
    assert.match(once[2], /nextTrackCommand\.addTarget/);
    assert.deepEqual(await apply(), once);
  } finally { rmSync(projectRoot, { recursive: true, force: true }); }
});

const compiler = spawnSync("cc", ["--version"]).status === 0;
test("the iPhone equalizer and Sing mode do what Android's do", { skip: !compiler && "needs a C compiler" }, () => {
  const folder = mkdtempSync(path.join(tmpdir(), "mint-dsp-"));
  try {
    const root = path.join(import.meta.dirname, ".."), program = path.join(folder, "dsp");
    const built = spawnSync("cc", ["-x", "c", "-std=gnu11", "-O2", "-o", program, path.join(root, "plugins/dsp/MintDsp.m"), path.join(root, "tests/MintDspTest.c"), "-lm"], { encoding: "utf8" });
    assert.equal(built.status, 0, built.stderr);
    const ran = spawnSync(program, { encoding: "utf8" });
    assert.equal(ran.status, 0, ran.stdout);
  } finally { rmSync(folder, { recursive: true, force: true }); }
});

test("the car service and its covers are declared once, for the car to open", () => {
  const { manifest } = require("../plugins/withMintCar.js");
  const empty = { manifest: { application: [{ $: { "android:name": ".MainApplication" } }] } };
  const [app] = manifest(manifest(empty, "app.example"), "app.example").manifest.application;
  assert.deepEqual(app.service.map(({ $ }) => [$["android:name"].split(".").pop(), $["android:exported"]]),
    [["MintCarService", "true"], ["MintDeviceService", "false"]]);
  assert.equal(app.receiver.length, 1);
  assert.equal(app.receiver[0].$["android:exported"], "false");
  assert.equal(app.receiver[0]["intent-filter"][0].action[0].$["android:name"], "android.intent.action.MEDIA_BUTTON");
  assert.equal(app.provider.length, 1);
  assert.equal(app.provider[0].$["android:authorities"], "app.example.carart");
  assert.equal(app["meta-data"].length, 1);
});

test("the widget and the screen behind its buttons are declared once, closed to other apps", () => {
  const { manifest } = require("../plugins/withMintWidget.js");
  const empty = { manifest: { application: [{ $: { "android:name": ".MainApplication" } }] } };
  const [app] = manifest(manifest(empty)).manifest.application;
  assert.equal(app.receiver.length, 1);
  assert.equal(app.receiver[0].$["android:exported"], "false");
  assert.equal(app.receiver[0]["meta-data"][0].$["android:resource"], "@xml/mint_widget");
  assert.equal(app.activity.length, 1);
  assert.equal(app.activity[0].$["android:exported"], "false");
});

test("the speaker service is declared once, closed to other apps", () => {
  const { manifest } = require("../plugins/withMintCast.js");
  const empty = { manifest: { application: [{ $: { "android:name": ".MainApplication" } }] } };
  const [app] = manifest(manifest(empty)).manifest.application;
  assert.equal(app.service.length, 1);
  assert.equal(app.service[0].$["android:exported"], "false");
  assert.equal(app["meta-data"][0].$["android:value"], "expo.modules.audio.MintCastOptions");
});
