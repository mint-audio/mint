mod android;
mod apps;
mod assistant;
mod backup;
mod billing;
mod builder;
mod config;
mod deps;
mod game;
mod github;
mod health;
mod installs;
mod moved;
mod paths;
mod plugins;
mod proc;
mod report;
mod services;
mod source_build;
mod sources;
mod starter;
mod stem;
mod supervisor;
mod systemd;
mod tui;
mod tunnel;
mod update;

use std::io::IsTerminal;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::json;

use crate::config::{Mode, Settings};
use crate::paths::Home;
use crate::report::Reporter;
use crate::services::{Ctx, State, Svc};

#[derive(Parser)]
#[command(
    name = "mint",
    version,
    about = "Run and update a self-hosted Mint server from one folder"
)]
struct Cli {
    /// Folder that holds everything (default: $MINT_HOME or ~/mint-server)
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the interactive dashboard (default on a terminal)
    Tui,
    /// Says where the DJ is now
    #[command(hide = true)]
    Dj,
    /// Build if needed, then start every service
    Start {
        /// Fail instead of building when no release is installed
        #[arg(long)]
        no_build: bool,
        /// On a new server: begin without the Free music plugin
        #[arg(long)]
        no_plugin: bool,
        /// Do not ask anything
        #[arg(short, long)]
        yes: bool,
    },
    /// Stop every service (or just one)
    Stop { service: Option<String> },
    /// Restart every service (or just one)
    Restart { service: Option<String> },
    /// Show service state and URLs
    Status,
    /// Show a service log (default: mintd)
    Logs {
        service: Option<String>,
        #[arg(short, long)]
        follow: bool,
        #[arg(short = 'n', long, default_value_t = 80)]
        lines: usize,
    },
    /// Check for and apply updates
    Update {
        /// Only check and list new commits
        #[arg(long)]
        check: bool,
        /// Switch back to the previous release
        #[arg(long, conflicts_with = "check")]
        rollback: bool,
        /// Do not ask before rolling back
        #[arg(short, long, requires = "rollback")]
        yes: bool,
    },
    /// The Android and Windows apps Mint builds from each update
    Apps {
        #[command(subcommand)]
        action: Option<AppsCmd>,
    },
    /// Programs that add something to Mint, installed from the sources you added
    Plugins {
        /// Print JSON, for programs
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: Option<PluginsCmd>,
    },
    /// Places to get plugins from: web addresses, or folders on this computer
    Source {
        /// Print JSON, for programs
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: Option<SourceCmd>,
    },
    /// Save accounts, playlists, history and keys now (the service does this every night)
    Backup,
    /// Put a backup back. Today's data is saved first
    Restore {
        /// A backup, or a folder of them such as one on another drive (default: choose from a list)
        folder: Option<PathBuf>,
        /// Also put back the settings, such as the web address (for a move to a new computer)
        #[arg(long)]
        settings: bool,
        /// Do not ask; without a folder, take the newest nightly backup
        #[arg(short, long)]
        yes: bool,
    },
    /// Log in to GitHub with the gh CLI (only a private copy of Mint needs it)
    Login,
    /// Log out of GitHub (gh auth logout)
    Logout,
    /// Show the GitHub account and repository access
    Account,
    /// Old name of `mint plugins login`
    #[command(hide = true)]
    Youtube {
        #[command(subcommand)]
        action: Option<YoutubeCmd>,
    },
    /// The AI service behind Mint's assistant: OpenAI, OpenRouter, Ollama or another one like them
    Assistant {
        #[command(subcommand)]
        action: Option<AssistantCmd>,
    },
    /// Selling memberships with your own Stripe account (off by default)
    Billing {
        #[command(subcommand)]
        action: Option<BillingCmd>,
    },
    /// Sign in with Stem, a server of your own that signs people in to several apps (optional)
    Stem {
        #[command(subcommand)]
        action: Option<stem::StemCmd>,
    },
    /// Check dependencies and optionally install missing ones
    Doctor {
        #[arg(long)]
        install: bool,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Read or change launcher settings (config/mint.toml)
    Config {
        #[command(subcommand)]
        action: Option<ConfigCmd>,
    },
    /// Give an account a new password when its owner is locked out
    ResetPassword {
        /// The account's email (default: admin.email from the settings)
        email: Option<String>,
    },
    /// systemd integration
    Service {
        #[command(subcommand)]
        action: ServiceCmd,
    },
}

#[derive(Subcommand)]
enum AppsCmd {
    /// Show what is offered and what is being built (default)
    Status,
    /// Build now, also when nothing changed or the last try failed
    Build { app: Option<apps::App> },
    /// Build what is due (started by the service)
    #[command(hide = true)]
    Run,
}

#[derive(Subcommand)]
enum PluginsCmd {
    /// Show what is installed and what the sources offer (default)
    List,
    /// Install a plugin, or another version of it
    Install {
        id: String,
        /// The source to take it from, by name or number, when more than one has it
        #[arg(long)]
        from: Option<String>,
        /// An older version that the source still has (default: the newest)
        #[arg(long)]
        version: Option<String>,
        /// Do not ask
        #[arg(short, long)]
        yes: bool,
    },
    /// Take an installed plugin away. Its settings and account stay
    Remove {
        id: String,
        /// Do not ask
        #[arg(short, long)]
        yes: bool,
    },
    /// Install newer versions now, of one plugin or of all
    Update {
        id: Option<String>,
        /// Also what wants more than the version here
        #[arg(short, long)]
        yes: bool,
    },
    /// Sign in to a plugin's account
    Login {
        id: String,
        /// Anything else the plugin's own sign-in knows
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        options: Vec<OsString>,
    },
    /// Sign out of it, which deletes the saved sign-in
    Logout { id: String },
    /// Check that it still works (default: every plugin's account)
    #[command(alias = "account")]
    Status { id: Option<String> },
}

#[derive(Subcommand)]
enum SourceCmd {
    /// Show the sources (default)
    List,
    /// Add a source. Leave out an address with a password and Mint asks for it: your shell's history
    /// and other users of this computer can see what you write here
    Add {
        /// An https:// address, also https://user:password@host/, or a folder
        address: Option<String>,
        /// Do not ask
        #[arg(short, long)]
        yes: bool,
    },
    /// Forget a source. Plugins from it stay, without updates
    Remove { source: String },
    /// For makers: put plugins into a folder that any web server can hand out, and sign it
    Build {
        folder: PathBuf,
        /// The folder of a plugin: plugin.json, and its source code, bin/<program>, or one for each kind
        /// of computer: bin/linux-x86_64/<program>, bin/linux-aarch64/<program>, and for volunteers
        /// bin/windows-x86_64/<program>.exe, bin/macos-x86_64/<program>, bin/macos-aarch64/<program>
        #[arg(long = "plugin", value_name = "DIR", required = true)]
        plugins: Vec<PathBuf>,
        /// What people see the source as (default: as before, or the name of the folder)
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Print the settings file
    Show,
    /// Set a value, e.g. `mint config set server.port 8088`
    Set { key: String, value: String },
    /// Print the Caddyfile generated from the current settings
    Caddyfile,
    /// Save the Cloudflare Tunnel token from stdin (hidden prompt on a terminal) to
    /// config/cloudflared-token (0600); never pass it as an argument
    TunnelToken,
}

#[derive(Subcommand)]
enum YoutubeCmd {
    /// Sign in through a browser window of its own. Use a spare account, not your main one
    Login {
        /// Take the session from an exported cookies.txt instead (for servers without a browser)
        #[arg(long, value_name = "FILE")]
        cookies: Option<PathBuf>,
    },
    /// Delete the saved session
    Logout,
    /// Check that the account can still play age-restricted videos (default)
    Status,
}

#[derive(Subcommand)]
enum AssistantCmd {
    /// Choose a service, enter its key and try it
    Login {
        /// The address of its API, such as https://api.openai.com/v1
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        model: Option<String>,
    },
    /// Disconnect the service and delete its key
    Logout,
    /// Check that the service still works (default)
    Status,
}

#[derive(Subcommand)]
enum BillingCmd {
    /// Connect Stripe and turn billing on
    Login,
    /// Delete the Stripe keys and turn billing off
    Logout,
    /// Check the connection (default)
    Status,
}

#[derive(Subcommand)]
enum ServiceCmd {
    /// Install and enable a systemd unit that starts Mint on boot
    Install {
        #[arg(long, conflicts_with = "system")]
        user: bool,
        #[arg(long)]
        system: bool,
    },
    /// Disable and remove the systemd unit
    Uninstall,
    /// Run the supervisor in the foreground (used by the unit)
    Run,
    /// Start the services of a release being installed; the updating launcher holds the lock
    #[command(hide = true)]
    StartRelease,
}

pub fn main() -> ExitCode {
    let cli = Cli::parse();
    let home = Home::resolve(cli.home.clone());
    keep_up(&home);
    match run(cli, &home) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            if update::is_auth_needed(&error) {
                eprintln!("hint: run `mint login` (or `gh auth login`) and try again");
            }
            ExitCode::FAILURE
        }
    }
}

