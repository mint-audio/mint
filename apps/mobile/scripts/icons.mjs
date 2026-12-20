// Draws the app icons from the leaf in the Mint logo: `node scripts/icons.mjs`.
import { createRequire } from "node:module";
const sharp = createRequire(new URL("../../../package.json", import.meta.url))("sharp");

const at = name => new URL(`../${name}`, import.meta.url).pathname;
const back = `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
  <stop offset="0" stop-color="#7df5c3"/><stop offset=".5" stop-color="#42e3a4"/><stop offset="1" stop-color="#12a878"/>
</linearGradient></defs><rect width="1024" height="1024" fill="url(#g)"/>`;
/** `size` is the leaf's share of the picture. Android crops icons to a circle and only promises the middle 61%. */
const leaf = (size, color) => `<defs><mask id="vein"><rect x="-40" y="-40" width="100" height="100" fill="#fff"/>
  <path d="M8 25 17.6 15.4" stroke="#000" stroke-width="1.5" stroke-linecap="round"/></mask></defs>
  <g transform="translate(512 512) scale(${1024 * size / 14}) translate(-16 -17)"><path mask="url(#vein)" fill="${color}"
  d="M9 21.5C9 14.9 13.6 10.3 23 10c-.2 9.4-4.9 14-11.5 14-.9 0-1.7-.1-2.5-.3Z"/></g>`;

const draw = (name, ...parts) => sharp(Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024">${parts.join("")}</svg>`)).png().toFile(at(name));
await draw("icon.png", back, leaf(0.52, "#04140d"));
await draw("assets/icon-background.png", back);
await draw("assets/icon-leaf.png", leaf(0.35, "#04140d"));
await draw("assets/icon-themed.png", leaf(0.35, "#fff"));
