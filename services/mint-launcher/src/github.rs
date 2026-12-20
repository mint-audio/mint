//! Mint is public: reading it needs no account. A private copy is read with the login of the official `gh` CLI,
//! which does everything that needs one: login, repository
//! access checks, releases, and git credentials (`gh auth git-credential`).
//! The launcher never stores or prints tokens.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

pub const HOST: &str = "github.com";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState {
    NotInstalled,
    LoggedOut,
    /// A login exists but GitHub rejects it (expired or revoked).
    Invalid(String),
    LoggedIn(String),
}

impl AuthState {
    pub fn is_ok(&self) -> bool {
        matches!(self, AuthState::LoggedIn(_))
    }
    pub fn describe(&self) -> String {
        match self {
            AuthState::NotInstalled => "GitHub CLI (gh) is not installed".into(),
            AuthState::LoggedOut => "not logged in to GitHub".into(),
            AuthState::Invalid(reason) => format!("GitHub login needed ({reason})"),
            AuthState::LoggedIn(user) => format!("logged in as {user}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoAccess {
    Ok {
        default_branch: String,
        private: bool,
    },
    NoAccess(String),
    AuthNeeded(String),
}

fn gh_command(gh: &Path) -> Command {
    let mut cmd = Command::new(gh);
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN");
    cmd
}

fn output(cmd: &mut Command) -> Result<(bool, String, String)> {
    let out = cmd.stdin(Stdio::null()).output().context("cannot run gh")?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).trim().to_string(),
        String::from_utf8_lossy(&out.stderr).trim().to_string(),
    ))
}

