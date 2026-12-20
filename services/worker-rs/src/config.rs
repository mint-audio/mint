use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

pub const INVITE_PREFIX: &str = "mintw1.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub server: String,
    pub token: String,
}

#[derive(Deserialize)]
struct Invite {
    u: String,
    t: String,
}

pub fn parse_invite(code: &str) -> Result<Config, String> {
    let compact: String = code.split_whitespace().collect();
    let body = compact
        .strip_prefix(INVITE_PREFIX)
        .ok_or("That doesn't look like a Mint invite code (it should start with mintw1.)")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(body.trim_end_matches('='))
        .map_err(|_| "The invite code is damaged. Please copy it again in full.")?;
    let invite: Invite = serde_json::from_slice(&bytes).map_err(|_| "The invite code is damaged.")?;
    Ok(Config { server: normalize_server(&invite.u)?, token: check_token(&invite.t)? })
}

pub fn check_token(token: &str) -> Result<String, String> {
    let token = token.trim();
    if token.len() < 20 || token.len() > 200 || !token.starts_with("mw_") {
        return Err("The worker token is invalid (it should start with mw_).".into());
    }
    Ok(token.to_string())
}

fn is_local_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00,
        };
    }
    let host = host.to_ascii_lowercase();
    host == "localhost"
        || !host.contains('.')
        || [".local", ".lan", ".internal", ".home.arpa", ".localhost"].iter().any(|s| host.ends_with(s))
}

pub fn normalize_server(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw.trim()).map_err(|_| "The server address is not a valid URL.")?;
    let host = url.host_str().ok_or("The server address has no host.")?;
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err("The server address must not contain credentials, a query or a fragment.".into());
    }
    match url.scheme() {
        "https" => {}
        "http" if is_local_host(host) => {}
        "http" => return Err("Plain http is only allowed for localhost or local-network servers; use https.".into()),
        _ => return Err("The server address must start with https:// (or http:// on a local network).".into()),
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("MINT_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|d| d.join("mint-worker")))
        .unwrap_or_else(|| PathBuf::from(".mint-worker"))
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("MINT_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::data_local_dir().map(|d| d.join("mint-worker")))
        .unwrap_or_else(|| PathBuf::from(".mint-worker-data"))
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn load_from(path: &Path) -> Option<Config> {
    let config: Config = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(Config { server: normalize_server(&config.server).ok()?, token: check_token(&config.token).ok()? })
}

pub fn save_to(path: &Path, config: &Config) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(config).map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn token_hint(token: &str) -> String {
    format!("mw_…{}", &token[token.len().saturating_sub(4)..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite(json: &str) -> String {
        format!("{INVITE_PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
    }

    const TOKEN: &str = "mw_abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";

    #[test]
    fn parses_invite() {
        let code = invite(&format!(r#"{{"u":"https://mint.example.com/","t":"{TOKEN}"}}"#));
        let config = parse_invite(&format!(" {code}\n")).unwrap();
        assert_eq!(config.server, "https://mint.example.com");
        assert_eq!(config.token, TOKEN);
    }

    #[test]
    fn rejects_bad_invites() {
        assert!(parse_invite("hello").is_err());
        assert!(parse_invite("mintw1.!!!").is_err());
        assert!(parse_invite(&invite(r#"{"u":"http://example.com","t":"mw_abcdefghijklmnopqrstuvwxyz"}"#)).is_err());
        assert!(parse_invite(&invite(r#"{"u":"https://a.example","t":"nope"}"#)).is_err());
        assert!(parse_invite(&invite(r#"{"u":"https://user:pw@a.example","t":"mw_abcdefghijklmnopqrstuvwxyz"}"#)).is_err());
    }

    #[test]
    fn allows_http_on_lan_only() {
        for ok in ["http://localhost:3000", "http://192.168.1.5:8080", "http://[::1]:1", "http://nas", "http://box.local"] {
            assert!(normalize_server(ok).is_ok(), "{ok}");
        }
        assert!(normalize_server("http://8.8.8.8").is_err());
        assert!(normalize_server("ftp://localhost").is_err());
    }

    #[test]
    fn config_round_trip() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(".test-tmp-{}", std::process::id()));
        let path = dir.join("nested").join("config.json");
        let config = Config { server: "https://mint.example.com".into(), token: TOKEN.into() };
        save_to(&path, &config).unwrap();
        assert_eq!(load_from(&path), Some(config));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
