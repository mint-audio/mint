//! Interactive terminal UI (`mint` with no arguments on a TTY).

pub mod app;
pub mod plugins;
pub mod ui;

use std::io::{self, Write};
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event as TermEvent, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::deps::{self, Toolset};
use crate::github;
use crate::paths::Home;
use app::{App, Suspend};

type Term = Terminal<CrosstermBackend<io::Stdout>>;

fn enter() -> Result<Term> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    terminal.clear()?;
    Ok(terminal)
}

fn leave() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
}

pub fn run(home: &Home) -> Result<()> {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        leave();
        default_hook(info);
    }));
    let mut app = App::new(home.clone());
    app.start_background();
    let mut terminal = enter()?;
    // A dropped SSH session must not kill an update halfway; finish the task first.
    // (A handler, not SIG_IGN: ignored signals would be inherited by spawned services.)
    extern "C" fn on_hangup(_: libc::c_int) {}
    unsafe {
        libc::signal(libc::SIGHUP, on_hangup as *const () as libc::sighandler_t);
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        event_loop(&mut terminal, &mut app)
    }));
    leave();
    app.wait_for_job(&mut io::stderr());
    let result = result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    if let Some(password) = &app.password {
        use std::io::Write;
        let _ = writeln!(io::stdout(), "Admin password (shown once): {password}");
    }
    result
}

fn event_loop(terminal: &mut Term, app: &mut App) -> Result<()> {
    let mut dirty = true;
    while !app.may_exit() {
        if dirty {
            terminal.draw(|f| ui::draw(f, app))?;
            dirty = false;
        }
        if event::poll(Duration::from_millis(200))? {
            match event::read()? {
                TermEvent::Key(key) if key.kind != KeyEventKind::Release => {
                    app.on_key(key);
                    dirty = true;
                }
                TermEvent::Resize(..) => {
                    terminal.autoresize()?;
                    dirty = true;
                }
                _ => {}
            }
        }
        dirty |= app.pump();
        if let Some(action) = app.suspend.take() {
            leave();
            run_suspended(&app.home, action);
            *terminal = enter()?;
            app.resumed();
            dirty = true;
        }
        // Keep job timers and transient messages ticking.
        if app.job_running() || app.message.is_some() {
            dirty = true;
        }
    }
    Ok(())
}

fn run_suspended(home: &Home, action: Suspend) {
    let settings = crate::config::Settings::load_or_default(home).unwrap_or_default();
    let tools = Toolset::resolve(home, &settings);
    let result = match &action {
        Suspend::Login | Suspend::Logout => match github::gh_path(&tools.gh) {
            Ok(gh) if action == Suspend::Login => {
                println!("Logging in to GitHub with the GitHub CLI. Follow the prompts below.\n");
                github::login_interactive(gh)
            }
            Ok(gh) => github::logout_interactive(gh),
            Err(error) => Err(error),
        },
        Suspend::PluginAccount(id, what) => match crate::plugins::account(home, id, &[what.as_ref()]) {
            Ok(true) => Ok(()),
            // It has said why above.
            Ok(false) => Err(anyhow::anyhow!("nothing was changed")),
            Err(error) => Err(error),
        },
        Suspend::AssistantLogin => crate::assistant::login(home, None, None),
        Suspend::AssistantLogout => crate::assistant::logout(home),
        Suspend::BillingLogin => crate::billing::login(home),
        Suspend::BillingLogout => crate::billing::logout(home),
        Suspend::Install(plan) => deps::run_plan(home, plan, true),
    };
    match result {
        Ok(()) => println!("\nDone."),
        Err(error) => println!("\nFailed: {error:#}"),
    }
    print!("Press Enter to return to Mint… ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
}
