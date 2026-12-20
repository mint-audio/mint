mod analysis;
mod api;
mod config;
mod host;
mod job;
mod limits;
mod offers;
mod plugins;
mod service;
mod songs;
mod tools;
mod update;
mod worker;

use config::Config;
use std::io::{BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const HELP: &str = "mint-worker — help your Mint server find and analyse music

USAGE
  mint-worker                  start working (asks for an invite code the first time)
  mint-worker join <code>      save an invite code
  mint-worker run              start working
  mint-worker status           show settings and detected tools (alias: --dry-run)
  mint-worker install-service  start automatically at login
  mint-worker uninstall-service
  mint-worker update           download the latest worker from your server

SONGS come from plugins that you choose; your server can't install any.
  mint-worker source           the places plugins come from
  mint-worker source add <address>, source remove <name>
  mint-worker plugins          what is installed, and what there is
  mint-worker plugins install <id>, update [<id>], remove <id>
  mint-worker plugins update --auto on|off    newer versions by themselves
  mint-worker plugins login <id>, logout <id>, status <id>
                               the plugin's account; it stays on this computer
  mint-worker plugins allow <id>, forbid <id> whether it may help your server
  mint-worker limits [--data 5GB] [--speed 2MB] [--hours 22:00-07:00]
                               how much a day, how fast, and when; `off` ends one

OPTIONS
  --server <url> --token <mw_…>   connect without an invite (or MINT_URL / MINT_WORKER_TOKEN)
  MINT_INVITE                     invite code via environment
  MINT_CONFIG_DIR / MINT_DATA_DIR override where settings and tools live";

struct Args {
    command: Option<String>,
    positional: Vec<String>,
    server: Option<String>,
    token: Option<String>,
    dry_run: bool,
}

fn parse_args(raw: Vec<String>) -> Result<Args, String> {
    let mut args = Args { command: None, positional: Vec::new(), server: None, token: None, dry_run: false };
    let mut iter = raw.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--server" => args.server = Some(iter.next().ok_or("--server needs a value")?),
            "--token" => args.token = Some(iter.next().ok_or("--token needs a value")?),
            "--dry-run" => args.dry_run = true,
            "-h" | "--help" | "help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" | "version" => {
                println!("mint-worker {}", worker::VERSION);
                std::process::exit(0);
            }
            _ if arg.starts_with("--server=") => args.server = Some(arg["--server=".len()..].to_string()),
            _ if arg.starts_with("--token=") => args.token = Some(arg["--token=".len()..].to_string()),
            _ if arg.starts_with("--") => return Err(format!("Unknown option {arg}. Try --help.")),
            _ if args.command.is_none() => args.command = Some(arg),
            _ => args.positional.push(arg),
        }
    }
    Ok(args)
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn prompt_invite() -> Result<Config, String> {
    if !std::io::stdin().is_terminal() {
        return Err("No saved setup found. Run `mint-worker join <invite code>` or set MINT_INVITE.".into());
    }
    say!("Welcome to Mint Worker!\n");
    say!("Paste the invite code your Mint admin gave you (it starts with mintw1.)");
    for _ in 0..5 {
        print!("Invite code: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("No invite code entered.".into());
        }
        match config::parse_invite(&line) {
            Ok(config) => return Ok(config),
            Err(e) => say!("{e}\n"),
        }
    }
    Err("Too many attempts.".into())
}

fn resolve(args: &Args, allow_prompt: bool) -> Result<Config, String> {
    if args.server.is_some() || args.token.is_some() || (env("MINT_URL").is_some() && env("MINT_WORKER_TOKEN").is_some()) {
        let server = args.server.clone().or_else(|| env("MINT_URL")).ok_or("--token needs --server (or MINT_URL)")?;
        let token = args.token.clone().or_else(|| env("MINT_WORKER_TOKEN")).ok_or("--server needs --token (or MINT_WORKER_TOKEN)")?;
        return Ok(Config { server: config::normalize_server(&server)?, token: config::check_token(&token)? });
    }
    let path = config::config_path();
    if let Some(code) = env("MINT_INVITE") {
        let invited = config::parse_invite(&code)?;
        if config::load_from(&path).as_ref() != Some(&invited) {
            config::save_to(&path, &invited)?;
        }
        return Ok(invited);
    }
    if let Some(saved) = config::load_from(&path) {
        return Ok(saved);
    }
    if !allow_prompt {
        return Err("This worker isn't set up yet. Run `mint-worker join <invite code>` first.".into());
    }
    let config = prompt_invite()?;
    config::save_to(&path, &config)?;
    say!("Saved. You won't need to do this again.\n");
    Ok(config)
}

