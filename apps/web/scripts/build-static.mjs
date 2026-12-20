import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { mkdir, readFile, readdir, unlink, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import postcss from "postcss";
import tailwind from "@tailwindcss/postcss";

const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(web, "src");
const output = process.env.MINT_STATIC_OUTPUT ? resolve(process.env.MINT_STATIC_OUTPUT) : join(web, "dist");
const assets = join(output, "assets");

const browserOnly = {
  name: "browser-only",
  setup(builder) {
    builder.onResolve({ filter: /^(?:node:|(?:server-only|next|pg|drizzle-orm|ioredis|@mint\/core\/(?:db|schema|playback|crypto|redis|public-cache|.*-db))(?:\/|$))/ }, (args) => ({
      errors: [{ text: `Server-only import ${args.path} is not allowed in the browser bundle.` }],
    }));
  },
};

const common = {
  absWorkingDir: web, outdir: assets, bundle: true, write: false, format: "esm", platform: "browser",
  target: ["es2022"], minify: true, sourcemap: false, legalComments: "none",
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  plugins: [browserOnly],
};
/** Sound that is worked on next to the audio hardware lives in files of its own. */
async function worklet(name) {
  const built = await build({ ...common, entryPoints: [join(source, `lib/${name}-worklet.ts`)], entryNames: `app-${name}-worklet-[hash]` });
  const file = built.outputFiles.find((file) => file.path.endsWith(".js"));
  if (!file) throw new Error(`Expected a ${name} worklet bundle.`);
  return file;
}
const voiceFile = await worklet("voice");

const result = await build({
  absWorkingDir: web,
  entryPoints: [join(source, "browser/main.tsx")],
  outdir: assets,
  entryNames: "app-[hash]",
  chunkNames: "app-[hash]",
  bundle: true,
  splitting: true,
  write: false,
  metafile: true,
  format: "esm",
  platform: "browser",
  target: ["es2022"],
  jsx: "automatic",
  minify: true,
  // Error reports stay readable without shipping a source map.
  keepNames: true,
  sourcemap: false,
  legalComments: "eof",
  define: {
    "process.env.NODE_ENV": JSON.stringify("production"),
    __VOICE_WORKLET_URL__: JSON.stringify(`/assets/${relative(assets, voiceFile.path)}`),
  },
  plugins: [browserOnly],
});

const outputs = Object.entries(result.metafile.outputs).map(([path, output]) => ({ ...output, name: relative(assets, resolve(web, path)) }));
const entry = outputs.find((file) => file.entryPoint === "src/browser/main.tsx");
if (!entry) throw new Error("Expected a browser JavaScript entry.");
// What the first page needs is fetched at the same time, not one after another.
const together = entry.imports.filter((file) => file.kind === "import-statement").map((file) => relative(assets, resolve(web, file.path)));
const environmentReferences = [...result.outputFiles.map((file) => file.text).join("\n").matchAll(/\bprocess\.env(?:\.[A-Za-z_$][\w$]*|\[[^\]]+\])?/g)]
  .map((match) => match[0]);
if (environmentReferences.length) throw new Error(`Browser bundle contains unapproved environment references: ${[...new Set(environmentReferences)].join(", ")}`);

const cssInput = join(source, "browser/globals.css");
const css = await postcss([tailwind({ base: source, optimize: true })]).process(await readFile(cssInput, "utf8"), {
  from: cssInput,
  to: join(assets, "app.css"),
});
/** Browsers and caches keep these files for a year, with the headers they came with, so a name belongs to one content. "2" since plugin pages may read them. */
const typeFile = (path, name) => { const from = join(web, "../../node_modules", path); return { from, file: `app-font-${name}-${createHash("sha256").update("2").update(readFileSync(from)).digest("hex").slice(0, 10)}.woff2` }; };
/** Type for themes. A browser only fetches the one that is in use. All are under the SIL Open Font License. */
const fonts = [["Pixelify Sans", "pixelify-sans", 400, 700], ["VT323", "vt323", 400], ["Monocraft", "monocraft", 400, 700], ["JetBrains Mono", "jetbrains-mono", 400, 700], ["Lora", "lora", 400, 700],
  ["Nunito", "nunito", 400, 700], ["Orbitron", "orbitron", 400, 700], ["Patrick Hand", "patrick-hand", 400]]
  .flatMap(([family, name, ...weights]) => weights.flatMap((weight) => (["orbitron", "monocraft"].includes(name) ? ["latin"] : ["latin", "latin-ext"]).map((subset) => ({ family, weight, subset, ...typeFile(`@fontsource/${name}/files/${name}-${subset}-${weight}-normal.woff2`, `${name}-${subset}-${weight}`) }))));
