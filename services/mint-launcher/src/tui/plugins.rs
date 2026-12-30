//! The Plugins tab: what is installed, what the sources offer, and the sources themselves.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, Wrap};
use ratatui::Frame;

use super::app::{App, Event};
use super::ui::{centered, draw_job, rows, ACCENT};
use crate::report::Reporter;
use crate::services::Ctx;
use crate::{deps, installs, proc, sources};

const NEW: &str = "A plugin is a program that adds something to Mint, such as looking up and downloading music. \
    Plugins come from sources: web addresses, or folders on this computer, where their makers put them. \
    Press a to add one.";

/// A source without its address, which can hold a password.
#[derive(Clone, Debug)]
pub struct SourceRow {
    key: String,
    name: String,
    shown: String,
    failing: Option<String>,
}

/// What there is, as far as files on this computer tell.
#[derive(Clone, Debug, Default)]
pub struct Lists {
    plugins: Vec<installs::Row>,
    sources: Vec<SourceRow>,
    error: Option<String>,
}

impl Lists {
    pub fn read(ctx: &Ctx) -> Self {
        let read = || -> anyhow::Result<Self> {
            let row = |source: sources::Source| SourceRow {
                shown: source.shown(),
                key: source.key,
                name: source.name,
                failing: source.failing.map(|failing| failing.why),
            };
            let sources = sources::load(&ctx.home)?.into_iter().map(row).collect();
            Ok(Self { plugins: installs::rows(ctx)?, sources, error: None })
        };
        read().unwrap_or_else(|error| Self { error: Some(format!("{error:#}")), ..Self::default() })
    }
}

pub enum Question {
    Install(installs::Offer, Vec<String>),
    Add(sources::Offer),
    /// Id and name.
    Remove(String, String),
    /// Key and name.
    Forget(String, String),
}

impl Question {
    /// What to know, then what always has to be read, and the question.
    fn text(&self) -> (Vec<String>, String, &'static str) {
        match self {
            Self::Install(_, lines) => {
                let (last, lines) = lines.split_last().expect("the warning is always there");
                (lines.to_vec(), last.clone(), "Install it? Mint may restart for a moment.")
            }
            Self::Add(offer) => (
                offer.lines(),
                "From now on, only what is signed with this key is accepted from there. Compare it with the one its maker gives, \
                 and only add sources you trust."
                    .into(),
                offer.question(),
            ),
            Self::Remove(_, name) => (
                vec![format!("Remove {name}")],
                "What it does stops, and Mint may restart for a moment. Songs it added, its settings and its account stay.".into(),
                "Remove it?",
            ),
            Self::Forget(_, name) => (
                vec![format!("Remove the source {name}")],
                "Plugins that were installed from it stay, but get no updates any more.".into(),
                "Remove it?",
            ),
        }
    }
}

#[derive(Default)]
pub struct Page {
    /// Counts through the plugins, then the sources.
    selected: usize,
    /// The address being typed.
    pub address: Option<String>,
    error: Option<String>,
    pub question: Option<Question>,
    asked: bool,
}

enum Selected<'a> {
    Plugin(&'a installs::Row),
    Source(&'a SourceRow),
    Nothing,
}

impl Lists {
    fn len(&self) -> usize {
        self.plugins.len() + self.sources.len()
    }
    /// The list can get shorter at any time.
    fn at(&self, index: usize) -> Selected<'_> {
        let index = index.min(self.len().saturating_sub(1));
        match self.plugins.get(index) {
            Some(plugin) => Selected::Plugin(plugin),
            None => self.sources.get(index - self.plugins.len()).map_or(Selected::Nothing, Selected::Source),
        }
    }
}

impl App {
    /// The first look asks the sources, like `mint plugins`.
    pub fn plugins_shown(&mut self) {
        if !std::mem::replace(&mut self.plugins.asked, true) {
            let home = self.home.clone();
            std::thread::spawn(move || installs::ask(&Ctx::load(&home)?, &Reporter::Quiet).map(drop));
        }
    }

