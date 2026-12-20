//! Cloudflare Tunnel connector token and cloudflared command line.
//!
//! The token is written once to `config/cloudflared-token` (0600) and only cloudflared reads it
//! (`--token-file`, cloudflared ≥ 2025.4). It never appears in mint.toml, arguments, the child
//! environment, status output or launcher logs.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::Path;

use anyhow::{bail, Context, Result};

use crate::paths::{self, Home};

/// Minimum cloudflared release with `tunnel run --token-file`.
pub const MIN_VERSION: (u32, u32) = (2025, 4);

/// Accepts the bare token or a pasted install command containing it (`… --token eyJ…`).
pub fn normalize_token(input: &str) -> Result<String> {
    let words: Vec<&str> = input.split_whitespace().collect();
    let token = match words.as_slice() {
        [] => bail!("the tunnel token is empty"),
        [one] => *one,
        many => many
            .iter()
            .copied()
            .find(|w| w.starts_with("eyJ"))
            .context("paste only the tunnel token (it starts with eyJ)")?,
    };
    let charset = token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b));
    if !charset || !(50..=4096).contains(&token.len()) {
        // The value itself is never echoed back.
        bail!(
            "that does not look like a Cloudflare tunnel token (copy the eyJ… value from the tunnel's install command)"
        );
    }
    Ok(token.to_string())
}

pub fn save_token(home: &Home, token: &str) -> Result<()> {
    std::fs::create_dir_all(home.config_dir())?;
    paths::write_private(&home.tunnel_token_file(), token.as_bytes(), 0o600)
        .context("cannot write the tunnel token file")?;
    Ok(())
}

/// Whether a non-empty token file exists; tightens its mode to 0600 if needed.
pub fn has_token(home: &Home) -> bool {
    let path = home.tunnel_token_file();
    let present = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0);
    if present {
        let _ = paths::set_mode(&path, 0o600);
    }
    present
}

/// Reads the token from stdin: a hidden prompt on a terminal, otherwise the first line.
pub fn read_token_input() -> Result<String> {
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        return normalize_token(&line);
    }
    use crossterm::event::{read, Event, KeyCode, KeyEventKind, KeyModifiers};
    use std::io::Write;
    eprint!("Paste the Cloudflare tunnel token (input hidden), then press Enter: ");
    std::io::stderr().flush()?;
    crossterm::terminal::enable_raw_mode()?;
    let mut buffer = String::new();
    let result = loop {
        match read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err(anyhow::anyhow!("cancelled"))
                }
                KeyCode::Esc => break Err(anyhow::anyhow!("cancelled")),
                KeyCode::Backspace => {
                    buffer.pop();
                }
                KeyCode::Char(c) => buffer.push(c),
                _ => {}
            },
            Ok(Event::Paste(text)) => buffer.push_str(&text),
            Ok(_) => {}
            Err(error) => break Err(error.into()),
        }
    };
    let _ = crossterm::terminal::disable_raw_mode();
    eprintln!();
    result?;
    normalize_token(&buffer)
}

/// `cloudflared` arguments: remotely managed tunnel over HTTP/2 (outbound TCP 7844), readiness on
/// a loopback metrics port, and an empty config file so no ~/.cloudflared or /etc config applies.
pub fn cloudflared_args(
    token_file: &Path,
    empty_config: &Path,
    metrics_port: u16,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "tunnel",
        "--no-autoupdate",
        "--protocol",
        "http2",
        "--loglevel",
        "info",
        "--metrics",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(format!("127.0.0.1:{metrics_port}").into());
    args.push("--config".into());
    args.push(empty_config.into());
    args.push("run".into());
    args.push("--token-file".into());
    args.push(token_file.into());
    args
}

/// `cloudflared version 2025.4.0 (built …)` → whether it supports `--token-file`.
pub fn version_supported(text: &str) -> bool {
    let Some(rest) = text.split("version ").nth(1) else {
        return false;
    };
    let mut parts = rest
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .map(|p| p.parse::<u32>().unwrap_or(0));
    match (parts.next(), parts.next()) {
        (Some(year), Some(month)) => (year, month) >= MIN_VERSION,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str =
        "eyJhIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInQiOiJhYmNkZWYtMDEyMyIsInMiOiJzZWNyZXQ9In0=";

    #[test]
    fn token_input_is_validated_without_echo() {
        assert_eq!(normalize_token(&format!("  {TOKEN}\n")).unwrap(), TOKEN);
        assert_eq!(
            normalize_token(&format!("sudo cloudflared service install {TOKEN}")).unwrap(),
            TOKEN
        );
        for bad in ["", "short", "not a token at all", &format!("{TOKEN}'$(x)")] {
            let error = normalize_token(bad).unwrap_err().to_string();
            assert!(
                !error.contains("$(x)") && !error.contains("short"),
                "{error}"
            );
        }
    }

    #[test]
    fn version_gate_requires_token_file_support() {
        assert!(version_supported(
            "cloudflared version 2025.4.0 (built 2025-04-01)"
        ));
        assert!(version_supported("cloudflared version 2026.10.1 (built x)"));
        assert!(!version_supported("cloudflared version 2025.2.1 (built x)"));
        assert!(!version_supported("cloudflared version 2024.12.0"));
        assert!(!version_supported("garbage"));
    }

    #[test]
    fn saved_token_is_private_and_only_referenced_by_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-scratch/tunnel token 'q'");
        let _ = std::fs::remove_dir_all(&dir);
        let home = Home { root: dir.clone() };
        assert!(!has_token(&home));
        save_token(&home, TOKEN).unwrap();
        assert!(has_token(&home));
        let meta = std::fs::metadata(home.tunnel_token_file()).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let args = cloudflared_args(&home.tunnel_token_file(), &dir.join("run/empty.yml"), 59083);
        assert!(args.iter().all(|a| !a.to_string_lossy().contains("eyJ")));
        assert!(args.contains(&OsString::from(home.tunnel_token_file())));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