/// When the installed launcher is older than the release it runs, it updates itself and starts over.
fn keep_up(home: &Home) {
    use std::os::unix::process::CommandExt;
    const DONE: &str = "MINT_LAUNCHER_CAUGHT_UP";
    let installed = std::fs::canonicalize(home.launcher()).ok();
    let running = std::env::current_exe().ok();
    if std::env::var_os(DONE).is_some() || installed.is_none() || installed != running {
        return;
    }
    if update::catch_up(home, &Reporter::Quiet) {
        eprintln!("The launcher updated itself to match the installed release.");
        let error = std::process::Command::new(home.launcher())
            .args(std::env::args_os().skip(1))
            .env(DONE, "1")
            .exec();
        eprintln!("The updated launcher did not start: {error}");
    }
}

fn run(cli: Cli, home: &Home) -> Result<ExitCode> {
    crate::proc::linux_preflight()?;
    let reporter = Reporter::Print;
    let command = match cli.command {
        Some(command) => command,
        None if std::io::stdout().is_terminal() && std::io::stdin().is_terminal() => Cmd::Tui,
        None => Cmd::Status,
    };
    match command {
        Cmd::Tui => tui::run(home)?,
        Cmd::Dj => println!("The DJ is in Mint itself now, on every device: press DJ in the player. It is a plugin; to add it: mint plugins install dj"),
        Cmd::Start { no_build, no_plugin, yes } => {
            stem::offer(home, yes, &reporter);
            if no_plugin {
                starter::decline(home)?;
            }
            let generated = start(home, no_build, &reporter)?;
            let ctx = Ctx::load(home)?;
            print_urls(&ctx);
            if let Some(password) = generated {
                println!();
                println!(
                    "First admin account (shown once; also saved to {}):",
                    home.admin_password_file().display()
                );
                println!("  email:    {}", ctx.settings.admin.email);
                println!("  password: {password}");
            }
        }
        Cmd::Stop { service } => {
            let svc = service.as_deref().map(|name| plugins::parse(home, name)).transpose()?;
            stop_services(home, svc, &reporter)?;
            if svc.is_none() {
                println!("All services stopped.");
            }
        }
        Cmd::Restart { service } => {
            let svc = service.as_deref().map(|name| plugins::parse(home, name)).transpose()?;
            restart_services(home, svc, &reporter)?;
            print_urls(&Ctx::load(home)?);
        }
        Cmd::Status => {
            let ctx = Ctx::load(home)?;
            let all_up = print_status(&ctx);
            return Ok(if all_up {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            });
        }
        Cmd::Logs {
            service,
            follow,
            lines,
        } => {
            let name = service.unwrap_or_else(|| "mintd".into());
            if !["build", "apps"].contains(&name.as_str()) {
                plugins::parse(home, &name)?;
            }
            logs(home, &name, follow, lines)?;
        }
        Cmd::Update {
            check,
            rollback,
            yes,
        } => {
            Settings::ensure_saved(home)?;
            let ctx = Ctx::load(home)?;
            if check {
                let info = update::check(&ctx, &reporter)?;
                println!("{}", info.summary());
                for line in &info.commits {
                    println!("  {line}");
                }
                if info.count > info.commits.len() {
                    println!("  … and {} more", info.count - info.commits.len());
                }
                return Ok(if info.available {
                    ExitCode::from(10)
                } else {
                    ExitCode::SUCCESS
                });
            }
            let plan = rollback
                .then(|| update::Rollback::plan(home))
                .transpose()?;
            if let Some(plan) = plan.as_ref().filter(|_| !yes) {
                if !confirm(&plan.question(builder::now()))? {
                    return Ok(ExitCode::SUCCESS);
                }
            }
            let _lock = proc::lock(&home.run_lock(), "update")?;
            if let Some(plan) = plan {
                let saved = update::rollback(&ctx, &plan, &reporter)?;
                println!("Rolled back to {}", name_of(&plan.to));
                if let Some(saved) = saved {
                    println!("The data from just before is in {}", saved.display());
                    println!("Run `mint update --rollback` again to return to it.");
                }
            } else {
                match update::apply(&ctx, &reporter)? {
                    update::Outcome::AlreadyCurrent => println!("Already up to date."),
                    update::Outcome::Installed(to) => println!("Installed {}", to.display()),
                    update::Outcome::Updated { from, to } => {
                        println!("Updated {} → {}", name_of(&from), name_of(&to))
                    }
                    update::Outcome::RolledBack { to, error } => {
                        println!(
                            "Update failed and was rolled back to {}: {error}",
                            name_of(&to)
                        );
                        return Ok(ExitCode::from(4));
                    }
                }
                if let Some(text) = apps::after_update(home) {
                    println!("{text}");
                }
            }
        }
        Cmd::Apps { action } => match action {
            None | Some(AppsCmd::Status) => apps::print(home)?,
            Some(AppsCmd::Build { app }) => {
                if !apps::build(home, app, &reporter)? {
                    return Ok(ExitCode::FAILURE);
                }
            }
            Some(AppsCmd::Run) => apps::run(home, &reporter)?,
        },
        Cmd::Plugins { json, action } => return answered(json, plugin_command(home, action.unwrap_or(PluginsCmd::List), json, &reporter)),
        Cmd::Source { json, action } => return answered(json, source_command(home, action.unwrap_or(SourceCmd::List), json, &reporter)),
        Cmd::Backup => {
            println!("Saved {}", backup::backup_now(home, &reporter)?.display());
        }
        Cmd::Restore { folder, settings, yes } => {
            return restore(home, folder, settings, yes, &reporter)
        },
        Cmd::Login => {
            let ctx = Ctx::load(home)?;
            let gh = github::gh_path(&ctx.tools.gh)?;
            match github::auth_state(Some(gh)) {
                github::AuthState::LoggedIn(user) => {
                    println!("Already logged in to GitHub as {user}.")
                }
                _ => github::login_interactive(gh)?,
            }
            account(&ctx)?;
        }
        Cmd::Logout => {
            let ctx = Ctx::load(home)?;
            github::logout_interactive(github::gh_path(&ctx.tools.gh)?)?;
        }
        Cmd::Account => {
            let ok = account(&Ctx::load(home)?)?;
            return Ok(if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            });
        }
        // A name of its own from before there were plugins.
        Cmd::Youtube { action } => {
            let args: &[&OsStr] = match &action {
                Some(YoutubeCmd::Login { cookies: Some(file) }) => &["login".as_ref(), "--cookies".as_ref(), file.as_os_str()],
                Some(YoutubeCmd::Login { cookies: None }) => &["login".as_ref()],
                Some(YoutubeCmd::Logout) => &["logout".as_ref()],
                None | Some(YoutubeCmd::Status) => &["status".as_ref()],
            };
            return plugin_account(home, "youtube", args);
        }
        Cmd::Assistant { action } => match action {
            Some(AssistantCmd::Login { url, model }) => assistant::login(home, url, model)?,
            Some(AssistantCmd::Logout) => assistant::logout(home)?,
            None | Some(AssistantCmd::Status) => assistant::status(home)?,
        },
        Cmd::Billing { action } => match action {
            Some(BillingCmd::Login) => billing::login(home)?,
            Some(BillingCmd::Logout) => billing::logout(home)?,
            None | Some(BillingCmd::Status) => billing::status(home)?,
        },
        Cmd::Stem { action } => stem::run(home, action.unwrap_or(stem::StemCmd::Status), &reporter)?,
        Cmd::Doctor { install, yes } => {
            let ok = doctor(home, install, yes)?;
            return Ok(if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            });
        }
        Cmd::Config { action } => match action {
            None | Some(ConfigCmd::Show) => {
                let settings = Settings::load_or_default(home)?;
                println!("# {}", home.settings_file().display());
                print!("{}", toml::to_string_pretty(&settings)?);
            }
            Some(ConfigCmd::Set { key, value }) => {
                home.ensure_layout()?;
                let before = Settings::load_or_default(home)?;
                let settings = config::set_value(&before, &key, &value)?;
                settings.save(home)?;
                println!("{key} = {value} (run `mint restart` to apply)");
                if let Some(text) = stem::after_moving(&before.public_origin(), &settings) {
                    eprintln!("{text}");
                }
            }
            Some(ConfigCmd::Caddyfile) => {
                print!("{}", services::caddyfile(&Settings::load_or_default(home)?));
            }
            Some(ConfigCmd::TunnelToken) => {
                home.ensure_layout()?;
                let token = tunnel::read_token_input()?;
                tunnel::save_token(home, &token)?;
                println!(
                    "Saved the tunnel token to {} (mode 0600). Restart cloudflared to use it.",
                    home.tunnel_token_file().display()
                );
            }
        },
        Cmd::ResetPassword { email } => {
            let ctx = Ctx::load(home)?;
            let email = email.unwrap_or_else(|| ctx.settings.admin.email.trim().to_string());
            let reset = ctx.reset_password(&email)?;
            println!("New password for {} (shown once):", reset.email);
            println!("  {}", reset.password);
            println!("They are signed out everywhere. Change it in Settings after signing in.");
            println!("If sign-in says there were too many attempts, wait 15 minutes first.");
            if reset.status != "active" {
                println!(
                    "Note: this account is {}, so it can't sign in until an admin allows it.",
                    reset.status
                );
            }
        }
        Cmd::Service { action } => match action {
            ServiceCmd::Install { user, system } => {
                Settings::ensure_saved(home)?;
                let prefer = if user {
                    Some(systemd::Scope::User)
                } else if system {
                    Some(systemd::Scope::System)
                } else {
                    None
                };
                systemd::install(home, systemd::choose_scope(prefer), &reporter)?;
            }
            ServiceCmd::Uninstall => systemd::uninstall(home, &reporter)?,
            ServiceCmd::Run => supervisor::run(home)?,
            ServiceCmd::StartRelease => Ctx::load(home)?.start_release(&std::env::var(plugins::DOWN).unwrap_or_default(), &reporter)?,
        },
    }
    Ok(ExitCode::SUCCESS)
}

