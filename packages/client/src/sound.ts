/**
 * Every sound setting, as both apps show it. A new one goes here first: each app has a test that fails
 * until its own settings show it too. Choices stay on the device they were made on.
 */
export const SOUND = {
  shuffleMode: { title: "Shuffle", detail: "Fewer repeats spreads artists out. Standard is completely random." },
  fadeMode: { title: "Crossfade", detail: "Smart follows the beat and key of both songs." },
  crossfade: { title: "Longest overlap", detail: "The longest two songs will blend" },
  albumSafe: { title: "Keep albums gapless", detail: "Never blends songs that were mixed to flow together" },
  speed: { title: "Speed", detail: "How fast songs play" },
  normalize: { title: "Even volume", detail: "Plays every song about equally loud" },
  targetLufs: { title: "Volume level", detail: "Normal and Quiet keep the most detail" },
  normalizeMode: { title: "Even volume by", detail: "Auto keeps an album’s quiet and loud songs when you play it in order" },
  mono: { title: "Mono audio", detail: "The same sound on the left and right" },
  bands: { title: "Equalizer", detail: "Shape the sound with ten bands" },
  preamp: { title: "Equalizer headroom", detail: "Lowers the sound a little so boosted bands don’t distort" },
  loudnessContour: { title: "Fuller bass and treble", detail: "Good for listening quietly" },
  compressor: { title: "Compress loud parts", detail: "Evens out loud and quiet moments. Useful in noisy places." },
  limiter: { title: "Prevent clipping", detail: "Stops loud peaks from distorting" },
  history: { title: "Save listening history", detail: "Songs you play on this device shape your mixes and Wrapped" },
} as const;

export type SoundKey = keyof typeof SOUND;

export const SHUFFLE_MODES = [{ id: "spread", label: "Fewer repeats" }, { id: "random", label: "Standard" }] as const;
export type ShuffleMode = (typeof SHUFFLE_MODES)[number]["id"];

export const FADE_MODES = [{ id: "off", label: "Off" }, { id: "fixed", label: "Crossfade" }, { id: "smart", label: "Smart" }] as const;

export const VOLUME_LEVELS = [{ id: "quiet", label: "Quiet", lufs: -19 }, { id: "normal", label: "Normal", lufs: -16 }, { id: "loud", label: "Loud", lufs: -12 }] as const;

export const NORMALIZE_MODES = [{ id: "auto", label: "Auto" }, { id: "track", label: "Song" }, { id: "album", label: "Album" }] as const;

export const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;

/** The equalizer's bands in Hz, and how far each goes up or down in dB. */
export const BANDS = ["31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"] as const;
export const BAND_RANGE = 12;
/** In half decibels. */
export const bandGain = (db: number) => Math.max(-BAND_RANGE, Math.min(BAND_RANGE, Math.round(db * 2) / 2));
/** The graph, on a 1000 × 100 canvas: 0 dB runs along the middle. */
export const bandY = (db: number) => (BAND_RANGE - db) / (BAND_RANGE * 2) * 100;
export const bandX = (index: number) => 50 + index * 100;

/** A smooth line through the bands. */
export function bandCurve(bands: readonly number[]): string {
  const points = bands.map((db, index) => [bandX(index), bandY(db)] as const);
  return points.reduce((path, [x, y], index) => {
    if (!index) return `M 0 ${y} L ${x} ${y}`;
    const [px, py] = points[index - 1]!, mid = (px + x) / 2;
    return `${path} C ${mid} ${py}, ${mid} ${y}, ${x} ${y}`;
  }, "") + ` L 1000 ${points.at(-1)![1]}`;
}
