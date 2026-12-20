use crate::api::{download_client, Api};
use crate::worker::VERSION;
use std::fs;
use std::io::Read;
use std::process::Command;

const MAX_BINARY_BYTES: u64 = 150 << 20;

pub fn target() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("macos", "x86_64") => "macos-x86_64",
        ("macos", "aarch64") => "macos-aarch64",
        ("windows", "x86_64") => "windows-x86_64.exe",
        _ => return None,
    })
}

pub fn run(server: &str, token: &str) -> Result<String, String> {
    let target = target().ok_or("No prebuilt worker exists for this system.")?;
    let api = Api::new(server, token)?;
    let latest = api.version().map_err(|e| format!("Could not check for updates: {e}"))?;
    if !mint_sources::newer(&latest.version, VERSION) {
        return Ok(format!("Already up to date (version {VERSION})."));
    }
    println!("Updating {VERSION} → {} …", latest.version);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let staged = exe.with_extension("new");
    let response = download_client()?
        .get(format!("{server}/api/agent/v1/download/{target}"))
        .send()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("Download failed: HTTP {}", response.status().as_u16()));
    }
    let mut out = fs::File::create(&staged).map_err(|e| format!("Cannot write {}: {e}", staged.display()))?;
    let copied = std::io::copy(&mut response.take(MAX_BINARY_BYTES + 1), &mut out).map_err(|e| format!("Download interrupted: {e}"))?;
    drop(out);
    if copied > MAX_BINARY_BYTES || copied < 1 << 20 {
        let _ = fs::remove_file(&staged);
        return Err("The downloaded file does not look like a worker binary.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&staged, fs::Permissions::from_mode(0o755));
    }
    let ok = Command::new(&staged).arg("--version").output().map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).starts_with("mint-worker")).unwrap_or(false);
    if !ok {
        let _ = fs::remove_file(&staged);
        return Err("The downloaded worker does not run on this system; keeping the current one.".into());
    }
    #[cfg(windows)]
    {
        let old = exe.with_extension("old");
        let _ = fs::remove_file(&old);
        fs::rename(&exe, &old).map_err(|e| format!("Could not move the old worker aside: {e}"))?;
        if let Err(e) = fs::rename(&staged, &exe) {
            let _ = fs::rename(&old, &exe);
            return Err(format!("Could not install the new worker: {e}"));
        }
    }
    #[cfg(not(windows))]
    fs::rename(&staged, &exe).map_err(|e| format!("Could not install the new worker: {e}"))?;
    Ok(format!("Updated to {}. Restart the worker (or it picks up the new version at next start).", latest.version))
}
