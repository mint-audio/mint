// Draws the app's icon and the taskbar's buttons: `npm run icons`.
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
const sharp = createRequire(new URL("../../../package.json", import.meta.url))("sharp");
const at = name => new URL(`../${name}`, import.meta.url).pathname;

// The phone's icon with the round corners Windows doesn't add, and almost no empty edge.
const corners = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024"><rect x="24" y="24" width="976" height="976" rx="220"/></svg>');
const icon = await sharp(at("../mobile/icon.png")).resize(1024, 1024).ensureAlpha().composite([{ input: corners, blend: "dest-in" }]).png().toBuffer();
const sizes = [16, 20, 24, 32, 40, 48, 64, 256];
const pictures = await Promise.all(sizes.map(size => sharp(icon).resize(size, size).png().toBuffer()));
const head = Buffer.alloc(6 + 16 * sizes.length);
head.writeUInt16LE(1, 2);
head.writeUInt16LE(sizes.length, 4);
let offset = head.length;
sizes.forEach((size, i) => {
  const entry = 6 + 16 * i;
  head[entry] = head[entry + 1] = size % 256;
  head.writeUInt16LE(1, entry + 4);
  head.writeUInt16LE(32, entry + 6);
  head.writeUInt32LE(pictures[i].length, entry + 8);
  head.writeUInt32LE(offset, entry + 12);
  offset += pictures[i].length;
});
writeFileSync(at("assets/icon.ico"), Buffer.concat([head, ...pictures]));
writeFileSync(at("assets/tray.png"), pictures[3]);

const buttons = { play: "M10 7v18l15-9z", pause: "M9 7h5v18H9zM18 7h5v18h-5z", next: "M7 7v18l12-9zM21 7h4v18h-4z", previous: "M25 7v18L13 16zM7 7h4v18H7z" };
for (const [name, path] of Object.entries(buttons)) {
  await sharp(Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><path fill="#fff" d="${path}"/></svg>`)).png().toFile(at(`assets/${name}.png`));
}