    pub fn plugins_key(&mut self, key: KeyEvent) {
        if self.plugins.address.is_some() {
            return self.address_key(key);
        }
        let none = Lists::default();
        let lists = self.snapshot.as_ref().map_or(&none, |snapshot| &snapshot.plugins);
        let last = lists.len().saturating_sub(1);
        let at = self.plugins.selected.min(last);
        match (key.code, lists.at(at)) {
            (KeyCode::Up | KeyCode::Char('k'), _) => self.plugins.selected = at.saturating_sub(1),
            (KeyCode::Down | KeyCode::Char('j'), _) => self.plugins.selected = (at + 1).min(last),
            (KeyCode::Char('a'), _) if self.job_running() => self.flash("Another task is running; wait for it to finish"),
            (KeyCode::Char('a'), _) => {
                self.job = None;
                self.plugins.address = Some(String::new());
            }
            (KeyCode::Char('c'), _) => self.run_job("Ask the sources", |home, reporter, _| {
                let answers = installs::ask(&Ctx::load(home)?, reporter)?;
                let failed = answers.iter().filter_map(|answer| Some(format!("{}: {:#}", answer.source.name, answer.list.as_ref().err()?)));
                let failed: Vec<String> = failed.inspect(|line| reporter.line(line)).collect();
                anyhow::ensure!(failed.is_empty(), "{} of {} can't be used right now", failed.len(), answers.len());
                Ok("The lists are up to date".into())
            }),
            (KeyCode::Char('i'), Selected::Plugin(row)) if row.installed.is_none() && !row.key.is_empty() => {
                let (id, name, from) = (row.id.clone(), row.name.clone(), row.key.clone());
                if !lists.sources.iter().any(|source| source.key == from) {
                    return self.flash(format!("Its source was removed; add {} again first", row.from));
                }
                self.run_job(&format!("Look up {name}"), move |home, reporter, tx| {
                    let offer = installs::find(&installs::ask(&Ctx::load(home)?, reporter)?, &id, Some(&from), None)?;
                    let (found, lines) = (format!("Found {name} {}", offer.version), offer.lines(home));
                    let _ = tx.send(Event::Question(Box::new(Question::Install(offer, lines))));
                    Ok(found)
                });
            }
            (KeyCode::Char('u'), Selected::Plugin(row)) if row.installed.is_some() && !row.key.is_empty() => {
                let id = row.id.clone();
                self.run_job(&format!("Update {}", row.name.clone()), move |home, reporter, _| {
                    let ctx = Ctx::load(home)?;
                    let installs::Updated { lines, well, .. } = installs::update(&ctx, &installs::ask(&ctx, reporter)?, Some(&id), installs::By::Hand, reporter)?;
                    anyhow::ensure!(well, "{}", lines.join("\n"));
                    Ok(lines.join("\n"))
                });
            }
            (KeyCode::Char('x'), Selected::Plugin(row)) => {
                let (id, name) = (row.id.clone(), row.name.clone());
                // One can be listed as installed while its program is missing, as after a restore.
                let installed = |record: &installs::Record| record.id == id && record.source == row.key;
                if row.key.is_empty() {
                    self.flash(format!("{name} came with Mint and can't be removed on its own"));
                } else if !installs::records(&self.home).is_ok_and(|all| all.iter().any(installed)) {
                    self.flash(format!("{name} is not installed"));
                } else {
                    self.plugins.question = Some(Question::Remove(id, name));
                }
            }
            (KeyCode::Char('x'), Selected::Source(row)) => self.plugins.question = Some(Question::Forget(row.key.clone(), row.name.clone())),
            (KeyCode::Esc, _) => self.job = self.job.take().filter(|job| job.running),
            _ => {}
        }
    }

    fn address_key(&mut self, key: KeyEvent) {
        let page = &mut self.plugins;
        let Some(address) = &mut page.address else { return };
        page.error = None;
        match key.code {
            KeyCode::Enter => {
                if let Err(error) = sources::Address::parse(address) {
                    page.error = Some(format!("{error:#}"));
                    return;
                }
                let address = page.address.take().unwrap_or_default();
                self.run_job("Look at the source", move |home, _, tx| {
                    let offer = sources::Offer::look(home, &address, deps::which_native("curl").as_deref())?;
                    let found = format!("Found {}", offer.list.name);
                    let _ = tx.send(Event::Question(Box::new(Question::Add(offer))));
                    Ok(found)
                });
            }
            KeyCode::Esc => page.address = None,
            KeyCode::Backspace => {
                address.pop();
            }
            KeyCode::Char(c) => address.push(c),
            _ => {}
        }
    }

