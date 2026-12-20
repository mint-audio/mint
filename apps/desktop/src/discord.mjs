// "Listening to Mint" on Discord. The Discord app on this computer listens on a pipe; each message is an operation
// and a length, four bytes each, then JSON. It needs the id of a Discord application, which the server's owner sets.
import { connect as open } from "node:net";
import { randomUUID } from "node:crypto";

export function frame(op, message) {
  const body = Buffer.from(JSON.stringify(message)), head = Buffer.alloc(8);
  head.writeUInt32LE(op, 0);
  head.writeUInt32LE(body.length, 4);
  return Buffer.concat([head, body]);
}

/** What Discord shows for a song: its texts need 2 to 128 characters, and a bar between a start and an end. */
export function activity(now, at = Date.now()) {
  if (!now?.playing || !now.title) return null;
  const text = value => value ? String(value).slice(0, 128).padEnd(2, "⠀") : undefined;
  const start = Math.round(at - now.position * 1000);
  return {
    type: 2, details: text(now.title), state: text(now.artist),
    timestamps: now.duration > 0 ? { start, end: Math.round(start + now.duration * 1000) } : { start },
    ...(/^https:\/\//.test(now.cover ?? "") && now.cover.length <= 256 && { assets: { large_image: now.cover, large_text: text(now.album) } }),
  };
}

const pipe = at => process.platform === "win32" ? `\\\\?\\pipe\\discord-ipc-${at}` : `${process.env.XDG_RUNTIME_DIR ?? process.env.TMPDIR ?? "/tmp"}/discord-ipc-${at}`;

export function createDiscord({ connect = at => open(pipe(at)), pause = 15_000 } = {}) {
  let socket, ready = false, wanted = null, app = "", told = "", waiting;
  function stop() { socket?.destroy(); socket = undefined; ready = false; told = ""; }
  function start(at = 0) {
    if (socket || !app || at > 9) return;
    const mine = socket = connect(at), id = app;
    mine.on("connect", () => mine.write(frame(0, { v: 1, client_id: id })));
    mine.on("data", data => {
      if (mine !== socket) return;
      if (data.length >= 8 && data.readUInt32LE(0) === 3) return void mine.write(Buffer.concat([Buffer.from([4, 0, 0, 0]), data.subarray(4)]));
      if (!ready && data.includes("READY")) { ready = true; send(); }
    });
    mine.on("error", () => {});
    mine.on("close", () => { if (mine !== socket) return; const was = ready; stop(); if (!was) start(at + 1); });
  }
  function send() {
    if (!ready) return;
    const next = activity(wanted), key = JSON.stringify([next?.details, next?.state, next && Math.round(next.timestamps.start / 3000)]);
    if (key === told) return;
    told = key;
    socket.write(frame(1, { cmd: "SET_ACTIVITY", nonce: randomUUID(), args: { pid: process.pid, activity: next } }));
  }
  return {
    show(now) {
      const id = /^\d{15,22}$/.test(now?.discord ?? "") ? now.discord : "";
      wanted = id ? now : null;
      if (id && id !== app) { stop(); app = id; }
      if (ready) {
        send();
        // Switched off: let go of Discord once it has cleared the song.
        if (!id) { app = ""; const old = socket; setTimeout(() => { if (socket === old && !app) stop(); }, 500).unref?.(); }
      } else if (activity(wanted) && !waiting) {
        start();
        waiting = setTimeout(() => { waiting = undefined; }, pause);
        waiting.unref?.();
      }
    },
    stop,
  };
}
