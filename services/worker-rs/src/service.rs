use std::path::{Path, PathBuf};
use std::process::Command;

fn exe_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("Cannot locate this program: {e}"))
}

fn run(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).output().map(|o| o.status.success()).unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn log_path(data: &Path) -> PathBuf {
    data.join("worker.log")
}

#[cfg(target_os = "linux")]
fn unit_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("systemd/user/mint-worker.service"))
}

#[cfg(target_os = "linux")]
pub fn install(_data: &Path) -> Result<String, String> {
    let exe = exe_path()?;
    let unit = unit_path().ok_or("Cannot find your config folder")?;
    std::fs::create_dir_all(unit.parent().unwrap()).map_err(|e| e.to_string())?;
    let content = format!(
        "[Unit]\nDescription=Mint volunteer worker\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nExecStart=\"{}\" run\nRestart=always\nRestartSec=10\nNice=10\n\n[Install]\nWantedBy=default.target\n",
        exe.display()
    );
    std::fs::write(&unit, content).map_err(|e| e.to_string())?;
    if !run("systemctl", &["--user", "daemon-reload"]) {
        return Err(format!("Wrote {} but systemd --user is not available. Start the worker manually with `mint-worker run`.", unit.display()));
    }
    if !run("systemctl", &["--user", "enable", "--now", "mint-worker.service"]) {
        return Err("Could not enable the systemd user service. Start the worker manually with `mint-worker run`.".into());
    }
    let _ = run("systemctl", &["--user", "restart", "mint-worker.service"]);
    if let Ok(user) = std::env::var("USER") {
        let _ = run("loginctl", &["enable-linger", &user]);
    }
    Ok("Installed as a systemd user service (starts automatically). Logs: journalctl --user -u mint-worker -f".into())
}

#[cfg(target_os = "linux")]
pub fn uninstall() -> Result<String, String> {
    let _ = run("systemctl", &["--user", "disable", "--now", "mint-worker.service"]);
    if let Some(unit) = unit_path() {
        let _ = std::fs::remove_file(unit);
    }
    let _ = run("systemctl", &["--user", "daemon-reload"]);
    Ok("Autostart removed.".into())
}

#[cfg(target_os = "macos")]
fn plist_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/LaunchAgents/com.mint.worker.plist"))
}

#[cfg(target_os = "macos")]
pub fn install(data: &Path) -> Result<String, String> {
    let exe = exe_path()?;
    let plist = plist_path().ok_or("Cannot find your home folder")?;
    std::fs::create_dir_all(plist.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(data).map_err(|e| e.to_string())?;
    let log = log_path(data);
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>com.mint.worker</string>\n<key>ProgramArguments</key><array><string>{}</string><string>run</string></array>\n<key>RunAtLoad</key><true/>\n<key>KeepAlive</key><true/>\n<key>ProcessType</key><string>Background</string>\n<key>StandardOutPath</key><string>{}</string>\n<key>StandardErrorPath</key><string>{}</string>\n</dict></plist>\n",
        exe.display(),
        log.display(),
        log.display()
    );
    std::fs::write(&plist, content).map_err(|e| e.to_string())?;
    let path = plist.to_string_lossy().to_string();
    let _ = run("launchctl", &["unload", &path]);
    if !run("launchctl", &["load", "-w", &path]) {
        return Err(format!("Wrote {path} but launchctl refused it. Start the worker manually with `mint-worker run`."));
    }
    Ok(format!("Installed as a login item (starts automatically). Logs: {}", log.display()))
}

#[cfg(target_os = "macos")]
pub fn uninstall() -> Result<String, String> {
    if let Some(plist) = plist_path() {
        let _ = run("launchctl", &["unload", "-w", &plist.to_string_lossy()]);
        let _ = std::fs::remove_file(plist);
    }
    Ok("Autostart removed.".into())
}

#[cfg(windows)]
fn startup_script() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\Startup\MintWorker.vbs"))
}

#[cfg(windows)]
pub fn install(_data: &Path) -> Result<String, String> {
    let exe = exe_path()?;
    let script = startup_script().ok_or("Cannot find your Startup folder")?;
    let content = format!("CreateObject(\"WScript.Shell\").Run \"\"\"{}\"\" run\", 0, False\r\n", exe.display());
    std::fs::write(&script, content).map_err(|e| e.to_string())?;
    let _ = Command::new("wscript.exe").arg(&script).spawn();
    Ok("Added to Startup: the worker runs hidden whenever you log in, and was just started.".into())
}

#[cfg(windows)]
pub fn uninstall() -> Result<String, String> {
    if let Some(script) = startup_script() {
        let _ = std::fs::remove_file(script);
    }
    Ok("Autostart removed (a running worker keeps going until you close it).".into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn install(_: &Path) -> Result<String, String> {
    Err("Autostart is not supported on this system; run `mint-worker run` yourself.".into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn uninstall() -> Result<String, String> {
    Err("Autostart is not supported on this system.".into())
}
