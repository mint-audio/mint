// The equalizer, the limiter and Sing for the Windows app, through the same sound stage as the web player's. It gives
// expo-audio's browser player the two functions the phones' players have (plugins/withMintDsp.js).
import * as AudioModule from "expo-audio/build/AudioModule.web";
import { BrowserDSP } from "../../../web/src/lib/browser-dsp";
import { defaultDsp } from "../../../web/src/lib/player-protocol";
import { health } from "../services/health";
import { desktop } from "./bridge";

type Player = { media: HTMLAudioElement; src: string | { uri?: string } | null; remove(): void; play(): void; mintAttached?: HTMLAudioElement };
export const webSound = !!desktop;

if (desktop) {
  // build.sh puts the web player's own worklet beside the page.
  (globalThis as { __VOICE_WORKLET_URL__?: string }).__VOICE_WORKLET_URL__ = "/voice.js";
  const stage = new BrowserDSP([]);
  const player = AudioModule.AudioPlayerWeb.prototype as unknown as Player & { setMintDsp(json: string): void; setMintVoice(level: number): void };
  const failed = (error: unknown) => health.error(error, { where: "sound" });
  /** The player makes a new element for each source. */
  const attach = (self: Player) => {
    if (self.mintAttached === self.media) return;
    if (self.mintAttached) stage.detach(self.mintAttached);
    self.mintAttached = self.media;
    const address = typeof self.src === "string" ? self.src : self.src?.uri ?? "";
    // The server sends songs with leave to be shaped; without asking, the stage would only hear silence.
    if (/^https?:/.test(address)) self.media.crossOrigin = "anonymous";
    stage.attach(self.media);
    stage.separate(self.media, /\/api\/player\/sing\/[^/]+\/file/.test(address));
  };
  player.setMintDsp = function (json) {
    attach(this);
    const { fading, ...tone } = JSON.parse(json) as { fading: boolean };
    void stage.configure({ ...defaultDsp, ...tone, normalize: false, crossfade: fading ? 1 : 0, fadeMode: fading ? "smart" : "off" }).catch(failed);
  };
  player.setMintVoice = function (level) { attach(this); void stage.sing(level).catch(failed); };
  const { remove, play } = player;
  player.remove = function () { if (this.mintAttached) stage.detach(this.mintAttached); this.mintAttached = undefined; remove.call(this); };
  player.play = function () { if (this.mintAttached && this.mintAttached !== this.media) attach(this); play.call(this); };
}
