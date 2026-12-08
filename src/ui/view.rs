// SPDX-License-Identifier: AGPL-3.0-or-later

use super::{
    Hit, Hits,
    style::{Palette, fit, pad, width},
};
use crate::{
    api::Latency,
    app::{
        Action, App, Dialog, EditKind, Input, LOG_LEVELS, Page, Panel, RequestFilter, Tool,
        dns_log, includes, log_name,
    },
    lang::{Lang, clean},
    model::{Mode, Source, clock, epoch, size},
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols::bar,
    text::{Line, Span, Text},
    widgets::{Clear, Paragraph, Sparkline, Wrap},
};
use std::path::Path;

#[derive(Clone)]
struct Button {
    label: String,
    action: Action,
    active: bool,
}

impl Button {
    fn new(label: impl Into<String>, action: Action) -> Self {
        Self {
            label: label.into(),
            action,
            active: false,
        }
    }

    fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

struct Row {
    key: String,
    cells: Vec<String>,
    tone: Option<Color>,
}

impl Row {
    fn new(key: impl Into<String>, cells: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            key: key.into(),
            cells: cells.into_iter().map(Into::into).collect(),
            tone: None,
        }
    }

    fn tone(mut self, tone: Color) -> Self {
        self.tone = Some(tone);
        self
    }
}

type Column<'a> = (&'a str, u16);

struct Scene<'a, 'b> {
    frame: &'a mut Frame<'b>,
    app: &'a mut App,
    palette: Palette,
    hits: Hits,
}

pub fn render(frame: &mut Frame<'_>, app: &mut App, ascii: bool) -> Hits {
    let palette = Palette::new(app.store.data.preferences.theme, ascii);
    let mut scene = Scene {
        frame,
        app,
        palette,
        hits: Hits::default(),
    };
    scene.render();
    scene.hits
}

fn inset(area: Rect, x: u16, y: u16) -> Rect {
    Rect::new(
        area.x.saturating_add(x),
        area.y.saturating_add(y),
        area.width.saturating_sub(2 * x),
        area.height.saturating_sub(2 * y),
    )
}

fn row_rect(area: Rect, row: u16) -> Rect {
    Rect::new(
        area.x,
        area.y.saturating_add(row),
        area.width,
        u16::from(row < area.height),
    )
}

fn after(area: Rect, rows: u16) -> Rect {
    Rect::new(
        area.x,
        area.y.saturating_add(rows),
        area.width,
        area.height.saturating_sub(rows),
    )
}

fn part(area: Rect, offset: u16, width: u16) -> Rect {
    Rect::new(
        area.x.saturating_add(offset),
        area.y,
        width.min(area.width.saturating_sub(offset)),
        area.height,
    )
}

fn split(
    area: Rect,
    direction: Direction,
    amounts: impl IntoIterator<Item = Constraint>,
) -> std::rc::Rc<[Rect]> {
    Layout::new(direction, amounts).split(area)
}

impl Scene<'_, '_> {
    fn render(&mut self) {
        let area = self.frame.area();
        let l = self.app.lang;
        let p = self.palette;
        self.frame
            .buffer_mut()
            .set_style(area, p.normal().bg(p.base));
        if area.width < 26 || area.height < 9 {
            self.line(
                area,
                l.pick("请放大终端窗口", "Expand the terminal"),
                p.normal(),
            );
            return;
        }
        let wide = area.width >= 100;
        let header_rows = if area.height >= 20 { 3 } else { 1 };
        let header = Rect::new(area.x, area.y, area.width, header_rows);
        let footer = Rect::new(area.x, area.bottom().saturating_sub(2), area.width, 2);
        let body = Rect::new(
            area.x,
            area.y + header_rows,
            area.width,
            area.height.saturating_sub(header_rows + 2),
        );

        self.header(header);
        let content = if wide {
            let pieces = split(
                body,
                Direction::Horizontal,
                [
                    Constraint::Length(22),
                    Constraint::Length(1),
                    Constraint::Min(1),
                ],
            );
            self.navigation(pieces[0], true);
            pieces[2]
        } else {
            self.navigation(row_rect(body, 0), false);
            after(body, 1)
        };
        let content = inset(content, u16::from(content.width >= 60), 0);
        let content = self.heading(content);
        match self.app.page {
            Page::Overview => self.overview(content),
            Page::Proxies => self.proxies(content),
            Page::Requests => self.requests(content),
            Page::Profiles => self.profiles(content),
            Page::Tools => self.tools(content),
            Page::Settings => self.settings(content),
        }
        self.footer(footer);
        if self.app.dialog.is_some() {
            self.hits = Hits::default();
            self.dialog(area);
        }
    }

    fn line(&mut self, area: Rect, text: impl AsRef<str>, style: Style) {
        if area.is_empty() {
            return;
        }
        let text = fit(text.as_ref(), area.width, self.palette.ascii);
        self.frame
            .render_widget(Paragraph::new(Line::styled(text, style)), area);
    }