fn status(args: &Args) -> Result<(), String> {
    say!("mint-worker {} ({}-{})", worker::VERSION, std::env::consts::OS, std::env::consts::ARCH);
    say!("Config file: {}", config::config_path().display());
    say!("Data folder: {}", config::data_dir().display());
    match resolve(args, false) {
        Ok(config) => {
            say!("Server:      {}", config.server);
            say!("Token:       {}", config::token_hint(&config.token));
            match api::Api::new(&config.server, &config.token).and_then(|a| a.version().map_err(|e| e.to_string())) {
                Ok(v) => say!("Reachable:   yes (server worker version {})", v.version),
                Err(e) => say!("Reachable:   no ({e})"),
            }
        }
        Err(e) => say!("Setup:       {e}"),
    }
    let tools = tools::detect(&config::data_dir());
    let dirs = plugins::Dirs::of_this_user().map_err(|e| format!("{e:#}"))?;
    let helping: Vec<String> = plugins::installed(&dirs)
        .map_err(|e| format!("{e:#}"))?
        .into_iter()
        .filter_map(|(_, plugin)| plugin.ok().filter(|plugin| plugin.allowed).map(|plugin| plugin.record.name))
        .collect();
    say!("Songs:       {}", if helping.is_empty() { "no plugin helps yet (mint-worker plugins)".into() } else { format!("from {}", helping.join(", ")) });
    limits::Limits::load(&dirs.limits()).lines().iter().for_each(|line| say!("{line}"));
    say!("ffmpeg:      {}", tools.ffmpeg_version.as_deref().unwrap_or("not found"));
    say!("Analysis:    {}", tools.analysis_reason().map_or("ready".to_string(), |r| format!("off ({r})")));
    Ok(())
}

/// Commands with arguments of their own. The number is what the program ends with.
fn with_arguments(raw: &[String]) -> Option<anyhow::Result<i32>> {
    let (command, rest) = raw.split_first()?;
    if rest.iter().any(|arg| ["-h", "--help"].contains(&arg.as_str())) {
        return None;
    }
    match command.as_str() {
        "plugins" => Some(plugins::command(rest.to_vec())),
        "source" => Some(plugins::source_command(rest.to_vec()).map(|()| 0)),
        "limits" => Some(plugins::limits_command(rest.to_vec()).map(|()| 0)),
        host::KEEPER => Some(match rest {
            [log, program] => host::keep(log, program),
            _ => Ok(2),
        }),
        _ => None,
    }
}

fn real_main(raw: Vec<String>) -> Result<(), String> {
    let mut args = parse_args(raw)?;
    if args.dry_run && args.command.is_none() {
        args.command = Some("status".into());
    }
    let command = args.command.clone().unwrap_or_else(|| "run".into());
    match command.as_str() {
        "join" => {
            let code = args.positional.first().cloned().or_else(|| env("MINT_INVITE")).ok_or("Usage: mint-worker join <invite code>")?;
            let config = config::parse_invite(&code)?;
            config::save_to(&config::config_path(), &config)?;
            say!("Joined {} — settings saved to {}", config.server, config::config_path().display());
            Ok(())
        }
        "status" => status(&args),
        "run" => {
            let config = resolve(&args, true)?;
            let shutdown = Arc::new(AtomicBool::new(false));
            let flag = shutdown.clone();
            ctrlc::set_handler(move || {
                if flag.swap(true, Ordering::SeqCst) {
                    std::process::exit(130);
                }
                println!("\nStopping… (press Ctrl-C again to force quit)");
            })
            .map_err(|e| e.to_string())?;
            let dirs = plugins::Dirs::of_this_user().map_err(|e| format!("{e:#}"))?;
            worker::run(&config.server, &config.token, dirs, shutdown)?;
            say!("Goodbye!");
            Ok(())
        }
        "install-service" => {
            resolve(&args, false)?;
            say!("{}", service::install(&config::data_dir())?);
            Ok(())
        }
        "uninstall-service" => {
            say!("{}", service::uninstall()?);
            Ok(())
        }
        "update" => {
            let config = resolve(&args, false)?;
            say!("{}", update::run(&config.server, &config.token)?);
            Ok(())
        }
        other => Err(format!("Unknown command '{other}'. Try --help.")),
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let interactive_launch = raw.is_empty() && std::io::stdin().is_terminal();
    let done = match with_arguments(&raw) {
        Some(Ok(code)) => std::process::exit(code),
        Some(Err(error)) => Err(format!("{error:#}")),
        None => real_main(raw),
    };
    let code = match done {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("\nSomething went wrong: {error}");
            if interactive_launch {
                eprint!("Press Enter to exit");
                let _ = std::io::stderr().flush();
                let _ = std::io::stdin().lock().read_line(&mut String::new());
            }
            1
        }
    };
    std::process::exit(code);
}
