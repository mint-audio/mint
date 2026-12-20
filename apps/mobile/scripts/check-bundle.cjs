// Bundles the app as a release does and looks for variables that are set but no longer exist. Taking out code that
// never runs on Android can remove a variable and leave the line that sets it, and then the app crashes as it opens.
const { execFileSync } = require("node:child_process"), fs = require("node:fs"), os = require("node:os"), path = require("node:path");
const parser = require("@babel/parser"), traverse = require("@babel/traverse").default;
const folder = fs.mkdtempSync(path.join(os.tmpdir(), "mint-bundle-"));
try {
  const file = path.join(folder, "app.js");
  execFileSync("npx", ["expo", "export:embed", "--platform", "android", "--dev", "false", "--minify", "true", "--entry-file", "node_modules/expo/AppEntry.js", "--bundle-output", file, "--assets-dest", path.join(folder, "assets")],
    { cwd: path.join(__dirname, ".."), stdio: ["ignore", "ignore", "inherit"], env: { ...process.env, NODE_ENV: "production" } });
  const lost = new Set();
  // Babel's helper sets this one on purpose, and catches the error.
  const known = new Set(["regeneratorRuntime"]);
  traverse(parser.parse(fs.readFileSync(file, "utf8"), { sourceType: "script" }), {
    AssignmentExpression({ node: { left }, scope }) { if (left.type === "Identifier" && !known.has(left.name) && !scope.hasBinding(left.name, true)) lost.add(left.name); },
  });
  if (lost.size) { console.error(`The release build would crash: ${[...lost].join(", ")} is set but was removed. Keep it as a property of an object instead.`); process.exitCode = 1; }
} finally { fs.rmSync(folder, { recursive: true, force: true }); }
