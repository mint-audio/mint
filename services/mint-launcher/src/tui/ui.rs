//! Rendering. Pure functions of `App`, so screens are testable with `TestBackend`.

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, Tabs, Wrap};
use ratatui::Frame;

use super::app::{field_value, App, FieldKind, Tab, WizardStep, FIELDS, TABS};
use crate::config::Mode;
use crate::github::{AuthState, RepoAccess};
use crate::services::State;

pub const MIN_WIDTH: u16 = 80;
pub const MIN_HEIGHT: u16 = 24;

pub(super) const ACCENT: Color = Color::Green;

fn hint(keys: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, label) in keys {
        spans.push(Span::styled(
            format!(" {key} "),
            Style::new().fg(Color::Black).bg(Color::Gray),
        ));
        spans.push(Span::raw(format!(" {label}  ")));
    }
    Line::from(spans)
}

fn state_span(state: &State) -> Span<'static> {
    match state {
        State::Up => Span::styled("● up", Style::new().fg(Color::Green)),
        State::Starting => Span::styled("◐ starting", Style::new().fg(Color::Yellow)),
        State::Down => Span::styled("○ down", Style::new().fg(Color::Red)),
        State::Off => Span::styled("- off", Style::new().fg(Color::DarkGray)),
    }
}

fn ago(seconds: u64) -> String {
    let delta = crate::builder::now().saturating_sub(seconds);
    match delta {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", delta / 60),
        3600..=172_799 => format!("{}h ago", delta / 3600),
        _ => format!("{}d ago", delta / 86400),
    }
}

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let text = format!(
            "Terminal too small ({}x{}).\nMint needs at least {MIN_WIDTH}x{MIN_HEIGHT}.\n\nq quits",
            area.width, area.height
        );
        frame.render_widget(
            Paragraph::new(text)
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    if app.wizard.is_some() {
        draw_wizard(frame, app, area);
        draw_confirm(frame, app, area);
        return;
    }
    let banner = app.auth_needed() as u16;
    let [header, tabs, banner_area, body, status, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(banner),
        Constraint::Min(5),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    draw_header(frame, app, header);
    let titles: Vec<Line> = TABS
        .iter()
        .enumerate()
        .map(|(i, t)| Line::from(format!("{} {}", i + 1, t.title())))
        .collect();
    let selected = TABS.iter().position(|t| *t == app.tab).unwrap_or(0);
    frame.render_widget(
        Tabs::new(titles)
            .select(selected)
            .highlight_style(
                Style::new()
                    .fg(ACCENT)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED),
            )
            // Eight of them have to fit into 80 columns.
            .padding("", "")
            .divider("│"),
        tabs,
    );
    if banner == 1 {
        frame.render_widget(
            Paragraph::new(" GitHub login needed — press L to log in with the GitHub CLI ").style(
                Style::new()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD),
            ),
            banner_area,
        );
    }
    match app.tab {
        Tab::Dashboard => draw_dashboard(frame, app, body),
        Tab::Logs => draw_logs(frame, app, body),
        Tab::Updates => draw_updates(frame, app, body),
        Tab::Settings => draw_settings(frame, app, body),
        Tab::Account => draw_account(frame, app, body),
        Tab::Doctor => draw_doctor(frame, app, body),
        Tab::Plugins => super::plugins::draw(frame, app, body),
    }
    let message = app
        .message
        .as_ref()
        .map(|(m, _)| m.clone())
        .or_else(|| {
            app.job.as_ref().filter(|j| j.running).map(|j| {
                format!(
                    "⏳ {} ({}s) — {}",
                    j.title,
                    j.started.elapsed().as_secs(),
                    j.lines.last().cloned().unwrap_or_default()
                )
            })
        })
        .unwrap_or_default();
    frame.render_widget(
        Paragraph::new(message).style(Style::new().fg(Color::Yellow)),
        status,
    );
    frame.render_widget(Paragraph::new(footer_hints(app)), footer);
    draw_confirm(frame, app, area);
    if app.tab == Tab::Plugins {
        super::plugins::draw_question(frame, app, area);
    }
}

