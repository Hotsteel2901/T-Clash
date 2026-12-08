// SPDX-License-Identifier: AGPL-3.0-or-later

mod style;
mod view;

use crate::{
    app::{Action, App, Dialog, Input, Page, Panel},
    lang::{Fault, Lang, Result},
};
use crossterm::{
    cursor::Show,
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use futures_util::StreamExt;
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Position, Rect},
};
use std::{
    io::{self, Stdout},
    time::Duration,
};
use tokio::{sync::mpsc, time};
use tui_textarea::CursorMove;

type Term = Terminal<CrosstermBackend<Stdout>>;

struct Session {
    mouse: bool,
}

impl Session {
    fn enter(mouse: bool) -> Result<(Self, Term)> {
        enable_raw_mode().map_err(Fault::io)?;
        let guard = Self { mouse };
        execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste).map_err(Fault::io)?;
        if mouse {
            execute!(io::stdout(), EnableMouseCapture).map_err(Fault::io)?;
        }
        let terminal = Terminal::new(CrosstermBackend::new(io::stdout())).map_err(Fault::io)?;
        Ok((guard, terminal))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.mouse {
            let _ = execute!(io::stdout(), DisableMouseCapture);
        }
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
        let _ = disable_raw_mode();
    }
}

#[derive(Clone, Copy)]
enum Hit {
    Action(Action),
    Row(Panel, usize),
}

#[derive(Default)]
struct Hits {
    click: Vec<(Rect, Hit)>,
    panels: Vec<(Rect, Panel)>,
    actions: Vec<Action>,
    editor: Option<Rect>,
    editor_scroll: (usize, usize),
    editor_gutter: u16,
    info_rows: usize,
}

pub async fn run(mut app: App, mouse: bool, ascii: bool, lang: &mut Lang) -> Result<()> {
    let (guard, mut terminal) = Session::enter(mouse)?;
    app.initialize();
    let result = event_loop(&mut app, &mut terminal, ascii).await;
    *lang = app.lang;
    drop(guard);
    let shutdown = app.shutdown().await;
    result.and(shutdown)
}

struct Feed {
    queue: mpsc::Receiver<crate::api::Update>,
    workers: Vec<tokio::task::JoinHandle<()>>,
}

impl Feed {
    fn new(app: &mut App) -> Self {
        let (sender, queue) = mpsc::channel(512);
        let workers = if app.demo {
            Vec::new()
        } else {
            app.api.workers(sender.clone())
        };
        app.updates = Some(sender);
        Self { queue, workers }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        for worker in &self.workers {
            worker.abort();
        }
    }
}

async fn event_loop(app: &mut App, terminal: &mut Term, ascii: bool) -> Result<()> {
    let mut feed = Feed::new(app);
    let mut events = EventStream::new();
    let mut ticker = time::interval(Duration::from_millis(50));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut hits = Hits::default();
    let mut dirty = true;
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(Fault::io)?;
    #[cfg(unix)]
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        .map_err(Fault::io)?;
    let stop = async {
        #[cfg(unix)]
        tokio::select! {
            _ = terminate.recv() => {},
            _ = hangup.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    };
    tokio::pin!(stop);
    while !app.quit {
        tokio::select! {
            _ = &mut stop => break,
            event = events.next() => {
                let Some(event) = event else { break; };
                let event = event.map_err(Fault::io)?;
                dirty |= handle(app, &hits, event);
                // Rebuild regions immediately after an input. A second click can target the new page.
                if dirty && !app.quit {
                    terminal.draw(|frame| { hits = view::render(frame, app, ascii); }).map_err(Fault::io)?;
                    dirty = false;
                }
            }
            Some(update) = feed.queue.recv() => {
                app.update(update);
                dirty = true;
            }
            _ = ticker.tick() => {
                dirty |= app.tick();
                if std::mem::take(&mut app.reconnect_requested) {
                    feed = Feed::new(app);
                }
                if dirty {
                    terminal.draw(|frame| { hits = view::render(frame, app, ascii); }).map_err(Fault::io)?;
                    dirty = false;
                }
            }
        }
    }
    Ok(())
}

fn handle(app: &mut App, hits: &Hits, event: Event) -> bool {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => {
            if app.dialog.is_some() {
                dialog_key(app, hits, key);
            } else {
                keyboard(app, hits, key);
            }
            true
        }
        Event::Mouse(event)
            if !matches!(
                event.kind,
                MouseEventKind::Moved | MouseEventKind::Up(_) | MouseEventKind::Drag(_)
            ) =>
        {
            mouse(app, hits, event);
            true
        }
        Event::Paste(text) => {
            if let Some(dialog) = &mut app.dialog {
                let text = text
                    .chars()
                    .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                    .collect::<String>();
                match dialog {
                    Dialog::Input { kind, field, error } => {
                        let limit = if *kind == Input::Import {
                            crate::model::MAX_PROFILE
                        } else {
                            8192
                        };
                        if text.len() > limit {
                            *error = Some(Fault::new(
                                "粘贴的内容过长，请从文件导入",
                                "Paste is too long. Import it from a file",
                            ));
                        } else {
                            field.insert_str(text.replace(['\n', '\t'], " "));
                            *error = None;
                        }
                    }
                    Dialog::Editor {
                        find: Some(field),
                        error,
                        ..
                    } => {
                        if text.len() <= 8192 {
                            field.insert_str(text.replace(['\n', '\t'], " "));
                            *error = None;
                        }
                    }
                    Dialog::Editor { field, error, .. } => {
                        if text.len() <= crate::model::MAX_PROFILE {
                            field.insert_str(text);
                            *error = None;
                        } else {
                            *error = Some(Fault::new(
                                "粘贴内容超过配置大小限制",
                                "Paste exceeds the profile size limit",
                            ));
                        }
                    }
                    _ => {}
                }
            }
            true
        }
        Event::Resize(_, _) => true,
        _ => false,
    }
}