    pub fn plugins_answer(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y' | 'Y') if self.job_running() => self.flash("Another task is running; wait for it to finish"),
            KeyCode::Char('y' | 'Y') => {
                if let Some(question) = self.plugins.question.take() {
                    self.agreed(question);
                }
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                self.plugins.question = None;
                self.job = self.job.take().filter(|job| job.running);
            }
            _ => {}
        }
    }

    fn agreed(&mut self, question: Question) {
        match question {
            Question::Install(offer, _) => self.run_job(&format!("Install {}", offer.plugin.name), move |home, reporter, tx| {
                let fetched = offer.clone().fetch(&Ctx::load(home)?, reporter)?;
                let _lock = proc::lock(&home.run_lock(), "plugin")?;
                let ctx = Ctx::load(home)?;
                installs::install(&ctx, fetched, reporter)?;
                let done = format!("Installed {} {}", offer.plugin.name, offer.version);
                if let Some(partner) = sources::ask_now(home).ok().and_then(|answers| installs::partner(home, &answers, &offer)) {
                    let mut lines = vec![format!("{} works together with it.", offer.plugin.name)];
                    lines.extend(partner.lines(home));
                    let _ = tx.send(Event::Question(Box::new(Question::Install(partner, lines))));
                }
                Ok(installs::waits(&ctx, &offer).map_or(done.clone(), |line| format!("{done}. {line}")))
            }),
            Question::Add(offer) => self.run_job("Add the source", move |home, _, _| {
                home.ensure_layout()?;
                let name = offer.list.name.clone();
                Ok(match offer.add(home)? {
                    sources::Added::New => format!("Added {name}. Choose one of its plugins and press i to install it"),
                    sources::Added::Moved => format!("Changed the address of {name}"),
                    sources::Added::Known => format!("{name} was there already"),
                })
            }),
            Question::Remove(id, name) => self.run_job(&format!("Remove {name}"), move |home, reporter, _| {
                let _lock = proc::lock(&home.run_lock(), "plugin")?;
                let mut lines = vec![format!("Removed {name}")];
                lines.extend(installs::remove(&Ctx::load(home)?, &id, reporter)?);
                Ok(lines.join("\n"))
            }),
            Question::Forget(key, name) => self.run_job(&format!("Remove the source {name}"), move |home, _, _| {
                Ok(format!("Removed {}", sources::remove(home, &key)?.name))
            }),
        }
    }
}

// ----- drawing ------------------------------------------------------------------------

pub fn hints(app: &App) -> Vec<(&'static str, &'static str)> {
    let mut keys = vec![("↑↓", "select")];
    match app.snapshot.as_ref().map(|snapshot| snapshot.plugins.at(app.plugins.selected)) {
        Some(Selected::Plugin(row)) if row.key.is_empty() => {}
        Some(Selected::Plugin(row)) if row.installed.is_none() => keys.push(("i", "install")),
        Some(Selected::Plugin(_)) => keys.extend([("u", "update"), ("x", "remove")]),
        Some(Selected::Source(_)) => keys.push(("x", "remove")),
        _ => {}
    }
    keys.push(("a", "add source"));
    keys
}