    fn header(&mut self, area: Rect) {
        let p = self.palette;
        let l = self.app.lang;
        self.frame
            .buffer_mut()
            .set_style(area, p.normal().bg(p.panel));
        let middle = row_rect(area, area.height / 2);
        let brand = Line::from(vec![
            Span::styled(
                " T",
                Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled("Clash ", p.normal().add_modifier(Modifier::BOLD)),
        ]);
        self.frame
            .render_widget(Paragraph::new(brand), part(middle, 0, 9));
        let change_language = l.pick(" English ", if p.ascii { " ZH " } else { " 中文 " });
        let lang_width = width(change_language) as u16;
        let toggle = part(
            middle,
            middle.width.saturating_sub(lang_width + 1),
            lang_width,
        );
        self.line(toggle, change_language, p.highlight());
        self.hits
            .click
            .push((toggle, Hit::Action(Action::Language)));

        let (status, tone) = if self.app.demo {
            (l.pick("演示", "DEMO"), p.warning)
        } else if self.app.live {
            (l.pick("内核已连接", "CONNECTED"), p.accent)
        } else if self
            .app
            .managed
            .as_ref()
            .is_some_and(crate::core::Managed::running)
        {
            (l.pick("等待内核", "CONNECTING"), p.warning)
        } else {
            (l.pick("内核离线", "OFFLINE"), p.danger)
        };
        let spacing = if p.ascii { "* " } else { "● " };
        let mut text = format!("{spacing}{status}");
        if middle.width >= 56 && !self.app.version.is_empty() {
            text.push_str(&format!("   mihomo {}", self.app.version));
        }
        self.line(
            part(middle, 11, middle.width.saturating_sub(lang_width + 14)),
            text,
            Style::default().fg(tone),
        );
    }

    fn navigation(&mut self, area: Rect, wide: bool) {
        let l = self.app.lang;
        let p = self.palette;
        if wide {
            self.frame.render_widget(p.block(false), area);
        }
        let cell_width = area.width / 6;
        for (index, page) in Page::ALL.into_iter().enumerate() {
            let target = if wide {
                row_rect(
                    inset(area, 1, 1),
                    index as u16 + u16::from(area.height >= 12),
                )
            } else {
                let start = index as u16 * cell_width;
                part(
                    area,
                    start,
                    if index == 5 {
                        area.width - start
                    } else {
                        cell_width
                    },
                )
            };
            if target.is_empty() {
                continue;
            }
            let label = if wide {
                format!(" {}  {}", index + 1, page.name(l))
            } else if width(page.name(l)) < target.width as usize {
                format!(" {}", page.name(l))
            } else {
                format!(" {} {}", index + 1, page.name(l))
            };
            let style = if self.app.page == page {
                p.highlight().fg(p.accent)
            } else {
                p.quiet().bg(p.panel)
            };
            self.line(target, pad(&label, target.width, p.ascii), style);
            self.hits
                .click
                .push((target, Hit::Action(Action::Page(page))));
        }
        if wide && area.height >= 13 {
            let local = if self.app.managed.is_some() {
                l.pick("托管内核", "Managed core")
            } else {
                l.pick("外部控制器", "External core")
            };
            let inner = inset(area, 2, 1);
            self.line(
                row_rect(inner, inner.height.saturating_sub(3)),
                local,
                p.quiet(),
            );
            let address = self.app.api.address();
            let host = address.host_str().unwrap_or("—");
            let port = address
                .port_or_known_default()
                .map(|port| format!(":{port}"))
                .unwrap_or_default();
            self.line(
                row_rect(inner, inner.height.saturating_sub(2)),
                format!("{host}{port}"),
                p.normal(),
            );
        }
    }

    fn heading(&mut self, area: Rect) -> Rect {
        let l = self.app.lang;
        let p = self.palette;
        let title = self.app.page.name(l);
        self.line(
            row_rect(area, 0),
            title,
            p.normal().add_modifier(Modifier::BOLD),
        );
        let query = self.app.query();
        if !query.is_empty() && area.width >= 45 {
            let offset = width(title) as u16 + 3;
            self.line(
                part(row_rect(area, 0), offset, area.width.saturating_sub(offset)),
                format!("{}  {query}", l.pick("搜索", "Search")),
                p.quiet(),
            );
        }
        after(area, if area.height >= 16 { 2 } else { 1 })
    }

    fn footer(&mut self, area: Rect) {
        let l = self.app.lang;
        let p = self.palette;
        let info = if self.app.busy {
            (l.pick("正在处理…", "Working…").to_owned(), p.secondary)
        } else if let Some(error) = self.app.error.as_ref() {
            (error.display(l), p.danger)
        } else if let Some((zh, en)) = self.app.notice {
            (l.pick(zh, en).to_owned(), p.accent)
        } else if !self.app.live {
            self.app.connection_error.as_ref().map_or_else(
                || {
                    (
                        l.pick("等待 mihomo 控制器", "Waiting for the mihomo controller")
                            .into(),
                        p.muted,
                    )
                },
                |error| (error.display(l), p.warning),
            )
        } else {
            (String::new(), p.muted)
        };
        self.line(
            row_rect(area, 0),
            format!(" {}", info.0),
            Style::default().fg(info.1),
        );
        let menu = row_rect(area, 1);
        self.frame
            .buffer_mut()
            .set_style(menu, p.normal().bg(p.panel));
        let quit = if area.width >= 58 {
            l.pick(" q 退出 ", " q Quit ")
        } else {
            " q "
        };
        let help = if area.width >= 58 {
            l.pick(" ? 帮助 ", " ? Help ")
        } else {
            " ? "
        };
        let right = (width(quit) + width(help)) as u16;
        let quit_rect = part(
            menu,
            menu.width.saturating_sub(width(quit) as u16),
            width(quit) as u16,
        );
        let help_rect = part(menu, menu.width.saturating_sub(right), width(help) as u16);
        self.line(quit_rect, quit, p.quiet());
        self.line(help_rect, help, p.highlight());
        self.hits.click.push((quit_rect, Hit::Action(Action::Quit)));
        self.hits.click.push((help_rect, Hit::Action(Action::Help)));
        let shortcuts = if area.width >= 80 {
            l.pick(
                " 1–6 页面    Tab 焦点    Enter 执行    / 搜索    l 中英切换",
                " 1–6 Page    Tab Focus    Enter Act    / Search    l Language",
            )
        } else {
            l.pick(
                " Tab 焦点  Enter 执行  / 搜索",
                " Tab Focus   Enter Act   / Search",
            )
        };
        self.line(
            part(menu, 0, menu.width.saturating_sub(right + 1)),
            shortcuts,
            p.quiet(),
        );
    }

    fn toolbar(&mut self, area: Rect, buttons: &[Button]) -> Rect {
        if buttons.is_empty() || area.is_empty() {
            return area;
        }
        let p = self.palette;
        let height = if area.height >= 15 {
            3
        } else if area.height >= 6 {
            2
        } else {
            1
        };
        let arrange = |width: u16| {
            let mut regions = Vec::with_capacity(buttons.len());
            let mut row = 0_u16;
            let mut position = 0_u16;
            for button in buttons {
                let length = (self::width(&button.label) as u16)
                    .saturating_add(4)
                    .min(width);
                if position != 0 && position.saturating_add(length) > width {
                    position = 0;
                    row += 1;
                }
                regions.push((position, row, length));
                position = position.saturating_add(length + 1);
            }
            (regions, row + 1)
        };
        let (mut regions, mut row_count) = arrange(area.width);
        let paged = row_count > height && area.width >= 12;
        if paged {
            (regions, row_count) = arrange(area.width - 4);
        }
        let used = row_count.min(height);
        let cursor = self.app.cursors.entry(Panel::Controls).or_default();
        cursor.fit(
            buttons
                .iter()
                .map(|button| format!("{:?}", button.action))
                .collect(),
            1,
        );
        let focus = self.app.focus == Panel::Controls;
        let first_row = (regions[cursor.index].1 / height) * height;
        let next = paged.then(|| {
            regions
                .iter()
                .position(|(_, row, _)| *row >= first_row + used)
                .unwrap_or(0)
        });
        let region = Rect::new(area.x, area.y, area.width, used);
        self.hits.panels.push((region, Panel::Controls));
        self.hits.actions = buttons.iter().map(|button| button.action).collect();
        for (index, ((x, y, length), button)) in regions.into_iter().zip(buttons).enumerate() {
            if y < first_row || y >= first_row + used {
                continue;
            }
            let rect = part(row_rect(region, y - first_row), x, length);
            let style = if (focus && index == cursor.index) || button.active {
                p.highlight().fg(p.accent)
            } else {
                p.normal().bg(p.panel)
            };
            let chosen = if button.active {
                if p.ascii { "*" } else { "•" }
            } else {
                " "
            };
            let text = format!(" {chosen}{} ", button.label);
            let label = pad(&text, rect.width, p.ascii);
            self.frame
                .render_widget(Paragraph::new(Line::styled(label, style)), rect);
            self.hits.click.push((rect, Hit::Action(button.action)));
        }
        if let Some(next) = next {
            let rect = part(row_rect(region, used - 1), area.width - 4, 4);
            self.line(rect, if p.ascii { " >> " } else { "  » " }, p.highlight());
            self.hits
                .click
                .push((rect, Hit::Row(Panel::Controls, next)));
        }
        after(area, used)
    }

    fn table(
        &mut self,
        area: Rect,
        title: impl AsRef<str>,
        panel: Panel,
        columns: &[Column<'_>],
        rows: Vec<Row>,
        empty: &str,
    ) {
        if area.is_empty() {
            return;
        }
        let p = self.palette;
        let focused = self.app.focus == panel;
        let mut inner = area;
        if area.width >= 5 && area.height >= 3 {
            let title = format!(
                " {} ",
                fit(title.as_ref(), area.width.saturating_sub(4), p.ascii)
            );
            let block = p.block(focused).title(Span::styled(title, p.normal()));
            inner = block.inner(area);
            self.frame.render_widget(block, area);
        }
        self.hits.panels.push((area, panel));
        let total = rows.len();
        let show_head = columns.len() > 1 && inner.height >= 3;
        let available = inner.height.saturating_sub(u16::from(show_head));
        let cursor = self.app.cursors.entry(panel).or_default();
        cursor.fit(
            rows.iter().map(|row| row.key.clone()).collect(),
            usize::from(available),
        );
        if total == 0 {
            self.line(
                row_rect(inner, u16::from(show_head)),
                format!(" {empty}"),
                p.quiet(),
            );
            return;
        }
        let offset = cursor.offset;
        let selected = cursor.index;
        let widths = column_widths(inner.width, columns);
        if show_head {
            let header = Line::from(
                widths
                    .iter()
                    .zip(columns)
                    .enumerate()
                    .map(|(index, (length, (name, _)))| {
                        let name = if index == 0 {
                            format!("  {name}")
                        } else {
                            format!(" {name}")
                        };
                        Span::styled(
                            pad(&name, *length, p.ascii),
                            p.quiet().add_modifier(Modifier::BOLD),
                        )
                    })
                    .collect::<Vec<_>>(),
            );
            self.frame
                .render_widget(Paragraph::new(header), row_rect(inner, 0));
        }
        for (row_index, row) in rows
            .into_iter()
            .enumerate()
            .skip(offset)
            .take(usize::from(available))
        {
            let target = row_rect(inner, (row_index - offset) as u16 + u16::from(show_head));
            let current = row_index == selected;
            let base = if current { p.highlight() } else { p.normal() };
            let line = Line::from(
                widths
                    .iter()
                    .enumerate()
                    .map(|(index, length)| {
                        let text = row.cells.get(index).map_or("", String::as_str);
                        let display = if index == 0 && current {
                            format!("{} {text}", if p.ascii { ">" } else { "›" })
                        } else if index == 0 {
                            format!("  {text}")
                        } else {
                            format!(" {text}")
                        };
                        let style = if index == 0 || index + 1 == widths.len() {
                            row.tone.map_or(base, |tone| base.fg(tone))
                        } else if current {
                            base
                        } else {
                            p.quiet()
                        };
                        Span::styled(pad(&display, *length, p.ascii), style)
                    })
                    .collect::<Vec<_>>(),
            );
            self.frame.render_widget(Paragraph::new(line), target);
            self.hits.click.push((target, Hit::Row(panel, row_index)));
        }
        if total > usize::from(available) && area.width >= 18 && area.height >= 3 {
            let count = format!(" {}/{} ", selected + 1, total);
            let length = width(&count) as u16;
            let right = area.width.saturating_sub(length + 2);
            self.line(
                part(row_rect(area, 0), right, length),
                count,
                p.quiet().bg(p.panel),
            );
        }
    }

    fn overview(&mut self, mut area: Rect) {
        let l = self.app.lang;
        let p = self.palette;
        let live_count = self
            .app
            .requests
            .values()
            .filter(|request| request.status() == RequestFilter::Active)
            .count();
        let active = self.app.store.data.active().map_or_else(
            || {
                if self.app.managed.is_some() {
                    l.pick("本地默认配置", "Local defaults")
                } else {
                    "—"
                }
            },
            |profile| profile.name.as_str(),
        );
        let active = clean(active);
        let traffic = &self.app.traffic;
        let dash = if p.ascii { "-" } else { "—" };
        let rate = |bytes| {
            if self.app.live {
                format!("{}/s", size(bytes))
            } else {
                dash.to_owned()
            }
        };
        let totals = [
            format!("{} {}", l.pick("累计", "Total"), size(traffic.down_total)),
            format!("{} {}", l.pick("累计", "Total"), size(traffic.up_total)),
            format!("{} {}", l.pick("内存", "Memory"), size(self.app.memory)),
        ];
        let names = [
            l.pick("下载", "DOWNLOAD"),
            l.pick("上传", "UPLOAD"),
            l.pick("活跃连接", "ACTIVE REQUESTS"),
        ];
        let values = [
            rate(traffic.down),
            rate(traffic.up),
            if self.app.live {
                live_count.to_string()
            } else {
                dash.to_owned()
            },
        ];
        if area.width >= 49 && area.height >= 6 {
            let sections = Layout::horizontal([Constraint::Fill(1); 3])
                .spacing(1)
                .split(Rect::new(area.x, area.y, area.width, 4));
            for (index, card) in sections.iter().copied().enumerate() {
                let color = [p.accent, p.secondary, p.text][index];
                let block = p
                    .block(false)
                    .title(Span::styled(format!(" {} ", names[index]), p.quiet()));
                let inside = block.inner(card);
                self.frame.render_widget(block, card);
                self.line(
                    row_rect(inside, 0),
                    format!(" {}", values[index]),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                );
                self.line(
                    row_rect(inside, 1),
                    format!(" {}", totals[index]),
                    p.quiet(),
                );
            }
            self.hits
                .click
                .push((sections[2], Hit::Action(Action::ActiveRequests)));
            area = after(area, 4);
        } else if area.height >= 5 {
            for (index, name) in names.iter().enumerate() {
                self.line(
                    row_rect(area, index as u16),
                    format!("{name}  {}", values[index]),
                    p.normal(),
                );
            }
            self.hits
                .click
                .push((row_rect(area, 2), Hit::Action(Action::ActiveRequests)));
            area = after(area, 3);
        }

        let state = |value| {
            l.pick(
                if value { "开" } else { "关" },
                if value { "On" } else { "Off" },
            )
        };
        let mut controls = Mode::ALL
            .into_iter()
            .map(|mode| {
                Button::new(mode.name(l), Action::Mode(mode))
                    .active(self.app.config.mode == Some(mode) && self.app.live)
            })
            .collect::<Vec<_>>();
        controls.extend([
            Button::new(
                format!("TUN {}", state(self.app.config.tun.enable)),
                Action::Tun,
            )
            .active(self.app.config.tun.enable),
            Button::new(
                format!("LAN {}", state(self.app.config.allow_lan)),
                Action::Lan,
            )
            .active(self.app.config.allow_lan),
            Button::new(
                if self.app.system_proxy.enabled() {
                    l.pick("关闭系统代理", "System proxy off")
                } else {
                    l.pick("系统代理", "System proxy")
                },
                Action::SystemProxy,
            )
            .active(self.app.system_proxy.enabled()),
        ]);
        if let Some(core) = &self.app.managed {
            controls.push(Button::new(
                if core.running() {
                    l.pick("停止内核", "Stop core")
                } else {
                    l.pick("启动内核", "Start core")
                },
                Action::Core,
            ));
        }
        if self
            .app
            .managed
            .as_ref()
            .is_some_and(crate::core::Managed::running)
        {
            controls.push(Button::new(
                l.pick("重启内核", "Restart core"),
                Action::Restart,
            ));
        }
        if area.height >= 8 && area.width >= 49 {
            let height = (area.height.saturating_sub(5)).clamp(4, 10);
            let charts = Layout::horizontal([Constraint::Fill(1); 2])
                .spacing(1)
                .split(Rect::new(area.x, area.y, area.width, height));
            let down = self.app.down_history.iter().copied().collect::<Vec<_>>();
            let up = self.app.up_history.iter().copied().collect::<Vec<_>>();
            self.chart(
                charts[0],
                l.pick("下载趋势", "Download history"),
                &down,
                p.accent,
            );
            self.chart(
                charts[1],
                l.pick("上传趋势", "Upload history"),
                &up,
                p.secondary,
            );
            area = after(area, height);
        }
        area = self.toolbar(area, &controls);
        if area.height >= 2 {
            let port = |port| {
                if port > 0 {
                    format!("{port}")
                } else {
                    dash.to_owned()
                }
            };
            let listeners = format!(
                "{}  {} {}   HTTP {}   SOCKS {}",
                l.pick("监听", "Listeners"),
                l.pick("混合", "Mixed"),
                port(self.app.config.mixed_port),
                port(self.app.config.port),
                port(self.app.config.socks_port)
            );
            let outbound = self
                .app
                .proxies
                .iter()
                .find(|(name, proxy)| !proxy.now.is_empty() && *name != "GLOBAL")
                .or_else(|| self.app.proxies.get_key_value("GLOBAL"))
                .map_or(dash, |(_, proxy)| proxy.now.as_str());
            let arrow = if p.ascii { ">" } else { "›" };
            let status = format!(
                "{}  {active}   {arrow}   {}  {outbound}",
                l.pick("配置", "Profile"),
                l.pick("当前出口", "Selected exit")
            );
            self.line(row_rect(area, 0), status, p.normal());
            self.line(row_rect(area, 1), listeners, p.quiet());
            if !self.app.live && area.height >= 3 {
                let hint = if self.app.managed.is_some() {
                    l.pick(
                        "内核就绪后会自动连接。",
                        "TClash connects when the core is ready.",
                    )
                } else {
                    l.pick(
                        "启动现有 mihomo，或使用 tclash --core <路径>。",
                        "Start your mihomo service or run tclash --core <path>.",
                    )
                };
                self.line(row_rect(area, 2), hint, p.quiet());
            }
        }
    }

    fn chart(&mut self, area: Rect, title: &str, values: &[u64], color: Color) {
        let p = self.palette;
        let p_l = self.app.lang;
        let values = &values[values
            .len()
            .saturating_sub(area.width.saturating_sub(2) as usize)..];
        let suffix = if values.is_empty() {
            p_l.pick("等待数据", "Waiting for data").to_owned()
        } else {
            format!("{} s", values.len())
        };
        let block = p
            .block(false)
            .title(Span::styled(format!(" {title} · {suffix} "), p.quiet()));
        let inner = block.inner(area);
        self.frame.render_widget(block, area);
        self.sparkline(inner, values, color);
    }

    fn sparkline(&mut self, area: Rect, values: &[u64], color: Color) {
        let mut sparkline = Sparkline::default()
            .data(values)
            .style(Style::default().fg(color));
        if self.palette.ascii {
            sparkline = sparkline.bar_set(bar::Set {
                full: "#",
                seven_eighths: "#",
                three_quarters: "+",
                five_eighths: "+",
                half: ":",
                three_eighths: ":",
                one_quarter: ".",
                one_eighth: ".",
                empty: " ",
            });
        }
        self.frame.render_widget(sparkline, area);
    }

    fn proxies(&mut self, area: Rect) {
        let l = self.app.lang;
        let p = self.palette;
        let favorite = self
            .app
            .group()
            .zip(self.app.selected(Panel::Nodes))
            .is_some_and(|(group, name)| self.app.is_favorite(group, name));
        let buttons = [
            Button::new(l.pick("搜索", "Search"), Action::Open(Input::Search)),
            Button::new(l.pick("切换节点", "Select"), Action::SetNode),
            Button::new(l.pick("测速", "Test"), Action::TestNode),
            Button::new(l.pick("整组测速", "Test group"), Action::TestGroup),
            Button::new(self.app.sort.name(l), Action::Sort),
            Button::new(l.pick("隐藏超时", "Hide timeouts"), Action::HideTimeout)
                .active(self.app.hide_timeout),
            Button::new(
                if self.app.fold_groups {
                    l.pick("展开节点", "Show nodes")
                } else {
                    l.pick("折叠节点", "Fold nodes")
                },
                Action::FoldGroups,
            ),
            Button::new(
                if favorite {
                    l.pick("取消收藏", "Unstar")
                } else {
                    l.pick("收藏节点", "Star node")
                },
                Action::Favorite,
            ),
            Button::new(l.pick("仅收藏", "Favorites only"), Action::FavoritesOnly)
                .active(self.app.favorites_only),
            Button::new(l.pick("恢复自动", "Reset auto"), Action::AutoSelect),
        ];
        let area = self.toolbar(area, &buttons);
        let (groups, nodes) = if self.app.fold_groups {
            (area, Rect::default())
        } else if area.width >= 53 {
            let parts = split(
                area,
                Direction::Horizontal,
                [Constraint::Percentage(34), Constraint::Percentage(66)],
            );
            (parts[0], parts[1])
        } else {
            let height = (area.height / 3).clamp(2, 6).min(area.height);
            (
                Rect::new(area.x, area.y, area.width, height),
                after(area, height),
            )
        };
        let rows = self
            .app
            .groups()
            .into_iter()
            .map(|name| {
                let proxy = &self.app.proxies[&name];
                let selected = &proxy.now;
                let label = if selected.is_empty() {
                    name.clone()
                } else {
                    format!("{}  {} {}", name, if p.ascii { ">" } else { "›" }, selected)
                };
                Row::new(name, [label])
            })
            .collect();
        self.table(
            groups,
            l.pick("策略组", "Groups"),
            Panel::Groups,
            &[("", 0)],
            rows,
            l.pick("无匹配策略组", "No groups match"),
        );
        if nodes.is_empty() {
            return;
        }
        let group = self.app.group().unwrap_or_default();
        let selected = self.app.proxies.get(group).map_or("", |proxy| &proxy.now);
        let title = self.app.proxies.get(group).map_or_else(
            || l.pick("节点", "Nodes").into(),
            |proxy| format!("{group} · {}", localized_proxy_kind(&proxy.kind, l)),
        );
        let rows = self
            .app
            .nodes()
            .into_iter()
            .map(|name| {
                let kind = self
                    .app
                    .proxies
                    .get(&name)
                    .map_or("", |proxy| localized_proxy_kind(&proxy.kind, l));
                let (delay, tone) = match self.app.latency(&name) {
                    Latency::Ms(ms) => (
                        format!("{ms} ms"),
                        if ms <= 180 { p.accent } else { p.warning },
                    ),
                    Latency::Timeout => (l.pick("超时", "Timeout").to_owned(), p.danger),
                    Latency::Unknown => (if p.ascii { "-" } else { "—" }.to_owned(), p.muted),
                };
                let current = if name == selected {
                    if p.ascii { "* " } else { "● " }
                } else {
                    "  "
                };
                let marker = if self.app.is_favorite(group, &name) {
                    "* "
                } else {
                    ""
                };
                Row::new(
                    name.clone(),
                    [format!("{current}{marker}{name}"), delay, kind.into()],
                )
                .tone(tone)
            })
            .collect::<Vec<_>>();
        let columns = [
            (l.pick("节点", "Node"), 0),
            (l.pick("延迟", "Latency"), 11),
            (l.pick("类型", "Type"), 13),
        ];
        self.table(
            nodes,
            title,
            Panel::Nodes,
            &columns,
            rows,
            l.pick("无匹配节点", "No nodes match"),
        );
    }

    fn requests(&mut self, area: Rect) {
        let l = self.app.lang;
        let p = self.palette;
        let filter = self.app.request_filter;
        let filters = &self.app.fields;
        let buttons = [
            Button::new(
                format!("{} {}", l.pick("状态", "Status"), filter.name(l)),
                Action::CycleFilter,
            ),
            Button::new(l.pick("搜索", "Search"), Action::Open(Input::Search)),
            Button::new(l.pick("应用", "App"), Action::Open(Input::AppFilter))
                .active(!filters.app.is_empty()),
            Button::new(l.pick("出口", "Exit"), Action::Open(Input::ExitFilter))
                .active(!filters.exit.is_empty()),
            Button::new(l.pick("规则", "Rule"), Action::Open(Input::RuleFilter))
                .active(!filters.rule.is_empty()),
            Button::new(
                l.pick("协议", "Protocol"),
                Action::Open(Input::ProtocolFilter),
            )
            .active(!filters.protocol.is_empty()),
            Button::new(l.pick("清除", "Clear"), Action::ClearFilters),
            Button::new(
                if self.app.frozen_requests.is_some() {
                    l.pick("继续", "Resume")
                } else {
                    l.pick("暂停", "Pause")
                },
                Action::PauseRequests,
            )
            .active(self.app.frozen_requests.is_some()),
            Button::new(l.pick("详情", "Details"), Action::Detail),
            Button::new(l.pick("关闭", "Close"), Action::CloseRequest),
            Button::new(l.pick("关闭全部", "Close all"), Action::CloseAll),
            Button::new(self.app.request_sort.name(l), Action::SortRequests),
            Button::new(
                l.pick("导出 JSON", "Export JSON"),
                Action::Open(Input::ExportRequests),
            ),
        ];
        let mut area = self.toolbar(area, &buttons);
        let all = self.app.request_list();
        let mut counts = [all.len(), 0, 0, 0];
        let mut minute_counts = [0_u64; 8];
        let minute = epoch() / 60;
        for request in all {
            let age = minute.saturating_sub(request.received / 60);
            if age < minute_counts.len() as u64 {
                let index = minute_counts.len() - 1 - age as usize;
                minute_counts[index] += 1;
            }
            counts[RequestFilter::ALL
                .iter()
                .position(|status| *status == request.status())
                .unwrap_or(0)] += 1;
        }
        if area.height >= 5 {
            let statuses = RequestFilter::ALL
                .into_iter()
                .zip(counts)
                .map(|(status, count)| format!("{} {count}", status.name(l)))
                .collect::<Vec<_>>()
                .join("   ");
            let status_row = row_rect(area, 0);
            let caption = l.pick("每分钟", "Per minute");
            let chart_width = width(caption) as u16 + 11;
            if width(&statuses) as u16 + chart_width + 2 <= status_row.width {
                let start = status_row.width - chart_width;
                let label_width = width(caption) as u16 + 2;
                let bars = part(status_row, start + label_width, minute_counts.len() as u16);
                self.line(part(status_row, 0, start), statuses, p.quiet());
                self.line(part(status_row, start, label_width), caption, p.quiet());
                self.sparkline(bars, &minute_counts, p.secondary);
            } else {
                self.line(status_row, statuses, p.quiet());
            }
            area = after(area, 1);
        }
        let rows = self
            .app
            .shown_requests()
            .into_iter()
            .map(|request| {
                let data = &request.data;
                let status = request.status();
                let color = match status {
                    RequestFilter::Active => p.accent,
                    RequestFilter::Failed => p.danger,
                    _ => p.muted,
                };
                let exit = data.chains.first().cloned().unwrap_or_default();
                let measure = match self.app.request_sort {
                    crate::app::RequestSort::Recent => {
                        size(data.download.saturating_add(data.upload))
                    }
                    crate::app::RequestSort::Download => size(data.download),
                    crate::app::RequestSort::Upload => size(data.upload),
                    crate::app::RequestSort::Rate => format!("{}/s", size(request.rate)),
                    crate::app::RequestSort::Duration => format!(
                        "{} s",
                        request
                            .ended
                            .unwrap_or_else(epoch)
                            .saturating_sub(request.received)
                    ),
                };
                Row::new(
                    data.id.clone(),
                    [
                        data.destination(),
                        status.name(l).to_owned(),
                        measure,
                        exit,
                        data.metadata.process.clone(),
                        data.metadata.network.to_uppercase(),
                    ],
                )
                .tone(color)
            })
            .collect();
        let title = if self.app.frozen_requests.is_some() {
            l.pick("已暂停的请求", "Paused requests")
        } else {
            l.pick("请求列表", "Connection activity")
        };
        self.table(
            area,
            title,
            Panel::Requests,
            &[
                (l.pick("目标", "Destination"), 0),
                (l.pick("状态", "Status"), 11),
                (
                    match self.app.request_sort {
                        crate::app::RequestSort::Recent => l.pick("用量", "Bytes"),
                        kind => kind.name(l),
                    },
                    14,
                ),
                (l.pick("出口", "Exit"), 16),
                (l.pick("应用", "Application"), 16),
                (l.pick("协议", "Protocol"), 10),
            ],
            rows,
            l.pick("暂无匹配请求", "No requests match"),
        );
    }

    fn profiles(&mut self, area: Rect) {
        let l = self.app.lang;
        let p = self.palette;
        let buttons = [
            Button::new(l.pick("导入", "Import"), Action::Open(Input::Import)),
            Button::new(l.pick("新建", "New"), Action::Open(Input::NewName)),
            Button::new(l.pick("应用", "Apply"), Action::Apply),
            Button::new(l.pick("编辑", "Edit YAML"), Action::Edit),
            Button::new(l.pick("同步", "Sync"), Action::Sync),
            Button::new(l.pick("重命名", "Rename"), Action::Open(Input::Rename)),
            Button::new(
                l.pick("订阅地址", "Subscription URL"),
                Action::Open(Input::Source),
            ),
            Button::new(l.pick("覆写", "Overrides"), Action::Override),
            Button::new(l.pick("详情", "Details"), Action::Detail),
            Button::new(l.pick("删除", "Delete"), Action::Delete),
            Button::new(l.pick("同步全部", "Sync all"), Action::SyncAll),
            Button::new(
                l.pick("单配置覆写", "Profile overlay"),
                Action::ProfileOverride,
            ),
            Button::new(l.pick("前置规则", "Prepend rules"), Action::ProfileRules),
            Button::new(l.pick("预览", "Preview"), Action::PreviewProfile),
            Button::new(l.pick("校验配置", "Validate"), Action::ValidateProfile),
            Button::new(
                l.pick("导出 YAML", "Export YAML"),
                Action::Open(Input::ExportProfile),
            ),
        ];
        let rows = self
            .app
            .profile_rows()
            .map(|profile| {
                let active = self.app.store.data.active.as_ref() == Some(&profile.id);
                let origin = match &profile.source {
                    Source::Subscription(url) => url::Url::parse(url)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_owned))
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                Row::new(
                    profile.id.clone(),
                    [
                        profile.name.clone(),
                        profile.source.name(l).to_owned(),
                        if active {
                            l.pick("已选用", "Selected")
                        } else {
                            "—"
                        }
                        .into(),
                        size(profile.yaml.len() as u64),
                        origin,
                    ],
                )
                .tone(if active { p.accent } else { p.text })
            })
            .collect();
        let area = self.toolbar(area, &buttons);
        self.table(
            area,
            l.pick("配置文件", "Profile library"),
            Panel::Profiles,
            &[
                (l.pick("名称", "Name"), 0),
                (l.pick("来源", "Source"), 14),
                (l.pick("状态", "Status"), 12),
                (l.pick("用量", "Usage"), 24),
                (l.pick("订阅主机", "Subscription host"), 22),
            ],
            rows,
            l.pick(
                "导入 YAML 或新建自定义配置",
                "Import YAML or create a custom profile",
            ),
        );
    }

    fn tools(&mut self, area: Rect) {
        let l = self.app.lang;
        let p = self.palette;
        let (menu, body) = if area.width >= 54 {
            let parts = split(
                area,
                Direction::Horizontal,
                [Constraint::Length(19), Constraint::Min(1)],
            );
            (parts[0], parts[1])
        } else {
            let height = (area.height / 3).clamp(2, 4).min(area.height);
            (
                Rect::new(area.x, area.y, area.width, height),
                after(area, height),
            )
        };
        let tool_rows = Tool::ALL
            .into_iter()
            .enumerate()
            .map(|(index, tool)| Row::new(index.to_string(), [tool.name(l)]))
            .collect();
        self.table(
            menu,
            l.pick("分类", "Categories"),
            Panel::ToolMenu,
            &[("", 0)],
            tool_rows,
            "",
        );
        let tool = self.app.tool;
        let search = self.app.query().to_lowercase();
        let mut buttons: Vec<Button> = Vec::new();
        if tool != Tool::Probe && tool != Tool::Geo {
            buttons.push(Button::new(
                l.pick("搜索", "Search"),
                Action::Open(Input::Search),
            ));
        }
        let (columns, rows, empty) = match tool {
            Tool::Logs => {
                buttons.extend([
                    Button::new(
                        log_name(LOG_LEVELS[self.app.log_filter], l),
                        Action::LogFilter,
                    ),
                    Button::new(
                        l.pick("内核日志级别", "Core log level"),
                        Action::Open(Input::LogLevel),
                    ),
                ]);
                let rows = self
                    .app
                    .log_rows()
                    .into_iter()
                    .map(|(key, log)| {
                        let tone = match log.level.as_str() {
                            "error" => p.danger,
                            "warn" | "warning" => p.warning,
                            "debug" => p.muted,
                            _ => p.text,
                        };
                        Row::new(
                            key,
                            [
                                log.payload.clone(),
                                log_name(&log.level, l).to_owned(),
                                clock(log.at),
                            ],
                        )
                        .tone(tone)
                    })
                    .collect();
                (
                    vec![
                        (l.pick("消息", "Message"), 0),
                        (l.pick("级别", "Level"), 10),
                        ("UTC", 10),
                    ],
                    rows,
                    l.pick("暂无匹配日志", "No logs match"),
                )
            }
            Tool::Dns => {
                buttons.insert(
                    0,
                    Button::new(l.pick("发起查询", "Query DNS"), Action::Open(Input::Dns)),
                );
                buttons.extend([
                    Button::new(
                        l.pick("清空 DNS 缓存", "Flush DNS"),
                        Action::FlushCache(false),
                    ),
                    Button::new(
                        l.pick("清空 Fake-IP", "Flush Fake-IP"),
                        Action::FlushCache(true),
                    ),
                ]);
                let mut rows = self
                    .app
                    .dns
                    .iter()
                    .enumerate()
                    .filter(|(_, record)| includes(&record.title, &search))
                    .map(|(index, record)| {
                        Row::new(
                            index.to_string(),
                            [record.title.clone(), record.summary.clone()],
                        )
                    })
                    .collect::<Vec<_>>();
                rows.extend(
                    self.app
                        .logs
                        .iter()
                        .filter(|log| dns_log(log))
                        .enumerate()
                        .filter(|(_, log)| includes(&log.payload, &search))
                        .map(|(index, log)| {
                            Row::new(
                                (index + self.app.dns.len()).to_string(),
                                [log.payload.clone(), format!("{} UTC", clock(log.at))],
                            )
                            .tone(p.muted)
                        }),
                );
                (
                    vec![
                        (l.pick("解析记录与内核日志", "Queries and DNS logs"), 0),
                        (l.pick("结果", "Result"), 25),
                    ],
                    rows,
                    l.pick(
                        "发起 DNS 查询或在内核启用 DNS 日志",
                        "Run a query or enable DNS logging in mihomo",
                    ),
                )
            }
            Tool::Providers => {
                buttons.extend([
                    Button::new(l.pick("更新", "Update"), Action::ProviderRefresh),
                    Button::new(l.pick("健康检测", "Health check"), Action::ProviderTest),
                ]);
                let mut rows = Vec::new();
                for (kind, providers, label) in [
                    ("proxies", &self.app.providers, l.pick("代理", "Proxy")),
                    ("rules", &self.app.rule_providers, l.pick("规则", "Rule")),
                ] {
                    rows.extend(
                        providers
                            .iter()
                            .filter(|(name, _)| includes(name, &search))
                            .map(|(name, provider)| {
                                let count = if kind == "rules" {
                                    provider.rule_count
                                } else {
                                    provider.proxies.len()
                                };
                                Row::new(
                                    format!("{kind}:{name}"),
                                    [
                                        name.clone(),
                                        label.into(),
                                        provider.vehicle_type.clone(),
                                        count.to_string(),
                                    ],
                                )
                            }),
                    );
                }
                (
                    vec![
                        (l.pick("名称", "Name"), 0),
                        (l.pick("类型", "Type"), 10),
                        (l.pick("载入", "Vehicle"), 10),
                        (l.pick("数量", "Count"), 7),
                    ],
                    rows,
                    l.pick("暂无匹配提供者", "No providers match"),
                )
            }
            Tool::Rules => {
                let disabled = self
                    .app
                    .selected_rule()
                    .ok()
                    .and_then(|rule| rule.extra.as_ref())
                    .is_some_and(|extra| extra.disabled);
                buttons.push(Button::new(
                    if disabled {
                        l.pick("启用规则", "Enable rule")
                    } else {
                        l.pick("暂停规则", "Disable rule")
                    },
                    Action::ToggleRule,
                ));
                let rows = self
                    .app
                    .rules
                    .iter()
                    .enumerate()
                    .filter(|(_, rule)| {
                        includes(rule.notation(), &search)
                            || includes(&rule.kind, &search)
                            || includes(&rule.payload, &search)
                            || includes(&rule.proxy, &search)
                    })
                    .map(|(index, rule)| {
                        let rule_type = if rule.payload.is_empty() {
                            rule.notation().to_owned()
                        } else {
                            format!("{} · {}", rule.notation(), rule.payload)
                        };
                        let (state, hits, tone) = rule.extra.as_ref().map_or_else(
                            || ("—", "—".to_owned(), p.text),
                            |extra| {
                                let state = if extra.disabled {
                                    l.pick("已暂停", "Disabled")
                                } else {
                                    l.pick("启用", "Enabled")
                                };
                                (
                                    state,
                                    extra.hit_count.to_string(),
                                    if extra.disabled { p.warning } else { p.text },
                                )
                            },
                        );
                        Row::new(
                            index.to_string(),
                            [rule_type, hits, state.into(), rule.proxy.clone()],
                        )
                        .tone(tone)
                    })
                    .collect();
                (
                    vec![
                        (l.pick("规则", "Rule"), 0),
                        (l.pick("命中", "Hits"), 9),
                        (l.pick("状态", "Status"), 11),
                        (l.pick("出口", "Exit"), 18),
                    ],
                    rows,
                    l.pick("暂无匹配规则", "No rules match"),
                )
            }
            Tool::Probe => {
                buttons.extend([
                    Button::new(l.pick("连通性", "Connectivity"), Action::Probe),
                    Button::new(l.pick("出口 IP", "Exit IP"), Action::PublicIp),
                ]);
                let rows = self
                    .app
                    .probes
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        Row::new(
                            index.to_string(),
                            [item.title.clone(), item.summary.clone()],
                        )
                    })
                    .collect();
                (
                    vec![
                        (l.pick("目标或出口 IP", "Target or exit IP"), 0),
                        (l.pick("状态与耗时", "Status & time"), 25),
                    ],
                    rows,
                    l.pick(
                        "通过混合端口或 HTTP 端口发起检测",
                        "Run a probe through the mixed or HTTP listener",
                    ),
                )
            }
            Tool::Controllers => {
                buttons.extend([
                    Button::new(l.pick("添加", "Add"), Action::Open(Input::NewController)),
                    Button::new(l.pick("连接", "Connect"), Action::ConnectController),
                    Button::new(l.pick("编辑", "Edit"), Action::Open(Input::EditController)),
                    Button::new(l.pick("删除", "Delete"), Action::DeleteController),
                ]);
                let rows = self
                    .app
                    .store
                    .data
                    .controllers
                    .iter()
                    .filter(|bookmark| {
                        includes(&bookmark.name, &search) || includes(&bookmark.url, &search)
                    })
                    .map(|bookmark| {
                        let active = self.app.current_controller.as_ref() == Some(&bookmark.name);
                        Row::new(
                            bookmark.name.clone(),
                            [
                                bookmark.name.clone(),
                                if active {
                                    l.pick("已连接", "Connected")
                                } else {
                                    ""
                                }
                                .to_owned(),
                                bookmark.url.clone(),
                            ],
                        )
                        .tone(if active { p.accent } else { p.text })
                    })
                    .collect();
                (
                    vec![
                        (l.pick("名称", "Name"), 0),
                        (l.pick("状态", "Status"), 13),
                        (l.pick("控制器 URL", "Controller URL"), 32),
                    ],
                    rows,
                    l.pick("添加常用外部控制器", "Add an external controller"),
                )
            }
            Tool::Geo => {
                buttons.push(Button::new(
                    l.pick("更新地理库", "Update geo data"),
                    Action::GeoUpdate,
                ));
                let core_dir = self.app.store.core_dir();
                let rows = ["geoip.dat", "geosite.dat", "country.mmdb", "ASN.mmdb"]
                    .into_iter()
                    .map(|file| {
                        let length = if self.app.managed.is_some() {
                            Path::new(&core_dir).join(file).metadata().ok().map_or_else(
                                || l.pick("未下载", "Missing").to_owned(),
                                |meta| size(meta.len()),
                            )
                        } else {
                            l.pick("外部内核", "External core").to_owned()
                        };
                        Row::new(file, [file.to_owned(), length])
                    })
                    .collect();
                (
                    vec![
                        (l.pick("资源文件", "Resource file"), 0),
                        (l.pick("大小", "Size"), 20),
                    ],
                    rows,
                    "",
                )
            }
        };
        buttons.push(Button::new(l.pick("详情", "Details"), Action::Detail));
        let body = self.toolbar(body, &buttons);
        self.table(body, tool.name(l), Panel::ToolRows, &columns, rows, empty);
    }

    fn settings(&mut self, area: Rect) {
        let l = self.app.lang;
        let prefs = &self.app.store.data.preferences;
        let schedule = if prefs.sync_minutes == 0 {
            l.pick("关闭", "Off").into()
        } else {
            format!("{} {}", prefs.sync_minutes, l.pick("分钟", "min"))
        };
        let override_state = if self.app.store.data.overrides.trim().is_empty() {
            l.pick("空", "Empty")
        } else {
            l.pick("已配置", "Configured")
        };
        let host = url::Url::parse(&prefs.webdav_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_else(|| "—".into());
        let definitions = [
            (
                "language",
                l.pick("语言", "Language"),
                l.pick("简体中文", "English").into(),
            ),
            ("theme", l.pick("主题", "Theme"), prefs.theme.name(l).into()),
            (
                "delay_url",
                Input::DelayUrl.title(l),
                prefs.test_url.clone(),
            ),
            (
                "delay_timeout",
                Input::DelayTimeout.title(l),
                format!("{} ms", prefs.test_timeout_ms),
            ),
            ("schedule", Input::Schedule.title(l), schedule),
            ("bypass", Input::Bypass.title(l), prefs.bypass.clone()),
            (
                "probe_url",
                Input::ProbeUrl.title(l),
                prefs.probe_url.clone(),
            ),
            (
                "override",
                l.pick("YAML 覆写", "YAML overrides"),
                override_state.into(),
            ),
            (
                "backup",
                l.pick("导出本地备份", "Export local backup"),
                "JSON".into(),
            ),
            (
                "restore",
                l.pick("恢复本地备份", "Restore local backup"),
                "JSON".into(),
            ),
            ("webdav", Input::WebDav.title(l), host),
            (
                "upload",
                l.pick("上传 WebDAV 备份", "Upload WebDAV backup"),
                String::new(),
            ),
            (
                "download",
                l.pick("恢复 WebDAV 备份", "Restore WebDAV backup"),
                String::new(),
            ),
            (
                "about",
                l.pick("关于 TClash", "About TClash"),
                env!("CARGO_PKG_VERSION").into(),
            ),
            (
                "auto_apply",
                l.pick("订阅更新后热加载", "Auto-reload subscriptions"),
                if prefs.auto_apply_subscriptions {
                    l.pick("开启", "On")
                } else {
                    l.pick("关闭", "Off")
                }
                .into(),
            ),
        ];
        let rows = definitions
            .into_iter()
            .map(|(key, name, value)| Row::new(key, [name.to_owned(), value]))
            .collect();
        let table_area = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
        let value_width = (area.width / 2).saturating_sub(2).max(10);
        self.table(
            table_area,
            l.pick("偏好与数据", "Preferences and data"),
            Panel::Settings,
            &[
                (l.pick("设置", "Setting"), 0),
                (l.pick("当前值", "Value"), value_width),
            ],
            rows,
            "",
        );
        if let Some(action) = self.app.selected(Panel::Settings).and_then(setting_action) {
            let controls = row_rect(area, area.height.saturating_sub(1));
            self.toolbar(
                controls,
                &[Button::new(
                    l.pick("打开所选设置", "Open selected setting"),
                    action,
                )],
            );
        }
    }

    fn dialog(&mut self, parent: Rect) {
        let p = self.palette;
        let l = self.app.lang;
        let Some(dialog) = &mut self.app.dialog else {
            return;
        };
        let desired = match dialog {
            Dialog::Input { .. } => (76, 10),
            Dialog::Confirm { .. } => (63, 9),
            Dialog::Info { .. } => (93, 24),
            Dialog::Editor { .. } => (
                parent.width.saturating_sub(4),
                parent.height.saturating_sub(2),
            ),
        };
        let mut area = centered(parent, desired.0, desired.1);
        if matches!(dialog, Dialog::Editor { .. }) && parent.width < 60 {
            area = parent;
        }
        self.frame.render_widget(Clear, area);
        match dialog {
            Dialog::Input { kind, field, error } => {
                let block = p.block(true).title(Span::styled(
                    format!(" {} ", kind.title(l)),
                    p.normal().add_modifier(Modifier::BOLD),
                ));
                let inner = inset(block.inner(area), 1, 0);
                self.frame.render_widget(block, area);
                let hint = Rect::new(inner.x, inner.y, inner.width, 2.min(inner.height));
                self.frame.render_widget(
                    Paragraph::new(kind.hint(l))
                        .style(p.quiet())
                        .wrap(Wrap { trim: true }),
                    hint,
                );
                let input_y = if inner.height >= 6 { 2 } else { 1 };
                let input = Rect::new(
                    inner.x,
                    inner.y + input_y,
                    inner.width,
                    3.min(inner.height.saturating_sub(input_y + 1)),
                );
                input_field(field, p, input.height >= 3);
                self.frame.render_widget(&**field, input);
                let buttons = row_rect(inner, inner.height.saturating_sub(1));
                let error = error.as_ref().map(|error| error.display(l));
                if let Some(error) = error {
                    self.line(
                        row_rect(inner, inner.height.saturating_sub(2)),
                        error,
                        Style::default().fg(p.danger),
                    );
                }
                self.dialog_buttons(
                    buttons,
                    &[
                        Button::new(l.pick("确认  Enter", "Confirm  Enter"), Action::Confirm)
                            .active(true),
                        Button::new(l.pick("取消  Esc", "Cancel  Esc"), Action::Cancel),
                    ],
                );
            }
            Dialog::Confirm {
                title,
                title_en,
                body,
                body_en,
                ..
            } => {
                let block = p.block(true).title(Span::styled(
                    format!(" {} ", l.pick(title, title_en)),
                    p.normal(),
                ));
                let inner = inset(block.inner(area), 1, 0);
                self.frame.render_widget(block, area);
                let body_area = Rect::new(
                    inner.x,
                    inner.y + 1,
                    inner.width,
                    inner.height.saturating_sub(3),
                );
                self.frame.render_widget(
                    Paragraph::new(l.pick(body, body_en))
                        .style(p.normal())
                        .wrap(Wrap { trim: true }),
                    body_area,
                );
                let buttons = row_rect(inner, inner.height.saturating_sub(1));
                self.dialog_buttons(
                    buttons,
                    &[
                        Button::new(l.pick("确认  Enter", "Confirm  Enter"), Action::Confirm)
                            .active(true),
                        Button::new(l.pick("取消  Esc", "Cancel  Esc"), Action::Cancel),
                    ],
                );
            }
            Dialog::Info {
                title,
                lines,
                scroll,
            } => {
                let title = fit(title, area.width.saturating_sub(4), p.ascii);
                let block = p
                    .block(true)
                    .title(Span::styled(format!(" {title} "), p.normal()));
                let inner = inset(block.inner(area), 1, 0);
                self.frame.render_widget(block, area);
                let details = Rect::new(
                    inner.x,
                    inner.y,
                    inner.width,
                    inner.height.saturating_sub(1),
                );
                let wrapped = lines
                    .iter()
                    .flat_map(|line| wrap(line, details.width))
                    .collect::<Vec<_>>();
                self.hits.info_rows = wrapped.len().saturating_sub(1);
                let text = Text::from(
                    wrapped
                        .into_iter()
                        .skip(*scroll)
                        .take(details.height as usize)
                        .map(Line::from)
                        .collect::<Vec<_>>(),
                );
                self.frame
                    .render_widget(Paragraph::new(text).style(p.normal()), details);
                self.dialog_buttons(
                    row_rect(inner, inner.height.saturating_sub(1)),
                    &[Button::new(
                        l.pick("关闭  Esc", "Close  Esc"),
                        Action::Cancel,
                    )],
                );
            }
            Dialog::Editor {
                kind,
                field,
                find,
                error,
                ..
            } => {
                let is_rules = matches!(kind, EditKind::ProfileRules(_));
                let name = match kind {
                    EditKind::Override => l.pick("键级 YAML 覆写", "YAML overrides").to_owned(),
                    EditKind::Profile(id) => self
                        .app
                        .store
                        .data
                        .profile(id)
                        .map_or("YAML", |profile| &profile.name)
                        .into(),
                    EditKind::New(name) => name.clone(),
                    EditKind::ProfileOverride(id) | EditKind::ProfileRules(id) => {
                        let description = if is_rules {
                            l.pick("前置规则 · 每行一条", "Prepended rules · one per line")
                        } else {
                            l.pick("单配置覆写", "Profile overlay")
                        };
                        let base = self
                            .app
                            .store
                            .data
                            .profile(id)
                            .map_or("", |profile| &profile.name);
                        format!("{base} · {description}")
                    }
                };
                let title = format!(
                    " {} ",
                    fit(
                        &format!("YAML · {name}"),
                        area.width.saturating_sub(4),
                        p.ascii
                    )
                );
                let block = p
                    .block(true)
                    .title(Span::styled(title, p.normal().add_modifier(Modifier::BOLD)));
                let inner = block.inner(area);
                self.frame.render_widget(block, area);
                let find_rows = u16::from(find.is_some()) * 2;
                let editor = Rect::new(
                    inner.x,
                    inner.y,
                    inner.width,
                    inner.height.saturating_sub(find_rows + 2),
                );
                field.set_style(p.normal().bg(p.panel));
                field.set_cursor_line_style(p.normal().bg(p.selected));
                field.set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
                field.set_line_number_style(p.quiet());
                field.set_selection_style(p.highlight());
                field.set_search_style(
                    Style::default()
                        .fg(p.warning)
                        .add_modifier(Modifier::UNDERLINED),
                );
                self.frame.render_widget(&**field, editor);
                let digits = field.lines().len().max(1).ilog10() as u16 + 1;
                self.hits.editor_gutter = digits + 2;
                if let Some(first) = line_number(self.frame, editor, digits) {
                    self.hits.editor = Some(editor);
                    self.hits.editor_scroll = (first.saturating_sub(1), 0);
                    yaml_highlight(self.frame, editor, field, first - 1, digits + 2, p);
                }
                if let Some(find) = find {
                    let search = Rect::new(
                        inner.x + 1,
                        editor.bottom(),
                        inner.width.saturating_sub(2),
                        1,
                    );
                    input_field(find, p, false);
                    self.frame.render_widget(&**find, search);
                }
                let finding = find.is_some();
                let (line, column) = field.cursor();
                let label = if let Some(error) = error {
                    error.display(l)
                } else if find.is_some() {
                    l.pick(
                        "输入正则表达式再按 Enter。",
                        "Enter a search pattern and press Enter.",
                    )
                    .into()
                } else {
                    format!(
                        "{} {}  ·  {} {}",
                        l.pick("行", "Ln"),
                        line + 1,
                        l.pick("列", "Col"),
                        column + 1
                    )
                };
                let notice_rect = row_rect(inner, inner.height.saturating_sub(2));
                let footer_rect = row_rect(inner, inner.height.saturating_sub(1));
                let error_style = if error.is_some() {
                    Style::default().fg(p.danger)
                } else {
                    p.quiet()
                };
                self.line(notice_rect, label, error_style);
                self.dialog_buttons(
                    footer_rect,
                    &[
                        Button::new(l.pick("保存", "Save"), Action::SaveEditor).active(true),
                        Button::new(l.pick("查找", "Find"), Action::FindEditor),
                        if finding {
                            Button::new(l.pick("搜索", "Search"), Action::Confirm)
                        } else {
                            Button::new(l.pick("下一个", "Next"), Action::NextMatch)
                        },
                        Button::new(l.pick("关闭", "Close"), Action::Cancel),
                    ],
                );
            }
        }
    }

    fn dialog_buttons(&mut self, area: Rect, buttons: &[Button]) {
        let p = self.palette;
        let mut start = 0;
        for button in buttons {
            let length = (width(&button.label) as u16 + 2).min(area.width.saturating_sub(start));
            if length == 0 {
                break;
            }
            let target = part(area, start, length);
            self.line(
                target,
                format!(" {} ", button.label),
                if button.active {
                    p.highlight().fg(p.accent)
                } else {
                    p.normal()
                },
            );
            self.hits.click.push((target, Hit::Action(button.action)));
            start += length + 1;
        }
    }
}

