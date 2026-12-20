// Hermetic tests for run-local.sh: every external program (sudo, apt, curl, gh, git, cargo…)
// is a recording mock on a restricted PATH; nothing is installed and nothing touches the network.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const REAL = ["bash", "env", "mkdir", "mktemp", "rm", "chmod", "install", "cat", "dirname", "find", "tail", "sha256sum", "uname", "cp", "mv", "printf"];

function which(name) {
  for (const dir of (process.env.PATH ?? "").split(":")) {
    const file = path.join(dir, name);
    if (dir && existsSync(file)) return file;
  }
  return null;
}

function script(file, body) {
  rmSync(file, { force: true });
  writeFileSync(file, `#!/bin/sh\n${body}\n`);
  chmodSync(file, 0o755);
}

const logArgs = (name) => `printf '${name}' >>"$LOG"; for a; do printf ' [%s]' "$a" >>"$LOG"; done; echo >>"$LOG"`;
const RUSTUP_INIT = `#!/bin/sh\n${logArgs("rustup-init")}\nmkdir -p "$HOME/.cargo/bin" && cp "$LATER/cargo" "$HOME/.cargo/bin/cargo"\n`;

/** A scratch world whose mock bin dir (so the gh path) and home contain quotes, spaces and shell syntax. */
function world({ rustupSum, mintChannel, withoutGit = false, isPrivate = false } = {}) {
  const dir = mkdtempSync(path.join(root, ".mint-run-local-test-"));
  const bin = path.join(dir, `bin it's "x" $(nope)`);
  const later = path.join(dir, "later");
  const boot = path.join(dir, "boot");
  const home = path.join(dir, `home 'quoted' dir`);
  const user = path.join(dir, "user");
  const log = path.join(dir, "log");
  for (const d of [bin, later, boot, user]) mkdirSync(d);
  for (const tool of REAL) {
    const real = which(tool);
    if (real) symlinkSync(real, path.join(bin, tool));
  }
  // A copy outside the checkout, so the script clones src/ itself.
  copyFileSync(path.join(root, "run-local.sh"), path.join(boot, "run-local.sh"));
  script(path.join(bin, "id"), `echo 1000`);
  script(path.join(bin, "cc"), `exit 0`);
  script(path.join(bin, "dpkg"), `echo amd64`);
  script(path.join(bin, "sudo"), `${logArgs("sudo")}
if [ "$2" = install ] && [ "$3" = -m ]; then cat "$6" >>"$LOG"; fi
if [ "$2 $3" = "apt-get install" ]; then cp "$LATER/git" "$BIN/git"; fi`);
  script(path.join(bin, "curl"), `${logArgs("curl")}
out=""; prev=""; for a; do [ "$prev" = -o ] && out="$a"; prev="$a"; url="$a"; done
case "$url" in
  *rustup-init.sha256) printf '%s  *rustup-init\\n' "$RUSTUP_SUM" >"$out" ;;
  *rustup-init) cp "$LATER/rustup-init" "$out" ;;
  *) echo fake-key >"$out" ;;
esac`);
  script(path.join(withoutGit ? later : bin, "git"), `${logArgs("git")}
case " $* " in *" ls-remote "*) ${isPrivate ? `echo "fatal: could not read Username for 'https://github.com'" >&2; exit 128` : "exit 0"} ;; esac
printf 'MINT_GH_BIN=[%s]\\n' "$MINT_GH_BIN" >>"$LOG"
for a; do dest="$a"; done
mkdir -p "$dest/.git" "$dest/services/mint-launcher/src" && : >"$dest/services/mint-launcher/Cargo.toml"`);
  script(path.join(later, "gh"), logArgs("gh"));
  writeFileSync(path.join(later, "rustup-init"), RUSTUP_INIT);
  script(path.join(later, "mint"), logArgs("launcher"));
  script(path.join(later, "cargo"), `${logArgs("cargo")}
mkdir -p "$CARGO_TARGET_DIR/release" && cp "$LATER/mint" "$CARGO_TARGET_DIR/release/mint"`);
  const sum = rustupSum ?? createHash("sha256").update(RUSTUP_INIT).digest("hex");
  const run = (...args) => spawnSync(path.join(bin, "bash"), [path.join(boot, "run-local.sh"), "--home", home, "-y", ...args], {
    encoding: "utf8",
    cwd: dir,
    env: { PATH: bin, HOME: user, LOG: log, BIN: bin, LATER: later, RUSTUP_SUM: sum, ...(mintChannel ? { MINT_CHANNEL: mintChannel } : {}), MINT_CARGO_TARGET_DIR: path.join(dir, "target") },
  });
  const lines = () => (existsSync(log) ? readFileSync(log, "utf8").split("\n") : []);
  return { dir, bin, home, run, lines, cleanup: () => rmSync(dir, { recursive: true, force: true }) };
}

const debianLike = process.platform === "linux" && existsSync("/etc/os-release")
  && /^(ID|ID_LIKE)=.*\b(debian|ubuntu)\b/m.test(readFileSync("/etc/os-release", "utf8"));
const staged = (home) => readdirSync(home).filter((name) => name.startsWith(".bootstrap-"));

test("refuses a non-Linux system before creating the home folder", () => {
  const w = world();
  try {
    script(path.join(w.bin, "uname"), "echo Darwin");
    const result = w.run("status");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /runs on Linux only .*\/proc.*this system is Darwin/);
    assert.equal(existsSync(w.home), false);
    assert.deepEqual(w.lines().filter(Boolean), []);
  } finally {
    w.cleanup();
  }
});