fn footer_hints(app: &App) -> Line<'static> {
    if app.text_input_active() {
        return hint(&[("Enter", "accept"), ("Esc", "cancel")]);
    }
    let (plugins, selected) = if app.tab == Tab::Account { app.plugin_accounts() } else { Default::default() };
    let plugin = plugins.get(selected).map(|plugin| (format!("{} sign-in", plugin.name), format!("{} sign-out", plugin.name)));
    let mut keys: Vec<(&str, &str)> = match app.tab {
        Tab::Dashboard => vec![
            ("↑↓", "select"),
            ("s", "start"),
            ("S", "stop"),
            ("r", "restart"),
            ("l", "logs"),
        ],
        Tab::Logs => vec![
            ("←→", "service"),
            ("↑↓", "scroll"),
            ("f", "follow"),
            ("/", "filter"),
        ],
        Tab::Updates => vec![
            ("c", "check"),
            ("a", "apply"),
            ("b", "rollback"),
            ("h", "channel"),
        ],
        Tab::Settings => vec![
            ("↑↓", "select"),
            ("Enter", "edit"),
            ("w", "save"),
            ("Esc", "discard"),
        ],
        Tab::Account => {
            let mut keys = vec![("l", "GitHub login"), ("o", "GitHub logout")];
            if plugins.len() > 1 {
                keys.push(("↑↓", "choose plugin"));
            }
            if let Some((sign_in, sign_out)) = &plugin {
                keys.extend([("y", sign_in.as_str()), ("u", sign_out.as_str())]);
            }
            keys.push(("c", "recheck"));
            keys
        }
        Tab::Doctor => vec![("i", "install missing"), ("r", "recheck")],
        Tab::Plugins => super::plugins::hints(app),
    };
    keys.extend([("Tab", "next"), ("q", "quit")]);
    hint(&keys)
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![Span::styled(
        " Mint ",
        Style::new()
            .fg(Color::Black)
            .bg(ACCENT)
            .add_modifier(Modifier::BOLD),
    )];
    if let Some(snapshot) = &app.snapshot {
        let enabled: Vec<_> = snapshot
            .statuses
            .iter()
            .filter(|s| s.state != State::Off)
            .collect();
        let up = enabled.iter().filter(|s| s.state == State::Up).count();
        let color = if up == enabled.len() {
            Color::Green
        } else if up == 0 {
            Color::Red
        } else {
            Color::Yellow
        };
        spans.push(Span::styled(
            format!(" {up}/{} up ", enabled.len()),
            Style::new().fg(color),
        ));
        let release = snapshot
            .release
            .as_ref()
            .map(|r| r.short().chars().take(7).collect::<String>())
            .unwrap_or_else(|| "not built".into());
        spans.push(Span::raw(format!("│ release {release} ")));
    }
    if let Some(info) = &app.update {
        if info.available && info.error.is_none() {
            spans.push(Span::styled(
                " ⬆ update available ",
                Style::new().fg(Color::Black).bg(Color::Yellow),
            ));
        }
    }
    let account = match &app.auth {
        Some(AuthState::LoggedIn(user)) => format!(" │ GitHub: {user}"),
        _ if app.auth_needed() => " │ GitHub: login needed".into(),
        _ => String::new(),
    };
    spans.push(Span::raw(account));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_dashboard(frame: &mut Frame, app: &App, area: Rect) {
    let job_height = if app.job.is_some() { 7 } else { 0 };
    let [table_area, info_area, job_area] = Layout::vertical([
        Constraint::Length(9),
        Constraint::Min(4),
        Constraint::Length(job_height),
    ])
    .areas(area);
    let mut rows = vec![Row::new(vec![
        Cell::from("All services"),
        Cell::from(""),
        Cell::from(""),
        Cell::from(""),
        Cell::from("s start · S stop · r restart"),
    ])];
    if let Some(snapshot) = &app.snapshot {
        for status in &snapshot.statuses {
            rows.push(Row::new(vec![
                Cell::from(status.svc.name()),
                Cell::from(state_span(&status.state)),
                Cell::from(
                    status
                        .pid
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "-".into()),
                ),
                Cell::from(crate::fmt_uptime(status.uptime)),
                Cell::from(status.endpoint.clone()),
            ]));
        }
    }
    let rows: Vec<Row> = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            if i == app.selected {
                row.style(Style::new().add_modifier(Modifier::REVERSED))
            } else {
                row
            }
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Length(13),
            Constraint::Length(11),
            Constraint::Length(8),
            Constraint::Length(7),
            Constraint::Min(20),
        ],
    )
    .header(
        Row::new(vec!["Service", "State", "PID", "Uptime", "Endpoint"])
            .style(Style::new().add_modifier(Modifier::BOLD)),
    )
    .block(Block::new().borders(Borders::TOP).title(" Services "));
    frame.render_widget(table, table_area);

    let mut lines = Vec::new();
    match &app.snapshot {
        Some(s) => {
            lines.push(Line::from(vec![
                Span::raw("Open      "),
                Span::styled(s.public_url.clone(), Style::new().fg(ACCENT).bold()),
            ]));
            if !s.other_urls.is_empty() {
                lines.push(Line::from(format!("Also      {}", s.other_urls.join("  "))));
            }
            let mode = match s.mode {
                Mode::Lan => "LAN (http via Caddy)",
                Mode::Domain => "Domain (HTTPS via Caddy on :80/:443)",
                Mode::Tunnel => "Cloudflare Tunnel (HTTPS at Cloudflare, Caddy on loopback)",
            };
            lines.push(Line::from(format!("Mode      {mode}")));
            lines.push(Line::from(format!(
                "Admin     {}  (password: {})",
                s.admin_email, s.admin_file
            )));
            let release = s
                .release
                .as_ref()
                .map(|r| format!("{} {} — {}", r.short(), r.describe, r.subject))
                .unwrap_or_else(|| "not built yet (press s to build and start)".into());
            lines.push(Line::from(format!("Release   {release}")));
            if let Some(info) = &app.update {
                lines.push(Line::from(format!("Updates   {}", info.summary())));
            }
            if !s.apps.is_empty() {
                let apps: Vec<String> =
                    s.apps.iter().map(|app| format!("{} {}", app.label(), app.describe())).collect();
                lines.push(Line::from(format!("Apps      {}", apps.join(" · "))));
            }
            lines.push(Line::from(format!(
                "Boot      {}",
                s.boot_service
                    .clone()
                    .unwrap_or_else(|| "not installed (run `mint service install`)".into())
            )));
        }
        None => lines.push(Line::from("Loading…")),
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(Block::new().borders(Borders::TOP).title(" Server ")),
        info_area,
    );
    if let Some(job) = &app.job {
        draw_job(frame, job, job_area);
    }
}