fn mouse(app: &mut App, hits: &Hits, event: MouseEvent) {
    let point = Position::new(event.column, event.row);
    match event.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some((_, hit)) = hits
                .click
                .iter()
                .rev()
                .find(|(area, _)| area.contains(point))
            {
                match *hit {
                    Hit::Action(action) => app.dispatch(action),
                    Hit::Row(panel, index) => app.select_row(panel, index),
                }
            } else if let Some(area) = hits.editor.filter(|area| area.contains(point))
                && let Some(Dialog::Editor {
                    field, find: None, ..
                }) = &mut app.dialog
            {
                let row = (hits.editor_scroll.0 + usize::from(point.y.saturating_sub(area.y)))
                    .min(field.lines().len().saturating_sub(1));
                let visual_col = hits.editor_scroll.1
                    + usize::from(point.x.saturating_sub(area.x + hits.editor_gutter));
                use unicode_width::UnicodeWidthChar;
                let mut width = 0;
                let col = field.lines()[row]
                    .chars()
                    .take_while(|ch| {
                        width += ch.width().unwrap_or(0);
                        width <= visual_col
                    })
                    .count();
                field.move_cursor(CursorMove::Jump(
                    u16::try_from(row).unwrap_or(u16::MAX),
                    u16::try_from(col).unwrap_or(u16::MAX),
                ));
            }
        }
        MouseEventKind::ScrollDown
        | MouseEventKind::ScrollUp
        | MouseEventKind::ScrollLeft
        | MouseEventKind::ScrollRight => {
            let direction = if matches!(
                event.kind,
                MouseEventKind::ScrollDown | MouseEventKind::ScrollRight
            ) {
                3
            } else {
                -3
            };
            if let Some(dialog) = &mut app.dialog {
                match dialog {
                    Dialog::Editor {
                        field, find: None, ..
                    } => {
                        field.input(event);
                    }
                    Dialog::Info { scroll, .. } => {
                        *scroll = scroll.saturating_add_signed(direction).min(hits.info_rows)
                    }
                    _ => {}
                }
            } else if let Some((_, panel)) = hits
                .panels
                .iter()
                .rev()
                .find(|(area, _)| area.contains(point))
            {
                move_row(app, *panel, direction);
            }
        }
        _ => {}
    }
}

fn move_row(app: &mut App, panel: Panel, delta: isize) {
    let index = app
        .cursor(panel)
        .map_or(0, |cursor| cursor.index)
        .saturating_add_signed(delta);
    app.select_row(panel, index);
}