/// The plugin has already said what went wrong.
fn plugin_account(home: &Home, id: &str, args: &[&OsStr]) -> Result<ExitCode> {
    Ok(if plugins::account(home, id, args)? { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// A program that asked for JSON also gets it when something went wrong.
fn answered(json: bool, done: Result<ExitCode>) -> Result<ExitCode> {
    match done {
        Err(error) if json => {
            print_json(&json!({ "error": format!("{error:#}") }))?;
            Ok(ExitCode::FAILURE)
        }
        done => done,
    }
}

fn print_json(value: &serde_json::Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

/// What a command says at its end.
fn done(json: bool, lines: &[String]) -> Result<()> {
    if json {
        return print_json(&json!({ "ok": true, "lines": lines }));
    }
    lines.iter().for_each(|line| println!("{line}"));
    Ok(())
}

/// What people read before they agree. It is not part of an answer for programs, which agree with `--yes`.
fn tell(json: bool, line: &str) {
    match json {
        true => eprintln!("{line}"),
        false => println!("{line}"),
    }
}

/// Whether somebody agrees. A program that asked for JSON can't be asked, also where there is a terminal.
fn agreed(yes: bool, json: bool, question: &str) -> Result<bool> {
    if json && !yes {
        bail!("pass --yes to confirm");
    }
    Ok(yes || confirm(question)?)
}

fn plugin_command(home: &Home, action: PluginsCmd, json: bool, reporter: &Reporter) -> Result<ExitCode> {
    match action {
        PluginsCmd::List => {
            let ctx = Ctx::load(home)?;
            let answers = installs::ask(&ctx, reporter)?;
            let rows = installs::rows(&ctx)?;
            if json {
                let silent: Vec<_> = answers.iter().filter_map(|answer| Some(json!({ "name": answer.source.name, "error": format!("{:#}", answer.list.as_ref().err()?) }))).collect();
                print_json(&json!({ "items": rows.iter().map(installs::Row::json).collect::<Vec<_>>(), "unreachable": silent }))?;
                return Ok(ExitCode::SUCCESS);
            }
            if rows.is_empty() {
                println!("No plugins are installed and no source offers any. Add one with: mint source add ADDRESS");
            } else {
                println!("{:<14} {:<20} {:<10} {:<10} {:<20} state", "plugin", "name", "installed", "offered", "from");
            }
            for row in &rows {
                let dash = |text: &Option<String>| text.clone().unwrap_or_else(|| "-".into());
                println!("{:<14} {:<20} {:<10} {:<10} {:<20} {}", row.id, row.name, dash(&row.installed), dash(&row.offered), row.from, row.state);
            }
            if starter::wanted(home) {
                println!("{} is installed as soon as its source can be reached.", starter::NAME);
            }
            print_unreachable(&answers);
        }
        PluginsCmd::Login { id, options } => {
            let args: Vec<&OsStr> = std::iter::once("login".as_ref()).chain(options.iter().map(OsString::as_os_str)).collect();
            return plugin_account(home, &id, &args);
        }
        PluginsCmd::Logout { id } => return plugin_account(home, &id, &["logout".as_ref()]),
        PluginsCmd::Status { id: Some(id) } => return plugin_account(home, &id, &["status".as_ref()]),
        PluginsCmd::Status { id: None } => {
            let all = plugins::with_accounts(home);
            if all.is_empty() {
                println!("None of the plugins here has an account.");
            }
            let mut works = true;
            for plugin in &all {
                println!("{} ({})", plugin.name, plugin.id);
                works &= plugins::account(home, &plugin.id, &["status".as_ref()])?;
            }
            if !works {
                return Ok(ExitCode::FAILURE);
            }
        }
        PluginsCmd::Install { id, from, version, yes } => {
            let answers = installs::ask(&Ctx::load(home)?, reporter)?;
            let offer = installs::find(&answers, &id, from.as_deref(), version.as_deref())?;
            let mut lines = install_plugin(home, offer.clone(), yes, json, reporter)?;
            if installs::version(home, &id).is_some() {
                if let Some(partner) = installs::partner(home, &answers, &offer) {
                    // This one is there, whatever becomes of the other.
                    if !json {
                        lines.drain(..).for_each(|line| println!("{line}"));
                    }
                    tell(json, &format!("\n{} works together with {}, which isn't installed:", offer.plugin.name, partner.plugin.name));
                    lines.extend(install_plugin(home, partner, yes, json, reporter)?);
                }
            }
            done(json, &lines)?;
        }
        PluginsCmd::Remove { id, yes } => {
            if !agreed(yes, json, &format!("Remove {id}? What it does stops, and Mint restarts for a moment. Songs it added stay."))? {
                return Ok(ExitCode::SUCCESS);
            }
            let _lock = proc::lock(&home.run_lock(), "plugin")?;
            let mut lines = vec![format!("Removed {id}.")];
            lines.extend(installs::remove(&Ctx::load(home)?, &id, reporter)?);
            done(json, &lines)?;
        }
        PluginsCmd::Update { id, yes } => {
            let ctx = Ctx::load(home)?;
            let by = if yes { installs::By::Yes } else { installs::By::Hand };
            let installs::Updated { lines, well, waiting } = installs::update(&ctx, &installs::ask(&ctx, reporter)?, id.as_deref(), by, reporter)?;
            match json {
                true => print_json(&json!({ "ok": well, "lines": lines, "waiting": waiting }))?,
                false if lines.is_empty() => println!("No plugins are installed."),
                false => lines.iter().for_each(|line| println!("{line}")),
            }
            if !well {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_unreachable(answers: &[sources::Answer]) {
    for answer in answers {
        if let Err(error) = &answer.list {
            println!("{}: {error:#}", answer.source.name);
        }
    }
}

/// Asks, installs it and returns what to say about that; nothing when somebody said no.
fn install_plugin(home: &Home, offer: installs::Offer, yes: bool, json: bool, reporter: &Reporter) -> Result<Vec<String>> {
    let id = offer.plugin.id.as_str();
    let is = |record: &installs::Record| record.id == id && record.source == offer.source.key;
    if installs::version(home, id).as_ref() == Some(&offer.version)
        && installs::records(home)?.iter().any(is)
        && plugins::added(home).get(id).is_some_and(|plugin| plugin.is_ok())
    {
        return Ok(vec![format!("{} {} is installed already.", offer.plugin.name, offer.version)]);
    }
    for line in offer.lines(home) {
        tell(json, &line);
    }
    if !agreed(yes, json, "Install it? Mint may restart for a moment.")? {
        return Ok(Vec::new());
    }
    let fetched = offer.clone().fetch(&Ctx::load(home)?, reporter)?;
    let _lock = proc::lock(&home.run_lock(), "plugin")?;
    let ctx = Ctx::load(home)?;
    installs::install(&ctx, fetched, reporter)?;
    let mut lines = vec![format!("Installed {} {}.", offer.plugin.name, offer.version)];
    lines.extend(installs::waits(&ctx, &offer));
    Ok(lines)
}

fn source_command(home: &Home, action: SourceCmd, json: bool, reporter: &Reporter) -> Result<ExitCode> {
    match action {
        SourceCmd::List => {
            let sources = sources::load(home)?;
            if json {
                let row = |source: &sources::Source| json!({ "name": source.name, "address": source.shown(), "key": sources::fingerprint(&source.key), "failing": source.failing.as_ref().map(|failing| &failing.why) });
                print_json(&json!({ "items": sources.iter().map(row).collect::<Vec<_>>() }))?;
                return Ok(ExitCode::SUCCESS);
            }
            if sources.is_empty() {
                println!("There is no source for plugins yet. Add one with: mint source add ADDRESS");
            }
            for (index, source) in sources.iter().enumerate() {
                println!("{:>2}  {}  {}", index + 1, source.name, source.shown());
                println!("    key {}", sources::fingerprint(&source.key));
                if let Some(failing) = &source.failing {
                    println!("    hasn't worked since {}: {}", backup::when(failing.since, builder::now()), failing.why);
                }
            }
        }
        SourceCmd::Add { address, yes } => {
            home.ensure_layout()?;
            let address = match address {
                Some(address) => address,
                None if json => bail!("say the address of the source"),
                None => ask("Address of the source: ")?,
            };
            let offer = sources::Offer::look(home, &address, deps::which_native("curl").as_deref())?;
            for line in offer.lines() {
                tell(json, &line);
            }
            tell(json, "From now on, only lists and plugins signed with this key are accepted from there. Compare it with the one its maker gives.");
            if !agreed(yes, json, offer.question())? {
                return Ok(ExitCode::SUCCESS);
            }
            let name = offer.list.name.clone();
            let line = match offer.add(home)? {
                sources::Added::New => format!("Added {name}. `mint plugins install` takes a plugin from it."),
                sources::Added::Moved => format!("Changed the address of {name}."),
                sources::Added::Known => format!("{name} was there already."),
            };
            done(json, &[line])?;
        }
        SourceCmd::Remove { source } => {
            let gone = sources::remove(home, &source)?;
            let mut lines = vec![format!("Removed {}.", gone.name)];
            for record in installs::records(home)?.iter().filter(|record| record.source == gone.key) {
                lines.push(format!("{} {} stays installed, without updates. To remove it too: mint plugins remove {}", record.name, record.version, record.id));
            }
            done(json, &lines)?;
        }
        SourceCmd::Build { folder, plugins, name, description } => {
            let cargo = deps::Toolset::resolve(home, &Settings::load_or_default(home)?).cargo;
            let list = source_build::build(&source_build::Job { folder: &folder, plugins: &plugins, name, description, cargo, key: source_build::key_file() }, reporter)?;
            if json {
                print_json(&serde_json::to_value(&list)?)?;
                return Ok(ExitCode::SUCCESS);
            }
            println!("{} is ready in {}", list.name, folder.display());
            println!("Key: {}", sources::fingerprint(&list.key));
            println!("Put this folder on any web server with https. People add it with: mint source add ADDRESS");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Plugins of the backup whose programs are not here, as after a move to a new computer.
fn restore_plugins(home: &Home, dir: &std::path::Path, yes: bool, reporter: &Reporter) -> Result<()> {
    let missing = installs::missing(home, dir);
    if missing.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = missing.iter().map(|plugin| format!("{} {}", plugin.name, plugin.version)).collect();
    println!("These plugins were installed, but backups don't hold programs: {}", names.join(", "));
    if !yes && confirm("Install them again from their sources now?")? {
        let answers = installs::ask(&Ctx::load(home)?, reporter)?;
        for plugin in &missing {
            let find = |version| installs::find(&answers, &plugin.id, Some(&plugin.source), version);
            let installed = match answers.iter().any(|answer| answer.source.key == plugin.source) {
                // The one that worked, or the newest if that isn't offered any more.
                true => find(Some(&plugin.version)).or_else(|_| find(None)).and_then(|offer| done(false, &install_plugin(home, offer, true, false, reporter)?)),
                false => Err(anyhow::anyhow!("its source {} is not known here; add it first: mint source add ADDRESS", plugin.source_name)),
            };
            if let Err(error) = installed {
                println!("{}: {error:#}", plugin.name);
            }
        }
        return Ok(());
    }
    for plugin in &missing {
        println!("  mint plugins install {} --version {}", plugin.id, plugin.version);
    }
    Ok(())
}

fn restore(
    home: &Home,
    folder: Option<PathBuf>,
    settings: bool,
    yes: bool,
    reporter: &Reporter,
) -> Result<ExitCode> {
    let ctx = Ctx::load(home)?;
    let now = builder::now();
    let dir = match folder {
        Some(folder) => backup::find(&folder)?,
        None => {
            let all = backup::choices(&ctx);
            // The newest one may be what an update or restore set aside; that takes choosing.
            let newest = all
                .iter()
                .position(|(_, dir)| dir.parent() != Some(&home.backups()))
                .or((!all.is_empty()).then_some(0))
                .context("there are no backups yet; run `mint backup`, or name a folder")?;
            if yes {
                all[newest].1.clone()
            } else {
                for (index, (at, dir)) in all.iter().enumerate() {
                    println!("{:>3}  {}  {}", index + 1, backup::when(*at, now), dir.display());
                }
                let answer = ask(&format!("Which one? [{}] ", newest + 1))?;
                let picked = match answer.as_str() {
                    "" => newest + 1,
                    text => text.parse().context("that is not a number from the list")?,
                };
                let (_, dir) = picked
                    .checked_sub(1)
                    .and_then(|index| all.get(index))
                    .context("that is not a number from the list")?;
                dir.clone()
            }
        }
    };
    let from = backup::made_at(&dir).map_or_else(|| dir.display().to_string(), |at| backup::when(at, now));
    if !yes
        && !confirm(&format!(
            "Put back accounts, playlists and history from {from}? Mint stops briefly. Today's data is saved first."
        ))?
    {
        return Ok(ExitCode::SUCCESS);
    }
    if settings && !dir.join("mint.toml").is_file() {
        bail!("this backup has no settings in it; nothing was changed");
    }
    let theirs = match backup::settings_in(&dir, &ctx.settings) {
        Err(error) if settings => return Err(error.context("nothing was changed")),
        // Only worth mentioning once the rest is back; it is below.
        other => other.ok().flatten(),
    };
    let theirs = match theirs {
        Some(new)
            if settings
                || (!yes
                    && confirm(
                        "Also use the backup's settings, such as the web address? Say yes on a new computer.",
                    )?) =>
        {
            Some(new)
        }
        _ => None,
    };
    let moved = theirs.is_some();
    let saved = backup::restore(home, &dir, theirs, reporter)?;
    println!("Restored the backup from {from}");
    if let Some(saved) = saved {
        println!("To undo this: mint restore {}", saved.display());
    }
    let saved_file = dir.join("mint.toml");
    let theirs = std::fs::read_to_string(&saved_file)
        .ok()
        .map(|text| Settings::parse(&text).ok());
    if moved {
        let now = Ctx::load(home)?.settings;
        println!("Mint's address is {}", now.public_origin());
        if let Some(text) = stem::after_moving(&ctx.settings.public_origin(), &now) {
            println!("{text}");
        }
        if let Some(Some(old)) = theirs.filter(|old| {
            old.as_ref().is_some_and(|old| {
                !old.music.library_dir.trim().is_empty() && old.music != now.music
            })
        }) {
            println!(
                "Your own music was in {}. Copy it to this computer, then run: mint config set music.library_dir FOLDER",
                old.music.library_dir
            );
        }
    } else if theirs.is_some_and(|old| old.as_ref() != Some(&ctx.settings)) {
        println!(
            "Settings were left as they are. The ones from the backup are in {}",
            saved_file.display()
        );
    }
    restore_plugins(home, &dir, yes, reporter)?;
    Ok(ExitCode::SUCCESS)
}

fn name_of(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().chars().take(10).collect())
        .unwrap_or_default()
}

/// Shared by the CLI and the TUI: first-run defaults, build when needed, start everything.
pub fn stop_services(home: &Home, svc: Option<Svc>, reporter: &Reporter) -> Result<()> {
    let _lock = proc::lock(&home.run_lock(), "stop")?;
    let ctx = Ctx::load(home)?;
    match svc {
        Some(svc) => ctx.stop(svc, reporter),
        None => {
            services::set_desired(home, false)?;
            ctx.stop_all(reporter)
        }
    }
}

pub fn restart_services(home: &Home, svc: Option<Svc>, reporter: &Reporter) -> Result<()> {
    let _lock = proc::lock(&home.run_lock(), "restart")?;
    let ctx = Ctx::load(home)?;
    match svc {
        Some(svc) => {
            ctx.stop(svc, reporter)?;
            ctx.start_many(&[svc], reporter)
        }
        None => {
            ctx.stop_all(reporter)?;
            services::set_desired(home, true)?;
            ctx.start_all(reporter)
        }
    }
}

/// Returns the first-admin password when it was generated by this call.
pub fn start(home: &Home, no_build: bool, reporter: &Reporter) -> Result<Option<String>> {
    let lock = proc::lock(&home.run_lock(), "start")?;
    home.ensure_layout()?;
    if Settings::ensure_saved(home)?.1 {
        reporter.line(format!(
            "Created {} with defaults",
            home.settings_file().display()
        ));
    }
    let ctx = Ctx::load(home)?;
    let statuses = deps::check(&ctx.tools, &ctx.settings);
    let missing = deps::missing(&statuses, false);
    if !missing.is_empty() {
        let names: Vec<&str> = missing.iter().map(|d| d.label()).collect();
        bail!(
            "missing dependencies: {} — run `mint doctor --install`",
            names.join(", ")
        );
    }
    services::set_desired(home, true)?;
    starter::begin(&ctx, reporter);
    if ctx.release().is_none() {
        if no_build {
            bail!("no release installed; run `mint update`");
        }
        reporter.step("First run: building Mint (this takes a while)");
        update::apply(&ctx, reporter)?;
    }
    let ctx = Ctx::load(home)?;
    let generated = ctx.ensure_admin_password()?;
    if let Err(error) = stem::environment(home, &ctx.settings.stem) {
        reporter.line(format!("Mint starts without Stem: {error:#}"));
    }
    ctx.start_all(reporter)?;
    drop(lock);
    if let Err(error) = starter::install_now(home, reporter) {
        reporter.line(format!("{error:#}"));
    }
    Ok(generated)
}

fn print_urls(ctx: &Ctx) {
    println!();
    println!("Mint is running: {}", ctx.settings.public_origin());
    if ctx.settings.mode() == Mode::Lan {
        let others: Vec<String> = ctx.settings.allowed_origins().into_iter().skip(1).collect();
        if !others.is_empty() {
            println!("  also reachable as: {}", others.join("  "));
        }
    }
    println!(
        "Admin: {} (first password: {})",
        ctx.settings.admin.email,
        ctx.home.admin_password_file().display()
    );
}

pub fn fmt_uptime(seconds: Option<u64>) -> String {
    match seconds {
        None => "-".into(),
        Some(s) if s < 120 => format!("{s}s"),
        Some(s) if s < 7200 => format!("{}m", s / 60),
        Some(s) if s < 172800 => format!("{}h{}m", s / 3600, (s % 3600) / 60),
        Some(s) => format!("{}d{}h", s / 86400, (s % 86400) / 3600),
    }
}

fn state_label(state: &State) -> &'static str {
    match state {
        State::Up => "up",
        State::Down => "down",
        State::Starting => "starting",
        State::Off => "off",
    }
}

fn print_status(ctx: &Ctx) -> bool {
    let release = update::current_info(&ctx.home)
        .map(|r| format!("{} ({})", r.short(), r.describe))
        .unwrap_or_else(|| "not built".into());
    println!(
        "Mint home: {}   release: {release}",
        ctx.home.root.display()
    );
    println!(
        "{:<12} {:<9} {:>8} {:>8}  endpoint",
        "service", "state", "pid", "uptime"
    );
    let mut all_up = true;
    for status in ctx.statuses() {
        if !matches!(status.state, State::Up | State::Off) {
            all_up = false;
        }
        println!(
            "{:<12} {:<9} {:>8} {:>8}  {}",
            status.svc.name(),
            state_label(&status.state),
            status
                .pid
                .map(|p| p.to_string())
                .unwrap_or_else(|| "-".into()),
            fmt_uptime(status.uptime),
            status.endpoint
        );
    }
    println!("URL: {}", ctx.settings.public_origin());
    println!(
        "Backups: {}",
        backup::Status::load(&ctx.home).summary(builder::now())
    );
    if let Some(info) = update::load_state(&ctx.home) {
        println!("Updates: {}", info.summary());
    }
    for note in installs::notes(&ctx.home, ctx.settings.updates.auto_update) {
        println!("{}", note.line());
    }
    all_up
}

fn logs(home: &Home, name: &str, follow: bool, lines: usize) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let path = home.log(name);
    for line in proc::tail_file(&path, lines) {
        println!("{line}");
    }
    if !follow {
        return Ok(());
    }
    let mut offset = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if len < offset {
            offset = 0;
        }
        if len > offset {
            let mut file = std::fs::File::open(&path)?;
            file.seek(SeekFrom::Start(offset))?;
            let mut buffer = Vec::new();
            file.read_to_end(&mut buffer)?;
            offset += buffer.len() as u64;
            std::io::stdout().write_all(&buffer)?;
            std::io::stdout().flush()?;
        }
    }
}

fn account(ctx: &Ctx) -> Result<bool> {
    println!("GitHub: {}", github::auth_state(ctx.tools.gh.as_deref()).describe());
    let repo = ctx.settings.github.repo.trim();
    match github::access(builder::git_bin(ctx)?, ctx.tools.gh.as_deref(), repo) {
        github::RepoAccess::Ok {
            default_branch,
            private,
        } => {
            println!(
                "Repository {repo}: accessible ({}, default branch {default_branch})",
                if private { "private" } else { "public, no login needed" }
            );
            Ok(true)
        }
        github::RepoAccess::NoAccess(msg) | github::RepoAccess::AuthNeeded(msg) => {
            println!("Repository {repo}: {msg}");
            Ok(false)
        }
    }
}

fn doctor(home: &Home, install: bool, yes: bool) -> Result<bool> {
    home.ensure_layout()?;
    let settings = Settings::load_or_default(home)?;
    let tools = deps::Toolset::resolve(home, &settings);
    let statuses = deps::check(&tools, &settings);
    for status in &statuses {
        let mark = match (status.ok, status.required) {
            (true, _) => "ok  ",
            (false, true) => "MISS",
            (false, false) => "opt ",
        };
        let detail = if status.ok {
            format!("{}  {}", status.short_version(), status.location)
        } else if !status.location.is_empty() {
            format!("{} ({})", status.note, status.short_version())
        } else {
            status.note.clone()
        };
        println!("[{mark}] {:<28} {}", status.dep.label(), detail);
    }
    if settings.github.repo.trim() != config::DEFAULT_REPO {
        println!("GitHub login: {}", github::auth_state(tools.gh.as_deref()).describe());
    }
    if settings.tunnel.enabled {
        println!(
            "Cloudflare Tunnel: https://{} → http://127.0.0.1:{}; token {}",
            settings.tunnel.hostname.trim(),
            settings.server.port,
            if tunnel::has_token(home) {
                "saved"
            } else {
                "MISSING (run `mint config tunnel-token`)"
            }
        );
    }
    let stem = stem::doctor(home, &settings.stem, &settings.public_origin());
    for (level, text) in &stem {
        let mark = match level {
            stem::Level::Good => "ok  ",
            stem::Level::Warning => "warn",
            stem::Level::Bad => "BAD ",
        };
        println!("[{mark}] {text}");
    }
    let well = stem.iter().all(|(level, _)| *level != stem::Level::Bad);
    let wanted = deps::missing(&statuses, true);
    let required_missing = deps::missing(&statuses, false);
    if wanted.is_empty() {
        println!("All dependencies are installed.");
        return Ok(well);
    }
    let distro = deps::detect_distro();
    let plan = deps::install_plan(distro, &wanted, home);
    if plan.is_empty() {
        println!("No automatic install for this system ({distro:?}); install the missing items manually.");
        return Ok(well && required_missing.is_empty());
    }
    println!("\nInstall commands ({distro:?}):");
    for command in &plan {
        println!("  {command}");
    }
    if !install {
        println!("\nRun `mint doctor --install` to run them.");
        return Ok(well && required_missing.is_empty());
    }
    if !yes && !confirm("Run these commands now?")? {
        return Ok(false);
    }
    deps::run_plan(home, &plan, !yes)?;
    let tools = deps::Toolset::resolve(home, &settings);
    let statuses = deps::check(&tools, &settings);
    let after = deps::missing(&statuses, false);
    if after.is_empty() {
        println!("Required dependencies installed.");
    } else {
        println!(
            "Still missing: {} (open a new shell if PATH changed, e.g. after rustup)",
            after
                .iter()
                .map(|d| d.label())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for status in statuses.iter().filter(|status| {
        !status.ok
            && matches!(
                status.dep,
                deps::Dep::SpotifyUpload | deps::Dep::SpotifyUploadHttps
            )
    }) {
        println!("Import upload check: {}", status.note);
    }
    Ok(well && after.is_empty())
}

fn confirm(question: &str) -> Result<bool> {
    let answer = ask(&format!("{question} [y/N] "))?;
    Ok(matches!(answer.as_str(), "y" | "Y" | "yes"))
}

fn ask(question: &str) -> Result<String> {
    use std::io::Write;
    if !std::io::stdin().is_terminal() {
        bail!("not a terminal; pass --yes to confirm");
    }
    print!("{question}");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().to_string())
}