/// How many rows a text takes when it is wrapped.
pub(super) fn rows(text: &str, width: usize) -> usize {
    let width = width.max(1);
    let row = |line: &str| {
        let (mut rows, mut used) = (1, 0);
        for word in line.split(' ').map(|word| word.chars().count()) {
            if used > 0 && used + 1 + word > width {
                rows += 1;
                used = 0;
            }
            used += word + usize::from(used > 0);
            rows += used.saturating_sub(1) / width;
            used -= used.saturating_sub(1) / width * width;
        }
        rows
    };
    text.split('\n').map(row).sum()
}

pub(super) fn draw_job(frame: &mut Frame, job: &super::app::Job, area: Rect) {
    let title = match &job.result {
        None => format!(" {} — running ", job.title),
        Some(Ok(_)) => format!(" {} — done ", job.title),
        Some(Err(_)) => format!(" {} — failed ", job.title),
    };
    let (width, visible) = (area.width.saturating_sub(2) as usize, area.height.saturating_sub(2) as usize);
    // The last lines that fit. Of one that is too long, the beginning says the most.
    let (mut start, mut used) = (job.lines.len(), 0);
    while start > 0 && (used == 0 || used + rows(&job.lines[start - 1], width) <= visible) {
        start -= 1;
        used += rows(&job.lines[start], width);
    }
    let text: Vec<Line> = job.lines[start..]
        .iter()
        .flat_map(|l| l.split('\n'))
        .map(Line::raw)
        .collect();
    let color = match &job.result {
        Some(Err(_)) => Color::Red,
        Some(Ok(_)) => Color::Green,
        None => Color::Yellow,
    };
    frame.render_widget(
        Paragraph::new(text).wrap(Wrap { trim: false }).block(
            Block::bordered()
                .title(title)
                .border_style(Style::new().fg(color)),
        ),
        area,
    );
}

fn draw_logs(frame: &mut Frame, app: &App, area: Rect) {
    let [selector, body] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(3)]).areas(area);
    let mut spans: Vec<Span> = Vec::new();
    let names = app.log_names();
    for (i, name) in names.iter().enumerate() {
        let style = if i == app.logs.service {
            Style::new().fg(Color::Black).bg(ACCENT)
        } else {
            Style::new()
        };
        spans.push(Span::styled(format!(" {name} "), style));
    }
    let filter = if app.logs.editing_filter || !app.logs.filter.is_empty() {
        format!(
            "  filter: {}{}",
            app.logs.filter,
            if app.logs.editing_filter { "▏" } else { "" }
        )
    } else {
        String::new()
    };
    spans.push(Span::styled(filter, Style::new().fg(Color::Yellow)));
    spans.push(Span::raw(if app.logs.follow {
        "  [following]"
    } else {
        "  [paused]"
    }));
    frame.render_widget(Paragraph::new(Line::from(spans)), selector);

    let lines = app.filtered_logs();
    let height = body.height.saturating_sub(2) as usize;
    let end = lines.len().saturating_sub(app.logs.scroll.min(lines.len()));
    let start = end.saturating_sub(height);
    let text: Vec<Line> = lines[start..end]
        .iter()
        .map(|l| Line::from(l.as_str().to_string()))
        .collect();
    let title = format!(
        " {} ({} lines) ",
        app.home.log(names.get(app.logs.service).copied().unwrap_or(names[0])).display(),
        lines.len()
    );
    frame.render_widget(
        Paragraph::new(text).block(Block::bordered().title(title)),
        body,
    );
}

fn draw_updates(frame: &mut Frame, app: &App, area: Rect) {
    let [info_area, commits_area, log_area] = Layout::vertical([
        Constraint::Length(6),
        Constraint::Min(4),
        Constraint::Length(8),
    ])
    .areas(area);
    let current = app
        .snapshot
        .as_ref()
        .and_then(|s| s.release.as_ref())
        .map(|r| format!("{} ({})", r.short(), r.describe))
        .unwrap_or_else(|| "not built".into());
    let mut lines = vec![
        Line::from(format!(
            "Channel     {}",
            app.settings.draft.updates.channel.as_str()
        )),
        Line::from(format!("Installed   {current}")),
        Line::from(format!(
            "Auto        {} every {}h (quiet hour {}:00)",
            app.settings.draft.updates.auto_update.as_str(),
            app.settings.draft.updates.check_interval_hours,
            app.settings.draft.updates.quiet_hour
        )),
    ];
    match &app.update {
        Some(info) => {
            let style = if info.error.is_some() {
                Style::new().fg(Color::Red)
            } else if info.available {
                Style::new().fg(Color::Yellow).bold()
            } else {
                Style::new().fg(Color::Green)
            };
            lines.push(Line::from(Span::styled(info.summary(), style)));
            let checked = if app.checking_update {
                "checking now…".into()
            } else {
                format!("checked {}", ago(info.checked_at))
            };
            lines.push(Line::from(format!("            {checked}")));
        }
        None if app.checking_update => lines.push(Line::from("Checking for updates…")),
        None => lines.push(Line::from("Not checked yet — press c")),
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::new().borders(Borders::TOP).title(" Version ")),
        info_area,
    );
    let commits: Vec<Line> = app
        .update
        .as_ref()
        .filter(|u| u.available)
        .map(|u| {
            u.commits
                .iter()
                .map(|c| Line::from(format!("• {c}")))
                .collect()
        })
        .unwrap_or_default();
    let title = match app.update.as_ref() {
        Some(u) if u.available && u.count > u.commits.len() => {
            format!(" Changes (newest {} of {}) ", u.commits.len(), u.count)
        }
        _ => " Changes ".to_string(),
    };
    frame.render_widget(
        Paragraph::new(commits).block(Block::bordered().title(title)),
        commits_area,
    );
    match &app.job {
        Some(job) => draw_job(frame, job, log_area),
        None => frame.render_widget(
            Paragraph::new("No build running.").block(Block::bordered().title(" Build log ")),
            log_area,
        ),
    }
}