/// Recognises gh / git messages that mean "log in again".
pub fn is_auth_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "bad credentials",
        "http 401",
        "authentication failed",
        "could not read username",
        "could not read password",
        "unable to get password",
        "gh auth login",
        "not logged into",
        "token in default is invalid",
        "the token in",
        "terminal prompts disabled",
        "invalid username or password",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub fn auth_state(gh: Option<&Path>) -> AuthState {
    let Some(gh) = gh else {
        return AuthState::NotInstalled;
    };
    let status = output(gh_command(gh).args(["auth", "status", "--hostname", HOST]));
    match status {
        Ok((true, ..)) => {}
        Ok((false, out, err)) => {
            let text = format!("{out}\n{err}");
            if text.contains("not logged in") || text.contains("You are not logged") {
                return AuthState::LoggedOut;
            }
            return AuthState::Invalid(first_line(&text));
        }
        Err(error) => return AuthState::Invalid(error.to_string()),
    }
    match output(gh_command(gh).args(["api", "user", "--jq", ".login"])) {
        Ok((true, login, _)) if !login.is_empty() => AuthState::LoggedIn(login),
        Ok((_, out, err)) => AuthState::Invalid(first_line(&format!("{err}\n{out}"))),
        Err(error) => AuthState::Invalid(error.to_string()),
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("unknown error")
        .trim_start_matches(['X', '!', ' '])
        .chars()
        .take(160)
        .collect()
}

/// How the repository can be read: by anybody, or with the login of `gh`.
pub fn access(git_bin: &Path, gh: Option<&Path>, repo: &str) -> RepoAccess {
    let refused = match output(git(git_bin, None).args(["ls-remote", "--symref", &repo_url(repo), "HEAD"])) {
        Ok((true, text, _)) => {
            return RepoAccess::Ok { default_branch: head_branch(&text).unwrap_or_else(|| "develop".into()), private: false }
        }
        Ok((false, _, err)) if is_auth_error(&err) => err,
        Ok((false, _, err)) => return RepoAccess::NoAccess(first_line(&err)),
        Err(error) => return RepoAccess::NoAccess(error.to_string()),
    };
    match gh {
        Some(gh) if auth_state(Some(gh)).is_ok() => repo_access(gh, repo),
        Some(_) => RepoAccess::AuthNeeded(format!("{repo} is private or doesn't exist")),
        None => RepoAccess::NoAccess(format!(
            "{repo} is private or doesn't exist. For a private copy, install the GitHub CLI (https://cli.github.com) and run `mint login`. ({})",
            first_line(&refused)
        )),
    }
}

fn head_branch(text: &str) -> Option<String> {
    let name = text.lines().next()?.strip_prefix("ref: refs/heads/")?.split('\t').next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

fn repo_access(gh: &Path, repo: &str) -> RepoAccess {
    let path = format!("repos/{repo}");
    match output(gh_command(gh).args(["api", &path, "--jq", "[.default_branch, .private] | @tsv"]))
    {
        Ok((true, text, _)) => parse_repo_tsv(&text)
            .unwrap_or_else(|| RepoAccess::NoAccess(format!("unexpected response for {repo}"))),
        Ok((false, out, err)) => classify_repo_error(repo, &format!("{err}\n{out}")),
        Err(error) => RepoAccess::NoAccess(error.to_string()),
    }
}

pub fn parse_repo_tsv(text: &str) -> Option<RepoAccess> {
    let mut parts = text.trim().split('\t');
    let branch = parts.next()?.trim().to_string();
    let private = parts.next()?.trim() == "true";
    (!branch.is_empty()).then_some(RepoAccess::Ok {
        default_branch: branch,
        private,
    })
}

pub fn classify_repo_error(repo: &str, text: &str) -> RepoAccess {
    if text.contains("HTTP 404") || text.contains("Not Found") {
        RepoAccess::NoAccess(format!(
            "this GitHub account cannot see {repo}. Ask an owner to grant access, or log in with another account."
        ))
    } else if is_auth_error(text) {
        RepoAccess::AuthNeeded(first_line(text))
    } else {
        RepoAccess::NoAccess(first_line(text))
    }
}

/// Interactive browser login; must run with the terminal in normal (cooked) mode.
pub fn login_interactive(gh: &Path) -> Result<()> {
    let status = Command::new(gh)
        .args([
            "auth",
            "login",
            "--hostname",
            HOST,
            "--git-protocol",
            "https",
            "--web",
        ])
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("cannot run gh auth login")?;
    if !status.success() {
        bail!("gh auth login did not complete");
    }
    Ok(())
}

pub fn logout_interactive(gh: &Path) -> Result<()> {
    let status = Command::new(gh)
        .args(["auth", "logout", "--hostname", HOST])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("cannot run gh auth logout")?;
    if !status.success() {
        bail!("gh auth logout failed");
    }
    Ok(())
}

pub fn repo_url(repo: &str) -> String {
    format!("https://{HOST}/{repo}.git")
}

/// Environment variable carrying the gh path to the credential helper.
pub const GH_BIN_ENV: &str = "MINT_GH_BIN";
const GH_HELPER: &str = "!\"$MINT_GH_BIN\" auth git-credential";

/// A git command that asks nobody, or with `gh` authenticates through it only (any other helper is reset,
/// prompts are disabled, and no token appears in arguments or config files).
pub fn git(git: &Path, gh: Option<&Path>) -> Command {
    let mut cmd = Command::new(git);
    cmd.arg("-c").arg("credential.helper=");
    cmd.arg("-c")
        .arg(format!("credential.https://{HOST}.helper="));
    if let Some(gh) = gh {
        // Constant helper text; the gh path travels as an opaque environment value so no
        // character in it is ever parsed by the shell git uses for `!` helpers.
        cmd.arg("-c")
            .arg(format!("credential.https://{HOST}.helper={GH_HELPER}"));
        cmd.env(GH_BIN_ENV, gh);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GH_PROMPT_DISABLED", "1")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS");
    cmd
}

/// Latest published release tag, or None when the repository has no releases.
pub fn latest_release(curl: Option<&Path>, gh: Option<&Path>, repo: &str) -> Result<Option<String>> {
    if let Some(curl) = curl {
        let page = format!("https://{HOST}/{repo}/releases/latest");
        let (ok, to, _) = output(Command::new(curl).args(["-sS", "--proto", "=https", "--max-time", "30", "-o", "/dev/null", "-w", "%{redirect_url}", &page]))?;
        // It leads to the release, or to the empty list. A private repository leads nowhere.
        if ok && !to.is_empty() {
            return Ok(release_tag(&to));
        }
    }
    let Some(gh) = gh else {
        bail!("cannot read the releases of {repo}");
    };
    let (ok, out, err) = output(gh_command(gh).args([
        "release", "view", "--repo", repo, "--json", "tagName", "--jq", ".tagName",
    ]))?;
    if ok {
        return Ok((!out.is_empty()).then_some(out));
    }
    if err.contains("release not found") || err.contains("Not Found") {
        return Ok(None);
    }
    if is_auth_error(&err) {
        bail!("GitHub login needed: {}", first_line(&err));
    }
    bail!("gh release view failed: {}", first_line(&err))
}

fn release_tag(address: &str) -> Option<String> {
    let tag = address.split_once("/releases/tag/")?.1;
    (!tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))).then(|| tag.to_owned())
}