const ranges = { latin: "U+0000-00FF,U+0131,U+0152-0153,U+02BB-02BC,U+02C6,U+02DA,U+02DC,U+2000-206F,U+20AC,U+2122,U+2191,U+2193,U+2212,U+2215,U+FEFF,U+FFFD", "latin-ext": "U+0100-02BA,U+1E00-1E9F,U+1EF2-1EFF,U+20A0-20AB" };
const fontCss = fonts.map(({ family, weight, subset, file }) => `@font-face{font-family:"${family}";font-weight:${weight};font-display:swap;src:url(/assets/${file}) format("woff2");unicode-range:${ranges[subset]}}`).join("");
/** Mint's own type, the same as in the apps. One file for every weight. */
const figtree = ["latin", "latin-ext"].map((subset) => ({ subset, ...typeFile(`@fontsource-variable/figtree/files/figtree-${subset}-wght-normal.woff2`, `figtree-${subset}`) }));
const figtreeCss = figtree.map(({ subset, file }) => `@font-face{font-family:Figtree;font-weight:300 900;font-display:swap;src:url(/assets/${file}) format("woff2");unicode-range:${ranges[subset]}}`).join("");
const cssText = `:root{--font-figtree:Figtree}${figtreeCss}${fontCss}\n${css.css}`;
const cssName = `app-${createHash("sha256").update(cssText).digest("hex").slice(0, 16)}.css`;
const jsName = entry.name;
const manifest = {
  id: "/", name: "Mint Music", short_name: "Mint", description: "Your music library, wherever you listen.",
  start_url: "/app", scope: "/", display: "standalone", background_color: "#0a0d0c", theme_color: "#0a0d0c",
  orientation: "any", prefer_related_applications: false,
  icons: ["any", "maskable"].map((purpose) => ({
    src: "/assets/icon.svg", sizes: "any", type: "image/svg+xml", purpose,
  })),
  shortcuts: [{ name: "Your library", url: "/app/library" }, { name: "Liked songs", url: "/app/liked" }],
};

await mkdir(assets, { recursive: true });
const previousAssets = await readdir(assets);
await Promise.all(previousAssets.filter((name) => /^(?:app-[a-zA-Z0-9-]+\.(?:js|css)|ort-[a-zA-Z0-9.-]+\.(?:mjs|wasm))$/.test(name))
  .map((name) => unlink(join(assets, name))));
await Promise.all([
  ...result.outputFiles.map((file) => writeFile(file.path, file.contents)),
  writeFile(voiceFile.path, voiceFile.contents),
  ...[...figtree, ...fonts].map(async ({ from, file }) => writeFile(join(assets, file), await readFile(from))),
  writeFile(join(assets, cssName), cssText),
  ...(await readdir(join(web, "public/looks"))).map(async (name) => writeFile(join(assets, `look-${name}`), await readFile(join(web, "public/looks", name)))),
  ...(await readdir(join(web, "public/landing"))).filter((name) => name.endsWith(".webp")).map(async (name) => writeFile(join(assets, `landing-${name}`), await readFile(join(web, "public/landing", name)))),
  writeFile(join(assets, "icon.svg"), await readFile(join(web, "public/icons/mint.svg"))),
  writeFile(join(output, "manifest.webmanifest"), JSON.stringify(manifest)),
  writeFile(join(output, "sw.js"), await readFile(join(source, "browser/retire-sw.js"))),
  writeFile(join(output, "index.html"), `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
  <meta name="theme-color" content="#101311">
  <meta name="apple-mobile-web-app-capable" content="yes">
  <meta name="apple-mobile-web-app-title" content="Mint">
  <meta name="referrer" content="no-referrer">
  <meta name="description" content="A music server of their own: play, sing along, mix and listen together.">
  <title>Mint · Music for the people you like</title>
  <link rel="manifest" href="/manifest.webmanifest">
  <link rel="icon" type="image/svg+xml" href="/assets/icon.svg">
  <link rel="apple-touch-icon" href="/assets/icon.svg">
  <link rel="stylesheet" href="/assets/${cssName}">
  ${together.map((name) => `<link rel="modulepreload" href="/assets/${name}">`).join("")}
  <script type="module" src="/assets/${jsName}"></script>
</head>
<body class="min-h-dvh bg-bg font-sans text-fg">
  <div id="root"></div>
  <noscript>Mint needs JavaScript to browse and listen.</noscript>
</body>
</html>
`),
]);
console.log(`Built static browser: ${relative(web, output)} (${Object.keys(result.metafile.inputs).length} client modules)`);
if (process.argv.includes("--list-inputs")) {
  for (const input of Object.keys(result.metafile.inputs).filter((path) => !path.includes("node_modules/")).sort()) console.log(input);
}