fn draw_settings(frame: &mut Frame, app: &App, area: Rect) {
    let [table_area, help_area] =
        Layout::vertical([Constraint::Min(5), Constraint::Length(3)]).areas(area);
    let form = &app.settings;
    let height = table_area.height.saturating_sub(2) as usize;
    let offset = form.selected.saturating_sub(height.saturating_sub(1));
    let rows: Vec<Row> = FIELDS
        .iter()
        .enumerate()
        .skip(offset)
        .map(|(i, field)| {
            let value = match (&form.editing, i == form.selected) {
                (Some(buffer), true) => format!("{buffer}▏"),
                _ => {
                    let v = field_value(&form.draft, field.key);
                    let shown = if v.is_empty() {
                        "(auto)".to_string()
                    } else {
                        v
                    };
                    match field.kind {
                        FieldKind::Choice(_) | FieldKind::Bool => format!("‹ {shown} ›"),
                        FieldKind::Text => shown,
                    }
                }
            };
            let row = Row::new(vec![Cell::from(field.label), Cell::from(value)]);
            if i == form.selected {
                row.style(Style::new().add_modifier(Modifier::REVERSED))
            } else {
                row
            }
        })
        .collect();
    let title = if form.dirty {
        " Settings (unsaved — w saves) "
    } else {
        " Settings "
    };
    frame.render_widget(
        Table::new(rows, [Constraint::Length(20), Constraint::Min(20)])
            .block(Block::bordered().title(title)),
        table_area,
    );
    let field = &FIELDS[form.selected];
    let help = match &form.error {
        Some(error) => Line::from(Span::styled(error.clone(), Style::new().fg(Color::Red))),
        None => Line::from(format!("{} — {}", field.key, field.help)),
    };
    frame.render_widget(
        Paragraph::new(vec![
            help,
            Line::from(format!("File: {}", app.home.settings_file().display())),
        ])
        .wrap(Wrap { trim: true }),
        help_area,
    );
}

fn draw_account(frame: &mut Frame, app: &App, area: Rect) {
    let repo = app.settings.draft.github.repo.clone();
    let mut lines = vec![
        Line::from("Mint and its updates come from GitHub, which needs no account. Only for a private"),
        Line::from("copy, the launcher uses the official GitHub CLI (gh). Mint stores no token."),
        Line::from(""),
    ];
    let status = match &app.auth {
        None => Span::raw("checking…"),
        Some(AuthState::LoggedIn(user)) => Span::styled(
            format!("logged in as {user}"),
            Style::new().fg(Color::Green).bold(),
        ),
        Some(other) if app.auth_needed() => Span::styled(other.describe(), Style::new().fg(Color::Red).bold()),
        Some(_) => Span::raw("not logged in (not needed)"),
    };
    lines.push(Line::from(vec![Span::raw("Account     "), status]));
    let access = match &app.repo {
        None => Span::raw("-"),
        Some(RepoAccess::Ok {
            default_branch,
            private,
        }) => Span::styled(
            format!(
                "{repo}: access OK ({}, default branch {default_branch})",
                if *private { "private" } else { "public" }
            ),
            Style::new().fg(Color::Green),
        ),
        Some(RepoAccess::NoAccess(msg)) | Some(RepoAccess::AuthNeeded(msg)) => {
            Span::styled(msg.clone(), Style::new().fg(Color::Red))
        }
    };
    lines.push(Line::from(vec![Span::raw("Repository  "), access]));
    lines.push(Line::from(""));
    lines.push(Line::from(
        "l logs in through your browser (gh auth login --web); o logs out (gh auth logout).",
    ));
    let (plugins, selected) = app.plugin_accounts();
    for (at, plugin) in plugins.iter().enumerate() {
        let Some(account) = &plugin.account else { continue };
        let words = |text: &str| crate::sources::shows_well(text, 500) && !text.trim().is_empty();
        let label = if words(&account.label) { &account.label } else { &plugin.name };
        let chosen = plugins.len() > 1 && at == selected;
        lines.extend([
            Line::from(""),
            Line::from(vec![
                Span::styled(format!("{}{label:<22} ", if chosen { "> " } else { "" }), if chosen { Style::new().fg(ACCENT).bold() } else { Style::new() }),
                if crate::plugins::signed_in(&app.home, plugin) {
                    Span::styled("signed in", Style::new().fg(Color::Green).bold())
                } else {
                    Span::raw("not signed in (optional)")
                },
            ]),
        ]);
        if words(&account.about) {
            lines.push(Line::from(account.about.clone()));
        }
        lines.push(Line::from(format!("{} can use an account of yours. Better take one you can spare.", plugin.name)));
    }
    if !plugins.is_empty() {
        let choose = if plugins.len() > 1 { "↑↓ chooses a plugin; " } else { "" };
        lines.extend([Line::from(""), Line::from(format!("{choose}y signs in to it; u signs out and deletes the saved sign-in."))]);
    }
    lines.extend([
        Line::from(""),
        Line::from(vec![
            Span::raw("Assistant   "),
            if crate::assistant::connected(&app.settings.draft) {
                Span::styled(format!("{} at {}", app.settings.draft.assistant.model, app.settings.draft.assistant.url), Style::new().fg(Color::Green))
            } else {
                Span::raw("no AI service, so Mint shows no assistant (optional)")
            },
        ]),
        Line::from(""),
        Line::from("a connects OpenAI or a service like it; d disconnects it and deletes the key."),
        Line::from(""),
        Line::from(vec![
            Span::raw("Stripe      "),
            if app.settings.draft.billing.enabled {
                Span::styled("selling memberships", Style::new().fg(Color::Green))
            } else {
                Span::raw("off, so Mint sells nothing (optional)")
            },
        ]),
        Line::from(""),
        Line::from("b connects your Stripe account to sell memberships; x disconnects it. A live key needs Imports off; a test key doesn't."),
    ]);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(Block::new().borders(Borders::TOP).title(" Accounts ")),
        area,
    );
}

