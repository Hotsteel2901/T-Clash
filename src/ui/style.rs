// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{lang::clean, model::Theme};
use ratatui::{
    style::{Color, Modifier, Style},
    symbols::border,
    widgets::{Block, BorderType, Borders},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy)]
pub struct Palette {
    pub base: Color,
    pub panel: Color,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    pub accent: Color,
    pub secondary: Color,
    pub warning: Color,
    pub danger: Color,
    pub selected: Color,
    pub ascii: bool,
}

impl Palette {
    pub fn new(theme: Theme, ascii: bool) -> Self {
        if theme == Theme::Mono || std::env::var_os("NO_COLOR").is_some() {
            return Self {
                base: Color::Reset,
                panel: Color::Reset,
                text: Color::Reset,
                muted: Color::Reset,
                border: Color::Reset,
                accent: Color::Reset,
                secondary: Color::Reset,
                warning: Color::Reset,
                danger: Color::Reset,
                selected: Color::Reset,
                ascii,
            };
        }
        if ascii {
            return Self {
                base: Color::Black,
                panel: Color::Black,
                text: Color::White,
                muted: Color::Gray,
                border: Color::Gray,
                accent: Color::LightCyan,
                secondary: Color::Yellow,
                warning: Color::LightYellow,
                danger: Color::LightRed,
                selected: Color::Blue,
                ascii,
            };
        }
        match theme {
            Theme::Light => Self {
                base: Color::Rgb(235, 241, 246),
                panel: Color::Rgb(250, 252, 255),
                text: Color::Rgb(23, 38, 55),
                muted: Color::Rgb(74, 96, 114),
                border: Color::Rgb(151, 174, 193),
                accent: Color::Rgb(0, 111, 91),
                secondary: Color::Rgb(37, 78, 179),
                warning: Color::Rgb(135, 72, 19),
                danger: Color::Rgb(176, 40, 66),
                selected: Color::Rgb(205, 228, 243),
                ascii,
            },
            _ => Self {
                base: Color::Rgb(12, 20, 32),
                panel: Color::Rgb(19, 32, 48),
                text: Color::Rgb(229, 239, 249),
                muted: Color::Rgb(157, 180, 199),
                border: Color::Rgb(62, 86, 106),
                accent: Color::Rgb(90, 236, 187),
                secondary: Color::Rgb(140, 173, 255),
                warning: Color::Rgb(252, 200, 123),
                danger: Color::Rgb(255, 141, 160),
                selected: Color::Rgb(39, 68, 92),
                ascii,
            },
        }
    }

    pub fn normal(self) -> Style {
        Style::default().fg(self.text)
    }
    pub fn quiet(self) -> Style {
        Style::default().fg(self.muted)
    }
    pub fn highlight(self) -> Style {
        let style = self.normal().add_modifier(Modifier::BOLD);
        if self.selected == Color::Reset {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style.bg(self.selected)
        }
    }

    pub fn block(self, focused: bool) -> Block<'static> {
        let block = Block::default()
            .borders(Borders::ALL)
            .style(Style::default().fg(self.text).bg(self.panel))
            .border_style(Style::default().fg(if focused { self.accent } else { self.border }));
        if self.ascii {
            block.border_set(border::Set {
                top_left: "+",
                top_right: "+",
                bottom_left: "+",
                bottom_right: "+",
                vertical_left: "|",
                vertical_right: "|",
                horizontal_top: "-",
                horizontal_bottom: "-",
            })
        } else {
            block.border_type(BorderType::Rounded)
        }
    }
}

pub fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

pub fn fit(text: &str, cells: u16, ascii: bool) -> String {
    let text = clean(text);
    if width(&text) <= usize::from(cells) {
        return text;
    }
    if cells == 0 {
        return String::new();
    }
    let mut used = 0;
    let clipped: String = text
        .chars()
        .take_while(|ch| {
            used += ch.width().unwrap_or(0);
            used < usize::from(cells)
        })
        .collect();
    format!("{clipped}{}", if ascii { "." } else { "…" })
}

pub fn pad(text: &str, cells: u16, ascii: bool) -> String {
    let text = fit(text, cells, ascii);
    format!(
        "{text}{}",
        " ".repeat(usize::from(cells).saturating_sub(width(&text)))
    )
}