fn keyboard(app: &mut App, hits: &Hits, key: KeyEvent) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        if key.code == KeyCode::Char('c') {
            app.dispatch(Action::Quit);
        }
        return;
    }
    let focus = app.focus;
    let action = match key.code {
        KeyCode::Tab | KeyCode::BackTab => {
            let order: Vec<_> = hits.panels.iter().map(|(_, panel)| *panel).collect();
            if !order.is_empty() {
                let current = order.iter().position(|panel| *panel == focus).unwrap_or(0);
                let step = if key.code == KeyCode::BackTab
                    || key.modifiers.contains(KeyModifiers::SHIFT)
                {
                    order.len() - 1
                } else {
                    1
                };
                app.focus = order[(current + step) % order.len()];
            }
            None
        }
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::PageUp
        | KeyCode::PageDown
        | KeyCode::Home
        | KeyCode::End
        | KeyCode::Left
        | KeyCode::Right => {
            if app.page == Page::Proxies
                && focus != Panel::Controls
                && matches!(key.code, KeyCode::Left | KeyCode::Right)
            {
                app.focus = if key.code == KeyCode::Left || app.fold_groups {
                    Panel::Groups
                } else {
                    Panel::Nodes
                };
                return;
            }
            let rows = app.cursor(focus).map_or(1, |cursor| cursor.visible) as isize;
            match key.code {
                KeyCode::Up | KeyCode::Left => move_row(app, focus, -1),
                KeyCode::Down | KeyCode::Right => move_row(app, focus, 1),
                KeyCode::PageUp => move_row(app, focus, -rows),
                KeyCode::PageDown => move_row(app, focus, rows),
                KeyCode::Home => app.select_row(focus, 0),
                KeyCode::End => app.select_row(focus, usize::MAX),
                _ => {}
            }
            None
        }
        KeyCode::Enter => match focus {
            Panel::Controls => app
                .cursor(Panel::Controls)
                .and_then(|cursor| hits.actions.get(cursor.index))
                .copied(),
            Panel::Groups => {
                if app.fold_groups {
                    app.dispatch(Action::FoldGroups);
                }
                app.focus = Panel::Nodes;
                None
            }
            Panel::Nodes => Some(Action::SetNode),
            Panel::Requests | Panel::ToolRows => Some(Action::Detail),
            Panel::Profiles => Some(Action::Apply),
            Panel::ToolMenu => {
                app.focus = Panel::ToolRows;
                None
            }
            Panel::Settings => app.selected(Panel::Settings).and_then(view::setting_action),
        },
        KeyCode::Char('1'..='6') => {
            if let KeyCode::Char(ch) = key.code {
                Some(Action::Page(Page::ALL[(ch as u8 - b'1') as usize]))
            } else {
                None
            }
        }
        KeyCode::Char('q') => Some(Action::Quit),
        KeyCode::Char('l') => Some(Action::Language),
        KeyCode::Char('?') | KeyCode::F(1) => Some(Action::Help),
        KeyCode::Char('/') if app.page != Page::Overview && app.page != Page::Settings => {
            Some(Action::Open(Input::Search))
        }
        KeyCode::Char(ch) => shortcut(app, ch),
        _ => None,
    };
    if let Some(action) = action {
        app.dispatch(action);
    }
}

fn shortcut(app: &App, ch: char) -> Option<Action> {
    use crate::app::Page;
    use Action::*;
    use Input::*;
    Some(match (app.page, ch) {
        (Page::Overview, 'r') => Mode(crate::model::Mode::Rule),
        (Page::Overview, 'g') => Mode(crate::model::Mode::Global),
        (Page::Overview, 'd') => Mode(crate::model::Mode::Direct),
        (Page::Overview, 't') => Tun,
        (Page::Overview, 's') => SystemProxy,
        (Page::Overview, 'c') => Core,
        (Page::Overview, 'R') => Restart,
        (Page::Overview, 'b') => Lan,
        (Page::Proxies, 't') => TestNode,
        (Page::Proxies, 'T') => TestGroup,
        (Page::Proxies, 'h') => HideTimeout,
        (Page::Proxies, 'f') => FoldGroups,
        (Page::Proxies, 's') => Sort,
        (Page::Proxies, '*') => Favorite,
        (Page::Proxies, 'F') => FavoritesOnly,
        (Page::Proxies, 'A') => AutoSelect,
        (Page::Requests, 'f') => CycleFilter,
        (Page::Requests, 's') => SortRequests,
        (Page::Requests, 'E') => Open(ExportRequests),
        (Page::Requests, 'x') => CloseRequest,
        (Page::Requests, 'X') => CloseAll,
        (Page::Requests, 'p') => PauseRequests,
        (Page::Requests, 'a') => Open(AppFilter),
        (Page::Requests, 'e') => Open(ExitFilter),
        (Page::Requests, 'r') => Open(RuleFilter),
        (Page::Requests, 'n') => Open(ProtocolFilter),
        (Page::Requests, 'C') => ClearFilters,
        (Page::Profiles, 'i') => Open(Import),
        (Page::Profiles, 'n') => Open(NewName),
        (Page::Profiles, 'a') => Apply,
        (Page::Profiles, 'e') => Edit,
        (Page::Profiles, 'm') => Open(Rename),
        (Page::Profiles, 'b') => Open(Source),
        (Page::Profiles, 'u') => Sync,
        (Page::Profiles, 'U') => SyncAll,
        (Page::Profiles, 'O') => ProfileOverride,
        (Page::Profiles, 'R') => ProfileRules,
        (Page::Profiles, 'P') => PreviewProfile,
        (Page::Profiles, 'V') => ValidateProfile,
        (Page::Profiles, 'E') => Open(ExportProfile),
        (Page::Profiles, 'd') => Delete,
        (Page::Profiles, 'o') => Override,
        (Page::Profiles, 'v') => Detail,
        (Page::Tools, '[' | ']') => {
            let index = crate::app::Tool::ALL
                .iter()
                .position(|item| *item == app.tool)
                .unwrap_or(0);
            let step = if ch == '[' {
                crate::app::Tool::ALL.len() - 1
            } else {
                1
            };
            Tool(crate::app::Tool::ALL[(index + step) % crate::app::Tool::ALL.len()])
        }
        (Page::Tools, 'v') => Detail,
        (Page::Tools, 'f') if app.tool == crate::app::Tool::Logs => LogFilter,
        (Page::Tools, 'L') if app.tool == crate::app::Tool::Logs => Open(LogLevel),
        (Page::Tools, 'n') if app.tool == crate::app::Tool::Dns => Open(Dns),
        (Page::Tools, 'C') if app.tool == crate::app::Tool::Dns => FlushCache(false),
        (Page::Tools, 'F') if app.tool == crate::app::Tool::Dns => FlushCache(true),
        (Page::Tools, 'x') if app.tool == crate::app::Tool::Rules => ToggleRule,
        (Page::Tools, 'n') if app.tool == crate::app::Tool::Controllers => Open(NewController),
        (Page::Tools, 'e') if app.tool == crate::app::Tool::Controllers => Open(EditController),
        (Page::Tools, 'c') if app.tool == crate::app::Tool::Controllers => ConnectController,
        (Page::Tools, 'd') if app.tool == crate::app::Tool::Controllers => DeleteController,
        (Page::Tools, 'u') if app.tool == crate::app::Tool::Providers => ProviderRefresh,
        (Page::Tools, 't') if app.tool == crate::app::Tool::Providers => ProviderTest,
        (Page::Tools, 'u') if app.tool == crate::app::Tool::Geo => GeoUpdate,
        (Page::Tools, 'p') if app.tool == crate::app::Tool::Probe => Probe,
        (Page::Tools, 'i') if app.tool == crate::app::Tool::Probe => PublicIp,
        _ => return None,
    })
}

