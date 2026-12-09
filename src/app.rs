// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{
    api::{
        self, Api, Catalog, Config, Connection, Latency, Log, Provider, Proxies, Rule, Traffic,
        Update,
    },
    core::{self, Managed, SystemProxy},
    lang::{Fault, Lang, Result},
    model::{
        self, DEFAULT_CONFIG, MAX_STATE, Mode, Profile, Source, Store, clock, epoch, http_url, size,
    },
};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::Path,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle};
use tui_textarea::TextArea;

const LOG_LIMIT: usize = 1000;
const REQUEST_LIMIT: usize = 1000;
const SAMPLES: usize = 60;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Overview,
    Proxies,
    Requests,
    Profiles,
    Tools,
    Settings,
}

impl Page {
    pub const ALL: [Self; 6] = [
        Self::Overview,
        Self::Proxies,
        Self::Requests,
        Self::Profiles,
        Self::Tools,
        Self::Settings,
    ];

    pub fn name(self, lang: Lang) -> &'static str {
        match self {
            Self::Overview => lang.pick("概览", "Overview"),
            Self::Proxies => lang.pick("代理", "Proxies"),
            Self::Requests => lang.pick("请求", "Requests"),
            Self::Profiles => lang.pick("配置", "Profiles"),
            Self::Tools => lang.pick("工具", "Tools"),
            Self::Settings => lang.pick("设置", "Settings"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tool {
    Logs,
    Dns,
    Providers,
    Rules,
    Probe,
    Geo,
    Controllers,
}

impl Tool {
    pub const ALL: [Self; 7] = [
        Self::Logs,
        Self::Dns,
        Self::Providers,
        Self::Rules,
        Self::Probe,
        Self::Geo,
        Self::Controllers,
    ];

    pub fn name(self, lang: Lang) -> &'static str {
        match self {
            Self::Logs => lang.pick("日志", "Logs"),
            Self::Dns => lang.pick("DNS 查询", "DNS queries"),
            Self::Providers => lang.pick("提供者", "Providers"),
            Self::Rules => lang.pick("路由规则", "Routing rules"),
            Self::Probe => lang.pick("网络诊断", "Diagnostics"),
            Self::Geo => lang.pick("地理资源", "Geo resources"),
            Self::Controllers => lang.pick("控制器", "Controllers"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Panel {
    Groups,
    Nodes,
    Requests,
    Profiles,
    ToolMenu,
    ToolRows,
    Settings,
    Controls,
}

#[derive(Default)]
pub struct Cursor {
    pub index: usize,
    pub offset: usize,
    pub visible: usize,
    pub keys: Vec<String>,
    pub next_key: Option<String>,
}

impl Cursor {
    pub fn current(&self) -> Option<&str> {
        self.keys.get(self.index).map(String::as_str)
    }

    pub fn fit(&mut self, keys: Vec<String>, visible: usize) {
        let next_key = self.next_key.take();
        let new_index = next_key
            .as_deref()
            .or_else(|| self.current())
            .and_then(|key| keys.iter().position(|item| item == key));
        self.keys = keys;
        self.visible = visible.max(1);
        self.goto(new_index.unwrap_or(self.index));
    }

    pub fn goto(&mut self, index: usize) {
        self.index = index.min(self.keys.len().saturating_sub(1));
        if self.index < self.offset {
            self.offset = self.index;
        } else if self.index >= self.offset + self.visible.max(1) {
            self.offset = (self.index + 1).saturating_sub(self.visible.max(1));
        }
        self.offset = self
            .offset
            .min(self.keys.len().saturating_sub(self.visible));
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Sort {
    #[default]
    Original,
    Name,
    Delay,
}

impl Sort {
    pub fn name(self, lang: Lang) -> &'static str {
        match self {
            Self::Original => lang.pick("配置顺序", "Config order"),
            Self::Name => lang.pick("名称", "Name"),
            Self::Delay => lang.pick("延迟", "Latency"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RequestFilter {
    #[default]
    All,
    Active,
    Failed,
    Closed,
}

impl RequestFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Active, Self::Failed, Self::Closed];

    pub fn name(self, lang: Lang) -> &'static str {
        match self {
            Self::All => lang.pick("全部", "All"),
            Self::Active => lang.pick("活跃", "Active"),
            Self::Failed => lang.pick("失败", "Failed"),
            Self::Closed => lang.pick("已结束", "Closed"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RequestSort {
    #[default]
    Recent,
    Download,
    Upload,
    Rate,
    Duration,
}

impl RequestSort {
    pub fn next(self) -> Self {
        match self {
            Self::Recent => Self::Download,
            Self::Download => Self::Upload,
            Self::Upload => Self::Rate,
            Self::Rate => Self::Duration,
            Self::Duration => Self::Recent,
        }
    }

    pub fn name(self, l: Lang) -> &'static str {
        match self {
            Self::Recent => l.pick("最新", "Newest"),
            Self::Download => l.pick("下载量", "Downloaded"),
            Self::Upload => l.pick("上传量", "Uploaded"),
            Self::Rate => l.pick("实时速率", "Rate"),
            Self::Duration => l.pick("持续时间", "Duration"),
        }
    }

    fn key(self, request: &Request, now: u64) -> u64 {
        match self {
            Self::Recent => request.order,
            Self::Download => request.data.download,
            Self::Upload => request.data.upload,
            Self::Rate => request.rate,
            Self::Duration => request
                .ended
                .unwrap_or(now)
                .saturating_sub(request.received),
        }
    }
}

#[derive(Clone)]
pub struct Request {
    pub data: Connection,
    pub received: u64,
    pub ended: Option<u64>,
    pub failure: Option<String>,
    pub rate: u64,
    order: u64,
}

impl Request {
    pub fn status(&self) -> RequestFilter {
        if self.failure.is_some() {
            RequestFilter::Failed
        } else if self.ended.is_some() {
            RequestFilter::Closed
        } else {
            RequestFilter::Active
        }
    }
}

#[derive(Default)]
pub struct RequestFields {
    pub app: String,
    pub exit: String,
    pub rule: String,
    pub protocol: String,
}

#[derive(Clone)]
pub struct Record {
    pub title: String,
    pub summary: String,
    pub lines: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Search,
    AppFilter,
    ExitFilter,
    RuleFilter,
    ProtocolFilter,
    Import,
    NewName,
    Rename,
    Source,
    Dns,
    LogLevel,
    DelayUrl,
    DelayTimeout,
    Schedule,
    Bypass,
    ProbeUrl,
    Backup,
    Restore,
    WebDav,
    ExportProfile,
    ExportRequests,
    NewController,
    EditController,
}

impl Input {
    pub fn title(self, lang: Lang) -> &'static str {
        match self {
            Self::Search => lang.pick("搜索", "Search"),
            Self::AppFilter => lang.pick("来源应用筛选", "Filter by application"),
            Self::ExitFilter => lang.pick("出口筛选", "Filter by exit"),
            Self::RuleFilter => lang.pick("命中规则筛选", "Filter by rule"),
            Self::ProtocolFilter => lang.pick("协议筛选", "Filter by protocol"),
            Self::Import => lang.pick("导入配置", "Import profile"),
            Self::NewName => lang.pick("新建配置", "New profile"),
            Self::Rename => lang.pick("重命名配置", "Rename profile"),
            Self::Source => lang.pick("编辑订阅地址", "Edit subscription URL"),
            Self::Dns => lang.pick("发起 DNS 查询", "Run a DNS query"),
            Self::LogLevel => lang.pick("设置内核日志级别", "Set core log level"),
            Self::DelayUrl => lang.pick("测速 URL", "Latency test URL"),
            Self::DelayTimeout => lang.pick("测速超时（毫秒）", "Latency timeout (ms)"),
            Self::Schedule => lang.pick("订阅更新间隔（分钟）", "Subscription interval (minutes)"),
            Self::Bypass => lang.pick("系统代理绕过列表", "System proxy bypass list"),
            Self::ProbeUrl => lang.pick("连通性检测 URL", "Connectivity probe URL"),
            Self::Backup => lang.pick("保存本地备份", "Save local backup"),
            Self::Restore => lang.pick("恢复本地备份", "Restore local backup"),
            Self::WebDav => lang.pick("WebDAV 备份地址", "WebDAV backup URL"),
            Self::ExportProfile => lang.pick("导出有效 YAML", "Export effective YAML"),
            Self::ExportRequests => lang.pick("导出当前请求", "Export filtered requests"),
            Self::NewController => lang.pick("添加控制器", "Add controller"),
            Self::EditController => lang.pick("编辑控制器", "Edit controller"),
        }
    }

    pub fn hint(self, lang: Lang) -> &'static str {
        match self {
            Self::Search
            | Self::AppFilter
            | Self::ExitFilter
            | Self::RuleFilter
            | Self::ProtocolFilter => lang.pick(
                "不区分大小写，留空可清除条件。",
                "Case-insensitive. Leave empty to clear this filter.",
            ),
            Self::Import => lang.pick(
                "本地 YAML、订阅、安装链接，或粘贴分享链接（可多条）。",
                "Enter a YAML path, subscription, install link, or paste one or more share links.",
            ),
            Self::NewName | Self::Rename => lang.pick(
                "请输入 1 到 120 个字符。",
                "Enter a name up to 120 characters.",
            ),
            Self::Source => lang.pick(
                "新地址会在下次同步时生效。",
                "The new URL takes effect on the next sync.",
            ),
            Self::Dns => lang.pick(
                "输入域名与可选记录类型，例如 example.org AAAA",
                "Enter a hostname and optional type, e.g. example.org AAAA",
            ),
            Self::LogLevel => "debug / info / warning / error / silent",
            Self::DelayUrl | Self::ProbeUrl => {
                lang.pick("请输入完整的 HTTP(S) 地址。", "Enter the full HTTP(S) URL.")
            }
            Self::DelayTimeout => lang.pick("范围 250–30000 毫秒。", "Range 250–30000 ms."),
            Self::Schedule => lang.pick(
                "范围 0–43200 分钟。0 关闭定时更新。",
                "Range 0–43200 minutes. 0 disables automatic sync.",
            ),
            Self::Bypass => lang.pick(
                "用逗号分隔域名、IP 或 CIDR。",
                "Separate domains, IPs or CIDR ranges with commas.",
            ),
            Self::Backup | Self::ExportProfile | Self::ExportRequests => {
                lang.pick("输入一个新文件的路径。", "Enter a path for a new file.")
            }
            Self::Restore => lang.pick("输入备份文件路径。", "Enter the path to a TClash backup."),
            Self::NewController | Self::EditController => lang.pick(
                "名称 | 控制器 URL | 密钥环境变量名（可选）",
                "Name | Controller URL | Secret environment variable (optional)",
            ),
            Self::WebDav => lang.pick(
                "输入完整文件 URL，留空可清除设置。",
                "Enter the full file URL. Leave empty to clear it.",
            ),
        }
    }
}

#[derive(Clone)]
pub enum EditKind {
    Profile(String),
    New(String),
    Override,
    ProfileOverride(String),
    ProfileRules(String),
}

pub enum Dialog {
    Input {
        kind: Input,
        field: Box<TextArea<'static>>,
        error: Option<Fault>,
    },
    Editor {
        kind: EditKind,
        field: Box<TextArea<'static>>,
        original: String,
        find: Option<Box<TextArea<'static>>>,
        error: Option<Fault>,
    },
    Info {
        title: String,
        lines: Vec<String>,
        scroll: usize,
    },
    Confirm {
        title: &'static str,
        title_en: &'static str,
        body: &'static str,
        body_en: &'static str,
        choice: Confirm,
    },
}

pub enum Confirm {
    Delete(String),
    CloseAll,
    Restore(String),
    Upload,
    Download,
    Restart,
    FlushCache(bool),
    Rule(Box<Rule>, bool),
    DeleteController(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Page(Page),
    Help,
    Quit,
    Language,
    Theme,
    Mode(Mode),
    Tun,
    Lan,
    Core,
    Restart,
    SystemProxy,
    ActiveRequests,
    Open(Input),
    ClearFilters,
    Sort,
    SortRequests,
    HideTimeout,
    Favorite,
    FavoritesOnly,
    AutoSelect,
    FoldGroups,
    SetNode,
    TestNode,
    TestGroup,
    CycleFilter,
    PauseRequests,
    CloseRequest,
    CloseAll,
    Detail,
    Apply,
    Edit,
    Override,
    ProfileOverride,
    ProfileRules,
    PreviewProfile,
    ValidateProfile,
    Delete,
    Sync,
    SyncAll,
    AutoApply,
    Tool(Tool),
    FlushCache(bool),
    ToggleRule,
    ConnectController,
    DeleteController,
    LogFilter,
    ProviderRefresh,
    ProviderTest,
    GeoUpdate,
    Probe,
    PublicIp,
    Upload,
    Download,
    About,
    Confirm,
    Cancel,
    SaveEditor,
    FindEditor,
    NextMatch,
    PreviousMatch,
}

enum Done {
    Notice(&'static str, &'static str),
    Import(Profile),
    Synced {
        changed: Vec<(String, api::Subscription)>,
        failed: Vec<Fault>,
    },
    Applied(ActiveProfile),
    Reapplied(ActiveProfile, Option<Fault>),
    Rules(Vec<Rule>),
    Connected(Api, String),
    Restarted(Box<Managed>, Result<Option<String>>, Option<String>),
    Config(Value),
    Selected(String, String),
    Delays(Vec<(String, Latency)>),
    Dns(String, String, u128, Value),
    Probe(String, api::Probe, bool),
    Restore(Vec<u8>),
    Catalog(Catalog),
    Stopped(Box<Managed>, Result<()>),
}

struct ActiveProfile {
    id: Option<String>,
    yaml: String,
}

pub struct App {
    pub lang: Lang,
    pub page: Page,
    pub tool: Tool,
    pub store: Store,
    pub api: Api,
    pub managed: Option<Managed>,
    daemon_controller: Option<(String, String)>,
    pub current_controller: Option<String>,
    pub reconnect_requested: bool,
    pub system_proxy: SystemProxy,
    pub demo: bool,
    pub quit: bool,
    pub live: bool,
    pub ever_live: bool,
    pub connection_error: Option<Fault>,
    pub version: String,
    pub config: Config,
    pub traffic: Traffic,
    pub up_history: VecDeque<u64>,
    pub down_history: VecDeque<u64>,
    pub memory: u64,
    pub proxies: Proxies,
    pub providers: BTreeMap<String, Provider>,
    pub rule_providers: BTreeMap<String, Provider>,
    pub rules: Vec<Rule>,
    pub requests: HashMap<String, Request>,
    pub frozen_requests: Option<Vec<Request>>,
    pub logs: VecDeque<Log>,
    pub dns: Vec<Record>,
    pub probes: Vec<Record>,
    pub latencies: HashMap<String, Latency>,
    pub search: HashMap<String, String>,
    pub fields: RequestFields,
    pub request_filter: RequestFilter,
    pub sort: Sort,
    pub request_sort: RequestSort,
    pub favorites_only: bool,
    pub hide_timeout: bool,
    pub fold_groups: bool,
    pub log_filter: usize,
    pub focus: Panel,
    pub cursors: HashMap<Panel, Cursor>,
    pub dialog: Option<Dialog>,
    pub notice: Option<(&'static str, &'static str)>,
    pub error: Option<Fault>,
    pub busy: bool,
    refresh: Option<JoinHandle<()>>,
    pub updates: Option<mpsc::Sender<Update>>,
    jobs: mpsc::Sender<Result<Done>>,
    results: mpsc::Receiver<Result<Done>>,
    sequence: u64,
    active_profile: Option<ActiveProfile>,
    last_connections: Option<Instant>,
    last_sync: Instant,
    last_demo: Instant,
}

impl App {
    pub fn new(store: Store, api: Api, managed: Option<Managed>, lang: Lang) -> Self {
        let demo = store.ephemeral;
        let (jobs, results) = mpsc::channel(4);
        Self {
            store,
            api,
            managed,
            daemon_controller: None,
            current_controller: None,
            reconnect_requested: false,
            lang,
            demo,
            jobs,
            results,
            sequence: 0,
            active_profile: None,
            last_connections: None,
            page: Page::Overview,
            tool: Tool::Logs,
            system_proxy: SystemProxy::default(),
            live: false,
            ever_live: false,
            quit: false,
            connection_error: None,
            version: String::new(),
            config: Config::default(),
            traffic: Traffic::default(),
            up_history: VecDeque::new(),
            down_history: VecDeque::new(),
            memory: 0,
            proxies: BTreeMap::new(),
            providers: BTreeMap::new(),
            rule_providers: BTreeMap::new(),
            rules: Vec::new(),
            requests: HashMap::new(),
            frozen_requests: None,
            logs: VecDeque::new(),
            dns: Vec::new(),
            probes: Vec::new(),
            latencies: HashMap::new(),
            search: HashMap::new(),
            fields: RequestFields::default(),
            request_filter: RequestFilter::All,
            sort: Sort::Original,
            request_sort: RequestSort::Recent,
            favorites_only: false,
            hide_timeout: false,
            fold_groups: false,
            log_filter: 0,
            focus: Panel::Controls,
            cursors: HashMap::new(),
            dialog: None,
            notice: None,
            error: None,
            busy: false,
            refresh: None,
            updates: None,
            last_sync: Instant::now() - Duration::from_secs(20),
            last_demo: Instant::now(),
        }
    }

    /// An attached background core is not ours to stop, but its authenticated
    /// loopback controller must survive profile switches and rollback payloads.
    pub fn set_daemon_secret(&mut self, secret: String) -> Result<()> {
        self.daemon_controller = Some((self.api.managed_address()?, secret));
        Ok(())
    }

    fn profile_yaml(&self, profile: &Profile) -> Result<String> {
        let controller = self.managed.as_ref().map(Managed::controller).or_else(|| {
            self.daemon_controller
                .as_ref()
                .map(|(a, s)| (a.as_str(), s.as_str()))
        });
        core::payload(&self.store.data, Some(profile), controller)
    }

    pub fn initialize(&mut self) {
        if self.demo {
            crate::demo::populate(self);
        } else if self.managed.is_some()
            && let Err(error) = self.start_managed()
        {
            self.fail(error);
        }
    }

    fn start_managed(&mut self) -> Result<()> {
        if let Some(core) = &mut self.managed
            && let Some(yaml) = core.start(&self.store.data)?
        {
            self.active_profile = Some(ActiveProfile {
                id: self.store.data.active.clone(),
                yaml,
            });
            self.notice = None;
            self.error = None;
        }
        Ok(())
    }

    pub async fn shutdown(&mut self) -> Result<()> {
        // Let an in-flight controller or storage action finish before releasing the data lock.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(50);
        while self.busy
            && let Ok(Some(result)) = tokio::time::timeout_at(deadline, self.results.recv()).await
        {
            self.finish(result);
        }
        let proxy = self.system_proxy.restore();
        let stopped = match &mut self.managed {
            Some(core) => core.stop().await,
            None => Ok(()),
        };
        proxy.and(stopped)
    }

    pub fn cursor(&self, panel: Panel) -> Option<&Cursor> {
        self.cursors.get(&panel)
    }

    pub fn selected(&self, panel: Panel) -> Option<&str> {
        self.cursor(panel).and_then(Cursor::current)
    }

    pub fn group(&self) -> Option<&str> {
        self.selected(Panel::Groups)
            .filter(|key| self.proxies.contains_key(*key))
    }

    pub fn query(&self) -> &str {
        self.search
            .get(&self.search_key())
            .map_or("", String::as_str)
    }

    fn search_key(&self) -> String {
        match self.page {
            Page::Tools => format!("tools:{:?}", self.tool),
            other => format!("{other:?}"),
        }
    }

    pub fn latency(&self, name: &str) -> Latency {
        self.latencies
            .get(name)
            .copied()
            .or_else(|| self.proxies.get(name).map(api::Proxy::latency))
            .unwrap_or(Latency::Unknown)
    }

    pub fn is_favorite(&self, group: &str, name: &str) -> bool {
        self.store
            .data
            .favorites
            .get(group)
            .is_some_and(|nodes| nodes.contains(name))
    }

    pub fn groups(&self) -> Vec<String> {
        let query = self.query().to_lowercase();
        let mut groups = self
            .proxies
            .iter()
            .filter(|(name, proxy)| {
                !proxy.hidden
                    && proxy.all.as_ref().is_some_and(|members| {
                        includes(name, &query)
                            || members.iter().any(|member| includes(member, &query))
                    })
                    && (!self.favorites_only
                        || self
                            .store
                            .data
                            .favorites
                            .get(*name)
                            .is_some_and(|favorites| {
                                proxy.all.as_ref().is_some_and(|members| {
                                    members.iter().any(|member| favorites.contains(member))
                                })
                            }))
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        groups.sort_by_key(|name| name == "GLOBAL");
        groups
    }

    pub fn nodes(&self) -> Vec<String> {
        let Some((group, members)) = self
            .group()
            .and_then(|name| Some((name, self.proxies.get(name)?.all.as_ref()?)))
        else {
            return Vec::new();
        };
        let query = self.query().to_lowercase();
        let mut nodes: Vec<_> = members
            .iter()
            .filter(|name| {
                (includes(group, &query) || includes(name, &query))
                    && (!self.hide_timeout || self.latency(name) != Latency::Timeout)
                    && (!self.favorites_only || self.is_favorite(group, name))
            })
            .cloned()
            .collect();
        match self.sort {
            Sort::Name => nodes.sort_by_cached_key(|name| name.to_lowercase()),
            Sort::Delay => nodes.sort_by_key(|name| match self.latency(name) {
                Latency::Ms(ms) => (0, ms),
                Latency::Unknown => (1, 0),
                Latency::Timeout => (2, 0),
            }),
            Sort::Original => {}
        }
        nodes.sort_by_key(|name| !self.is_favorite(group, name));
        nodes
    }

    pub fn select_row(&mut self, panel: Panel, index: usize) {
        self.focus = panel;
        let cursor = self.cursors.entry(panel).or_default();
        let old = cursor.index;
        cursor.goto(index);
        let current = cursor.index;
        if panel == Panel::Groups && old != current {
            self.cursors.remove(&Panel::Nodes);
            self.fold_groups = false;
        }
        if panel == Panel::ToolMenu {
            let tool = Tool::ALL[current];
            if self.tool != tool {
                self.tool = tool;
                self.cursors.remove(&Panel::ToolRows);
                self.cursors.remove(&Panel::Controls);
            }
        }
    }

    fn set_page(&mut self, page: Page) {
        if page != self.page {
            self.page = page;
            self.cursors.remove(&Panel::Controls);
        }
        self.focus = match page {
            Page::Overview => Panel::Controls,
            Page::Proxies => Panel::Nodes,
            Page::Requests => Panel::Requests,
            Page::Profiles => Panel::Profiles,
            Page::Tools => Panel::ToolMenu,
            Page::Settings => Panel::Settings,
        };
    }

    pub fn request_list(&self) -> Vec<&Request> {
        let mut list: Vec<_> = match &self.frozen_requests {
            Some(items) => items.iter().collect(),
            None => self.requests.values().collect(),
        };
        let now = epoch();
        list.sort_unstable_by_key(|request| {
            std::cmp::Reverse((self.request_sort.key(request, now), request.order))
        });
        list
    }

    pub fn shown_requests(&self) -> Vec<&Request> {
        let search = self.query().to_lowercase();
        let app = self.fields.app.to_lowercase();
        let exit = self.fields.exit.to_lowercase();
        let rule = self.fields.rule.to_lowercase();
        let protocol = self.fields.protocol.to_lowercase();
        self.request_list()
            .into_iter()
            .filter(|request| {
                let data = &request.data;
                let metadata = &data.metadata;
                (self.request_filter == RequestFilter::All
                    || request.status() == self.request_filter)
                    && (includes(&data.destination(), &search)
                        || includes(&metadata.process, &search)
                        || includes(&metadata.source_ip, &search)
                        || includes(&data.rule, &search)
                        || data.chains.iter().any(|part| includes(part, &search))
                        || request
                            .failure
                            .as_ref()
                            .is_some_and(|error| includes(error, &search)))
                    && (includes(&metadata.process, &app) || includes(&metadata.process_path, &app))
                    && (exit.is_empty() || data.chains.iter().any(|part| includes(part, &exit)))
                    && (includes(&data.rule, &rule) || includes(&data.rule_payload, &rule))
                    && (includes(&metadata.network, &protocol)
                        || includes(&metadata.inbound, &protocol))
            })
            .collect()
    }

    pub fn update(&mut self, update: Update) {
        match update {
            Update::Live {
                version,
                config,
                connections,
            } => {
                self.live = true;
                self.ever_live = true;
                self.version = version;
                self.config = config;
                self.connection_error = None;
                if let Some(snapshot) = connections {
                    self.memory = snapshot.memory;
                    self.traffic.down_total = snapshot.download_total;
                    self.traffic.up_total = snapshot.upload_total;
                    self.connections(snapshot.connections);
                }
            }
            Update::Offline(error) => {
                if self.system_proxy.enabled()
                    && let Err(fault) = self.system_proxy.restore()
                {
                    self.fail(fault);
                }
                self.live = false;
                self.last_connections = None;
                if self.managed.is_none() {
                    self.active_profile = None;
                }
                self.traffic.up = 0;
                self.traffic.down = 0;
                self.connection_error = Some(error);
            }
            Update::Catalog(catalog) => self.catalog(catalog),
            Update::Traffic(traffic) => {
                if self.up_history.len() == SAMPLES {
                    self.up_history.pop_front();
                    self.down_history.pop_front();
                }
                self.up_history.push_back(traffic.up);
                self.down_history.push_back(traffic.down);
                self.traffic = traffic;
            }
            Update::Log(log) => {
                if let Some(failure) = log.dial_failure() {
                    self.sequence += 1;
                    let id = format!("fail-{}", self.sequence);
                    let data = Connection {
                        id: id.clone(),
                        metadata: api::Metadata {
                            host: failure.destination,
                            network: failure.network,
                            source_ip: failure.source,
                            ..Default::default()
                        },
                        chains: vec![failure.exit],
                        rule: failure.rule,
                        rule_payload: failure.rule_payload,
                        ..Default::default()
                    };
                    self.requests.insert(
                        id,
                        Request {
                            data,
                            received: log.at,
                            ended: Some(log.at),
                            failure: Some(failure.reason),
                            rate: 0,
                            order: self.sequence,
                        },
                    );
                    self.prune_requests();
                }
                self.logs.push_front(log);
                self.logs.truncate(LOG_LIMIT);
            }
        }
    }

    fn connections(&mut self, connections: Vec<Connection>) {
        let observed = epoch();
        let now = Instant::now();
        let interval = self
            .last_connections
            .replace(now)
            .map(|last| now.duration_since(last));
        let seen: HashSet<_> = connections.iter().map(|data| data.id.clone()).collect();
        for request in self.requests.values_mut() {
            if request.ended.is_none() && !seen.contains(&request.data.id) {
                request.ended = Some(observed);
                request.rate = 0;
            }
        }
        for data in connections {
            if let Some(request) = self.requests.get_mut(&data.id) {
                request.rate = interval
                    .filter(|time| !time.is_zero() && request.ended.is_none())
                    .map_or(0, |time| {
                        let delta = data
                            .download
                            .saturating_sub(request.data.download)
                            .saturating_add(data.upload.saturating_sub(request.data.upload));
                        (delta as f64 / time.as_secs_f64()) as u64
                    });
                request.data = data;
                request.ended = None;
            } else {
                self.sequence += 1;
                self.requests.insert(
                    data.id.clone(),
                    Request {
                        data,
                        received: observed,
                        ended: None,
                        failure: None,
                        rate: 0,
                        order: self.sequence,
                    },
                );
            }
        }
        self.prune_requests();
    }

    fn prune_requests(&mut self) {
        let mut ended: Vec<_> = self
            .requests
            .values()
            .filter(|request| request.ended.is_some())
            .map(|request| (request.order, request.data.id.clone()))
            .collect();
        if ended.len() > REQUEST_LIMIT {
            let trim = ended.len() - REQUEST_LIMIT;
            ended.sort_unstable_by_key(|(order, _)| *order);
            for (_, key) in ended.into_iter().take(trim) {
                self.requests.remove(&key);
            }
        }
    }

    fn catalog(&mut self, catalog: Catalog) {
        if let Some(value) = catalog.proxies {
            self.proxies = value;
        }
        if let Some(value) = catalog.providers {
            self.providers = value;
        }
        if let Some(value) = catalog.rule_providers {
            self.rule_providers = value;
        }
        if let Some(value) = catalog.rules {
            self.rules = value;
        }
    }

    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        while let Ok(result) = self.results.try_recv() {
            self.finish(result);
            changed = true;
        }
        if let Some(error) = self.managed.as_mut().and_then(Managed::check) {
            self.live = false;
            self.active_profile = None;
            let restore = self.system_proxy.restore();
            self.fail(restore.err().unwrap_or(error));
            changed = true;
        }
        if self.demo && self.last_demo.elapsed() >= Duration::from_secs(1) {
            self.last_demo = Instant::now();
            crate::demo::tick(self);
            changed = true;
        }
        if !self.busy
            && !self.demo
            && self.store.data.preferences.sync_minutes != 0
            && self.last_sync.elapsed() >= Duration::from_secs(20)
        {
            self.last_sync = Instant::now();
            let now = epoch();
            let interval = u64::from(self.store.data.preferences.sync_minutes) * 60;
            let due = self
                .store
                .data
                .profiles
                .iter()
                .filter(|profile| now.saturating_sub(profile.synced) >= interval)
                .filter_map(|profile| match &profile.source {
                    Source::Subscription(url) => Some((profile.id.clone(), url.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if !due.is_empty() {
                self.sync(due);
                changed = true;
            }
        }
        changed
    }

    pub fn succeed(&mut self, zh: &'static str, en: &'static str) {
        self.error = None;
        self.notice = Some((zh, en));
    }

    pub fn fail(&mut self, error: Fault) {
        self.notice = None;
        self.error = Some(error);
    }

    fn job(&mut self, task: impl std::future::Future<Output = Result<Done>> + Send + 'static) {
        self.busy = true;
        self.error = None;
        let sender = self.jobs.clone();
        tokio::spawn(async move {
            let _ = sender.send(task.await).await;
        });
    }

    fn require_live(&self) -> Result<()> {
        if self.live {
            Ok(())
        } else {
            Err(Fault::new(
                "请先连接或启动 mihomo",
                "Connect to or start mihomo first",
            ))
        }
    }

    fn finish(&mut self, result: Result<Done>) {
        self.busy = false;
        if let Err(error) = result.and_then(|outcome| self.apply_outcome(outcome)) {
            self.fail(error);
        }
    }

    fn apply_outcome(&mut self, outcome: Done) -> Result<()> {
        match outcome {
            Done::Notice(zh, en) => self.succeed(zh, en),
            Done::Stopped(managed, result) => {
                self.managed = Some(*managed);
                result?;
                self.live = false;
                self.active_profile = None;
                self.connection_error = None;
                self.succeed("内核已停止", "Core stopped");
            }
            Done::Catalog(catalog) => {
                self.catalog(catalog);
                self.succeed("提供者已更新", "Provider updated");
            }
            Done::Import(profile) => {
                let mut data = self.store.data.clone();
                let id = profile.id.clone();
                data.profiles.push(profile);
                self.store.commit(data)?;
                self.cursors.entry(Panel::Profiles).or_default().next_key = Some(id);
                self.succeed("配置已导入", "Profile imported");
            }
            Done::Synced { changed, failed } => self.finish_sync(changed, failed)?,
            Done::Applied(active) => {
                let mut data = self.store.data.clone();
                data.active = active.id.clone();
                let previous = self.active_profile.replace(active);
                if let Err(error) = self.store.commit(data) {
                    if !self.demo
                        && let Some(previous) = previous
                    {
                        let api = self.api.clone();
                        self.job(async move {
                            api.apply(&previous.yaml).await?;
                            Ok(Done::Reapplied(previous, Some(error)))
                        });
                        return Ok(());
                    }
                    return Err(error);
                }
                self.profile_applied();
                self.succeed("配置已应用", "Profile applied");
            }
            Done::Reapplied(active, failed) => {
                self.active_profile = Some(active);
                self.profile_applied();
                if let Some(error) = failed {
                    return Err(error);
                }
                self.succeed("订阅已更新并重新应用", "Subscription updated and reloaded");
            }
            Done::Restarted(core, result, id) => {
                self.managed = Some(*core);
                self.live = false;
                self.active_profile = result?.map(|yaml| ActiveProfile { id, yaml });
                self.latencies.clear();
                self.succeed("内核已重启", "Core restarted");
            }
            Done::Connected(api, name) => self.change_controller(api, name)?,
            Done::Rules(rules) => {
                self.rules = rules;
                self.succeed("运行时规则已更新", "Runtime rule updated");
            }
            Done::Config(change) => {
                let mut config = serde_json::to_value(&self.config).unwrap_or_default();
                if let (Some(config), Some(change)) = (config.as_object_mut(), change.as_object()) {
                    config.extend(change.clone());
                }
                if let Ok(config) = serde_json::from_value(config) {
                    self.config = config;
                }
                self.succeed("运行设置已更新", "Runtime setting updated");
            }
            Done::Selected(group, name) => {
                if let Some(proxy) = self.proxies.get_mut(&group) {
                    proxy.now = name;
                }
                self.succeed("节点已切换", "Node selected");
            }
            Done::Delays(delays) => {
                self.latencies.extend(delays);
                self.succeed("测速已完成", "Latency test complete");
            }
            Done::Dns(name, query, ms, answer) => {
                let title = format!("{name} · {query}");
                let summary = format!("RCODE {} · {ms} ms", answer["Status"]);
                let lines = serde_json::to_string_pretty(&answer)
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_owned)
                    .collect();
                self.dns.insert(
                    0,
                    Record {
                        title,
                        summary,
                        lines,
                    },
                );
                self.dns.truncate(100);
                self.succeed("已收到 DNS 响应", "DNS response received");
            }
            Done::Probe(label, result, ip) => {
                let summary = format!("HTTP {} · {} ms", result.status, result.milliseconds);
                let title = if ip {
                    let payload: Value = serde_json::from_str(&result.body).unwrap_or_default();
                    match payload.get("ip").and_then(Value::as_str) {
                        Some(ip) if ip.parse::<std::net::IpAddr>().is_ok() => ip.to_owned(),
                        _ => {
                            return Err(Fault::with(
                                "出口 IP 服务没有返回有效地址",
                                "Exit IP service did not return an address",
                                summary,
                            ));
                        }
                    }
                } else {
                    label
                };
                self.probes.insert(
                    0,
                    Record {
                        title,
                        summary: summary.clone(),
                        lines: vec![summary],
                    },
                );
                self.probes.truncate(60);
                self.succeed("检测已完成", "Probe complete");
            }
            Done::Restore(bytes) => {
                self.store.restore(&bytes)?;
                self.active_profile = None;
                self.lang = self.store.data.preferences.language.unwrap_or(self.lang);
                self.set_page(Page::Profiles);
                self.succeed(
                    "备份已恢复，应用配置后生效",
                    "Backup restored. Apply a profile to load it in mihomo",
                );
            }
        }
        Ok(())
    }

    fn change_controller(&mut self, api: Api, name: String) -> Result<()> {
        self.system_proxy.restore()?;
        if let Some(refresh) = self.refresh.take() {
            refresh.abort();
        }
        self.api = api;
        self.daemon_controller = None;
        self.current_controller = Some(name);
        self.reconnect_requested = true;
        self.live = false;
        self.ever_live = false;
        self.connection_error = None;
        self.version.clear();
        self.config = Config::default();
        self.traffic = Traffic::default();
        self.up_history.clear();
        self.down_history.clear();
        self.memory = 0;
        self.proxies.clear();
        self.rules.clear();
        self.providers.clear();
        self.rule_providers.clear();
        self.requests.clear();
        self.frozen_requests = None;
        self.logs.clear();
        self.dns.clear();
        self.probes.clear();
        self.latencies.clear();
        self.favorites_only = false;
        self.hide_timeout = false;
        self.fold_groups = false;
        self.fields = RequestFields::default();
        self.request_filter = RequestFilter::All;
        self.search
            .retain(|page, _| matches!(page.as_str(), "Profiles" | "tools:Controllers"));
        for panel in [Panel::Groups, Panel::Nodes, Panel::Requests] {
            self.cursors.remove(&panel);
        }
        self.last_connections = None;
        self.active_profile = None;
        self.succeed("已切换控制器", "Controller switched");
        Ok(())
    }

    fn profile_applied(&mut self) {
        self.latencies.clear();
        self.refresh_catalog();
    }

    fn finish_sync(
        &mut self,
        changed: Vec<(String, api::Subscription)>,
        failed: Vec<Fault>,
    ) -> Result<()> {
        let mut data = self.store.data.clone();
        let mut reload = false;
        let running = self
            .active_profile
            .as_ref()
            .and_then(|profile| profile.id.as_ref());
        for (id, download) in changed {
            if let Some(profile) = data.profiles.iter_mut().find(|profile| profile.id == id) {
                reload |= running == Some(&id) && profile.yaml != download.yaml;
                profile.yaml = download.yaml;
                profile.usage = download.usage;
                profile.synced = epoch();
            }
        }
        self.store.commit(data)?;
        let failed = failed.into_iter().next();
        if reload
            && self.live
            && self.store.data.preferences.auto_apply_subscriptions
            && let Some(id) = running
            && self.store.data.active.as_ref() == Some(id)
            && let Some(profile) = self.store.data.profile(id)
        {
            let yaml = self.profile_yaml(profile)?;
            let active = ActiveProfile {
                id: Some(id.clone()),
                yaml,
            };
            let api = self.api.clone();
            self.job(async move {
                api.apply(&active.yaml).await.map_err(|error| {
                    Fault::with(
                        "订阅已保存，但内核热加载失败",
                        "Subscription saved, but the core reload failed",
                        error.detail,
                    )
                })?;
                Ok(Done::Reapplied(active, failed))
            });
            return Ok(());
        }
        if let Some(error) = failed {
            return Err(error);
        }
        self.succeed(
            "订阅已更新，应用配置后生效",
            "Subscription updated. Apply the profile to use it now",
        );
        Ok(())
    }

    fn refresh_catalog(&mut self) {
        if self.demo {
            return;
        }
        if let Some(task) = self.refresh.take() {
            task.abort();
        }
        let api = self.api.clone();
        if let Some(sender) = self.updates.clone() {
            self.refresh = Some(tokio::spawn(async move {
                let catalog = api.catalog().await;
                let _ = sender.send(Update::Catalog(catalog)).await;
            }));
        }
    }

    pub fn dispatch(&mut self, action: Action) {
        if let Err(error) = self.act(action) {
            self.fail(error);
        }
    }

    fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Page(page) => self.set_page(page),
            Action::ActiveRequests => {
                self.set_page(Page::Requests);
                self.request_filter = RequestFilter::Active;
            }
            Action::Tool(tool) => self.select_row(
                Panel::ToolMenu,
                Tool::ALL.iter().position(|item| *item == tool).unwrap_or(0),
            ),
            Action::Quit => self.quit = true,
            Action::Help => self.help(),
            Action::About => self.about(),
            Action::Language | Action::Theme | Action::AutoApply => {
                let mut data = self.store.data.clone();
                if action == Action::Language {
                    data.preferences.language = Some(self.lang.swap());
                } else if action == Action::Theme {
                    data.preferences.theme = data.preferences.theme.next();
                } else {
                    data.preferences.auto_apply_subscriptions =
                        !data.preferences.auto_apply_subscriptions;
                }
                self.store.commit(data)?;
                if action == Action::Language {
                    self.lang = self.lang.swap();
                }
            }
            Action::Open(kind) => self.open(kind)?,
            Action::ClearFilters => {
                self.search.remove(&self.search_key());
                self.fields = RequestFields::default();
                self.request_filter = RequestFilter::All;
            }
            Action::Sort => {
                self.sort = match self.sort {
                    Sort::Original => Sort::Name,
                    Sort::Name => Sort::Delay,
                    Sort::Delay => Sort::Original,
                }
            }
            Action::HideTimeout => self.hide_timeout = !self.hide_timeout,
            Action::FavoritesOnly => self.favorites_only = !self.favorites_only,
            Action::SortRequests => self.request_sort = self.request_sort.next(),
            Action::FoldGroups => {
                self.fold_groups = !self.fold_groups;
                self.focus = if self.fold_groups {
                    Panel::Groups
                } else {
                    Panel::Nodes
                };
            }
            Action::CycleFilter => {
                let index = RequestFilter::ALL
                    .iter()
                    .position(|filter| *filter == self.request_filter)
                    .unwrap_or(0);
                self.request_filter = RequestFilter::ALL[(index + 1) % RequestFilter::ALL.len()];
            }
            Action::PauseRequests => {
                self.frozen_requests = if self.frozen_requests.is_some() {
                    None
                } else {
                    Some(self.request_list().into_iter().cloned().collect())
                };
            }
            Action::LogFilter => self.log_filter = (self.log_filter + 1) % 5,
            Action::Detail => self.detail()?,
            Action::Cancel => self.cancel(),
            Action::Confirm => self.confirm()?,
            Action::SaveEditor => self.save_editor()?,
            Action::FindEditor => {
                if let Some(Dialog::Editor { find, .. }) = &mut self.dialog {
                    *find = Some(Box::default());
                }
            }
            Action::NextMatch | Action::PreviousMatch => {
                if let Some(Dialog::Editor { field, .. }) = &mut self.dialog {
                    if action == Action::NextMatch {
                        field.search_forward(false);
                    } else {
                        field.search_back(false);
                    }
                }
            }
            _ => {
                if self.busy {
                    return Err(Fault::new(
                        "请等待当前操作完成",
                        "Wait for the current operation to finish",
                    ));
                }
                self.command(action)?;
            }
        }
        Ok(())
    }

    fn command(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Mode(mode) => self.patch(json!({"mode":mode.api()}))?,
            Action::Tun => {
                self.require_live()?;
                let enable = !self.config.tun.enable;
                if !self.demo {
                    core::check_tun(&self.api, enable)?;
                }
                self.patch(json!({"tun": {"enable": enable}}))?;
            }
            Action::Lan => self.patch(json!({"allow-lan": !self.config.allow_lan}))?,
            Action::Core => self.toggle_core()?,
            Action::Restart => {
                self.ask(
                    "重启托管内核",
                    "Restart the managed core",
                    "重启时会短暂断开连接。",
                    "Connections will briefly be interrupted.",
                    Confirm::Restart,
                );
            }
            Action::SystemProxy => self.toggle_system_proxy()?,
            Action::SetNode => self.set_node()?,
            Action::Favorite => self.toggle_favorite()?,
            Action::AutoSelect => self.auto_select()?,
            Action::TestNode | Action::TestGroup => self.test_delay(action == Action::TestGroup)?,
            Action::CloseRequest => {
                self.require_live()?;
                let id = self
                    .selected(Panel::Requests)
                    .ok_or_else(no_selection)?
                    .to_string();
                if self
                    .requests
                    .get(&id)
                    .is_none_or(|request| request.ended.is_some())
                {
                    return Err(Fault::new("此请求已结束", "This request is finished"));
                }
                if self.demo {
                    self.requests.get_mut(&id).unwrap().ended = Some(epoch());
                } else {
                    let api = self.api.clone();
                    self.job(async move {
                        api.write(Method::DELETE, &["connections", &id], None)
                            .await?;
                        Ok(Done::Notice("已请求关闭连接", "Connection close requested"))
                    });
                }
            }
            Action::CloseAll => self.ask(
                "关闭活跃连接",
                "Close active connections",
                "mihomo 将断开当前所有活跃连接。",
                "mihomo will disconnect every active connection.",
                Confirm::CloseAll,
            ),
            Action::Apply => self.apply_profile()?,
            Action::Edit => {
                let profile = self.profile()?;
                self.edit(EditKind::Profile(profile.id.clone()), &profile.yaml.clone());
            }
            Action::Override => self.edit(EditKind::Override, &self.store.data.overrides.clone()),
            Action::ProfileOverride => {
                let profile = self.profile()?;
                self.edit(
                    EditKind::ProfileOverride(profile.id.clone()),
                    &profile.overrides.clone(),
                );
            }
            Action::ProfileRules => {
                let profile = self.profile()?;
                self.edit(
                    EditKind::ProfileRules(profile.id.clone()),
                    &profile.extra_rules.join(
                        "
",
                    ),
                );
            }
            Action::PreviewProfile => {
                let profile = self.profile()?;
                let yaml = self.store.data.config(Some(profile))?;
                self.info(
                    format!(
                        "{} · {}",
                        self.lang.pick("有效配置", "Effective profile"),
                        profile.name
                    ),
                    yaml.lines().map(str::to_owned).collect(),
                );
            }
            Action::ValidateProfile => self.validate_profile()?,
            Action::Delete => {
                let profile = self.profile()?;
                if Some(&profile.id) == self.store.data.active.as_ref() {
                    return Err(Fault::new(
                        "请先应用另一份配置",
                        "Apply another profile before deleting this one",
                    ));
                }
                self.ask(
                    "删除配置",
                    "Delete profile",
                    "此配置将从 TClash 中删除。",
                    "This profile will be removed from TClash.",
                    Confirm::Delete(profile.id.clone()),
                );
            }
            Action::Sync => {
                let profile = self.profile()?;
                let Source::Subscription(url) = &profile.source else {
                    return Err(Fault::new("请选择远程订阅", "Select a remote subscription"));
                };
                self.sync(vec![(profile.id.clone(), url.clone())]);
            }
            Action::SyncAll => {
                let subscriptions = self
                    .store
                    .data
                    .profiles
                    .iter()
                    .filter_map(|profile| match &profile.source {
                        Source::Subscription(url) => Some((profile.id.clone(), url.clone())),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                if subscriptions.is_empty() {
                    return Err(Fault::new(
                        "没有可更新的订阅",
                        "There are no subscriptions to sync",
                    ));
                }
                self.sync(subscriptions);
            }
            Action::FlushCache(fake_ip) => {
                self.require_live()?;
                let (zh, en) = if fake_ip {
                    ("清空 Fake-IP 缓存", "Flush Fake-IP cache")
                } else {
                    ("清空 DNS 缓存", "Flush DNS cache")
                };
                self.ask(
                    zh,
                    en,
                    "后续请求会重新解析。",
                    "Subsequent requests will be resolved again.",
                    Confirm::FlushCache(fake_ip),
                );
            }
            Action::ToggleRule => {
                self.require_live()?;
                let rule = self.selected_rule()?.clone();
                let stats = rule
                    .extra
                    .as_ref()
                    .ok_or_else(api::rule_controls_unavailable)?;
                let disabled = !stats.disabled;
                let (zh, en) = if disabled {
                    ("暂停此规则", "Disable this rule")
                } else {
                    ("启用此规则", "Enable this rule")
                };
                self.ask(
                    zh,
                    en,
                    "此操作会影响内核中的实时分流。",
                    "This changes live routing in the core.",
                    Confirm::Rule(Box::new(rule), disabled),
                );
            }
            Action::ConnectController => self.connect_controller()?,
            Action::DeleteController => {
                let name = self.controller_bookmark()?.name.clone();
                self.ask(
                    "删除控制器书签",
                    "Delete controller bookmark",
                    "此书签将从配置库移除。",
                    "This removes the saved bookmark.",
                    Confirm::DeleteController(name),
                );
            }
            Action::ProviderRefresh | Action::ProviderTest => {
                self.provider(action == Action::ProviderTest)?
            }
            Action::GeoUpdate => {
                self.require_live()?;
                if self.demo {
                    self.succeed("已模拟地理库更新", "Simulated geo update");
                } else {
                    let api = self.api.clone();
                    self.job(async move {
                        api.write(Method::POST, &["configs", "geo"], None).await?;
                        Ok(Done::Notice("地理库更新请求已提交", "Geo update requested"))
                    });
                }
            }
            Action::Probe | Action::PublicIp => self.probe(action == Action::PublicIp)?,
            Action::Upload => self.ask(
                "上传 WebDAV 备份",
                "Upload WebDAV backup",
                "上传内容包含配置与订阅地址，将覆盖目标文件。",
                "This uploads profiles and subscription URLs and replaces the remote file.",
                Confirm::Upload,
            ),
            Action::Download => self.ask(
                "恢复 WebDAV 备份",
                "Restore WebDAV backup",
                "备份将替换本地配置与设置。",
                "The backup will replace local profiles and settings.",
                Confirm::Download,
            ),
            _ => {}
        }
        Ok(())
    }

    fn patch(&mut self, change: Value) -> Result<()> {
        self.require_live()?;
        if self.demo {
            self.apply_outcome(Done::Config(change))?;
        } else {
            let api = self.api.clone();
            self.job(async move {
                api.write(Method::PATCH, &["configs"], Some(change.clone()))
                    .await?;
                let actual: Value = api.get(&["configs"]).await?;
                if let Some(requested) = change["tun"]["enable"].as_bool()
                    && actual["tun"]["enable"].as_bool() != Some(requested)
                {
                    return Err(Fault::new(
                        "内核未切换 TUN，请查看日志和权限",
                        "Core did not switch TUN. Check logs and permissions",
                    ));
                }
                Ok(Done::Config(actual))
            });
        }
        Ok(())
    }

    fn toggle_core(&mut self) -> Result<()> {
        if self.demo {
            return Err(Fault::new(
                "演示模式中没有真实内核",
                "Demo mode has no real core",
            ));
        }
        let Some(managed) = &mut self.managed else {
            return Err(Fault::new(
                "外部内核由其服务管理；使用 --core 可托管本地内核",
                "The external core is managed by its service. Use --core to manage a local process",
            ));
        };
        if managed.running() {
            self.system_proxy.restore()?;
            let mut managed = self.managed.take().expect("managed core is present");
            self.job(async move {
                let result = managed.stop().await;
                Ok(Done::Stopped(Box::new(managed), result))
            });
        } else {
            self.start_managed()?;
        }
        Ok(())
    }

    fn restart_managed(&mut self) -> Result<()> {
        if self.managed.is_none() {
            return Err(Fault::new(
                "请使用 --core 托管本地内核",
                "Use --core to manage a local core",
            ));
        }
        self.system_proxy.restore()?;
        let mut core = self.managed.take().expect("managed core exists");
        let data = self.store.data.clone();
        self.job(async move {
            let result = match core.stop().await {
                Ok(()) => core.start(&data),
                Err(error) => Err(error),
            };
            Ok(Done::Restarted(Box::new(core), result, data.active))
        });
        Ok(())
    }

    fn toggle_system_proxy(&mut self) -> Result<()> {
        if self.system_proxy.enabled() {
            self.system_proxy.restore()?;
            self.succeed("已恢复原系统代理", "Previous system proxy restored");
            return Ok(());
        }
        self.require_live()?;
        if self.demo || !self.api.is_local() {
            return Err(Fault::new(
                "系统代理需要本地 mihomo",
                "System proxy needs a local mihomo controller",
            ));
        }
        let port = self.config.http_port().ok_or_else(no_http)?;
        let endpoint = self.api.proxy_address(port);
        self.system_proxy.enable(
            &endpoint,
            &self.store.data.preferences.bypass,
            self.config.mixed_port != 0,
        )?;
        self.succeed("系统代理已启用", "System proxy enabled");
        Ok(())
    }

    fn set_node(&mut self) -> Result<()> {
        self.require_live()?;
        let group = self.group().ok_or_else(no_selection)?.to_owned();
        let name = self
            .selected(Panel::Nodes)
            .ok_or_else(no_selection)?
            .to_string();
        if self.demo {
            self.apply_outcome(Done::Selected(group, name))?;
        } else {
            let api = self.api.clone();
            self.job(async move {
                api.select(&group, &name).await?;
                Ok(Done::Selected(group, name))
            });
        }
        Ok(())
    }

    fn toggle_favorite(&mut self) -> Result<()> {
        let group = self.group().ok_or_else(no_selection)?;
        let node = self.selected(Panel::Nodes).ok_or_else(no_selection)?;
        if self.proxies[group]
            .all
            .as_ref()
            .is_none_or(|nodes| !nodes.iter().any(|item| item == node))
        {
            return Err(no_selection());
        }
        let mut data = self.store.data.clone();
        let favorites = data.favorites.entry(group.to_owned()).or_default();
        let removed = favorites.remove(node);
        if !removed {
            favorites.insert(node.to_owned());
        }
        if favorites.is_empty() {
            data.favorites.remove(group);
        }
        self.store.commit(data)?;
        if removed {
            self.succeed("已取消收藏", "Favorite removed");
        } else {
            self.succeed("已收藏节点", "Node added to favorites");
        }
        Ok(())
    }

    fn auto_select(&mut self) -> Result<()> {
        self.require_live()?;
        let group = self.group().ok_or_else(no_selection)?.to_owned();
        if !matches!(
            self.proxies[&group].kind.as_str(),
            "URLTest" | "Fallback" | "LoadBalance" | "Smart"
        ) {
            return Err(Fault::new(
                "请选择自动策略组",
                "Select an automatic proxy group",
            ));
        }
        if self.demo {
            self.succeed("已恢复自动选择", "Automatic selection restored");
        } else {
            let api = self.api.clone();
            self.job(async move {
                api.write(Method::DELETE, &["proxies", &group], None)
                    .await?;
                Ok(Done::Notice(
                    "已恢复自动选择",
                    "Automatic selection restored",
                ))
            });
        }
        Ok(())
    }

    fn controller_bookmark(&self) -> Result<&model::ControllerBookmark> {
        let name = self.selected(Panel::ToolRows).ok_or_else(no_selection)?;
        self.store
            .data
            .controllers
            .iter()
            .find(|item| item.name == name)
            .ok_or_else(no_selection)
    }

    fn connect_controller(&mut self) -> Result<()> {
        if self.managed.is_some() {
            return Err(Fault::new(
                "请在外部控制器模式中切换书签",
                "Switch bookmarks in external-controller mode",
            ));
        }
        let bookmark = self.controller_bookmark()?;
        if self.demo {
            self.current_controller = Some(bookmark.name.clone());
            self.succeed("已模拟切换控制器", "Simulated controller switch");
        } else {
            let api = Api::new(bookmark.validate()?, bookmark.secret()?)?;
            let name = bookmark.name.clone();
            self.job(async move {
                tokio::try_join!(api.version(), api.get::<Config>(&["configs"]))?;
                Ok(Done::Connected(api, name))
            });
        }
        Ok(())
    }

    pub fn selected_rule(&self) -> Result<&Rule> {
        self.selected(Panel::ToolRows)
            .and_then(|key| key.parse::<usize>().ok())
            .and_then(|index| self.rules.get(index))
            .ok_or_else(no_selection)
    }

    fn test_delay(&mut self, all: bool) -> Result<()> {
        self.require_live()?;
        let group = self.group().ok_or_else(no_selection)?.to_owned();
        let names = if all {
            self.proxies[&group].all.clone().unwrap_or_default()
        } else {
            vec![self.selected(Panel::Nodes).ok_or_else(no_selection)?.into()]
        };
        if names.is_empty() {
            return Err(no_selection());
        }
        if self.demo {
            let delays = names
                .into_iter()
                .enumerate()
                .map(|(index, name)| {
                    (
                        name,
                        if index == 4 {
                            Latency::Timeout
                        } else {
                            Latency::Ms(42 + index as u64 * 29)
                        },
                    )
                })
                .collect();
            self.apply_outcome(Done::Delays(delays))?;
        } else {
            let api = self.api.clone();
            let preferences = self.store.data.preferences.clone();
            self.job(async move {
                let url = &preferences.test_url;
                let timeout = preferences.test_timeout_ms;
                let delays = if all {
                    let measured = api.group_delays(&group, url, timeout).await?;
                    names
                        .into_iter()
                        .map(|name| {
                            let latency = measured
                                .get(&name)
                                .filter(|ms| **ms > 0)
                                .map_or(Latency::Timeout, |ms| Latency::Ms(*ms));
                            (name, latency)
                        })
                        .collect()
                } else {
                    let name = names.into_iter().next().expect("one test node");
                    match api.delay(&name, url, timeout).await {
                        Ok(ms) => vec![(
                            name,
                            if ms == 0 {
                                Latency::Timeout
                            } else {
                                Latency::Ms(ms)
                            },
                        )],
                        Err(error)
                            if error.detail.starts_with("HTTP 504")
                                || error.detail.starts_with("HTTP 503") =>
                        {
                            vec![(name, Latency::Timeout)]
                        }
                        Err(error) => return Err(error),
                    }
                };
                Ok(Done::Delays(delays))
            });
        }
        Ok(())
    }

    fn profile(&self) -> Result<&Profile> {
        self.selected(Panel::Profiles)
            .and_then(|id| self.store.data.profile(id))
            .ok_or_else(no_selection)
    }

    fn apply_profile(&mut self) -> Result<()> {
        self.require_live()?;
        let profile = self.profile()?;
        let active = ActiveProfile {
            id: Some(profile.id.clone()),
            yaml: self.profile_yaml(profile)?,
        };
        if self.demo {
            self.apply_outcome(Done::Applied(active))?;
        } else {
            let api = self.api.clone();
            self.job(async move {
                api.apply(&active.yaml).await?;
                Ok(Done::Applied(active))
            });
        }
        Ok(())
    }

    fn validate_profile(&mut self) -> Result<()> {
        let profile = self.profile()?;
        let yaml = self.profile_yaml(profile)?;
        if self.demo {
            self.succeed("有效 YAML 格式正确", "Effective YAML parsed successfully");
        } else {
            let managed = self.managed.as_ref().ok_or_else(|| {
                Fault::new(
                    "使用 --core 提供本地 mihomo 可执行文件",
                    "Use --core to provide a local mihomo executable",
                )
            })?;
            let (mut command, input) = managed.prepare_check(&yaml)?;
            self.job(async move {
                let result = tokio::time::timeout(Duration::from_secs(20), command.output()).await;
                drop(input);
                let output = result
                    .map_err(|_| Fault::new("配置校验超时", "Configuration check timed out"))?
                    .map_err(Fault::io)?;
                if !output.status.success() {
                    let context = [output.stdout, output.stderr].concat();
                    let tail = String::from_utf8_lossy(&context);
                    let detail = tail
                        .lines()
                        .rev()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or_default()
                        .chars()
                        .take(300)
                        .collect::<String>();
                    return Err(Fault::with(
                        "mihomo 配置校验失败",
                        "mihomo rejected the configuration",
                        detail,
                    ));
                }
                Ok(Done::Notice(
                    "mihomo 配置校验通过",
                    "mihomo configuration check passed",
                ))
            });
        }
        Ok(())
    }

    fn sync(&mut self, due: Vec<(String, String)>) {
        use futures_util::{StreamExt, stream};
        self.job(async move {
            let results = stream::iter(due.into_iter().map(|(id, url)| async move {
                let yaml = api::download_profile(http_url(&url)?).await?;
                Ok((id, yaml))
            }))
            .buffer_unordered(4)
            .collect::<Vec<Result<(String, api::Subscription)>>>()
            .await;
            let mut changed = Vec::new();
            let mut failed = Vec::new();
            for result in results {
                match result {
                    Ok(value) => changed.push(value),
                    Err(error) => failed.push(error),
                }
            }
            Ok(Done::Synced { changed, failed })
        });
    }

    fn provider(&mut self, health: bool) -> Result<()> {
        self.require_live()?;
        let key = self.selected(Panel::ToolRows).ok_or_else(no_selection)?;
        let (kind, name) = key.split_once(':').ok_or_else(no_selection)?;
        if health && kind != "proxies" {
            return Err(Fault::new(
                "健康检测适用于代理提供者",
                "Health checks are available for proxy providers",
            ));
        }
        if self.demo {
            self.succeed("已模拟操作", "Simulated provider action");
        } else {
            let kind = kind.to_owned();
            let name = name.to_owned();
            let api = self.api.clone();
            self.job(async move {
                if health {
                    api.write(
                        Method::GET,
                        &["providers", &kind, &name, "healthcheck"],
                        None,
                    )
                    .await?;
                    Ok(Done::Notice("健康检测已触发", "Health check triggered"))
                } else {
                    api.write(Method::PUT, &["providers", &kind, &name], None)
                        .await?;
                    Ok(Done::Catalog(api.catalog().await))
                }
            });
        }
        Ok(())
    }

    fn probe(&mut self, public_ip: bool) -> Result<()> {
        self.require_live()?;
        let destination = if public_ip {
            "https://api.ipify.org?format=json"
        } else {
            &self.store.data.preferences.probe_url
        };
        let url = http_url(destination)?;
        let label = url.host_str().unwrap_or("HTTP").to_owned();
        if self.demo {
            let result = api::Probe {
                status: if public_ip { 200 } else { 204 },
                milliseconds: 78,
                body: r#"{"ip":"203.0.113.24"}"#.into(),
            };
            self.apply_outcome(Done::Probe(label, result, public_ip))?;
        } else {
            let proxy = self
                .api
                .proxy_address(self.config.http_port().ok_or_else(no_http)?);
            self.job(async move {
                let result = api::probe(proxy, url, public_ip).await?;
                Ok(Done::Probe(label, result, public_ip))
            });
        }
        Ok(())
    }

    fn open(&mut self, kind: Input) -> Result<()> {
        let prefs = &self.store.data.preferences;
        let text = match kind {
            Input::Search => self.query().to_owned(),
            Input::AppFilter => self.fields.app.clone(),
            Input::ExitFilter => self.fields.exit.clone(),
            Input::RuleFilter => self.fields.rule.clone(),
            Input::ProtocolFilter => self.fields.protocol.clone(),
            Input::EditController => {
                let bookmark = self.controller_bookmark()?;
                format!(
                    "{} | {} | {}",
                    bookmark.name,
                    bookmark.url,
                    bookmark.secret_env.as_deref().unwrap_or("")
                )
            }
            Input::Rename => self.profile()?.name.clone(),
            Input::Source => {
                let Source::Subscription(url) = &self.profile()?.source else {
                    return Err(Fault::new("请选择远程订阅", "Select a remote subscription"));
                };
                url.clone()
            }
            Input::LogLevel => self.config.log_level.clone(),
            Input::DelayUrl => prefs.test_url.clone(),
            Input::DelayTimeout => prefs.test_timeout_ms.to_string(),
            Input::Schedule => prefs.sync_minutes.to_string(),
            Input::Bypass => prefs.bypass.clone(),
            Input::ProbeUrl => prefs.probe_url.clone(),
            Input::WebDav => prefs.webdav_url.clone(),
            _ => String::new(),
        };
        let mut field = TextArea::new(vec![text]);
        field.move_cursor(tui_textarea::CursorMove::End);
        self.dialog = Some(Dialog::Input {
            kind,
            field: Box::new(field),
            error: None,
        });
        Ok(())
    }

    fn submit(&mut self, kind: Input, text: String) -> Result<()> {
        let text = text.trim().to_owned();
        let mut data = self.store.data.clone();
        match kind {
            Input::Search => {
                self.search.insert(self.search_key(), text);
            }
            Input::AppFilter => self.fields.app = text,
            Input::ExitFilter => self.fields.exit = text,
            Input::RuleFilter => self.fields.rule = text,
            Input::ProtocolFilter => self.fields.protocol = text,
            Input::Import => {
                if text.is_empty() {
                    return Err(no_selection());
                }
                self.job(async move { Ok(Done::Import(api::import(text).await?)) });
            }
            Input::NewName => {
                validate_name(&text)?;
                self.edit(EditKind::New(text), DEFAULT_CONFIG);
            }
            Input::NewController | Input::EditController => {
                let bookmark = model::ControllerBookmark::parse(&text)?;
                let old = if kind == Input::EditController {
                    Some(self.controller_bookmark()?.name.clone())
                } else {
                    None
                };
                if data
                    .controllers
                    .iter()
                    .any(|item| item.name == bookmark.name && Some(&item.name) != old.as_ref())
                {
                    return Err(Fault::new(
                        "控制器名称已存在",
                        "Controller name already exists",
                    ));
                }
                let name = bookmark.name.clone();
                if let Some(existing) = old
                    .as_ref()
                    .and_then(|name| data.controllers.iter_mut().find(|item| item.name == *name))
                {
                    *existing = bookmark;
                } else {
                    data.controllers.push(bookmark);
                }
                self.store.commit(data)?;
                if old.is_some() && self.current_controller == old {
                    // The stored endpoint may also have changed; identify it after a reconnect.
                    self.current_controller = None;
                }
                self.cursors.entry(Panel::ToolRows).or_default().next_key = Some(name);
                self.succeed("已保存控制器书签", "Controller bookmark saved");
            }
            Input::Rename => {
                validate_name(&text)?;
                let id = &self.profile()?.id;
                if let Some(profile) = data.profiles.iter_mut().find(|profile| &profile.id == id) {
                    profile.name = text;
                }
                self.store.commit(data)?;
            }
            Input::Source => {
                let url = http_url(&text)?;
                let id = &self.profile()?.id;
                if let Some(profile) = data.profiles.iter_mut().find(|profile| &profile.id == id) {
                    profile.source = Source::Subscription(url.into());
                    profile.usage = None;
                    profile.synced = 0;
                }
                self.store.commit(data)?;
            }
            Input::Dns => {
                self.require_live()?;
                let mut pieces = text.split_whitespace();
                let Some(name) = pieces.next() else {
                    return Err(no_selection());
                };
                let record = pieces.next().unwrap_or("A").to_ascii_uppercase();
                if pieces.next().is_some() || !record.chars().all(|ch| ch.is_ascii_alphanumeric()) {
                    return Err(Fault::new(
                        "请输入一个域名与记录类型",
                        "Enter one hostname and record type",
                    ));
                }
                let name = name.to_owned();
                if self.demo {
                    let answer = json!({"Status":0, "Answer":[{"name":name,"type":1,"TTL":120,"data":"192.0.2.20"}]});
                    self.apply_outcome(Done::Dns(name, record, 18, answer))?;
                } else {
                    let api = self.api.clone();
                    self.job(async move {
                        let start = Instant::now();
                        let answer = api.dns(&name, &record).await?;
                        Ok(Done::Dns(name, record, start.elapsed().as_millis(), answer))
                    });
                }
            }
            Input::LogLevel => {
                if !["debug", "info", "warning", "error", "silent"].contains(&text.as_str()) {
                    return Err(Fault::new("日志级别无效", "Invalid log level"));
                }
                self.patch(json!({"log-level":text}))?;
            }
            Input::DelayUrl | Input::ProbeUrl => {
                let url = http_url(&text)?.to_string();
                if kind == Input::DelayUrl {
                    data.preferences.test_url = url;
                } else {
                    data.preferences.probe_url = url;
                }
                self.store.commit(data)?;
            }
            Input::DelayTimeout => {
                data.preferences.test_timeout_ms = text
                    .parse()
                    .ok()
                    .filter(|ms| (250..=30_000).contains(ms))
                    .ok_or_else(|| {
                        Fault::new("请输入 250 到 30000", "Enter a number from 250 to 30000")
                    })?;
                self.store.commit(data)?;
            }
            Input::Schedule => {
                data.preferences.sync_minutes = text
                    .parse()
                    .ok()
                    .filter(|minutes| *minutes <= 43_200)
                    .ok_or_else(|| {
                        Fault::new("请输入 0 到 43200", "Enter a number from 0 to 43200")
                    })?;
                self.store.commit(data)?;
            }
            Input::Bypass => {
                data.preferences.bypass = text;
                self.store.commit(data)?;
            }
            Input::Backup => {
                let backup = self.store.backup()?;
                self.job(async move {
                    model::write_private(Path::new(&text), &backup, false)?;
                    Ok(Done::Notice("备份已写入", "Backup saved"))
                });
            }
            Input::ExportProfile => {
                let profile = self.profile()?;
                let yaml = self.store.data.config(Some(profile))?;
                self.export(text, yaml.into_bytes(), ("配置已导出", "Profile exported"));
            }
            Input::ExportRequests => {
                let entries = self.shown_requests().into_iter().map(|item| {
                    json!({
                        "status": if item.failure.is_some() { "failed" } else if item.ended.is_some() { "closed" } else { "active" },
                        "connection": item.data,
                        "firstSeen": item.received,
                        "closedAt": item.ended,
                        "failure": item.failure,
                        "bytesPerSecond": item.rate,
                    })
                }).collect::<Vec<_>>();
                let bytes =
                    serde_json::to_vec_pretty(&json!({"capturedAt": epoch(), "requests": entries}))
                        .map_err(|error| {
                            Fault::with("请求导出失败", "Could not export requests", error)
                        })?;
                self.export(text, bytes, ("请求已导出", "Requests exported"));
            }
            Input::Restore => {
                self.ask(
                    "恢复本地备份",
                    "Restore local backup",
                    "备份将替换本地配置与设置。",
                    "The backup will replace local profiles and settings.",
                    Confirm::Restore(text),
                );
            }
            Input::WebDav => {
                data.preferences.webdav_url = if text.is_empty() {
                    text
                } else {
                    http_url(&text)?.into()
                };
                self.store.commit(data)?;
            }
        }
        Ok(())
    }

    fn export(&mut self, path: String, bytes: Vec<u8>, notice: (&'static str, &'static str)) {
        self.job(async move {
            model::write_private(Path::new(&path), &bytes, false)?;
            Ok(Done::Notice(notice.0, notice.1))
        });
    }

    fn edit(&mut self, kind: EditKind, text: &str) {
        let mut field = TextArea::new(text.split('\n').map(str::to_owned).collect());
        field.set_tab_length(2);
        field.set_max_histories(120);
        self.dialog = Some(Dialog::Editor {
            kind,
            field: Box::new(field),
            original: text.into(),
            find: None,
            error: None,
        });
    }

    fn save_editor(&mut self) -> Result<()> {
        if self.busy {
            return Err(Fault::new(
                "请等待当前操作完成",
                "Wait for the current operation to finish",
            ));
        }
        let Some(Dialog::Editor { kind, field, .. }) = self.dialog.as_ref() else {
            return Ok(());
        };
        let text = field.lines().join("\n");
        let mut data = self.store.data.clone();
        let result = (|| -> Result<Option<String>> {
            match kind {
                EditKind::ProfileRules(_) => {}
                EditKind::ProfileOverride(_) | EditKind::Override if text.trim().is_empty() => {}
                _ => {
                    model::parse_yaml(&text)?;
                }
            }
            let new_id = match kind {
                EditKind::Profile(id) => {
                    let profile = data
                        .profiles
                        .iter_mut()
                        .find(|profile| &profile.id == id)
                        .ok_or_else(no_selection)?;
                    profile.yaml = text;
                    None
                }
                EditKind::New(name) => {
                    let profile = Profile::new(name.clone(), text, Source::Custom)?;
                    let id = profile.id.clone();
                    data.profiles.push(profile);
                    Some(id)
                }
                EditKind::ProfileOverride(id) | EditKind::ProfileRules(id) => {
                    let profile = data
                        .profiles
                        .iter_mut()
                        .find(|item| item.id == *id)
                        .ok_or_else(no_selection)?;
                    if matches!(kind, EditKind::ProfileOverride(_)) {
                        profile.overrides = text;
                    } else {
                        let rules = text
                            .lines()
                            .map(str::trim)
                            .filter(|line| !line.is_empty() && !line.starts_with('#'))
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        model::validate_rules(&rules)?;
                        profile.extra_rules = rules;
                    }
                    data.config(data.profile(id))?;
                    None
                }
                EditKind::Override => {
                    data.overrides = text;
                    None
                }
            };
            self.store.commit(data)?;
            Ok(new_id)
        })();
        match result {
            Err(fault) => {
                if let Some(Dialog::Editor { error, .. }) = &mut self.dialog {
                    *error = Some(fault);
                }
            }
            Ok(id) => {
                if let Some(id) = id {
                    self.cursors.entry(Panel::Profiles).or_default().next_key = Some(id);
                }
                self.dialog = None;
                self.succeed(
                    "YAML 已保存，应用配置后生效",
                    "YAML saved. Apply a profile to use the changes",
                );
            }
        }
        Ok(())
    }

    fn ask(
        &mut self,
        title: &'static str,
        title_en: &'static str,
        body: &'static str,
        body_en: &'static str,
        choice: Confirm,
    ) {
        self.dialog = Some(Dialog::Confirm {
            title,
            title_en,
            body,
            body_en,
            choice,
        });
    }

    fn confirm(&mut self) -> Result<()> {
        match self.dialog.take() {
            Some(Dialog::Input { kind, field, .. }) => {
                if self.busy {
                    self.dialog = Some(Dialog::Input {
                        kind,
                        field,
                        error: Some(Fault::new(
                            "请等待当前操作完成",
                            "Wait for the current operation to finish",
                        )),
                    });
                } else if let Err(error) = self.submit(kind, field.lines().join("")) {
                    self.dialog = Some(Dialog::Input {
                        kind,
                        field,
                        error: Some(error),
                    });
                }
            }
            Some(Dialog::Editor {
                kind,
                mut field,
                original,
                find: Some(find),
                ..
            }) => {
                let pattern = find.lines().join("");
                let error = field
                    .set_search_pattern(&pattern)
                    .err()
                    .map(|error| Fault::with("无效的搜索表达式", "Invalid search pattern", error));
                if error.is_none() && !pattern.is_empty() && !field.search_forward(true) {
                    self.dialog = Some(Dialog::Editor {
                        kind,
                        field,
                        original,
                        find: None,
                        error: Some(Fault::new("未找到匹配项", "No matches found")),
                    });
                } else {
                    self.dialog = Some(Dialog::Editor {
                        kind,
                        field,
                        original,
                        find: error.is_some().then_some(find),
                        error,
                    });
                }
            }
            Some(Dialog::Confirm { choice, .. }) => {
                if self.busy {
                    return Err(Fault::new(
                        "请等待当前操作完成",
                        "Wait for the current operation to finish",
                    ));
                }
                self.confirm_choice(choice)?;
            }
            Some(Dialog::Info { .. }) | None => {}
            editor => self.dialog = editor,
        }
        Ok(())
    }

    fn confirm_choice(&mut self, choice: Confirm) -> Result<()> {
        match choice {
            Confirm::Delete(id) => {
                let mut data = self.store.data.clone();
                data.profiles.retain(|profile| profile.id != id);
                self.store.commit(data)?;
                self.succeed("配置已删除", "Profile deleted");
            }
            Confirm::CloseAll => {
                self.require_live()?;
                if self.demo {
                    self.connections(Vec::new());
                } else {
                    let api = self.api.clone();
                    self.job(async move {
                        api.write(Method::DELETE, &["connections"], None).await?;
                        Ok(Done::Notice(
                            "已请求关闭全部连接",
                            "Requested closure of all connections",
                        ))
                    });
                }
            }
            Confirm::Restart => self.restart_managed()?,
            Confirm::FlushCache(fake_ip) => {
                self.require_live()?;
                if self.demo {
                    self.succeed("已模拟清空缓存", "Simulated cache flush");
                } else {
                    let api = self.api.clone();
                    self.job(async move {
                        let key = if fake_ip { "fakeip" } else { "dns" };
                        api.write(Method::POST, &["cache", key, "flush"], None)
                            .await?;
                        Ok(Done::Notice("缓存已清空", "Cache flushed"))
                    });
                }
            }
            Confirm::Rule(rule, disabled) => {
                self.require_live()?;
                if self.demo {
                    if let Some(current) =
                        self.rules.iter_mut().find(|item| item.index == rule.index)
                        && let Some(stats) = current.extra.as_mut()
                    {
                        stats.disabled = disabled;
                    }
                    self.succeed("运行时规则已更新", "Runtime rule updated");
                } else {
                    let api = self.api.clone();
                    self.job(
                        async move { Ok(Done::Rules(api.toggle_rule(&rule, disabled).await?)) },
                    );
                }
            }
            Confirm::DeleteController(name) => {
                let mut data = self.store.data.clone();
                data.controllers.retain(|item| item.name != name);
                self.store.commit(data)?;
                if self.current_controller.as_ref() == Some(&name) {
                    self.current_controller = None;
                }
                self.succeed("已删除控制器书签", "Controller bookmark deleted");
            }
            Confirm::Restore(path) => self.job(async move {
                let bytes = model::read_bounded(Path::new(&path), MAX_STATE)?;
                Ok(Done::Restore(bytes))
            }),
            Confirm::Upload => {
                let url = self.store.data.preferences.webdav_url.clone();
                let bytes = self.store.backup()?;
                self.job(async move {
                    api::webdav(&url, Some(bytes)).await?;
                    Ok(Done::Notice("备份已上传", "Backup uploaded"))
                });
            }
            Confirm::Download => {
                let url = self.store.data.preferences.webdav_url.clone();
                self.job(async move { Ok(Done::Restore(api::webdav(&url, None).await?)) });
            }
        }
        Ok(())
    }

    fn cancel(&mut self) {
        if let Some(Dialog::Editor {
            find,
            field,
            original,
            error,
            ..
        }) = &mut self.dialog
        {
            if find.take().is_some() {
                *error = None;
                return;
            }
            if field.lines().join("\n") != *original {
                let warning = Fault::new(
                    "有未保存的修改，再按一次 Esc 放弃",
                    "Unsaved changes. Press Esc again to discard",
                );
                if error.as_ref().map(|current| current.display(self.lang))
                    != Some(warning.display(self.lang))
                {
                    *error = Some(warning);
                    return;
                }
            }
        }
        self.dialog = None;
    }

    pub fn log_rows(&self) -> Vec<(String, &Log)> {
        let search = self.query().to_lowercase();
        self.logs
            .iter()
            .enumerate()
            .filter(|(_, log)| {
                (self.log_filter == 0 || log_index(&log.level) == self.log_filter)
                    && (includes(&log.payload, &search) || includes(&log.level, &search))
            })
            .map(|(index, log)| {
                (
                    format!(
                        "{}:{index}:{}",
                        log.at,
                        log.payload.chars().take(64).collect::<String>()
                    ),
                    log,
                )
            })
            .collect()
    }

    pub fn profile_rows(&self) -> impl Iterator<Item = &Profile> {
        let search = self.query().to_lowercase();
        self.store.data.profiles.iter().filter(move |profile| {
            includes(&profile.name, &search)
                || matches!(&profile.source, Source::Subscription(url) if url::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).is_some_and(|host| includes(&host, &search)))
        })
    }

    fn detail(&mut self) -> Result<()> {
        let l = self.lang;
        let (title, lines) = match self.page {
            Page::Requests => {
                let id = self.selected(Panel::Requests).ok_or_else(no_selection)?;
                let list = self.request_list();
                let request = list
                    .into_iter()
                    .find(|item| item.data.id == id)
                    .ok_or_else(no_selection)?;
                let data = &request.data;
                let meta = &data.metadata;
                let empty = |text: &str| {
                    if text.is_empty() {
                        "—".to_owned()
                    } else {
                        text.to_owned()
                    }
                };
                let mut lines = vec![
                    format!("{}  {}", l.pick("状态", "Status"), request.status().name(l)),
                    format!(
                        "{}  {} / {}",
                        l.pick("协议", "Protocol"),
                        empty(&meta.network),
                        empty(&meta.inbound)
                    ),
                    format!(
                        "{}  {} {}",
                        l.pick("来源", "Source"),
                        empty(&meta.source_ip),
                        meta.source_port
                    ),
                    format!("{}  {}", l.pick("应用", "App"), empty(&meta.process)),
                    format!(
                        "{}  {}",
                        l.pick("进程路径", "Process path"),
                        empty(&meta.process_path)
                    ),
                    format!(
                        "{}  {}",
                        l.pick("出口链", "Exit chain"),
                        data.chains.join(" > ")
                    ),
                    format!(
                        "{}  {} {}",
                        l.pick("命中规则", "Matched rule"),
                        data.rule,
                        data.rule_payload
                    ),
                    format!(
                        "{}  {}    {}  {}",
                        l.pick("下载", "Down"),
                        size(data.download),
                        l.pick("上传", "Up"),
                        size(data.upload)
                    ),
                    String::new(),
                    format!(
                        "{}  {}/s",
                        l.pick("速率", "Current rate"),
                        size(request.rate)
                    ),
                    l.pick("时间线", "Timeline").into(),
                    format!(
                        "{}  {}",
                        l.pick("内核开始", "Core start"),
                        empty(&data.start)
                    ),
                    format!(
                        "{}  {} UTC",
                        l.pick("首次观测", "First seen"),
                        clock(request.received)
                    ),
                ];
                if let Some(end) = request.ended {
                    lines.push(format!(
                        "{}  {} UTC",
                        l.pick("结束观测", "End observed"),
                        clock(end)
                    ));
                }
                if let Some(reason) = &request.failure {
                    lines.push(format!("{}  {}", l.pick("失败原因", "Failure"), reason));
                }
                (data.destination(), lines)
            }
            Page::Profiles => {
                let profile = self.profile()?;
                let mut lines = vec![
                    format!("{}  {}", l.pick("来源", "Source"), profile.source.name(l)),
                    format!(
                        "{}  {}",
                        l.pick("大小", "Size"),
                        size(profile.yaml.len() as u64)
                    ),
                ];
                if let Source::Subscription(url) = &profile.source {
                    let host = http_url(url)?.host_str().unwrap_or("—").to_owned();
                    lines.push(format!(
                        "{}  {host}",
                        l.pick("订阅主机", "Subscription host")
                    ));
                }
                if let Some(usage) = &profile.usage {
                    let transferred = size(usage.transferred());
                    let quota = if usage.total > 0 {
                        size(usage.total)
                    } else {
                        "—".into()
                    };
                    lines.push(format!(
                        "{}  {transferred} / {quota}",
                        l.pick("用量", "Usage")
                    ));
                    if let Some(expiration) = usage.expires {
                        let now = epoch();
                        let days = expiration.saturating_sub(now).div_ceil(86_400);
                        let expires = if expiration <= now {
                            l.pick("已到期", "Expired").to_owned()
                        } else {
                            format!(
                                "{} {days} {}",
                                l.pick("剩余", "Remaining"),
                                l.pick("天", "days")
                            )
                        };
                        lines.push(format!("{}  {expires}", l.pick("有效期", "Validity")));
                    }
                }
                (profile.name.clone(), lines)
            }
            Page::Tools => {
                let key = self.selected(Panel::ToolRows).ok_or_else(no_selection)?;
                match self.tool {
                    Tool::Logs => {
                        let log = self
                            .log_rows()
                            .into_iter()
                            .find(|(id, _)| id == key)
                            .map(|(_, log)| log)
                            .ok_or_else(no_selection)?;
                        (
                            format!("{} UTC · {}", clock(log.at), log_name(&log.level, l)),
                            vec![log.payload.clone()],
                        )
                    }
                    Tool::Dns | Tool::Probe => {
                        let index = key.parse::<usize>().map_err(|_| no_selection())?;
                        let records = if self.tool == Tool::Dns {
                            &self.dns
                        } else {
                            &self.probes
                        };
                        if self.tool == Tool::Dns && index >= self.dns.len() {
                            let log = self
                                .logs
                                .iter()
                                .filter(|log| dns_log(log))
                                .nth(index - self.dns.len())
                                .ok_or_else(no_selection)?;
                            (
                                format!("DNS · {} UTC", clock(log.at)),
                                vec![log.payload.clone()],
                            )
                        } else {
                            let record = records.get(index).ok_or_else(no_selection)?;
                            (record.title.clone(), record.lines.clone())
                        }
                    }
                    Tool::Providers => {
                        let (kind, name) = key.split_once(':').ok_or_else(no_selection)?;
                        let (providers, what) = if kind == "rules" {
                            (&self.rule_providers, l.pick("规则", "Rules"))
                        } else {
                            (&self.providers, l.pick("节点", "Nodes"))
                        };
                        let provider = providers.get(name).ok_or_else(no_selection)?;
                        let mut lines = vec![
                            format!(
                                "{}  {} / {}",
                                l.pick("类型", "Type"),
                                provider.kind,
                                provider.vehicle_type
                            ),
                            format!("{}  {}", l.pick("更新时间", "Updated"), provider.updated_at),
                            format!(
                                "{what}  {}",
                                if kind == "rules" {
                                    provider.rule_count
                                } else {
                                    provider.proxies.len()
                                }
                            ),
                        ];
                        lines.extend(provider.proxies.iter().map(|proxy| proxy.name.clone()));
                        (name.to_owned(), lines)
                    }
                    Tool::Rules => {
                        let rule = self.selected_rule()?;
                        let mut lines = vec![
                            rule.payload.clone(),
                            format!("{}  {}", l.pick("出口", "Exit"), rule.proxy),
                        ];
                        if let Some(extra) = &rule.extra {
                            lines.push(
                                l.pick(
                                    if extra.disabled {
                                        "当前已暂停"
                                    } else {
                                        "当前已启用"
                                    },
                                    if extra.disabled {
                                        "Currently disabled"
                                    } else {
                                        "Currently enabled"
                                    },
                                )
                                .into(),
                            );
                            lines.push(format!(
                                "{} {}   {} {}",
                                l.pick("命中", "Hits"),
                                extra.hit_count,
                                l.pick("未命中", "Misses"),
                                extra.miss_count
                            ));
                            lines.push(format!(
                                "{}  {}",
                                l.pick("上次命中", "Last hit"),
                                extra.hit_at
                            ));
                        }
                        (rule.notation().to_owned(), lines)
                    }
                    Tool::Controllers => {
                        let bookmark = self.controller_bookmark()?;
                        (
                            bookmark.name.clone(),
                            vec![
                                bookmark.url.clone(),
                                format!(
                                    "{}  {}",
                                    l.pick("密钥环境变量", "Secret variable"),
                                    bookmark.secret_env.as_deref().unwrap_or("—")
                                ),
                            ],
                        )
                    }
                    Tool::Geo => {
                        let path = self.store.core_dir().join(key);
                        (
                            key.to_string(),
                            vec![
                                l.pick(
                                    "自定义下载源可在 YAML 覆写中使用 geox-url 设置。",
                                    "Set custom sources under geox-url in the YAML overrides.",
                                )
                                .into(),
                                if self.managed.is_some() {
                                    path.display().to_string()
                                } else {
                                    l.pick(
                                        "文件由外部内核管理。",
                                        "Files are managed by the external core.",
                                    )
                                    .into()
                                },
                            ],
                        )
                    }
                }
            }
            _ => return Ok(()),
        };
        self.info(title, lines);
        Ok(())
    }

    fn info(&mut self, title: String, lines: Vec<String>) {
        self.dialog = Some(Dialog::Info {
            title,
            lines,
            scroll: 0,
        });
    }

    fn about(&mut self) {
        let l = self.lang;
        self.info(
            format!("TClash {}", env!("CARGO_PKG_VERSION")),
            vec![
                l.pick(
                    "基于 mihomo 控制器的 Rust 终端客户端。",
                    "A Rust terminal interface for the mihomo controller.",
                )
                .into(),
                format!(
                    "{}  {}",
                    l.pick("数据目录", "Data path"),
                    self.store.root.display()
                ),
                format!("{}  {}", l.pick("控制器", "Controller"), self.api.address()),
                format!(
                    "mihomo  {}",
                    if self.version.is_empty() {
                        "—"
                    } else {
                        &self.version
                    }
                ),
            ],
        );
    }

    fn help(&mut self) {
        let l = self.lang;
        self.info(
            l.pick("快捷键", "Keyboard shortcuts").into(),
            vec![
                l.pick(
                    "1–6  切换页面      Tab / Shift+Tab  切换焦点",
                    "1–6  Change page     Tab / Shift+Tab  Cycle focus",
                )
                .into(),
                l.pick(
                    "↑ ↓ / PgUp PgDn  移动      Enter  执行",
                    "↑ ↓ / PgUp PgDn  Move     Enter  Activate",
                )
                .into(),
                l.pick(
                    "Home / End  跳至首尾        Esc  返回",
                    "Home / End  Jump to first or last     Esc  Back",
                )
                .into(),
                l.pick(
                    "/  搜索    l  中英切换    ?  帮助    q  退出",
                    "/  Search    l  Language    ?  Help    q  Quit",
                )
                .into(),
                String::new(),
                l.pick(
                    "概览   r/g/d  出站模式    t  TUN    s  系统代理    R  重启",
                    "Overview  r/g/d  Outbound    t  TUN    s  System proxy    R  Restart",
                )
                .into(),
                l.pick(
                    "代理   t  测速    T  整组测速    s  排序    h  超时    f  折叠",
                    "Proxies   t  Test    T  Test group    s  Sort    h  Timeouts    f  Fold",
                )
                .into(),
                l.pick(
                    "       * 收藏    F 仅收藏    A 恢复自动",
                    "          * Star node    F Favorites only    A Reset auto selection",
                )
                .into(),
                l.pick(
                    "请求   f  状态    p  暂停    x  关闭    X  全部关闭",
                    "Requests  f  Status    p  Pause    x  Close    X  Close all",
                )
                .into(),
                l.pick(
                    "       s  排序    E  导出 JSON",
                    "          s  Sort    E  Export JSON",
                )
                .into(),
                l.pick(
                    "配置   i  导入    n  新建    e  编辑    a  应用    u  更新",
                    "Profiles  i  Import  n  New  e  Edit  a  Apply  u  Sync",
                )
                .into(),
                l.pick(
                    "       U  同步全部    O  单配置覆写    R  前置规则",
                    "          U  Sync all    O  Profile overlay    R  Prepend rules",
                )
                .into(),
                l.pick(
                    "       P  预览    V  校验    E  导出有效 YAML",
                    "          P  Preview    V  Validate    E  Export effective YAML",
                )
                .into(),
                l.pick(
                    "工具   [ / ]  切换分类    DNS C/F 清缓存    规则 x 暂停或启用",
                    "Tools     [ / ] Switch    DNS C/F Flush cache    Rules x Disable or enable",
                )
                .into(),
                l.pick(
                    "       控制器 n  添加    e  编辑    c  连接",
                    "          Controllers  n Add    e Edit    c Connect",
                )
                .into(),
                l.pick(
                    "编辑   Ctrl+S  保存   Ctrl+F  查找   F3 / Shift+F3  跳转",
                    "Editor    Ctrl+S  Save  Ctrl+F  Find  F3 / Shift+F3  Navigate matches",
                )
                .into(),
                l.pick(
                    "       Ctrl+Z / Ctrl+Y  撤销 / 重做",
                    "          Ctrl+Z / Ctrl+Y  Undo / Redo",
                )
                .into(),
                String::new(),
                l.pick(
                    "点击 » 翻看更多操作，滚轮可滚动指针所在区域。",
                    "Click » for more actions. The wheel scrolls the panel under the pointer.",
                )
                .into(),
            ],
        );
    }
}

pub fn includes(text: &str, lower_query: &str) -> bool {
    lower_query.is_empty() || text.to_lowercase().contains(lower_query)
}

pub fn dns_log(log: &Log) -> bool {
    log.payload.to_ascii_lowercase().starts_with("[dns]")
}

pub fn log_index(level: &str) -> usize {
    match level {
        "debug" => 1,
        "info" => 2,
        "warning" | "warn" => 3,
        "error" => 4,
        _ => 0,
    }
}

pub fn log_name(level: &str, l: Lang) -> &str {
    match log_index(level) {
        1 => l.pick("调试", "Debug"),
        2 => l.pick("信息", "Info"),
        3 => l.pick("警告", "Warning"),
        4 => l.pick("错误", "Error"),
        _ if level.is_empty() => l.pick("全部", "All"),
        _ => level,
    }
}

pub const LOG_LEVELS: [&str; 5] = ["", "debug", "info", "warning", "error"];

fn no_selection() -> Fault {
    Fault::new(
        "请选择有效的条目或输入值",
        "Select a valid item or enter a value",
    )
}

fn no_http() -> Fault {
    Fault::new(
        "内核没有开放 HTTP 或混合端口",
        "Core has no HTTP or mixed listener",
    )
}

fn validate_name(value: &str) -> Result<()> {
    if value.is_empty() || value.chars().count() > 120 {
        Err(Fault::new(
            "配置名称应为 1 到 120 个字符",
            "Profile name must be 1 to 120 characters",
        ))
    } else {
        Ok(())
    }
}
