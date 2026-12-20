import assert from "node:assert/strict";
import { test } from "node:test";
import { execFile, execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import {
  GEN_END,
  GEN_START,
  applyToSafe,
  compileManifest,
  contextPathAllowed,
  exportedNames,
  importSpecifiers,
  loadWorkspaces,
  memoryScope,
  replaceBlock,
  resolveImport,
  resolveOwnership,
  routeQuery,
  routingPlan,
  specificity,
  globToRegExp,
  triage,
} from "./lib.mjs";

const manifest = (domains, ignore = []) => compileManifest({ ignore, domains });

test("globToRegExp handles globstars, stars, braces and literal route folders", () => {
  assert.ok(globToRegExp("apps/web/**").test("apps/web/src/a.ts"));
  assert.ok(globToRegExp("**/x.ts").test("x.ts"));
  assert.ok(globToRegExp("**/x.ts").test("a/b/x.ts"));
  assert.ok(globToRegExp("lib/chart*.ts").test("lib/chart-cache.ts"));
  assert.ok(!globToRegExp("lib/*.ts").test("lib/a/b.ts"));
  assert.ok(globToRegExp("a.{ts,tsx}").test("a.tsx"));
  assert.ok(globToRegExp("app/(public)/browse/**").test("app/(public)/browse/page.tsx"));
  assert.ok(globToRegExp("api/[id]/route.ts").test("api/[id]/route.ts"));
  assert.ok(!globToRegExp("api/[id]/route.ts").test("api/i/route.ts"));
});

test("specificity prefers exact paths, then longer literals", () => {
  assert.ok(specificity("apps/web/src/lib/x.ts") > specificity("apps/web/src/lib/*.ts"));
  assert.ok(specificity("apps/web/src/lib/*.ts") > specificity("apps/web/**"));
});

test("resolveOwnership picks the most specific domain and reports gaps", () => {
  const m = manifest(
    [
      { id: "shell", paths: ["apps/web/**"] },
      { id: "play", paths: ["apps/web/src/lib/player*.ts", "apps/web/src/lib/shared.ts"] },
      { id: "other", paths: ["apps/web/src/lib/shared.ts"] },
    ],
    ["**/*.tsbuildinfo"],
  );
  const res = resolveOwnership(m, ["apps/web/src/lib/player.ts", "apps/web/src/app/page.tsx", "apps/web/src/lib/shared.ts", "README.md", "apps/web/tsconfig.tsbuildinfo"]);
  assert.equal(res.owners.get("apps/web/src/lib/player.ts"), "play");
  assert.equal(res.owners.get("apps/web/src/app/page.tsx"), "shell");
  assert.deepEqual(res.unowned, ["README.md"]);
  assert.deepEqual(res.ambiguous, [{ file: "apps/web/src/lib/shared.ts", domains: ["play", "other"] }]);
  assert.ok(!res.owners.has("apps/web/tsconfig.tsbuildinfo"));
});

test("compileManifest rejects duplicate or invalid ids", () => {
  assert.throws(() => manifest([{ id: "a", paths: [] }, { id: "a", paths: [] }]), /Duplicate/);
  assert.throws(() => manifest([{ id: "Bad Id", paths: [] }]), /Invalid/);
});

test("Rust catalog routing has its own scope without unrelated runtime contracts", () => {
  const current = compileManifest(JSON.parse(readFileSync(
    new URL("../../agents/domains.json", import.meta.url), "utf8",
  )));
  const paths = [
    "services/catalog-rs/src/lib.rs",
    "services/catalog-rs/src/bootstrap.rs",
    "services/cache-rs/src/lib.rs",
  ];
  const ownership = resolveOwnership(current, paths);
  for (const file of paths) assert.equal(ownership.owners.get(file), "catalog");
  for (const query of ["standalone catalog", "metadata crawler popularity graph", "catalog embeddings"]) {
    const packet = routingPlan(current, ownership.owners, [query]);
    assert.equal(packet.domains[0].id, "catalog", query);
    assert.ok(packet.read.includes("services/catalog-rs/README.md"));
  }
  const packet = routingPlan(current, ownership.owners, [paths[0]]);
  assert.deepEqual(packet.domains.map((domain) => domain.id), ["catalog"]);
  assert.ok(!packet.read.includes("agents/architecture.md"));
});

test("importSpecifiers finds static, type, re-export, side-effect and dynamic imports", () => {
  // Built from parts so the repository's own import scanner does not see a real cross-domain edge here.
  const im = "import";
  const src = `${im} a from "./a";\n${im} type { B } from '@/lib/b';\nexport * from "./c";\n${im} "./d.css";\nconst e = await ${im}("@mint/core/db");\n${im} {\n  f,\n} from "./f";`;
  assert.deepEqual(importSpecifiers(src).sort(), ["./a", "./c", "./d.css", "./f", "@/lib/b", "@mint/core/db"].sort());
});

test("resolveImport resolves relative, alias and workspace subpath exports", () => {
  const files = new Set(["apps/web/src/lib/b.ts", "apps/web/src/components/x/index.tsx", "packages/core/src/db/index.ts", "packages/core/src/index.ts", "packages/example/src/a.ts"]);
  const ws = [
    { dir: "apps/web", name: "@mint/web", exports: {} },
    { dir: "packages/example", name: "@mint/example", exports: {} },
    { dir: "packages/core", name: "@mint/core", exports: { ".": "./src/index.ts", "./db": "./src/db/index.ts" } },
  ];
  assert.equal(resolveImport("@/lib/b", "apps/web/src/app/page.tsx", files, ws), "apps/web/src/lib/b.ts");
  assert.equal(resolveImport("../components/x", "apps/web/src/lib/b.ts", files, ws), "apps/web/src/components/x/index.tsx");
  assert.equal(resolveImport("@mint/core/db", "apps/web/src/lib/b.ts", files, ws), "packages/core/src/db/index.ts");
  assert.equal(resolveImport("@mint/core", "apps/web/src/lib/b.ts", files, ws), "packages/core/src/index.ts");
  assert.equal(resolveImport("./a.js", "packages/example/src/index.ts", files, ws), "packages/example/src/a.ts");
  assert.equal(resolveImport("react", "apps/web/src/lib/b.ts", files, ws), null);
});

test("exportedNames lists declarations and anonymous defaults", () => {
  const src = "export async function a() {}\nexport const b = 1;\nexport type C = 1;\nexport default { d: 1 };";
  assert.deepEqual(exportedNames(src), ["a", "b", "C", "default"]);
  assert.deepEqual(exportedNames("export default function Page() {}"), ["Page"]);
});

test("routeQuery ranks by paths, keywords and file names", () => {
  const m = manifest([
    { id: "playback", keywords: ["queue", "shuffle"], paths: ["web/player*.ts"] },
    { id: "charts", keywords: ["chart", "provider"], paths: ["web/chart*.ts"] },
  ]);
  const owners = new Map([
    ["web/player.ts", "playback"],
    ["web/chart-service.ts", "charts"],
  ]);
  assert.equal(routeQuery(m, owners, ["shuffle the queue"])[0].id, "playback");
  assert.equal(routeQuery(m, owners, ["add a chart provider"])[0].id, "charts");
  assert.equal(routeQuery(m, owners, ["web/chart-service.ts"])[0].id, "charts");
  assert.equal(routeQuery(m, owners, ["web/chart-new.ts"])[0].id, "charts");
  assert.deepEqual(routeQuery(m, owners, ["unrelated words"]), []);
});

test("routingPlan preserves explicit paths, deduplicates guidance and adapts to new domains", () => {
  const m = compileManifest({
    alwaysRead: ["agents/engineering.md"],
    domains: [
      { id: "music", paths: ["music/**"], keywords: ["music", "queue", "shuffle", "audio"], guides: ["agents/engineering.md", "docs/music.md"] },
      { id: "future", paths: ["future/**"], keywords: [], guides: ["docs/future.md"] },
    ],
  });
  const plan = routingPlan(m, new Map([["music/player.ts", "music"], ["future/a.ts", "future"]]), ["music queue shuffle audio", "future/a.ts"]);
  assert.deepEqual(new Set(plan.domains.map((d) => d.id)), new Set(["music", "future"]));
  assert.equal(plan.read.filter((p) => p === "agents/engineering.md").length, 1);
  assert.ok(plan.read.includes("docs/future.md"));
  assert.equal(plan.multiDomain, true);
  assert.deepEqual(routingPlan(m, new Map(), ["unrelated"]).read, ["agents/engineering.md"]);
});

test("routingPlan never drops a low-scoring explicit owner", () => {
  const domains = Array.from({ length: 6 }, (_, i) => ({ id: `area-${i}`, paths: [`area-${i}/**`], keywords: [`topic-${i}`] }));
  const m = compileManifest({ domains });
  const plan = routingPlan(m, new Map(), ["topic-0 topic-1 topic-2 topic-3 topic-4", "area-5/new.ts"]);
  assert.ok(plan.domains.some((d) => d.id === "area-5"));
  assert.ok(plan.domains.length <= 5);
});

test("contextPathAllowed excludes secrets, local artifacts and escaping paths", () => {
  for (const file of [".agent-memory", ".agent-memory/library/task/NOTES.md", "apps/.AGENT-MEMORY/notes.ts", ".env", "apps/web/.env.local", "data/library.json", "private/a.ts", ".copilot/session.json", ".ssh/id_rsa", "keys/release.pem", "keys/release.KEY", "mint.keystore", "credentials.json", "operator-credentials.json", "run.log", "library.sqlite", "package-lock.json", "../README.md", "/etc/passwd", "apps\\secret", "a\nb"]) {
    assert.equal(contextPathAllowed(file), false, file);
  }
  for (const file of ["README.md", ".env.example", "apps/web/src/browser/library-page.tsx", "future/feature.ts"]) {
    assert.equal(contextPathAllowed(file), true, file);
  }
});

test("memoryScope accepts known domains and bounded safe task labels only", () => {
  const m = manifest([{ id: "library", paths: [] }]);
  assert.equal(memoryScope(m, "library", "search-a1"), ".agent-memory/library/search-a1");
  assert.equal(memoryScope(m, "library", "x"), ".agent-memory/library/x");
  assert.equal(memoryScope(m, "library", "a".repeat(64)), `.agent-memory/library/${"a".repeat(64)}`);
  assert.throws(() => memoryScope(m, "../library", "task"), /unknown domain/);
  for (const task of ["", "..", "../outside", "/outside", "a/b", "a\\b", "a\nb", "a\0b", "-a", "a-", "Upper", "a".repeat(65), "$(touch unsafe)", undefined]) {
    assert.throws(() => memoryScope(m, "library", task), /task-id/);
  }
});

function fixtureCheckout(t) {
  const root = fileURLToPath(new URL("../../", import.meta.url));
  const directory = path.join(root, ".agent-memory", `.test-${randomUUID()}`);
  mkdirSync(path.join(directory, "scripts/agents"), { recursive: true });
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  for (const name of ["cli.mjs", "lib.mjs"]) copyFileSync(path.join(root, "scripts/agents", name), path.join(directory, "scripts/agents", name));
  const write = (file, content) => {
    mkdirSync(path.dirname(path.join(directory, file)), { recursive: true });
    writeFileSync(path.join(directory, file), content);
  };
  write(".gitignore", "/.agent-memory/\n");
  write("package.json", '{"workspaces": []}\n');
  write("AGENTS.md", `${GEN_START}\n${GEN_END}\n`);
  write("agents/engineering.md", "# Engineering\n");
  write("agents/working-at-scale.md", "# Working at scale\n");
  for (const id of ["handbook", "library"]) write(`agents/domains/${id}.md`, `# ${id}\n\n${GEN_START}\n${GEN_END}\n`);
  write("agents/domains.json", JSON.stringify({
    alwaysRead: ["agents/engineering.md"],
    domains: [
      { id: "handbook", title: "Handbook", summary: "Agent tooling", paths: ["scripts/**", "agents/**", ".github/**", "AGENTS.md", ".gitignore", "package.json"], keywords: ["tooling"] },
      { id: "library", title: "Library", summary: "Catalog", paths: ["web/**"], keywords: ["catalog"] },
    ],
  }));
  write("web/catalog.ts", "export const catalog = 1;\n");
  const git = (...args) => execFileSync("git", args, { cwd: directory, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  const run = (...args) => execFileSync(process.execPath, [path.join(directory, "scripts/agents/cli.mjs"), ...args], { cwd: directory, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  git("init", "--quiet");
  run("sync");
  git("add", ".");
  git("-c", "user.name=Agent fixture", "-c", "user.email=fixture@example.invalid", "commit", "--quiet", "-m", "Fixture");
  return { directory, write, git, run };
}

test("memory CLI creates isolated ignored templates without overwriting or publishing notes", (t) => {
  const { directory, git, run } = fixtureCheckout(t);
  const command = (...args) => JSON.parse(run("memory", ...args, "--json"));
  assert.throws(() => command("path", "library", "task-a1"), /scope does not exist/);
  const first = command("init", "library", "task-a1");
  assert.deepEqual(first, { domain: "library", task: "task-a1", path: ".agent-memory/library/task-a1", files: ["README.md", "NOTES.md", "HANDOFF.md"], created: ["README.md", "NOTES.md", "HANDOFF.md"], ignored: true });
  const notes = path.join(directory, first.path, "NOTES.md");
  writeFileSync(notes, "Private sentinel: do not publish\n");
  assert.deepEqual(command("init", "library", "task-a1").created, []);
  assert.equal(readFileSync(notes, "utf8"), "Private sentinel: do not publish\n");
  assert.equal(command("path", "library", "task-a1").path, first.path);
  assert.equal(command("init", "library", "task-b2").created.length, 3);
  assert.match(readFileSync(path.join(directory, first.path, "HANDOFF.md"), "utf8"), /Validation: not run/);
  assert.equal(git("status", "--porcelain"), "");
  for (const args of [["init", "unknown", "task"], ["init", "../library", "task"], ["init", "library", "../outside"], ["init", "library", directory], ["init", "library", "a\\b"], ["init", "library", "task", "extra"]]) {
    assert.throws(() => command(...args), /memory|usage/);
  }
  const packet = run("context", "tooling", `${first.path}/NOTES.md`, "--json");
  assert.ok(!packet.includes("Private sentinel"));
  assert.ok(!packet.includes("task-a1"));
  assert.ok(JSON.parse(packet).notes.some((note) => note.includes("memory init")));
  run("check");
});

test("workspace discovery supports explicit paths alongside workspace globs", (t) => {
  const { directory, write } = fixtureCheckout(t);
  write("package.json", '{"workspaces":["web","packages/*","packages/shared"]}\n');
  write("web/package.json", '{"name":"@mint/test-web","scripts":{"test":"tsx --test tests/*.test.ts"}}\n');
  write("packages/shared/package.json", '{"name":"@mint/test-shared"}\n');
  assert.deepEqual(loadWorkspaces(directory).map(({ dir, name }) => [dir, name]), [
    ["packages/shared", "@mint/test-shared"],
    ["web", "@mint/test-web"],
  ]);
});

test("memory CLI rejects symlink directories, dangling links, linked notes and disabled ignores", (t) => {
  const { directory, run, write } = fixtureCheckout(t);
  const root = path.join(directory, ".agent-memory");
  mkdirSync(path.join(directory, "outside"));
  symlinkSync(path.join(directory, "outside"), root);
  assert.throws(() => run("memory", "init", "library", "task"), /unsafe entry/);
  assert.deepEqual(readFileSync(path.join(directory, ".gitignore"), "utf8"), "/.agent-memory/\n");
  rmSync(root);
  mkdirSync(root);
  symlinkSync(path.join(directory, "missing"), path.join(root, "library"));
  assert.throws(() => run("memory", "init", "library", "task"), /unsafe entry/);
  rmSync(path.join(root, "library"));
  mkdirSync(path.join(root, "library"));
  symlinkSync(path.join(directory, "outside"), path.join(root, "library", "task"));
  assert.throws(() => run("memory", "init", "library", "task"), /unsafe entry/);
  assert.throws(() => run("memory", "path", "library", "task"), /unsafe entry/);
  rmSync(path.join(root, "library", "task"));
  mkdirSync(path.join(root, "library", "task"));
  symlinkSync(path.join(directory, "missing"), path.join(root, "library", "task", "NOTES.md"));
  assert.throws(() => run("memory", "init", "library", "task"), /unsafe entry/);
  assert.ok(!existsSync(path.join(root, "library", "task", "README.md")));
  rmSync(root, { recursive: true });
  write(".gitignore", "");
  assert.throws(() => run("memory", "init", "library", "task"), /Git-ignored/);
  assert.ok(!existsSync(root));
});

test("simultaneous initialization uses exclusive creation and preserves a shared task's existing notes", async (t) => {
  const { directory, run } = fixtureCheckout(t);
  const execute = promisify(execFile);
  const results = await Promise.all(Array.from({ length: 2 }, () => execute(process.execPath, [
    path.join(directory, "scripts/agents/cli.mjs"), "memory", "init", "library", "shared-task", "--json",
  ], { cwd: directory, encoding: "utf8" })));
  assert.deepEqual(results.flatMap(({ stdout }) => JSON.parse(stdout).created).sort(), ["HANDOFF.md", "NOTES.md", "README.md"]);
  assert.deepEqual(JSON.parse(run("memory", "init", "library", "shared-task", "--json")).created, []);
});

test("force-tracked memory stays out of public context, maps, graph and checks", (t) => {
  const { directory, run, git, write } = fixtureCheckout(t);
  run("memory", "init", "library", "task");
  write(".agent-memory/library/task/private.ts", 'export const PRIVATE_SENTINEL = 1;\n');
  write("web/catalog.ts", 'export { PRIVATE_SENTINEL } from "../.agent-memory/library/task/private.js";\n');
  git("add", "-f", ".agent-memory/library/task/private.ts");
  for (const operation of ["init", "path"]) assert.throws(() => run("memory", operation, "library", "task"), /tracked local memory/);
  const context = run("context", "catalog", ".agent-memory/library/task/private.ts", "--json");
  assert.ok(!context.includes("PRIVATE_SENTINEL"));
  assert.ok(!context.includes("private.ts"));
  assert.deepEqual(JSON.parse(context).domains[0].contracts, []);
  assert.equal(JSON.parse(context).git.changedFiles, 1);
  const map = run("map", "library");
  assert.ok(!map.includes("PRIVATE_SENTINEL"));
  assert.ok(!map.includes("private.ts"));
  assert.ok(!run("map", "handbook").includes("private.ts"));
  const check = run("check");
  assert.ok(check.includes("agents:check ok"));
  assert.ok(!check.includes("private.ts"));
  const affected = run("affected", "--json");
  assert.ok(!affected.includes("private.ts"));
  assert.equal(JSON.parse(affected).changed, 1);
  // A public-looking symlink must not expose memory through source/export scans.
  symlinkSync(path.join(directory, ".agent-memory/library/task/private.ts"), path.join(directory, "web", "linked.ts"));
  assert.ok(!run("map", "library").includes("PRIVATE_SENTINEL"));
  assert.ok(!run("context", "catalog", "web/linked.ts", "--json").includes("linked.ts"));
});

test("context CLI emits bounded metadata and excludes supplied private paths", () => {
  const cli = fileURLToPath(new URL("./cli.mjs", import.meta.url));
  const run = (...args) => execFileSync(process.execPath, [cli, "context", ...args, "--json"], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  const raw = run("context tooling", "scripts/agents/lib.mjs", ".env", "../private-secret", "/etc/passwd");
  const packet = JSON.parse(raw);
  const currentManifest = compileManifest(JSON.parse(readFileSync(new URL("../../agents/domains.json", import.meta.url), "utf8")));
  const toolingOwner = resolveOwnership(currentManifest, ["scripts/agents/lib.mjs"]).owners.get("scripts/agents/lib.mjs");
  assert.ok(packet.alwaysRead.includes("agents/engineering.md"));
  assert.ok(packet.domains.some((d) => d.id === toolingOwner));
  assert.ok(packet.domains.every((d) => d.contracts.length <= 12 && Array.isArray(d.validation.cmds)));
  assert.equal(typeof packet.git.changedFiles, "number");
  for (const secret of [".env", "private-secret", "/etc/passwd", "export function routingPlan"]) assert.ok(!raw.includes(secret));
  const unmatched = JSON.parse(run("unrelated qzxvbn"));
  assert.equal(unmatched.domains.length, 0);
  assert.ok(unmatched.notes.some((note) => note.includes("No confident match")));
  assert.throws(() => run(), /usage/);
  const markdown = execFileSync(process.execPath, [cli, "context", "context tooling", "scripts/agents/lib.mjs"], { encoding: "utf8" });
  assert.ok(markdown.startsWith("# Focused repository context"));
  assert.ok(markdown.includes(`## ${toolingOwner}`));
  assert.ok(markdown.includes("npm run test:agents"));
});

test("the live map owns browser, Rust bootstrap, and deployment entry points", () => {
  const cli = fileURLToPath(new URL("./cli.mjs", import.meta.url));
  const inputs = {
    "apps/web/src/lib/native-player.ts": "playback",
    "apps/web/src/browser/playlist-detail.tsx": "collections",
    "apps/web/src/browser/acquisition-admin-api.ts": "acquisition",
    "apps/web/src/browser/catalog-pages.tsx": "library",
    "services/bootstrap-rs/migrations/0000_init.sql": "platform",
    "services/realtime-rs/src/lib.rs": "realtime",
    "run-local.sh": "deploy",
    ".github/skills/mint-rust-runtime/SKILL.md": "agent-tooling",
  };
  const result = execFileSync(process.execPath, [cli, "owner", ...Object.keys(inputs), "--json"], { encoding: "utf8" });
  assert.deepEqual(JSON.parse(result), inputs);
});

test("applyToSafe neutralizes minimatch character classes", () => {
  assert.equal(applyToSafe("api/[...path]/route.ts"), "api/?...path?/route.ts");
});

test("replaceBlock swaps only the generated section", () => {
  const doc = `hand\n${GEN_START}\nold\n${GEN_END}\ntail`;
  assert.equal(replaceBlock(doc, `${GEN_START}\nnew\n${GEN_END}`), `hand\n${GEN_START}\nnew\n${GEN_END}\ntail`);
  assert.throws(() => replaceBlock("no markers", "x"), /markers/);
});

// ---------- triage ----------

const triageThresholds = { score: 3, domains: 3, deliverables: 3, readKb: 60, paths: 6 };
const domain = (id, importsFrom = []) => ({ id, card: `agents/domains/${id}.md`, importsFrom });
test("triage keeps small and trace work direct and orchestrates multi-domain, multi-deliverable work", () => {
  const t = triageThresholds;
  assert.equal(triage("fix seek bar jitter", { domains: [domain("mobile-player")], readBytes: 20_000 }, t).decision, "DIRECT");
  const traced = triage("investigate why imports crash", { domains: [domain("library"), domain("acquisition"), domain("platform")], readBytes: 90_000 }, t);
  assert.equal(traced.decision, "DIRECT");
  const big = triage("- add share UI\n- add share endpoint\n- add admin counts", { domains: [domain("mobile-albums", ["mobile-contracts"]), domain("mobile-contracts"), domain("web-shell")], readBytes: 90_000 }, t);
  assert.equal(big.decision, "ORCHESTRATE");
  assert.deepEqual(big.breakdown.map((b) => b.domain).slice(0, 1), ["mobile-contracts"]);
  const cyclic = triage("a; b; c", { domains: [domain("x", ["y"]), domain("y", ["x"]), domain("z")] }, t);
  assert.ok(cyclic.breakdown.every((b, i) => b.dependsOn.every((d) => cyclic.breakdown.slice(0, i).some((p) => p.domain === d))));
});
