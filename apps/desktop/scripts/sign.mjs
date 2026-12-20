// `about <key> <build> <release>` prints what a build knows about itself; `file <key> <build> <file>` signs an installer.
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, sign } from "node:crypto";
import { createReadStream, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { signed } from "../src/updates.mjs";

const [what, key, build, subject] = process.argv.slice(2);
if (!existsSync(key)) {
  mkdirSync(dirname(key), { recursive: true, mode: 0o700 });
  writeFileSync(key, generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }), { mode: 0o600, flag: "wx" });
  console.error(`Created the key that signs updates at ${key}`);
}
const secret = createPrivateKey(readFileSync(key));
if (what === "about") {
  console.log(JSON.stringify({ build: Number(build), release: subject, key: createPublicKey(secret).export({ type: "spki", format: "der" }).toString("base64") }));
} else {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(subject)) hash.update(chunk);
  // The server offers the file once it has this many bytes.
  console.log(`${statSync(subject).size} ${sign(null, signed(build, hash.digest("hex")), secret).toString("base64")}`);
}