test("installs prerequisites as argument vectors into a quoted home, without any GitHub login", { skip: !debianLike && "needs a Debian/Ubuntu /etc/os-release" }, () => {
  const w = world({ withoutGit: true });
  try {
    const result = w.run("status");
    assert.equal(result.status, 0, result.stderr);
    const log = w.lines();
    const has = (line) => assert.ok(log.includes(line), `missing ${line}\n${log.join("\n")}`);
    has("sudo [--] [apt-get] [update]");
    has("sudo [--] [apt-get] [install] [-y] [curl] [ca-certificates] [git]");
    assert.equal(log.some((l) => l.includes("github-cli") || l.startsWith("gh ")), false, "nobody needs a GitHub login");
    assert.ok(log.some((l) => l.startsWith("rustup-init ") && l.endsWith(" [-y] [--profile] [minimal]")));
    has(`git [-c] [credential.helper=] [-c] [credential.https://github.com.helper=] [clone] [--branch] [develop] [https://github.com/mint-audio/mint.git] [${path.join(w.home, "src")}]`);
    has(`launcher [--home] [${w.home}] [status]`);
    assert.deepEqual(staged(w.home), []);
  } finally {
    w.cleanup();
  }
});

test("clones the dev branch when MINT_CHANNEL=dev", { skip: !debianLike && "needs a Debian/Ubuntu /etc/os-release" }, () => {
  const w = world({ mintChannel: "dev" });
  try {
    const result = w.run("status");
    assert.equal(result.status, 0, result.stderr);
    assert.ok(
      w.lines().includes(`git [-c] [credential.helper=] [-c] [credential.https://github.com.helper=] [clone] [--branch] [dev] [https://github.com/mint-audio/mint.git] [${path.join(w.home, "src")}]`),
      w.lines().join("\n"),
    );
  } finally {
    w.cleanup();
  }
});

test("reads a private copy through gh, whose path stays opaque, and says what is missing without it", { skip: !debianLike && "needs a Debian/Ubuntu /etc/os-release" }, () => {
  const w = world({ isPrivate: true });
  try {
    const refused = w.run("status");
    assert.notEqual(refused.status, 0);
    assert.match(refused.stderr, /is private or doesn't exist.*GitHub CLI/);
    copyFileSync(path.join(w.dir, "later", "gh"), path.join(w.bin, "gh"));
    chmodSync(path.join(w.bin, "gh"), 0o755);
    const result = w.run("status");
    assert.equal(result.status, 0, result.stderr);
    const log = w.lines();
    assert.ok(log.includes(`git [-c] [credential.helper=] [-c] [credential.https://github.com.helper=] [-c] [credential.https://github.com.helper=!"$MINT_GH_BIN" auth git-credential] [clone] [--branch] [develop] [https://github.com/mint-audio/mint.git] [${path.join(w.home, "src")}]`), log.join("\n"));
    assert.ok(log.includes(`MINT_GH_BIN=[${path.join(w.bin, "gh")}]`), log.join("\n"));
  } finally {
    w.cleanup();
  }
});

test("the constant credential helper runs a gh whose path contains quotes and shell syntax", { skip: !which("git") && "git not installed" }, () => {
  const w = world();
  try {
    const gh = path.join(w.bin, "gh");
    script(gh, `[ "$1 $2 $3" = "auth git-credential get" ] || exit 3\necho username=fake-user\necho password=fake-not-a-token`);
    const helper = readFileSync(path.join(root, "run-local.sh"), "utf8").match(/'(credential\.https:\/\/github\.com\.helper=![^']*)'/)[1];
    const result = spawnSync(which("git"), ["-c", "credential.helper=", "-c", "credential.https://github.com.helper=", "-c", helper, "credential", "fill"], {
      encoding: "utf8",
      cwd: w.dir,
      input: "protocol=https\nhost=github.com\n\n",
      env: { PATH: process.env.PATH, HOME: w.dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null", GIT_TERMINAL_PROMPT: "0", MINT_GH_BIN: gh },
    });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /username=fake-user/);
    assert.equal(existsSync(path.join(w.dir, "nope")), false);
  } finally {
    w.cleanup();
  }
});

test("a rustup-init checksum mismatch stops before running it and removes the staging folder", { skip: !debianLike && "needs a Debian/Ubuntu /etc/os-release" }, () => {
  const w = world({ rustupSum: "0".repeat(64) });
  try {
    const result = w.run("status");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /checksum mismatch/);
    assert.match(result.stderr, /install step failed: install Rust/);
    assert.equal(w.lines().some((l) => l.startsWith("rustup-init ") || l.startsWith("launcher ")), false);
    assert.deepEqual(staged(w.home), []);
  } finally {
    w.cleanup();
  }
});

test("installs only Rust without sudo when nothing else is missing", { skip: !debianLike && "needs a Debian/Ubuntu /etc/os-release" }, () => {
  const w = world();
  try {
    rmSync(path.join(w.bin, "sudo"));
    copyFileSync(path.join(w.dir, "later", "gh"), path.join(w.bin, "gh"));
    chmodSync(path.join(w.bin, "gh"), 0o755);
    script(path.join(w.bin, "curl"), `${logArgs("curl")}
out=""; prev=""; for a; do [ "$prev" = -o ] && out="$a"; prev="$a"; url="$a"; done
case "$url" in
  *rustup-init.sha256) printf '%s  *rustup-init\\n' "$RUSTUP_SUM" >"$out" ;;
  *) cp "$LATER/rustup-init" "$out" ;;
esac`);
    const result = w.run("status");
    assert.equal(result.status, 0, result.stderr);
    const log = w.lines();
    assert.equal(log.some((l) => l.startsWith("sudo ")), false);
    assert.ok(log.some((l) => l.startsWith("rustup-init ")), log.join("\n"));
    assert.ok(log.includes(`launcher [--home] [${w.home}] [status]`), log.join("\n"));
  } finally {
    w.cleanup();
  }
});
