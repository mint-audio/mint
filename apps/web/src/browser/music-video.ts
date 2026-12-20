/** The Song/Video switch, shared by the web and mobile players. A song always starts as its album
 * audio. Choosing Video has the server fetch it if needed, while the song keeps playing. */
export type MusicVideo = {
  /** This song has a video to switch to. */
  offered: boolean;
  preparing: boolean;
  /** The video should be on screen instead of the song. */
  showing: boolean;
  failed: boolean;
};

export const noVideo: MusicVideo = { offered: false, preparing: false, showing: false, failed: false };
const states = ["none", "available", "preparing", "ready"] as const;
/** Long enough for a long video; after that, pressing Video again carries on waiting. */
const PATIENCE = 180_000;

export const videoPath = (trackId: string) => `/api/player/video/${trackId}`;

export function followVideo(request: typeof fetch, trackId: string, change: (video: MusicVideo) => void, every = 700) {
  let video = noVideo, closed = false, turn = 0;
  const set = (next: Partial<MusicVideo>) => { if (!closed) change(video = { ...video, ...next }); };
  const ask = async (method: "GET" | "POST") => {
    const response = await request(videoPath(trackId), { method });
    if (!response.ok) throw new Error("Music video unavailable.");
    const { state } = await response.json() as { state: typeof states[number] };
    if (!states.includes(state)) throw new Error("Music video unavailable.");
    return state;
  };
  const pause = (time: number) => new Promise(done => setTimeout(done, time));
  // One more try, so a dropped connection doesn't hide the switch for a whole song.
  const look = () => ask("GET").catch(() => pause(every * 3).then(() => closed ? "none" : ask("GET")));
  void look().then(state => set({ offered: state !== "none" }), () => undefined);
  return {
    async choose(on: boolean) {
      const mine = ++turn;
      const waiting = () => !closed && mine === turn;
      if (!on) return set({ showing: false, preparing: false, failed: false });
      if (video.showing) return;
      set({ preparing: true, failed: false });
      const until = Date.now() + PATIENCE;
      try {
        let state = await ask("POST");
        while (waiting() && state === "preparing" && Date.now() < until) {
          await pause(every);
          if (waiting()) state = await ask("GET");
        }
        if (!waiting()) return;
        // Asked for and not here: the plugin refused it, for good (`none`) or just now.
        set({ offered: state !== "none", preparing: false, showing: state === "ready", failed: state !== "ready" });
      } catch {
        if (waiting()) set({ preparing: false, failed: true });
      }
    },
    close() { closed = true; },
  };
}

/** Where the video starts, in seconds. When both run equally long it carries on from the song's place;
 * otherwise the video has its own intro or story, so it starts at the beginning. */
export function videoStart(songSeconds: number, songLength: number, videoLength: number) {
  return songLength > 0 && Math.abs(songLength - videoLength) <= 2 && songSeconds < videoLength - 1 ? songSeconds : 0;
}