fn dialog_key(app: &mut App, hits: &Hits, key: KeyEvent) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl && key.code == KeyCode::Char('c') && !matches!(app.dialog, Some(Dialog::Editor { .. }))
    {
        app.dispatch(Action::Quit);
        return;
    }
    match (&mut app.dialog, key.code) {
        (_, KeyCode::Esc) => app.dispatch(Action::Cancel),
        (Some(Dialog::Info { scroll, .. }), code) => match code {
            KeyCode::Down => *scroll = (*scroll + 1).min(hits.info_rows),
            KeyCode::Up => *scroll = scroll.saturating_sub(1),
            KeyCode::PageDown => *scroll = (*scroll + 8).min(hits.info_rows),
            KeyCode::PageUp => *scroll = scroll.saturating_sub(8),
            KeyCode::Home => *scroll = 0,
            KeyCode::End => *scroll = hits.info_rows,
            KeyCode::Enter | KeyCode::Char('q') => app.dispatch(Action::Cancel),
            _ => {}
        },
        (Some(Dialog::Confirm { .. }), KeyCode::Enter | KeyCode::Char('y')) => {
            app.dispatch(Action::Confirm)
        }
        (Some(Dialog::Confirm { .. }), KeyCode::Char('n')) => app.dispatch(Action::Cancel),
        (Some(Dialog::Input { .. } | Dialog::Editor { find: Some(_), .. }), KeyCode::Enter) => {
            app.dispatch(Action::Confirm)
        }
        (Some(Dialog::Editor { .. }), KeyCode::Char('s')) if ctrl => {
            app.dispatch(Action::SaveEditor)
        }
        (Some(Dialog::Editor { .. }), KeyCode::Char('f')) if ctrl => {
            app.dispatch(Action::FindEditor)
        }
        (Some(Dialog::Editor { .. }), KeyCode::F(3)) => {
            app.dispatch(if key.modifiers.contains(KeyModifiers::SHIFT) {
                Action::PreviousMatch
            } else {
                Action::NextMatch
            });
        }
        (
            Some(
                Dialog::Input { field, error, .. }
                | Dialog::Editor {
                    find: Some(field),
                    error,
                    ..
                },
            ),
            code,
        ) => {
            if ctrl && code == KeyCode::Char('a') {
                field.select_all();
            } else if !matches!(
                code,
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('\n' | '\r')
            ) && field.input(key)
            {
                *error = None;
            }
        }
        (Some(Dialog::Editor { field, error, .. }), _) => {
            if field.input(key) {
                *error = None;
            }
        }
        _ => {}
    }
}
