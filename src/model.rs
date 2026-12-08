// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::lang::{Fault, Lang, Result};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;
use url::Url;
use uuid::Uuid;

pub const MAX_PROFILE: usize = 16 * 1024 * 1024;
pub const MAX_STATE: usize = 96 * 1024 * 1024;
pub const CORE_FILE: &str = "runtime.yaml";
pub const DEFAULT_CONFIG: &str = "mixed-port: 7890\nallow-lan: false\nmode: rule\nlog-level: info\n\nproxies: []\nproxy-groups:\n  - name: OUTBOUND\n    type: select\n    proxies: [DIRECT, REJECT]\nrules:\n  - MATCH,OUTBOUND\n";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Night,
    Light,
    Mono,
}

impl Theme {
    pub fn next(self) -> Self {
        match self {
            Self::Night => Self::Light,
            Self::Light => Self::Mono,
            Self::Mono => Self::Night,
        }
    }

    pub fn name(self, lang: Lang) -> &'static str {
        match self {
            Self::Night => lang.pick("深色", "Dark"),
            Self::Light => lang.pick("浅色", "Light"),
            Self::Mono => lang.pick("单色", "Mono"),
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Option<Lang>,
    pub theme: Theme,
    pub test_url: String,
    pub test_timeout_ms: u16,
    pub sync_minutes: u32,
    pub auto_apply_subscriptions: bool,
    pub bypass: String,
    pub webdav_url: String,
    pub probe_url: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: None,
            theme: Theme::Night,
            test_url: "https://www.gstatic.com/generate_204".into(),
            test_timeout_ms: 5000,
            sync_minutes: 0,
            auto_apply_subscriptions: false,
            bypass: "localhost, 127.0.0.0/8, ::1, 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16".into(),
            webdav_url: String::new(),
            probe_url: "https://www.gstatic.com/generate_204".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Rule,
    Global,
    Direct,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Rule, Self::Global, Self::Direct];