fn input_field(field: &mut tui_textarea::TextArea<'static>, p: Palette, border: bool) {
    field.set_style(p.normal().bg(p.panel));
    field.set_cursor_line_style(p.normal().bg(p.selected));
    field.set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    field.set_selection_style(p.highlight());
    if border {
        field.set_block(p.block(false));
    } else {
        field.remove_block();
    }
}

fn line_number(frame: &mut Frame<'_>, area: Rect, digits: u16) -> Option<usize> {
    if area.height == 0 || area.width <= digits + 2 {
        return None;
    }
    let mut text = String::new();
    for pos in 0..digits + 2 {
        let cell = frame.buffer_mut().cell((area.x + pos, area.y))?;
        text.push_str(cell.symbol());
    }
    let value = text
        .trim()
        .trim_end_matches([':', '|', '│'])
        .trim()
        .parse::<usize>()
        .ok()?;
    (value > 0).then_some(value)
}

fn yaml_highlight(
    frame: &mut Frame<'_>,
    editor: Rect,
    field: &tui_textarea::TextArea<'_>,
    top: usize,
    gutter: u16,
    palette: Palette,
) {
    let (cursor_row, cursor_col) = field.cursor();
    for (offset, line) in field
        .lines()
        .iter()
        .skip(top)
        .take(editor.height as usize)
        .enumerate()
    {
        let value = line.trim_start();
        let before = line.len() - value.len();
        let (start, end, color) = if value.starts_with('#') {
            (before, line.len(), palette.muted)
        } else if let Some(colon) = value.find(':').filter(|colon| {
            value
                .get(colon + 1..)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        }) {
            (before, before + colon, palette.accent)
        } else {
            continue;
        };
        let start = width(&line[..start]) as u16 + gutter;
        let end = (width(&line[..end]) as u16)
            .saturating_add(gutter)
            .min(editor.width);
        let caret = width(&line.chars().take(cursor_col).collect::<String>()) as u16 + gutter;
        for x in start.min(end)..end {
            if top + offset == cursor_row && x == caret {
                continue;
            }
            if let Some(cell) = frame
                .buffer_mut()
                .cell_mut((editor.x + x, editor.y + offset as u16))
                && cell.fg == palette.text
            {
                cell.set_fg(color);
            }
        }
    }
}