pub fn gh_path(tools_gh: &Option<PathBuf>) -> Result<&Path> {
    tools_gh
        .as_deref()
        .context("the GitHub CLI (gh) is not installed. Only a private copy of Mint needs it: https://cli.github.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_public_repository_says() {
        assert_eq!(head_branch("ref: refs/heads/develop\tHEAD\nabc\tHEAD").as_deref(), Some("develop"));
        assert_eq!(head_branch("abc\tHEAD"), None);
        assert_eq!(release_tag("https://github.com/o/r/releases/tag/v3.9.0").as_deref(), Some("v3.9.0"));
        assert_eq!(release_tag("https://github.com/o/r/releases"), None);
        assert_eq!(release_tag("https://github.com/o/r/releases/tag/--upload-pack=x y"), None);
    }

    #[test]
    fn classifies_repo_errors() {
        assert_eq!(
            parse_repo_tsv("dev\ttrue\n"),
            Some(RepoAccess::Ok {
                default_branch: "dev".into(),
                private: true
            })
        );
        assert!(parse_repo_tsv("").is_none());
        assert!(matches!(
            classify_repo_error("o/r", "gh: Not Found (HTTP 404)"),
            RepoAccess::NoAccess(msg) if msg.contains("cannot see o/r")
        ));
        assert!(matches!(
            classify_repo_error("o/r", "gh: Bad credentials (HTTP 401)"),
            RepoAccess::AuthNeeded(_)
        ));
    }

    #[test]
    fn detects_auth_failures() {
        assert!(is_auth_error(
            "fatal: Authentication failed for 'https://github.com/o/r.git/'"
        ));
        assert!(is_auth_error(
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled"
        ));
        assert!(is_auth_error("fatal: unable to get password from user"));
        assert!(!is_auth_error(
            "fatal: unable to access: Could not resolve host"
        ));
    }

    #[test]
    fn git_command_never_contains_tokens() {
        let cmd = git(Path::new("/usr/bin/git"), Some(Path::new("/usr/bin/gh")));
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args[1], "credential.helper=");
        assert_eq!(args[3], "credential.https://github.com.helper=");
        assert_eq!(
            args[5],
            "credential.https://github.com.helper=!\"$MINT_GH_BIN\" auth git-credential"
        );
        let env: Vec<_> = cmd.get_envs().collect();
        assert!(env.contains(&(
            std::ffi::OsStr::new(GH_BIN_ENV),
            Some(std::ffi::OsStr::new("/usr/bin/gh"))
        )));
    }

    /// Runs real `git credential fill` with a fake gh whose path contains quotes, spaces and
    /// shell syntax; the helper must reach exactly that program.
    #[test]
    fn credential_helper_survives_an_adversarial_gh_path() {
        use std::os::unix::fs::PermissionsExt;
        let Some(git_bin) = std::env::var_os("PATH").and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("git"))
                .find(|g| g.is_file())
        }) else {
            eprintln!("skipping: git not found");
            return;
        };
        let root = std::env::temp_dir().join(format!("mint launcher's git {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(r#"it's "gh" $(touch pwned) `x` ; dir"#);
        std::fs::create_dir_all(&dir).unwrap();
        let gh = dir.join("gh");
        std::fs::write(
            &gh,
            "#!/bin/sh\n[ \"$1 $2 $3\" = 'auth git-credential get' ] || exit 3\necho username=fake-user\necho password=fake-not-a-token\n",
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cmd = git(&git_bin, Some(&gh));
        cmd.args(["credential", "fill"])
            .current_dir(&root)
            .env("HOME", &root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"protocol=https\nhost=github.com\n\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("username=fake-user"),
            "{stdout} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!root.join("pwned").exists() && !dir.join("pwned").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