fn draw_doctor(frame: &mut Frame, app: &App, area: Rect) {
    let plan_height = if app.deps_plan.is_empty() {
        3
    } else {
        (app.deps_plan.len() as u16 + 3).min(10)
    };
    let [table_area, plan_area] =
        Layout::vertical([Constraint::Min(6), Constraint::Length(plan_height)]).areas(area);
    let rows: Vec<Row> = app
        .deps
        .iter()
        .map(|d| {
            let mark = match (d.ok, d.required) {
                (true, _) => Span::styled("ok", Style::new().fg(Color::Green)),
                (false, true) => Span::styled("MISSING", Style::new().fg(Color::Red).bold()),
                (false, false) => Span::styled("optional", Style::new().fg(Color::Yellow)),
            };
            let detail = if d.ok {
                d.short_version()
            } else {
                d.note.clone()
            };
            Row::new(vec![
                Cell::from(mark),
                Cell::from(d.dep.label()),
                Cell::from(detail),
            ])
        })
        .collect();
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Length(9),
                Constraint::Length(28),
                Constraint::Min(20),
            ],
        )
        .block(Block::new().borders(Borders::TOP).title(" Dependencies ")),
        table_area,
    );
    let distro = app.distro.map(|d| format!("{d:?}")).unwrap_or_default();
    let text: Vec<Line> = if app.deps_plan.is_empty() {
        vec![Line::from("Nothing to install.")]
    } else {
        app.deps_plan
            .iter()
            .map(|c| Line::from(format!("$ {c}")))
            .collect()
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(Block::bordered().title(format!(" Install plan ({distro}) — i runs it "))),
        plan_area,
    );
}

pub(super) fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn draw_confirm(frame: &mut Frame, app: &App, area: Rect) {
    let Some(confirm) = &app.confirm else { return };
    let mut lines = vec![Line::from(confirm.question()), Line::from("")];
    if *confirm == super::app::Confirm::InstallDeps {
        for command in app.deps_plan.iter().take(8) {
            lines.push(Line::from(format!(
                "$ {}",
                command.to_string().chars().take(90).collect::<String>()
            )));
        }
        lines.push(Line::from(""));
    }
    lines.push(Line::from(vec![
        Span::styled(" y ", Style::new().bg(Color::Gray).fg(Color::Black)),
        Span::raw(" yes   "),
        Span::styled(" n ", Style::new().bg(Color::Gray).fg(Color::Black)),
        Span::raw(" no"),
    ]));
    let height = lines.len() as u16 + 2 + (confirm.question().len() / 74) as u16;
    let popup = centered(area, 76, height.max(6));
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::bordered()
                .title(" Confirm ")
                .border_style(Style::new().fg(Color::Yellow)),
        ),
        popup,
    );
}

