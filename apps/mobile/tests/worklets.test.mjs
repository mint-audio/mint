// A UI-thread callback that calls an ordinary function closes the Android app; the browser preview hides it.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import test from "node:test";

const require = createRequire(import.meta.url);
const babel = createRequire(require.resolve("expo/package.json"))("@babel/core");
const traverse = babel.traverse;
const root = new URL("../src", import.meta.url).pathname;
const SAFE = /^(react-native-reanimated|react-native-worklets|react-native-gesture-handler)$/;

const here = new URL(import.meta.url).pathname;
function parse(code, filename) {
  return babel.parseSync(code, { filename, babelrc: false, configFile: false,
    parserOpts: { plugins: ["typescript", "jsx"] } });
}

/** Plain functions called from this file's worklets. */
export function unsafeCalls(code, filename = here) {
  const source = parse(code, filename), out = babel.transformSync(code, { filename, babelrc: false, configFile: false,
    parserOpts: { plugins: ["typescript", "jsx"] }, plugins: [require.resolve("react-native-worklets/plugin")] });
  const found = new Map();
  traverse(source, { enter(path) {
    for (const [name, binding] of Object.entries(path.scope.bindings)) {
      if (!found.has(name)) found.set(name, []);
      if (!found.get(name).includes(binding)) found.get(name).push(binding);
    }
  } });
  const bad = new Set();
  for (const [, quoted] of out.code.matchAll(/code: ("(?:[^"\\\\]|\\\\.)*")/g)) {
    const worklet = JSON.parse(quoted), names = worklet.match(/const\s*\{([^}]*)\}\s*=\s*this\.__closure/)?.[1].split(",") ?? [];
    for (const name of names.map(item => item.split(":")[0].trim()).filter(Boolean)) {
      if (!new RegExp(`(?<![.\\w$])${name.replaceAll("$", "\\$")}\\(`).test(worklet)) continue;
      const safe = (found.get(name) ?? []).some(({ path }) => path.parentPath?.isImportDeclaration()
        ? SAFE.test(path.parentPath.node.source.value)
        : /["']worklet["']/.test(code.slice(path.node.start, path.node.end)));
      if (!safe) bad.add(name);
    }
  }
  return [...bad];
}

test("finds a plain function called on the UI thread", () => {
  const code = directive => `import { useAnimatedStyle } from "react-native-reanimated";
    const half = (x) => { ${directive} return x / 2; };
    export const useIt = y => useAnimatedStyle(() => ({ opacity: half(y.value) }));`;
  assert.deepEqual(unsafeCalls(code("")), ["half"]);
  assert.deepEqual(unsafeCalls(code('"worklet";')), []);
});

test("UI-thread callbacks only call functions that can run there", () => {
  const files = readdirSync(root, { recursive: true }).filter(file => /\.tsx?$/.test(file));
  for (const file of files) {
    const code = readFileSync(join(root, file), "utf8");
    if (/reanimated|gesture-handler/.test(code)) assert.deepEqual(unsafeCalls(code, join(root, file)), [], file);
  }
});