pub fn draw(frame: &mut Frame, app: &App, area: Rect) {
    let Some(lists) = app.snapshot.as_ref().map(|snapshot| &snapshot.plugins) else {
        frame.render_widget(Paragraph::new("Loading…"), area);
        return;
    };
    let sources_height = (lists.sources.len() as u16 + 2).min(6);
    let [plugins_area, sources_area, detail_area] =
        Layout::vertical([Constraint::Min(5), Constraint::Length(sources_height), Constraint::Length(7)]).areas(area);
    let at = app.plugins.selected.min(lists.len().saturating_sub(1));
    let header = |names: Vec<&'static str>| Row::new(names).style(Style::new().add_modifier(Modifier::BOLD));
    // The rows around the selected one, which `first` is the index of the first of.
    let shown = |all: Vec<Row<'static>>, first: usize, height: u16| -> Vec<Row<'static>> {
        let height = height.saturating_sub(2) as usize;
        let mine = at.checked_sub(first).filter(|at| *at < all.len());
        let skip = mine.map_or(0, |at| (at + 1).saturating_sub(height));
        let mark = |(index, row): (usize, Row<'static>)| match mine == Some(index) {
            true => row.style(Style::new().add_modifier(Modifier::REVERSED)),
            false => row,
        };
        all.into_iter().enumerate().map(mark).skip(skip).collect()
    };

    let plugin = |row: &installs::Row| {
        let version = match (&row.installed, &row.offered) {
            (Some(have), Some(new)) => format!("{have} → {new}"),
            (Some(one), None) | (None, Some(one)) => one.clone(),
            (None, None) => "-".into(),
        };
        let color = match (&row.installed, row.state.as_str()) {
            (_, "running") => Color::Green,
            (_, "can be installed") => Color::Reset,
            (Some(_), "stopped" | "not needed by the settings" | "replaced by the installed one") => Color::DarkGray,
            _ => Color::Yellow,
        };
        Row::new(vec![
            Cell::from(row.name.clone()),
            Cell::from(version),
            Cell::from(row.from.clone()),
            Cell::from(Span::styled(row.state.clone(), Style::new().fg(color))),
        ])
    };
    let widths = [Constraint::Length(18), Constraint::Length(14), Constraint::Length(16), Constraint::Min(29)];
    let table = Table::new(shown(lists.plugins.iter().map(plugin).collect(), 0, plugins_area.height), widths)
        .header(header(vec!["Plugin", "Version", "From", "State"]));
    frame.render_widget(table.block(Block::new().borders(Borders::TOP).title(" Plugins — c asks the sources for news ")), plugins_area);

    let source = |row: &SourceRow| {
        let state = match &row.failing {
            Some(why) => Span::styled(why.clone(), Style::new().fg(Color::Yellow)),
            None => Span::raw(""),
        };
        Row::new(vec![Cell::from(row.name.clone()), Cell::from(row.shown.clone()), Cell::from(state)])
    };
    let rows_of_sources = shown(lists.sources.iter().map(source).collect(), lists.plugins.len(), sources_area.height);
    let state = if lists.sources.iter().any(|source| source.failing.is_some()) { 30 } else { 0 };
    let title = if lists.sources.is_empty() { " Sources — none yet, a adds one " } else { " Sources " };
    let table = Table::new(rows_of_sources, [Constraint::Length(18), Constraint::Min(20), Constraint::Length(state)])
        .header(header(vec!["Source", "Address", ""]));
    frame.render_widget(table.block(Block::new().borders(Borders::TOP).title(title)), sources_area);

    if let (Some(job), None) = (&app.job, &app.plugins.address) {
        draw_job(frame, job, detail_area);
        return;
    }
    let (title, lines) = detail(app, lists, at, detail_area.width.saturating_sub(2) as usize);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(Block::bordered().title(title)), detail_area);
}

/// What the box at the bottom says while nothing is going on.
fn detail(app: &App, lists: &Lists, at: usize, width: usize) -> (String, Vec<Line<'static>>) {
    if let Some(address) = &app.plugins.address {
        // The end is where the typing happens.
        let skip = (address.chars().count() + 1).saturating_sub(width);
        let tail: String = address.chars().skip(skip).collect();
        let below = match &app.plugins.error {
            Some(error) => Line::from(Span::styled(error.clone(), Style::new().fg(Color::Red))),
            None => Line::from("An https:// address, also https://user:password@host/, or a folder on this computer. Mint shows what is there before anything is added."),
        };
        return (" Address of the source ".into(), vec![Line::from(Span::styled(format!("{tail}▏"), Style::new().fg(ACCENT))), Line::from(""), below]);
    }
    if let Some(error) = &lists.error {
        return (" Plugins ".into(), vec![Line::from(Span::styled(error.clone(), Style::new().fg(Color::Red)))]);
    }
    match lists.at(at) {
        Selected::Plugin(row) => {
            let new = row.installed.as_ref().and(row.offered.as_ref()).map(|new| Line::from(format!("Version {new} is there; u installs it.")));
            let from = if row.key.is_empty() { "Came with Mint".into() } else { format!("From {}", row.from) };
            (format!(" {} ", row.name), [Line::from(from), Line::from(format!("State: {}", row.state))].into_iter().chain(new).collect())
        }
        Selected::Source(row) => {
            let mut lines = vec![Line::from(row.shown.clone()), Line::from(format!("Key {}", sources::fingerprint(&row.key)))];
            lines.extend(row.failing.clone().map(|why| Line::from(Span::styled(why, Style::new().fg(Color::Yellow)))));
            (format!(" {} ", row.name), lines)
        }
        Selected::Nothing => (" Plugins ".into(), vec![Line::from(NEW)]),
    }
}