fn draw_wizard(frame: &mut Frame, app: &App, area: Rect) {
    let Some(wizard) = &app.wizard else { return };
    let steps = [
        "Welcome",
        "GitHub",
        "Network",
        "Port",
        "Dependencies",
        "Stem",
        "Confirm",
        "Build",
        "Done",
    ];
    let index = match wizard.step {
        WizardStep::Welcome => 0,
        WizardStep::Github => 1,
        WizardStep::Mode => 2,
        WizardStep::Port => 3,
        WizardStep::Deps => 4,
        WizardStep::Stem => 5,
        WizardStep::Confirm => 6,
        WizardStep::Building => 7,
        WizardStep::Done => 8,
    };
    let [top, body, error_area, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(8),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .areas(area);
    let progress: Vec<Span> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let style = match i.cmp(&index) {
                std::cmp::Ordering::Less => Style::new().fg(Color::Green),
                std::cmp::Ordering::Equal => Style::new().fg(Color::Black).bg(ACCENT).bold(),
                std::cmp::Ordering::Greater => Style::new().fg(Color::DarkGray),
            };
            Span::styled(format!(" {s} "), style)
        })
        .collect();
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(" Mint setup ", Style::new().bold())),
            Line::from(progress),
        ]),
        top,
    );
    let mut keys: Vec<(&str, &str)> =
        vec![("Enter", "continue"), ("Esc", "back"), ("Ctrl-C", "quit")];
    let text: Text = match wizard.step {
        WizardStep::Welcome => Text::from(vec![
            Line::from("Welcome! This sets up a self-hosted Mint server in one folder:"),
            Line::from(Span::styled(
                app.home.root.display().to_string(),
                Style::new().fg(ACCENT).bold(),
            )),
            Line::from(""),
            Line::from("Steps: choose how people reach it, at home or under a domain"),
            Line::from("with HTTPS, check dependencies, then build and start everything."),
            Line::from("The first build compiles Rust and the web app and can take 10-30 minutes."),
        ]),
        WizardStep::Github => {
            keys.insert(0, ("l", "log in"));
            keys.insert(1, ("r", "recheck"));
            let auth = app
                .auth
                .as_ref()
                .map(|a| a.describe())
                .unwrap_or_else(|| "checking…".into());
            let repo = match &app.repo {
                Some(RepoAccess::Ok { .. }) => {
                    format!("{}: access OK", app.settings.draft.github.repo)
                }
                Some(RepoAccess::NoAccess(m)) | Some(RepoAccess::AuthNeeded(m)) => m.clone(),
                None => "-".into(),
            };
            Text::from(vec![
                Line::from("Mint is downloaded from GitHub, which needs no account for the public repository."),
                Line::from("For a private copy, press l to log in (a browser code is shown)."),
                Line::from(""),
                Line::from(format!("GitHub:      {auth}")),
                Line::from(format!("Repository:  {repo}")),
            ])
        }
        WizardStep::Mode => {
            let (lan, domain) = if wizard.domain_mode {
                ("  ", "▶ ")
            } else {
                ("▶ ", "  ")
            };
            let mut lines = vec![
                Line::from("How will people reach this server?  (←/→ to choose)"),
                Line::from(""),
                Line::from(format!("{lan}LAN / VPN: http://<this machine's IP>:<port> (simple, no certificates)")),
                Line::from(format!("{domain}Domain: https://your.domain with automatic HTTPS (needs ports 80+443 open")),
                Line::from("    and DNS pointing at this server; uses Caddy)"),
            ];
            if wizard.domain_mode {
                lines.push(Line::from(""));
                lines.push(Line::from(vec![
                    Span::raw("Domain: "),
                    Span::styled(format!("{}▏", wizard.input), Style::new().fg(ACCENT)),
                ]));
            }
            Text::from(lines)
        }
        WizardStep::Port => Text::from(vec![
            Line::from("Which port should the web app use on your network?"),
            Line::from(""),
            Line::from(vec![
                Span::raw("Port: "),
                Span::styled(format!("{}▏", wizard.input), Style::new().fg(ACCENT)),
            ]),
            Line::from(""),
            Line::from(
                "Internal services use loopback-only ports you can change later in Settings.",
            ),
        ]),
        WizardStep::Deps => {
            keys.insert(0, ("i", "install missing"));
            keys.insert(1, ("r", "recheck"));
            let mut lines = vec![Line::from("Dependencies:"), Line::from("")];
            if app.deps.is_empty() {
                lines.push(Line::from("checking…"));
            }
            for d in &app.deps {
                let mark = if d.ok {
                    Span::styled("  ok      ", Style::new().fg(Color::Green))
                } else if d.required {
                    Span::styled("  MISSING ", Style::new().fg(Color::Red))
                } else {
                    Span::styled("  optional", Style::new().fg(Color::Yellow))
                };
                lines.push(Line::from(vec![
                    mark,
                    Span::raw(format!(
                        " {:<28} {}",
                        d.dep.label(),
                        if d.ok {
                            d.short_version()
                        } else {
                            d.note.clone()
                        }
                    )),
                ]));
            }
            Text::from(lines)
        }
        WizardStep::Stem => Text::from(vec![
            Line::from("Do you use Stem, a server of your own that signs people in to several apps?"),
            Line::from(""),
            Line::from(vec![
                Span::raw("Its address: "),
                Span::styled(format!("{}▏", wizard.stem), Style::new().fg(ACCENT)),
            ]),
            Line::from(""),
            Line::from("Leave this empty to go on without. Mint has accounts of its own either way,"),
            Line::from("and you can connect it at any time: mint stem connect"),
        ]),
        WizardStep::Confirm => {
            let draft = &wizard.draft;
            keys.insert(0, ("p", if wizard.starter { "without the plugin" } else { "with the plugin" }));
            Text::from(vec![
                Line::from("Ready to build and start Mint:"),
                Line::from(""),
                Line::from(format!("  URL        {}", draft.public_origin())),
                Line::from(format!("  Folder     {}", app.home.root.display())),
                Line::from(format!("  Channel    {}", draft.updates.channel.as_str())),
                Line::from(format!("  Admin      {}", draft.admin.email)),
                Line::from(format!("  Plugin     {}", if wizard.starter { "Free music: songs under open licenses, from the internet" } else { "none; Mint plays your own music" })),
                Line::from(format!("  Stem       {}", if wizard.stem.trim().is_empty() { "without" } else { wizard.stem.trim() })),
                Line::from(if wizard.stem.trim().is_empty() { "" } else { "             First comes a code, for an administrator of Stem to type in a browser." }),
                Line::from("Press Enter to start (build output is shown live)."),
            ])
        }
        WizardStep::Building => {
            keys = vec![("Wait", "quit unlocks when the build finishes")];
            let visible = body.height.saturating_sub(2) as usize;
            let lines = app.job.as_ref().map(|j| {
                let start = j.lines.len().saturating_sub(visible);
                j.lines[start..]
                    .iter()
                    .map(|l| Line::from(l.clone()))
                    .collect::<Vec<_>>()
            });
            Text::from(lines.unwrap_or_default())
        }
        WizardStep::Done => {
            keys = vec![("Enter", "open dashboard")];
            let mut lines = vec![
                Line::from(Span::styled(
                    "Mint is running!",
                    Style::new().fg(Color::Green).bold(),
                )),
                Line::from(""),
                Line::from(format!("Open        {}", wizard.draft.public_origin())),
                Line::from(format!("Admin       {}", wizard.draft.admin.email)),
            ];
            match &app.password {
                Some(password) => {
                    lines.push(Line::from(vec![
                        Span::raw("Password    "),
                        Span::styled(password.clone(), Style::new().fg(Color::Yellow).bold()),
                    ]));
                    lines.push(Line::from("            (shown once; also saved in the file below — change it after logging in)"));
                }
                None => lines.push(Line::from("Password    (unchanged)")),
            }
            lines.push(Line::from(format!(
                "File        {}",
                app.home.admin_password_file().display()
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(
                "Tip: `mint service install` starts Mint automatically on boot.",
            ));
            Text::from(lines)
        }
    };
    let title = format!(" {} ", steps[index]);
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(title)),
        body,
    );
    if let Some(error) = &wizard.error {
        frame.render_widget(
            Paragraph::new(error.clone())
                .style(Style::new().fg(Color::Red))
                .wrap(Wrap { trim: true }),
            error_area,
        );
    }
    frame.render_widget(Paragraph::new(hint(&keys)), footer);
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::builder::ReleaseInfo;
    use crate::paths::Home;
    use crate::services::{Status, Svc};
    use crate::config::Settings;
    use crate::tui::app::{Snapshot, Wizard};
    use crate::update::UpdateInfo;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    pub fn test_app() -> App {
        let dir = std::env::current_dir()
            .unwrap()
            .join("target/tui-test-home");
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::write(dir.join("config/mint.toml"), "[server]\nport = 8088\n").unwrap();
        let mut app = App::new(Home { root: dir });
        app.auth = Some(AuthState::LoggedIn("octo".into()));
        app.snapshot = Some(Snapshot {
            statuses: vec![
                Status {
                    svc: Svc::Postgres,
                    state: State::Up,
                    pid: Some(101),
                    uptime: Some(90),
                    endpoint: "127.0.0.1:54329".into(),
                },
                Status {
                    svc: Svc::Mintd,
                    state: State::Down,
                    pid: None,
                    uptime: None,
                    endpoint: "127.0.0.1:59080".into(),
                },
                Status {
                    svc: Svc::Caddy,
                    state: State::Down,
                    pid: None,
                    uptime: None,
                    endpoint: "-".into(),
                },
            ],
            release: Some(ReleaseInfo {
                sha: "abcdef1234567".into(),
                describe: "v1.2".into(),
                subject: "Fix things".into(),
                ..Default::default()
            }),
            public_url: "http://192.168.1.9:8088".into(),
            other_urls: vec!["http://127.0.0.1:8088".into()],
            mode: Mode::Lan,
            admin_email: "admin@mint.local".into(),
            admin_file: "/x/config/admin-password".into(),
            boot_service: None,
            apps: vec![],
            plugins: Default::default(),
        });
        app
    }

    pub fn render(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn setup_can_leave_the_plugin_out() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = App::new(Home { root: "/nonexistent/mint-tui-setup".into() });
        app.wizard.as_mut().unwrap().step = WizardStep::Confirm;
        assert!(render(&app, 100, 24).contains("Free music: songs under open licenses"));
        app.on_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        let screen = render(&app, 100, 24);
        assert!(screen.contains("none; Mint plays your own music") && screen.contains("with the plugin"), "{screen}");
        assert!(!app.wizard.unwrap().starter);
    }

    #[test]
    fn the_wizard_asks_about_stem_and_goes_on_without() {
        let mut app = test_app();
        let mut draft = Settings::default();
        draft.server.domain = "music.example.org".into();
        app.wizard = Some(Wizard { step: WizardStep::Stem, draft, domain_mode: true, input: String::new(), error: None, starter: true, stem: String::new() });
        assert!(render(&app, 100, 24).contains("Do you use Stem, a server of your own"));
        let press = |app: &mut App, key| app.on_key(KeyEvent::new(key, KeyModifiers::NONE));
        press(&mut app, KeyCode::Enter);
        assert!(render(&app, 100, 24).contains("Stem       without"));
        press(&mut app, KeyCode::Esc);
        "http://stem.example.org".chars().for_each(|c| press(&mut app, KeyCode::Char(c)));
        press(&mut app, KeyCode::Enter);
        assert!(render(&app, 100, 24).contains("needs https://"));
        app.wizard.as_mut().unwrap().stem = "stem.example.org".into();
        press(&mut app, KeyCode::Enter);
        assert!(render(&app, 100, 24).contains("First comes a code"));
    }

    #[test]
    fn dashboard_shows_services_urls_and_account() {
        let app = test_app();
        let screen = render(&app, 80, 24);
        assert!(screen.contains("1/3 up"), "{screen}");
        assert!(screen.contains("postgres") && screen.contains("● up"));
        assert!(screen.contains("○ down"));
        assert!(screen.contains("http://192.168.1.9:8088"));
        assert!(screen.contains("GitHub: octo"));
        assert!(screen.contains("release abcdef1"));
        assert!(!screen.contains("login needed"));
    }

    #[test]
    fn updates_screen_lists_commits_and_banner_for_expired_login() {
        let mut app = test_app();
        app.tab = Tab::Updates;
        app.update = Some(UpdateInfo {
            reference: "dev".into(),
            current: Some("abcdef1234567".into()),
            target: "1234567abcdef".into(),
            commits: vec!["1234567 Add lyrics".into(), "89abcde Fix queue".into()],
            count: 2,
            available: true,
            checked_at: crate::builder::now(),
            ..Default::default()
        });
        let screen = render(&app, 80, 24);
        assert!(
            screen.contains("Update available: abcdef1..1234567, 2 commits"),
            "{screen}"
        );
        assert!(screen.contains("• 1234567 Add lyrics"));
        assert!(screen.contains("update available"));

        app.auth = Some(AuthState::Invalid("token expired".into()));
        app.repo = Some(RepoAccess::AuthNeeded("o/r is private".into()));
        let screen = render(&app, 80, 24);
        assert!(screen.contains("GitHub login needed — press L"), "{screen}");
    }

    #[test]
    fn small_terminal_message() {
        let app = test_app();
        let screen = render(&app, 60, 20);
        assert!(screen.contains("Terminal too small"));
    }

    #[test]
    fn quit_is_refused_while_an_update_runs() {
        use crate::tui::app::Job;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = test_app();
        app.job = Some(Job {
            title: "Update".into(),
            lines: Vec::new(),
            running: true,
            result: None,
            started: std::time::Instant::now(),
        });
        app.on_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        app.on_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(!app.may_exit());
        assert!(app.confirm.is_none());
        assert!(app.message.as_ref().unwrap().0.contains("Update"));
        app.job.as_mut().unwrap().running = false;
        app.on_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(app.may_exit());
    }

    #[test]
    fn disconnected_terminal_still_waits_for_the_running_job() {
        use crate::tui::app::Job;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        struct Hangup;
        impl std::io::Write for Hangup {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from_raw_os_error(libc::EIO))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::from_raw_os_error(libc::EIO))
            }
        }
        let mut app = test_app();
        app.job = Some(Job {
            title: "Update".into(),
            lines: Vec::new(),
            running: true,
            result: None,
            started: std::time::Instant::now(),
        });
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        app.set_worker(std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        }));
        app.wait_for_job(&mut Hangup);
        assert!(
            done.load(Ordering::SeqCst),
            "returned before the update finished"
        );
    }

    #[test]
    fn accounts_offers_the_sign_in_of_a_plugin_that_is_there() {
        let root = std::env::temp_dir().join(format!("mint-tui-account-{}", std::process::id()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/mint.toml"), "").unwrap();
        let mut app = App::new(Home { root: root.clone() });
        app.tab = Tab::Account;
        assert!(!render(&app, 130, 40).contains("sign-in"));

        let plugins = root.join("releases/one/plugins");
        crate::plugins::tests::write(&plugins, "demo", "");
        crate::paths::switch_symlink(&root.join("current"), std::path::Path::new("releases/one")).unwrap();
        let text = render(&app, 130, 45);
        assert!(text.contains("Demo account           not signed in (optional)") && !text.contains("choose plugin"), "{text}");
        assert!(text.contains(" y  Demo sign-in") && text.contains(" u  Demo sign-out"), "{text}");
        assert!(text.contains("Demo can use an account of yours. Better take one you can spare."), "{text}");

        // Each with its own words, and the keys are for the one that is selected.
        crate::plugins::tests::write(&plugins, "other", "");
        let file = plugins.join("other/plugin.json");
        let other = std::fs::read_to_string(&file).unwrap().replace(r#""name":"Demo""#, r#""name":"Other""#);
        std::fs::write(&file, other.replace("Demo account\"", "Other account\",\"about\":\"Brings your own songs.\"")).unwrap();
        std::fs::write(root.join("config/other-account"), "key").unwrap();
        app.on_key(KeyEvent::from(KeyCode::Down));
        app.on_key(KeyEvent::from(KeyCode::Down));
        let text = render(&app, 130, 45);
        assert!(text.contains("Demo account           not signed in") && text.contains("> Other account          signed in"), "{text}");
        assert!(text.contains("Brings your own songs.") && text.contains(" y  Other sign-in"), "{text}");
        app.on_key(KeyEvent::from(KeyCode::Char('u')));
        assert_eq!(app.suspend, Some(crate::tui::app::Suspend::PluginAccount("other".into(), "logout")));
        std::fs::remove_dir_all(root).unwrap();
    }
}
