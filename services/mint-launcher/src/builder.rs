//! Builds releases (static web + Rust binaries).

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::github;
use crate::proc;
use crate::report::Reporter;
use crate::services::Ctx;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct ReleaseInfo {
    pub sha: String,
    pub describe: String,
    pub reference: String,
    pub subject: String,
    pub built_at: u64,
}

impl ReleaseInfo {
    pub fn short(&self) -> &str {
        &self.sha[..self.sha.len().min(10)]
    }
}

pub fn read_release(dir: &Path) -> Option<ReleaseInfo> {
    let text = std::fs::read_to_string(dir.join("release.json")).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn fnv(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn target_dir(ctx: &Ctx) -> PathBuf {
    std::env::var_os("MINT_CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.home.build().join("target"))
}

pub fn git_bin(ctx: &Ctx) -> Result<&Path> {
    ctx.tools.git.as_deref().context("git not found (mint doctor)")
}

/// Git for what is on this computer already; `update` fetches.
pub fn git_cmd(ctx: &Ctx) -> Result<Command> {
    Ok(github::git(git_bin(ctx)?, None))
}

/// Checks the requested commit out into `worktree`, keeping only what `keep` names of earlier builds.
pub fn prepare_worktree(
    ctx: &Ctx,
    worktree: &Path,
    sha: &str,
    keep: &[&str],
    reporter: &Reporter,
    log: Option<&Path>,
) -> Result<()> {
    let src = ctx.home.src();
    if worktree.join(".git").exists() {
        let refresh = || -> Result<()> {
            let mut cmd = git_cmd(ctx)?;
            cmd.arg("-C").arg(worktree).args(["checkout", "--force", "--detach", sha]);
            proc::run_logged(&mut cmd, reporter, log)?;
            let mut clean = git_cmd(ctx)?;
            clean
                .arg("-C")
                .arg(worktree)
                .args(["clean", "-fdxq"])
                .args(keep.iter().flat_map(|name| ["-e", name]));
            proc::run_logged(&mut clean, reporter, log)
        };
        match refresh() {
            Ok(()) => return Ok(()),
            // Something cut the last build short. No later one would work either, so begin with a new folder.
            Err(error) => reporter.line(format!("{error:#}; starting over with a new folder")),
        }
    }
    if worktree.exists() {
        std::fs::remove_dir_all(worktree)?;
    }
    let mut prune = git_cmd(ctx)?;
    prune.arg("-C").arg(&src).args(["worktree", "prune"]);
    let _ = proc::capture(&mut prune);
    let mut cmd = git_cmd(ctx)?;
    cmd.arg("-C")
        .arg(&src)
        .args(["worktree", "add", "--force", "--detach"])
        .arg(worktree)
        .arg(sha);
    proc::run_logged(&mut cmd, reporter, log)
}

pub fn build_command(ctx: &Ctx, program: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .env("PATH", ctx.tools.build_env_path())
        .env("CARGO_TARGET_DIR", target_dir(ctx))
        .env("CI", "1");
    if std::env::var_os("npm_config_cache").is_none() {
        cmd.env("npm_config_cache", ctx.home.cache().join("npm"));
    }
    cmd
}

/// Installs the packages of `dir`, unless its lock file is still the one they came from.
pub fn npm_ci(ctx: &Ctx, dir: &Path, reporter: &Reporter, log: Option<&Path>) -> Result<()> {
    let npm = ctx.tools.npm().context("npm not found (mint doctor)")?;
    let lock = std::fs::read(dir.join("package-lock.json")).context("package-lock.json missing")?;
    let marker = dir.join("node_modules/.mint-lock-hash");
    let lock_hash = fnv(&lock);
    if std::fs::read_to_string(&marker).ok().as_deref() == Some(lock_hash.as_str()) {
        return Ok(());
    }
    reporter.step("Installing dependencies (npm ci)");
    let mut cmd = build_command(ctx, &npm, dir);
    cmd.env("ONNXRUNTIME_NODE_INSTALL_CUDA", "skip")
        .args(["ci", "--no-audit", "--no-fund", "--loglevel=error"]);
    proc::run_logged(&mut cmd, reporter, log)?;
    Ok(std::fs::write(&marker, &lock_hash)?)
}

/// Builds `worktree` into `releases/<sha>` (atomic: built in `<sha>.partial`, then renamed).
pub fn build_release(
    ctx: &Ctx,
    worktree: &Path,
    info: &ReleaseInfo,
    reporter: &Reporter,
) -> Result<PathBuf> {
    let dest = ctx.home.releases().join(&info.sha);
    if dest.join("release.json").exists() {
        reporter.line(format!("Release {} already built", info.short()));
        return Ok(dest);
    }
    let node = ctx
        .tools
        .node()
        .context("node ≥22 not found (mint doctor)")?;
    let cargo = ctx
        .tools
        .cargo
        .clone()
        .context("cargo not found (mint doctor)")?;
    let log = ctx.home.log("build");
    let partial = ctx.home.releases().join(format!("{}.partial", info.sha));
    if partial.exists() {
        std::fs::remove_dir_all(&partial)?;
    }
    std::fs::create_dir_all(partial.join("bin"))?;

    npm_ci(ctx, worktree, reporter, Some(&log))?;
    reporter.step("Building the web app");
    let mut cmd = build_command(ctx, &node, worktree);
    cmd.arg("apps/web/scripts/build-static.mjs")
        .env("MINT_STATIC_OUTPUT", partial.join("web"));
    proc::run_logged(&mut cmd, reporter, Some(&log))?;
    if !partial.join("web/index.html").exists() {
        bail!("web build produced no index.html");
    }

    let crates: [(&str, &str, &str); 3] = [
        ("services/mintd-rs", "mintd-rs", "mintd"),
        ("services/media-rs", "mint-media", "mint-media"),
        ("services/mint-launcher", "mint", "mint"),
    ];
    for (dir, binary, installed) in crates {
        let manifest = worktree.join(dir).join("Cargo.toml");
        if !manifest.exists() {
            if installed == "mint" {
                reporter
                    .line("  (this version has no launcher crate; keeping the current launcher)");
                continue;
            }
            bail!("{} is missing", manifest.display());
        }
        reporter.step(format!("Compiling {binary} (cargo build --release)"));
        let mut cmd = build_command(ctx, &cargo, worktree);
        cmd.args(["build", "--release", "--locked", "--manifest-path"])
            .arg(&manifest);
        proc::run_logged(&mut cmd, reporter, Some(&log))?;
        let built = target_dir(ctx).join("release").join(binary);
        std::fs::copy(&built, partial.join("bin").join(installed))
            .with_context(|| format!("cannot copy {}", built.display()))?;
    }
    let json = serde_json::to_string_pretty(info)?;
    std::fs::write(partial.join("release.json"), json)?;
    std::fs::rename(&partial, &dest)?;
    reporter.line(format!("Release {} ready", info.short()));
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable() {
        assert_eq!(fnv(b""), "cbf29ce484222325");
        assert_ne!(fnv(b"a"), fnv(b"b"));
    }
}