    pub fn api(self) -> &'static str {
        match self {
            Self::Rule => "rule",
            Self::Global => "global",
            Self::Direct => "direct",
        }
    }

    pub fn name(self, lang: Lang) -> &'static str {
        match self {
            Self::Rule => lang.pick("规则", "Rule"),
            Self::Global => lang.pick("全局", "Global"),
            Self::Direct => lang.pick("直连", "Direct"),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", content = "url", rename_all = "lowercase")]
pub enum Source {
    Custom,
    File,
    Subscription(String),
    Links,
}

impl Source {
    pub fn name(&self, lang: Lang) -> &'static str {
        match self {
            Self::Custom => lang.pick("自定义", "Custom"),
            Self::File => lang.pick("本地文件", "Local file"),
            Self::Subscription(_) => lang.pick("订阅", "Subscription"),
            Self::Links => lang.pick("分享链接", "Share links"),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Usage {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub expires: Option<u64>,
}

impl Usage {
    pub fn from_header(value: &str) -> Option<Self> {
        let mut usage = Self::default();
        let mut recognized = false;
        for item in value.split(';') {
            let Some((key, value)) = item.split_once('=') else {
                continue;
            };
            let Ok(amount) = value.trim().parse::<u64>() else {
                continue;
            };
            match key.trim().to_ascii_lowercase().as_str() {
                "upload" => usage.upload = amount,
                "download" => usage.download = amount,
                "total" => usage.total = amount,
                "expire" => usage.expires = (amount > 0).then_some(amount),
                _ => continue,
            }
            recognized = true;
        }
        recognized.then_some(usage)
    }

    pub fn transferred(&self) -> u64 {
        self.upload.saturating_add(self.download)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub yaml: String,
    pub source: Source,
    #[serde(default)]
    pub synced: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub overrides: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_rules: Vec<String>,
}

impl Profile {
    pub fn new(name: String, yaml: String, source: Source) -> Result<Self> {
        parse_yaml(&yaml)?;
        if name.trim().is_empty() || name.chars().count() > 120 {
            return Err(Fault::new(
                "配置名称应为 1 到 120 个字符",
                "Profile name must be 1 to 120 characters",
            ));
        }
        let synced = if matches!(&source, Source::Subscription(_)) {
            epoch()
        } else {
            0
        };
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            name,
            yaml,
            source,
            synced,
            usage: None,
            overrides: String::new(),
            extra_rules: Vec::new(),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ControllerBookmark {
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_env: Option<String>,
}

impl ControllerBookmark {
    pub fn parse(text: &str) -> Result<Self> {
        let mut fields = text.split('|').map(str::trim);
        let name = fields.next().unwrap_or_default().to_owned();
        let url = fields.next().unwrap_or_default().to_owned();
        let secret_env = fields
            .next()
            .filter(|part| !part.is_empty())
            .map(str::to_owned);
        if fields.next().is_some() {
            return Err(Fault::new(
                "用 | 分隔名称、URL 与可选的环境变量名",
                "Separate name, URL, and optional variable name with |",
            ));
        }
        let profile = Self {
            name,
            url,
            secret_env,
        };
        let url = profile.validate()?;
        Ok(Self {
            url: url.into(),
            ..profile
        })
    }

    pub fn validate(&self) -> Result<Url> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > 120
            || self.name.contains('|')
            || self.name.chars().any(char::is_control)
        {
            return Err(Fault::new(
                "控制器名称应为 1 到 120 个字符",
                "Controller name must be 1 to 120 characters",
            ));
        }
        if let Some(key) = &self.secret_env {
            let mut parts = key.bytes();
            let letter = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
            if !key.starts_with("TCLASH_")
                || !parts.next().is_some_and(letter)
                || !parts.all(|byte| letter(byte) || byte.is_ascii_digit())
            {
                return Err(Fault::new(
                    "密钥环境变量名必须以 TCLASH_ 开头",
                    "Secret environment variable names must start with TCLASH_",
                ));
            }
        }
        let url = http_url(&self.url)?;
        if url.query().is_some() || url.fragment().is_some() {
            return Err(Fault::new(
                "控制器 URL 不能含查询参数或片段",
                "Controller URL must have no query or fragment",
            ));
        }
        Ok(url)
    }

    pub fn secret(&self) -> Result<String> {
        match &self.secret_env {
            Some(key) => env::var(key)
                .ok()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    Fault::with(
                        "控制器密钥环境变量未设置",
                        "Controller secret environment variable is unset",
                        key,
                    )
                }),
            None => Ok(String::new()),
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Data {
    pub preferences: Preferences,
    pub profiles: Vec<Profile>,
    pub active: Option<String>,
    pub overrides: String,
    pub favorites: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    pub controllers: Vec<ControllerBookmark>,
}

impl Data {
    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn active(&self) -> Option<&Profile> {
        self.active.as_deref().and_then(|id| self.profile(id))
    }

    pub fn config(&self, profile: Option<&Profile>) -> Result<String> {
        let mut config = Value::Mapping(parse_yaml(
            profile.map_or(DEFAULT_CONFIG, |item| &item.yaml),
        )?);
        for overlay in [
            self.overrides.as_str(),
            profile.map_or("", |item| item.overrides.as_str()),
        ] {
            if !overlay.trim().is_empty() {
                merge(&mut config, Value::Mapping(parse_yaml(overlay)?));
            }
        }
        if let Some(profile) = profile
            && !profile.extra_rules.is_empty()
        {
            let mapping = config
                .as_mapping_mut()
                .expect("merged configuration is a mapping");
            let key = Value::from("rules");
            let existing = match mapping.remove(&key) {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Sequence(rules)) => rules,
                Some(_) => {
                    return Err(Fault::new(
                        "YAML 的 rules 必须是列表",
                        "YAML rules must be a list",
                    ));
                }
            };
            let rules = profile
                .extra_rules
                .iter()
                .cloned()
                .map(Value::String)
                .chain(existing)
                .collect();
            mapping.insert(key, Value::Sequence(rules));
        }
        serde_yaml_ng::to_string(&config).map_err(Fault::yaml)
    }
}

#[derive(Deserialize, Serialize)]
struct State {
    schema: u32,
    #[serde(flatten)]
    data: Data,
}

pub struct Store {
    pub root: PathBuf,
    pub data: Data,
    pub ephemeral: bool,
    _lock: Option<File>,
}

impl Store {
    pub fn open(root: PathBuf, writable: bool, ephemeral: bool) -> Result<Self> {
        if ephemeral {
            return Ok(Self {
                root,
                data: Data::default(),
                ephemeral,
                _lock: None,
            });
        }
        let lock = if writable {
            private_dir(&root)?;
            let mut options = OpenOptions::new();
            options.create(true).truncate(false).read(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = options.open(root.join("tclash.lock")).map_err(Fault::io)?;
            fs2::FileExt::try_lock_exclusive(&file).map_err(|error| {
                Fault::with("配置目录正在使用", "Data directory is in use", error)
            })?;
            Some(file)
        } else {
            None
        };
        let path = root.join("state.json");
        let data = if path.try_exists().map_err(Fault::io)? {
            decode(&read_bounded(&path, MAX_STATE)?)?
        } else {
            Data::default()
        };
        Ok(Self {
            root,
            data,
            ephemeral,
            _lock: lock,
        })
    }

    pub fn commit(&mut self, data: Data) -> Result<()> {
        if !self.ephemeral {
            write_private(&self.root.join("state.json"), &encode(&data)?, true)?;
        }
        self.data = data;
        Ok(())
    }

    pub fn backup(&self) -> Result<Vec<u8>> {
        encode(&self.data)
    }

    pub fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        self.commit(decode(bytes)?)
    }

    pub fn core_dir(&self) -> PathBuf {
        self.root.join("core")
    }
}

fn encode(data: &Data) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(&State {
        schema: 1,
        data: data.clone(),
    })
    .map_err(|error| Fault::with("备份编码失败", "Could not encode backup", error))?;
    if bytes.len() > MAX_STATE {
        return Err(too_large(MAX_STATE));
    }
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<Data> {
    if bytes.len() > MAX_STATE {
        return Err(too_large(MAX_STATE));
    }
    let state: State = serde_json::from_slice(bytes)
        .map_err(|error| Fault::with("配置数据格式无效", "Invalid state file", error))?;
    if state.schema != 1 {
        return Err(Fault::new("不支持此备份版本", "Unsupported backup format"));
    }
    let data = state.data;
    let mut ids = std::collections::HashSet::new();
    for profile in &data.profiles {
        if profile.id.is_empty() || !ids.insert(&profile.id) || profile.name.trim().is_empty() {
            return Err(Fault::new(
                "备份包含无效或重复配置",
                "Backup contains invalid or duplicate profiles",
            ));
        }
        parse_yaml(&profile.yaml)?;
        if !profile.overrides.trim().is_empty() {
            parse_yaml(&profile.overrides)?;
        }
        validate_rules(&profile.extra_rules)?;
        if let Source::Subscription(url) = &profile.source {
            http_url(url)?;
        }
    }
    let mut names = std::collections::BTreeSet::new();
    for controller in &data.controllers {
        controller.validate()?;
        if !names.insert(&controller.name) {
            return Err(Fault::new(
                "备份包含重复的控制器名称",
                "Backup contains duplicate controller names",
            ));
        }
    }
    if data.active.is_some() && data.active().is_none() {
        return Err(Fault::new(
            "备份缺少当前配置",
            "Backup refers to a missing active profile",
        ));
    }
    if !data.overrides.trim().is_empty() {
        parse_yaml(&data.overrides)?;
    }
    http_url(&data.preferences.test_url)?;
    http_url(&data.preferences.probe_url)?;
    if !data.preferences.webdav_url.is_empty() {
        http_url(&data.preferences.webdav_url)?;
    }
    if !(250..=30_000).contains(&data.preferences.test_timeout_ms)
        || data.preferences.sync_minutes > 43_200
    {
        return Err(Fault::new(
            "备份中的时间设置超出范围",
            "Backup contains out-of-range timing settings",
        ));
    }
    Ok(data)
}

pub fn parse_yaml(text: &str) -> Result<Mapping> {
    if text.len() > MAX_PROFILE {
        return Err(too_large(MAX_PROFILE));
    }
    let mut yaml: Value = serde_yaml_ng::from_str(text).map_err(Fault::yaml)?;
    yaml.apply_merge().map_err(Fault::yaml)?;
    match yaml {
        Value::Mapping(mapping) if mapping.keys().all(Value::is_string) => Ok(mapping),
        Value::Mapping(_) => Err(Fault::new(
            "YAML 顶层键必须为字符串",
            "YAML root keys must be strings",
        )),
        _ => Err(Fault::new(
            "YAML 顶层必须为映射",
            "YAML root must be a mapping",
        )),
    }
}

pub fn validate_rules(rules: &[String]) -> Result<()> {
    if rules
        .iter()
        .any(|rule| rule.contains(['\r', '\n']) || !rule.contains(','))
        || rules.iter().map(String::len).sum::<usize>() > MAX_PROFILE
    {
        return Err(Fault::new(
            "每条附加规则应为一行 mihomo 规则",
            "Use one mihomo rule per line",
        ));
    }
    Ok(())
}

fn merge(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Mapping(base), Value::Mapping(overlay)) => {
            for (key, value) in overlay {
                match base.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

pub fn default_root() -> PathBuf {
    #[cfg(windows)]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|path| Path::new(path).is_absolute())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|path| PathBuf::from(path).join(".config")));
    base.unwrap_or_else(|| PathBuf::from(".config"))
        .join("tclash")
}

pub fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(Fault::io)
}

pub fn write_private(path: &Path, data: &[u8], overwrite: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = NamedTempFile::new_in(parent).map_err(Fault::io)?;
    temp.write_all(data)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(Fault::io)?;
    if overwrite {
        temp.persist(path).map_err(Fault::io)?;
    } else {
        temp.persist_noclobber(path).map_err(Fault::io)?;
    }
    Ok(())
}

pub fn read_bounded(path: &Path, size: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = File::open(path).map_err(Fault::io)?;
    let mut bytes = Vec::new();
    file.take(size as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(Fault::io)?;
    if bytes.len() > size {
        return Err(too_large(size));
    }
    Ok(bytes)
}

pub fn too_large(size: usize) -> Fault {
    Fault::with(
        "数据超过大小限制",
        "Data exceeds size limit",
        format!("{} MiB", size / (1024 * 1024)),
    )
}

pub fn http_url(text: &str) -> Result<Url> {
    let bad = || {
        Fault::new(
            "请输入不含用户名或密码的 HTTP(S) URL",
            "Enter an HTTP(S) URL without a username or password",
        )
    };
    let url = Url::parse(text).map_err(|_| bad())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(bad());
    }
    Ok(url)
}

pub fn source_url(text: &str) -> Result<Option<Url>> {
    let Some((scheme, _)) = text.split_once(':') else {
        return Ok(None);
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => http_url(text).map(Some),
        "clash" | "clashmeta" | "flclash" => {
            let error = || Fault::new("配置导入链接无效", "Invalid profile installation link");
            let link = Url::parse(text).map_err(|_| error())?;
            if !link
                .host_str()
                .is_some_and(|host| host.eq_ignore_ascii_case("install-config"))
            {
                return Err(error());
            }
            let (_, url) = link
                .query_pairs()
                .find(|(key, _)| key == "url")
                .ok_or_else(error)?;
            http_url(&url).map(Some)
        }
        _ => Ok(None),
    }
}

pub fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn clock(second: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        second / 3600 % 24,
        second / 60 % 60,
        second % 60
    )
}

pub fn size(bytes: u64) -> String {
    let mut amount = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if unit == "TiB" || amount < 1024.0 {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{amount:.1} {unit}")
            };
        }
        amount /= 1024.0;
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_profile_migrates_and_overlays_keep_rule_precedence() {
        let backup = br#"{
            "schema": 1,
            "active": "old",
            "profiles": [{
                "id": "old", "name": "Legacy", "source": {"type": "custom"},
                "yaml": "dns: {enable: true, listen: '127.0.0.1:53'}\nrules: [MATCH,DIRECT]\n"
            }]
        }"#;
        let mut data = decode(backup).unwrap();
        assert!(!data.preferences.auto_apply_subscriptions);
        assert!(data.controllers.is_empty() && data.favorites.is_empty());
        assert!(data.profiles[0].usage.is_none());
        data.overrides = "dns: {listen: '127.0.0.1:5353', ipv6: true}".into();
        data.profiles[0].overrides = "dns: {listen: '127.0.0.1:1053'}".into();
        data.profiles[0].extra_rules = vec!["DOMAIN,example.org,REJECT".into()];
        let merged = parse_yaml(&data.config(data.active()).unwrap()).unwrap();
        assert_eq!(merged["dns"]["listen"], "127.0.0.1:1053");
        assert_eq!(merged["dns"]["ipv6"], Value::Bool(true));
        assert_eq!(merged["rules"][0], "DOMAIN,example.org,REJECT");
    }

    #[test]
    fn subscription_metadata_ignores_invalid_entries() {
        let usage =
            Usage::from_header("Upload=12; download=34; expire=0; total=100; invalid=3").unwrap();
        assert_eq!(
            (usage.transferred(), usage.total, usage.expires),
            (46, 100, None)
        );
        assert_eq!(Usage::from_header("download=unknown"), None);
    }

    #[test]
    fn override_merges_keys_and_preserves_other_sections() {
        let profile = Profile::new(
            "Test".into(),
            "dns: {enable: true, listen: '0.0.0.0:53', nameserver: [one]}\nrules: [MATCH,DIRECT]\n"
                .into(),
            Source::File,
        )
        .unwrap();
        let data = Data {
            overrides: "dns: {nameserver: [two]}\n".into(),
            ..Data::default()
        };
        let result = parse_yaml(&data.config(Some(&profile)).unwrap()).unwrap();
        assert_eq!(result["dns"]["enable"], Value::Bool(true));
        assert_eq!(result["dns"]["nameserver"][0].as_str(), Some("two"));
        assert!(result.contains_key("rules"));
    }

    #[test]
    fn invalid_restore_keeps_memory_and_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().to_path_buf(), true, false).unwrap();
        let mut data = Data::default();
        data.profiles
            .push(Profile::new("Test".into(), DEFAULT_CONFIG.into(), Source::Custom).unwrap());
        store.commit(data).unwrap();
        assert!(
            store
                .restore(br#"{"schema":1,"active":"missing"}"#)
                .is_err()
        );
        assert_eq!(store.data.profiles[0].name, "Test");
        assert_eq!(
            decode(&fs::read(dir.path().join("state.json")).unwrap())
                .unwrap()
                .profiles
                .len(),
            1
        );
    }
}
