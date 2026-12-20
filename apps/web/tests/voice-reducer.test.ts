import assert from "node:assert/strict";
import test from "node:test";
import { VoiceReducer } from "../src/lib/voice-reducer";

const rate = 48000, seconds = 3, tau = 2 * Math.PI;
type Sound = (t: number, i: number) => readonly [number, number];
function run(sound: Sound, voice: number) {
  const reducer = new VoiceReducer(rate), out = [new Float64Array(rate * seconds), new Float64Array(rate * seconds)];
  for (let i = 0; i < rate * seconds; i++) {
    reducer.push(...sound(i / rate, i), voice);
    out[0]![i] = reducer.left; out[1]![i] = reducer.right;
  }
  return { out, delay: reducer.delay };
}
/** Loudness of one frequency over the last two seconds, in dB. */
function tone(signal: Float64Array, hz: number) {
  let a = 0, b = 0;
  for (let i = rate; i < signal.length; i++) { a += signal[i]! * Math.cos(tau * hz * i / rate); b += signal[i]! * Math.sin(tau * hz * i / rate); }
  return 20 * Math.log10(2 * Math.hypot(a, b) / (signal.length - rate) + 1e-9);
}
// A centred voice with harmonics, a centred bass, and a different instrument on each side.
const song: Sound = (t) => {
  const voice = [220, 440, 660, 880].reduce((sum, hz) => sum + .1 * Math.sin(tau * hz * t), 0);
  const bass = .2 * Math.sin(tau * 60 * t);
  return [voice + bass + .1 * Math.sin(tau * 1000 * t), voice + bass + .1 * Math.sin(tau * 1500 * t)];
};

test("full voice gives back the same song, only later", () => {
  const { out, delay } = run(song, 1);
  for (let i = rate; i < rate * 2; i += 7) {
    const [left, right] = song((i - delay) / rate, i - delay);
    assert.ok(Math.abs(out[0]![i]! - left) < 1e-6 && Math.abs(out[1]![i]! - right) < 1e-6);
  }
});

test("the voice drops while bass and side instruments stay", () => {
  const { out } = run(song, 0), [left, right] = out;
  for (const hz of [220, 440, 660, 880]) assert.ok(tone(left!, hz) < -45, `${hz} Hz at ${tone(left!, hz)}`);
  assert.ok(Math.abs(tone(left!, 60) - 20 * Math.log10(.2)) < .5);
  assert.ok(Math.abs(tone(left!, 1000) + 20) < 1.5);
  assert.ok(Math.abs(tone(right!, 1500) + 20) < 1.5);
});

test("the slider is gradual", () => {
  const at = (voice: number) => tone(run(song, voice).out[0]!, 440);
  const [quiet, half, full] = [at(.2), at(.5), at(1)];
  assert.ok(Math.abs(half - full + 12) < 1, `half ${half - full}`);
  assert.ok(quiet < half - 10);
});

test("a mono song is lowered, not emptied", () => {
  const mono: Sound = (t) => { const x = song(t, 0)[0]; return [x, x]; };
  const change = tone(run(mono, 0).out[0]!, 440) + 20;
  assert.ok(change < -8 && change > -13, `${change}`);
});

test("centred drum hits come through better than the voice", () => {
  let seed = 1;
  const noise = () => { seed = seed * 16807 % 2147483647; return seed / 1073741823.5 - 1; };
  const drum: Sound = (t, i) => {
    const since = i % 24000, x = .5 * noise() * Math.exp(-since / 1500);
    return [x + .02 * Math.sin(tau * 1000 * t), x + .02 * Math.sin(tau * 1500 * t)];
  };
  const energy = (signal: Float64Array) => signal.subarray(rate).reduce((sum, x) => sum + x * x, 0);
  const change = 10 * Math.log10(energy(run(drum, 0).out[0]!) / energy(run(drum, 1).out[0]!));
  assert.ok(change > -6, `${change}`);
});