/// The last lines, which hold the warning, stay whole however much a maker writes.
pub fn draw_question(frame: &mut Frame, app: &App, area: Rect) {
    let Some(question) = &app.plugins.question else { return };
    let (lines, warning, ask) = question.text();
    let inner = 74;
    let body: usize = lines.iter().map(|line| rows(line, inner)).sum();
    let end = rows(&warning, inner) + 4;
    let popup = centered(area, inner as u16 + 2, (body + end + 2) as u16);
    frame.render_widget(Clear, popup);
    let block = Block::bordered().title(" Confirm ").border_style(Style::new().fg(Color::Yellow));
    let [top, bottom] = Layout::vertical([Constraint::Min(0), Constraint::Length(end as u16)]).areas(block.inner(popup));
    frame.render_widget(block, popup);
    let key = |key: &'static str| Span::styled(key, Style::new().bg(Color::Gray).fg(Color::Black));
    let lines: Vec<Line> = lines.into_iter().map(Line::from).collect();
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), top);
    let end = vec![
        Line::from(""),
        Line::from(warning).fg(Color::Yellow),
        Line::from(""),
        Line::from(ask).bold(),
        Line::from(vec![key(" y "), Span::raw(" yes   "), key(" n "), Span::raw(" no")]),
    ];
    frame.render_widget(Paragraph::new(end).wrap(Wrap { trim: false }), bottom);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installs::tests::{good, Maker, BAD};
    use crate::plugins::tests::Mint;
    use crate::tui::app::Tab;
    use crate::tui::ui::tests::{render, test_app};
    use crossterm::event::KeyModifiers;

    fn look(app: &mut App, mint: &Mint) -> String {
        app.snapshot.as_mut().unwrap().plugins = Lists::read(&mint.0);
        let screen = render(app, 80, 24);
        // To look at: cargo test plugins_tab -- --nocapture
        println!("{screen}\n{}", "=".repeat(80));
        screen
    }

    /// Presses the keys and waits for what they begin.
    fn press(app: &mut App, mint: &Mint, keys: &str) -> String {
        for c in keys.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '↓' => KeyCode::Down,
                c => KeyCode::Char(c),
            };
            app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        app.wait_for_job(&mut std::io::sink());
        app.pump();
        look(app, mint)
    }

    #[test]
    fn plugins_tab_adds_a_source_and_installs_updates_and_removes_from_it() {
        let mint = Mint::new("tui");
        let maker = Maker::new(&mint, "ada");
        maker.offer("1.0", &good("1.0")).unwrap();
        let mut app = App::new(mint.0.home.clone());
        app.wizard = None;
        app.snapshot = test_app().snapshot;

        // Choosing the tab would ask the sources in the background, which could hold the lock here.
        app.tab = Tab::Plugins;
        assert!(look(&mut app, &mint).contains("none yet, a adds one"));
        assert!(press(&mut app, &mint, "x").contains("came with Mint and can't be removed"));
        app.message = None;

        let screen = press(&mut app, &mint, "ahttp://example.org/qy\n");
        assert!(screen.contains("http://example.org/qy▏") && screen.contains("only https:// addresses"), "{screen}");
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let screen = press(&mut app, &mint, &format!("a{}\n", maker.folder().display()));
        assert!(screen.contains("Key:") && screen.contains("Add this source?"), "{screen}");
        assert!(!press(&mut app, &mint, "n").contains("Add this source?"));
        assert!(sources::load(&mint.0.home).unwrap().is_empty(), "no is no");
        press(&mut app, &mint, &format!("a{}\n", maker.folder().display()));
        let screen = press(&mut app, &mint, "y");
        assert!(screen.contains("can be installed") && screen.contains("Added Ada's plugins"), "{screen}");

        let screen = press(&mut app, &mint, "↓i");
        assert!(screen.contains("with the rights of Mint") && screen.contains("Install it?"), "{screen}");
        assert_eq!(installs::version(&mint.0.home, "demo"), None, "nothing happens before the answer");
        // Nor does the question take keys on another tab.
        app.tab = Tab::Doctor;
        app.on_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.plugins.question.is_some() && !render(&app, 80, 24).contains("Install it?"));
        app.tab = Tab::Plugins;
        let screen = press(&mut app, &mint, "y");
        assert!(screen.contains("Installed Ada's Demo 1.0") && screen.contains("replaced by the installed one"), "{screen}");

        maker.offer("1.1", BAD).unwrap();
        app.plugins.selected = 0;
        let screen = press(&mut app, &mint, "c");
        assert!(screen.contains("1.0 → 1.1"), "{screen}");
        let screen = press(&mut app, &mint, "u");
        assert!(screen.contains("— failed") && screen.contains("so version 1.0 is in use"), "{screen}");
        assert_eq!(installs::version(&mint.0.home, "demo").as_deref(), Some("1.0"));
        maker.offer("1.2", &good("1.2")).unwrap();
        assert!(press(&mut app, &mint, "u").contains("was updated to 1.2"));

        assert!(press(&mut app, &mint, "x").contains("Remove it?"));
        assert!(press(&mut app, &mint, "y").contains("that came with Mint is used again"));
        assert_eq!(installs::version(&mint.0.home, "demo"), None);
        press(&mut app, &mint, "↓↓↓↓");
        assert!(press(&mut app, &mint, "x").contains("get no updates any more"));
        press(&mut app, &mint, "y");
        assert!(sources::load(&mint.0.home).unwrap().is_empty());
    }

    #[test]
    fn a_maker_can_neither_hide_the_warning_nor_a_source_its_password() {
        let mut app = test_app();
        app.tab = Tab::Plugins;
        let long = "word ".repeat(100);
        let offer = || {
            // Only its lines matter here.
            let list = serde_json::json!({"format": 1, "name": "Ada", "description": long, "key": "", "serial": 1, "plugins": (0..40).map(|index|
                serde_json::json!({"id": format!("p{index}"), "name": long, "does": [], "runs_for": [], "protocol": 2, "versions": []})).collect::<Vec<_>>()});
            sources::tests::offer("https://ada:hunter2@example.org/s3cret/", list)
        };
        app.plugins.question = Some(Question::Add(offer()));
        let screen = render(&app, 80, 24);
        println!("{screen}");
        assert!(screen.contains("https://example.org/…") && screen.contains("only add sources you trust") && screen.contains(" y  yes"), "{screen}");
        assert!(!screen.contains("hunter2") && !screen.contains("s3cret"));

        app.plugins.question = None;
        let source = SourceRow { key: String::new(), name: "Ada's plugins".into(), shown: "https://example.org/…".into(), failing: Some("no server answers there".into()) };
        let row = |index: usize| installs::Row { id: format!("p{index}"), name: format!("Plugin {index}"), installed: None, offered: Some("1.0".into()), from: "Ada's plugins".into(), key: "k".into(), state: "can be installed".into() };
        app.snapshot.as_mut().unwrap().plugins = Lists { plugins: (0..30).map(row).collect(), sources: vec![source], error: None };
        app.plugins.selected = 25;
        let screen = render(&app, 80, 24);
        println!("{screen}");
        assert!(screen.contains("Plugin 25") && !screen.contains("Plugin 3 ") && screen.contains("no server answers"), "{screen}");
        app.plugins.selected = 99;
        assert!(render(&app, 80, 24).contains("Key "), "a list that got shorter");
    }

    #[test]
    fn wrapped_rows_are_counted() {
        for (text, width, count) in [("", 5, 1), ("ab cd", 5, 1), ("ab cde", 5, 2), ("abcdefghijk", 5, 3), ("a\nb", 5, 2), ("abcdefg hi", 5, 2)] {
            assert_eq!(rows(text, width), count, "{text:?}");
        }
    }
}