fn wrap(text: &str, cells: u16) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for ch in clean(text).chars() {
        let char_width = ch.width().unwrap_or(0);
        if used + char_width > cells as usize && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(ch);
        used += char_width;
    }
    lines.push(current);
    lines
}

fn centered(parent: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(parent.width);
    let height = height.min(parent.height);
    Rect::new(
        parent.x + (parent.width - width) / 2,
        parent.y + (parent.height - height) / 2,
        width,
        height,
    )
}

fn column_widths(width: u16, columns: &[Column<'_>]) -> Vec<u16> {
    let first_min = (width / 4).clamp(10, 24).min(width);
    let mut values = vec![width];
    for &(_, desired) in columns.iter().skip(1) {
        if values[0].saturating_sub(desired) >= first_min {
            values[0] -= desired;
            values.push(desired);
        } else {
            break;
        }
    }
    values
}

pub fn setting_action(key: &str) -> Option<Action> {
    Some(match key {
        "language" => Action::Language,
        "theme" => Action::Theme,
        "delay_url" => Action::Open(Input::DelayUrl),
        "delay_timeout" => Action::Open(Input::DelayTimeout),
        "schedule" => Action::Open(Input::Schedule),
        "bypass" => Action::Open(Input::Bypass),
        "probe_url" => Action::Open(Input::ProbeUrl),
        "override" => Action::Override,
        "backup" => Action::Open(Input::Backup),
        "restore" => Action::Open(Input::Restore),
        "webdav" => Action::Open(Input::WebDav),
        "upload" => Action::Upload,
        "download" => Action::Download,
        "about" => Action::About,
        "auto_apply" => Action::AutoApply,
        _ => return None,
    })
}

fn localized_proxy_kind(kind: &str, l: Lang) -> &str {
    match kind {
        "Selector" => l.pick("手动选择", "Selector"),
        "URLTest" => l.pick("自动测速", "URLTest"),
        "Fallback" => l.pick("故障转移", "Fallback"),
        "LoadBalance" => l.pick("负载均衡", "Load balance"),
        "Direct" => l.pick("直连", "Direct"),
        "Reject" => l.pick("拒绝", "Reject"),
        _ => kind,
    }
}
