// SPDX-License-Identifier: AGPL-3.0-or-later

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Zh,
    #[default]
    En,
}

impl Lang {
    pub fn detect() -> Self {
        if matches!(std::env::var("TERM").as_deref(), Ok("linux" | "dumb")) {
            return Self::En;
        }
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())
            .filter(|value| value.to_ascii_lowercase().starts_with("zh"))
            .map_or(Self::En, |_| Self::Zh)
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "zh" | "zh-CN" => Some(Self::Zh),
            "en" | "en-US" => Some(Self::En),
            _ => None,
        }
    }

    pub fn pick<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }

    pub fn swap(self) -> Self {
        match self {
            Self::En => Self::Zh,
            Self::Zh => Self::En,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Fault {
    zh: &'static str,
    en: &'static str,
    pub detail: String,
}

impl Fault {
    pub fn new(zh: &'static str, en: &'static str) -> Self {
        Self::with(zh, en, "")
    }

    pub fn with(zh: &'static str, en: &'static str, detail: impl fmt::Display) -> Self {
        Self {
            zh,
            en,
            detail: detail.to_string(),
        }
    }

    pub fn io(error: impl fmt::Display) -> Self {
        Self::with(
            "文件或系统操作失败",
            "File or system operation failed",
            error,
        )
    }

    pub fn yaml(error: impl fmt::Display) -> Self {
        Self::with("YAML 格式无效", "Invalid YAML", error)
    }

    pub fn display(&self, lang: Lang) -> String {
        let message = lang.pick(self.zh, self.en);
        if self.detail.is_empty() {
            message.into()
        } else {
            format!("{message} · {}", clean(&self.detail))
        }
    }
}

pub type Result<T> = std::result::Result<T, Fault>;

pub fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\n' | '\r' | '\t' => ' ',
            ch if ch.is_control()
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                '�'
            }
            ch => ch,
        })
        .collect()
}
