// Newer versions come from the listener's own server, as the phone app's do. They have to be signed with the key of
// whoever built this one (build.sh), so a server can offer an update but can't make one up.
import { spawn } from "node:child_process";
import { createHash, createPublicKey, verify } from "node:crypto";
import { createWriteStream } from "node:fs";
import { rm } from "node:fs/promises";
import { join } from "node:path";
import { Readable, Transform } from "node:stream";
import { pipeline } from "node:stream/promises";

/** What is signed: the build and the file, so an old file can't be offered as a new version. */
export const signed = (build, sha256) => Buffer.from(`mint-desktop ${build} ${sha256}`);

export function genuine(key, build, sha256, signature) {
  try { return verify(null, signed(build, sha256), createPublicKey({ key: Buffer.from(key, "base64"), format: "der", type: "spki" }), Buffer.from(signature, "base64")); }
  catch { return false; }
}

const run = file => { spawn(file, ["/S", "--updated", "--force-run"], { detached: true, stdio: "ignore" }).unref(); };

export function createUpdates({ own, fetch, folder, quit, launch = run }) {
  let busy = false;
  return {
    async install(server) {
      if (busy) return;
      busy = true;
      const file = join(folder, "mint-setup.exe");
      try {
        const base = new URL(server).origin;
        const { windows } = await (await fetch(`${base}/api/app`, { credentials: "omit" })).json();
        if (!windows || !own.build || windows.build <= own.build) throw new Error("This is already the newest version.");
        const response = await fetch(`${base}/api/app/windows`, { credentials: "omit", redirect: "error" });
        if (!response.ok || !response.body) throw new Error("The new version couldn’t be downloaded. Try again.");
        const hash = createHash("sha256");
        let bytes = 0;
        await pipeline(Readable.fromWeb(response.body), new Transform({ transform(chunk, _encoding, done) {
          bytes += chunk.length;
          if (bytes > windows.bytes) return done(new Error("The new version isn’t complete. Try again."));
          hash.update(chunk); done(null, chunk);
        } }), createWriteStream(file));
        if (!own.key || !genuine(own.key, windows.build, hash.digest("hex"), windows.signature ?? "")) throw new Error("This update wasn’t made by whoever made this app, so Mint didn’t install it.");
        launch(file);
        quit();
      } catch (error) { await rm(file, { force: true }).catch(() => {}); throw error; }
      finally { busy = false; }
    },
  };
}
