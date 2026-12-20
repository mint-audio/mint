import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { hostOf } from "@mint/client/features";
import { shade } from "@mint/client/host";
import { pickVoice } from "../src/lib/host/voice";
import { forgetHosts, hostStore } from "../src/lib/host/store";
import { allowedFile } from "../src/lib/host/voice-frame";

const kept = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", { configurable: true, value: new Proxy({}, {
  ownKeys: () => [...kept.keys()], getOwnPropertyDescriptor: (_, key) => ({ enumerable: true, configurable: true, value: kept.get(String(key)) }),
  get: (_, key) => ({ getItem: (name: string) => kept.get(name) ?? null, setItem: (name: string, value: string) => void kept.set(name, value), removeItem: (name: string) => void kept.delete(name) })[key as "getItem"],
}) });
beforeEach(() => kept.clear());

const from = "https://models.example/voice/main/";
const said = { feature: "dj", name: "DJ", colors: ["#0b58b8", "#0bb38a"], card: { kicker: "Your DJ", title: "Play me something", text: "A mix" }, voices: { page: "voice.html", from }, sets: "mix" };

test("who hosts the music is what the session says, and nobody where it says nothing", () => {
  assert.deepEqual(hostOf({ host: said }), said);
  for (const session of [null, {}, { host: null }, { host: { feature: "dj" } }]) assert.equal(hostOf(session), null);
  const part = (change: object) => hostOf({ host: { ...said, ...change } })!;
  assert.equal(part({ voices: { page: "../x.html", from } }).voices, null);
  for (const bad of ["http://models.example/a/", "https://models.example/a", "https://models.example/../a/", "https://a@b.example/"]) assert.equal(part({ voices: { page: "voice.html", from: bad } }).voices, null, bad);
  assert.equal(part({ card: null }).card, null);
  assert.equal(shade("#0b58b8", 1.13), "#0c63d0");
});

test("the voice page gets files below its one address, and no others", () => {
  assert.equal(allowedFile(`${from}onnx/model.onnx`, from), `${from}onnx/model.onnx`);
  for (const address of [`${from}../../secret`, `${from}%2e%2e/secret`, `${from}a?who=1`, `${from}a#b`, "https://models.example/voice/other", "https://models.example.evil.example/voice/main/a", "http://models.example/voice/main/a", "data:,x", 4, undefined])
    assert.equal(allowedFile(address, from), null, String(address));
});

test("a browser that knew the DJ from before keeps its choices, and hands the memory over once", () => {
  const memory = { version: 1, persona: "nell", commentary: "quiet", kindScore: { mood: 2 }, recent: [], sessions: 4, lastSession: 1 };
  kept.set("mint:djx:v1", JSON.stringify(memory));
  const robin = hostStore("dj", "robin"), sam = hostStore("dj", "sam");
  assert.deepEqual([robin.read("who"), robin.commentary(), robin.before()], ["nell", "quiet", memory]);
  robin.write("who", "lane"); robin.talk("intro"); robin.write("moved", true);
  assert.deepEqual([robin.read("who"), robin.commentary(), sam.read("who"), sam.read("moved")], ["lane", "intro", "nell", true]);
  assert.equal(hostStore("other", "robin").before(), undefined);
  kept.set("mint:theme", "{}");
  forgetHosts();
  assert.deepEqual([...kept.keys()], ["mint:theme"]);
  kept.set("mint:djx:v1", "{nope");
  assert.deepEqual([robin.before(), robin.commentary()], [undefined, "intro"]);
});

test("the device's voice fits whoever presents", () => {
  const voice = (name: string, lang: string) => ({ name, lang, localService: true }) as SpeechSynthesisVoice;
  const voices = [voice("Samantha", "en-US"), voice("Daniel", "en-GB"), voice("Alex", "en-US"), voice("Paulina", "es-MX"), voice("Jorge", "es-ES")];
  const person = (language: string, accents: string[], female: boolean) => ({ voice: { language, accents, listen: "", rate: 1, pitch: 1, female } });
  assert.equal(pickVoice(person("en", ["en-GB"], false), voices)?.name, "Daniel");
  assert.equal(pickVoice(person("en", ["en-US"], true), voices)?.name, "Samantha");
  assert.equal(pickVoice(person("es", ["es-MX", "es-US", "es-ES"], false), voices)?.name, "Jorge");
  assert.equal(pickVoice(person("de", [], false), voices), undefined);
});
