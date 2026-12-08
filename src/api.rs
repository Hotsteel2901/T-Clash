// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{
    lang::{Fault, Result},
    model::{
        self, MAX_PROFILE, MAX_STATE, Mode, Profile, Source, Usage, epoch, http_url, source_url,
    },
};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, redirect::Policy};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle, time};
use url::{Host, Url};

const DEADLINE: Duration = Duration::from_secs(8);
const STREAM_LIMIT: usize = 256 * 1024;

#[derive(Clone)]
pub struct Api {
    client: Client,
    base: Url,
    secret: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Config {
    pub mode: Option<Mode>,
    pub port: u16,
    pub socks_port: u16,
    pub mixed_port: u16,
    pub allow_lan: bool,
    pub log_level: String,
    pub tun: Tun,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Tun {
    pub enable: bool,
}

impl Config {
    pub fn http_port(&self) -> Option<u16> {
        [self.mixed_port, self.port]
            .into_iter()
            .find(|port| *port != 0)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Proxy {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub now: String,
    pub all: Option<Vec<String>>,
    pub history: Vec<DelaySample>,
    pub hidden: bool,
    pub alive: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DelaySample {
    pub delay: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Latency {
    Ms(u64),
    Timeout,
    Unknown,
}

impl Proxy {
    pub fn latency(&self) -> Latency {
        match self.history.last() {
            Some(sample) if sample.delay > 0 && self.alive != Some(false) => {
                Latency::Ms(sample.delay)
            }
            Some(_) => Latency::Timeout,
            None => Latency::Unknown,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Provider {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub vehicle_type: String,
    pub rule_count: usize,
    pub updated_at: String,
    pub proxies: Vec<Proxy>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rule {
    #[serde(rename = "type")]
    pub kind: String,
    pub payload: String,
    pub proxy: String,
    pub index: Option<usize>,
    pub extra: Option<RuleStats>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RuleStats {
    pub disabled: bool,
    pub hit_count: u64,
    pub hit_at: String,
    pub miss_count: u64,
}

impl Rule {
    pub fn notation(&self) -> &str {
        match self.kind.as_str() {
            "Domain" => "DOMAIN",
            "DomainSuffix" => "DOMAIN-SUFFIX",
            "DomainKeyword" => "DOMAIN-KEYWORD",
            "DomainRegex" => "DOMAIN-REGEX",
            "GeoIP" => "GEOIP",
            "GeoSite" => "GEOSITE",
            "IPCIDR" => "IP-CIDR",
            "IPCIDR6" => "IP-CIDR6",
            "SrcIPCIDR" => "SRC-IP-CIDR",
            "IPSuffix" => "IP-SUFFIX",
            "SrcPort" => "SRC-PORT",
            "DstPort" => "DST-PORT",
            "ProcessName" => "PROCESS-NAME",
            "ProcessPath" => "PROCESS-PATH",
            "RuleSet" => "RULE-SET",
            "Match" => "MATCH",
            _ => &self.kind,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Traffic {
    pub up: u64,
    pub down: u64,
    pub up_total: u64,
    pub down_total: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Connections {
    #[serde(deserialize_with = "nullable")]
    pub connections: Vec<Connection>,
    pub download_total: u64,
    pub upload_total: u64,
    pub memory: u64,
}

fn nullable<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Connection {
    pub id: String,
    pub metadata: Metadata,
    pub upload: u64,
    pub download: u64,
    pub start: String,
    pub chains: Vec<String>,
    pub rule: String,
    pub rule_payload: String,
}

impl Connection {
    pub fn destination(&self) -> String {
        let host = [
            &self.metadata.host,
            &self.metadata.sniff_host,
            &self.metadata.destination_ip,
        ]
        .into_iter()
        .find(|host| !host.is_empty())
        .map_or("—", String::as_str);
        if self.metadata.destination_port.is_empty() {
            host.to_owned()
        } else if host.contains(':') {
            format!("[{host}]:{}", self.metadata.destination_port)
        } else {
            format!("{host}:{}", self.metadata.destination_port)
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Metadata {
    pub network: String,
    #[serde(rename = "type")]
    pub inbound: String,
    #[serde(rename = "sourceIP")]
    pub source_ip: String,
    #[serde(rename = "destinationIP")]
    pub destination_ip: String,
    #[serde(deserialize_with = "string_or_number")]
    pub source_port: String,
    #[serde(deserialize_with = "string_or_number")]
    pub destination_port: String,
    pub host: String,
    pub sniff_host: String,
    pub process: String,
    pub process_path: String,
}

fn string_or_number<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct Log {
    #[serde(rename = "type", alias = "level")]
    pub level: String,
    #[serde(alias = "message")]
    pub payload: String,
    #[serde(default = "epoch", skip_deserializing)]
    pub at: u64,
}

#[derive(Debug, Clone)]
pub struct DialFailure {
    pub network: String,
    pub exit: String,
    pub source: String,
    pub destination: String,
    pub reason: String,
    pub rule: String,
    pub rule_payload: String,
}

impl Log {
    pub fn dial_failure(&self) -> Option<DialFailure> {
        if !matches!(self.level.as_str(), "warn" | "warning" | "error") {
            return None;
        }
        let log = self.payload.strip_prefix('[')?;
        let (network, log) = log.split_once("] dial ")?;
        if !matches!(network, "TCP" | "UDP") {
            return None;
        }
        let (path, reason) = log.split_once(" error: ")?;
        let (origin, destination) = path.rsplit_once(" --> ")?;
        let (exit, source) = origin.rsplit_once(' ')?;
        let (exit, matched) = exit.split_once(" (match ").unwrap_or((exit, ""));
        let matched = matched.trim_end_matches(')');
        let (rule, rule_payload) = matched.split_once('/').unwrap_or((matched, ""));
        Some(DialFailure {
            network: network.into(),
            exit: exit.into(),
            source: source.into(),
            destination: destination.into(),
            reason: reason.into(),
            rule: rule.into(),
            rule_payload: rule_payload.into(),
        })
    }
}

pub type Proxies = BTreeMap<String, Proxy>;

#[derive(Default)]
pub struct Catalog {
    pub proxies: Option<Proxies>,
    pub providers: Option<BTreeMap<String, Provider>>,
    pub rule_providers: Option<BTreeMap<String, Provider>>,
    pub rules: Option<Vec<Rule>>,
}

pub enum Update {
    Live {
        version: String,
        config: Config,
        connections: Option<Connections>,
    },
    Offline(Fault),
    Catalog(Catalog),
    Traffic(Traffic),
    Log(Log),
}

impl Api {
    pub fn new(base: Url, secret: String) -> Result<Self> {
        if base.cannot_be_a_base() || base.query().is_some() || base.fragment().is_some() {
            return Err(Fault::new("控制器地址无效", "Invalid controller address"));
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .build()
            .map_err(network)?;
        Ok(Self {
            client,
            base,
            secret,
        })
    }

    pub fn address(&self) -> &Url {
        &self.base
    }

    pub fn managed_address(&self) -> Result<String> {
        let port = self
            .base
            .port_or_known_default()
            .filter(|port| *port != 0)
            .ok_or_else(managed_address_error)?;
        if self.base.scheme() != "http" || self.base.path() != "/" {
            return Err(managed_address_error());
        }
        match self.base.host() {
            Some(Host::Ipv4(ip)) if ip.is_loopback() => Ok(format!("{ip}:{port}")),
            Some(Host::Ipv6(ip)) if ip.is_loopback() => Ok(format!("[{ip}]:{port}")),
            _ => Err(managed_address_error()),
        }
    }

    pub fn is_local(&self) -> bool {
        match self.base.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            None => false,
        }
    }

    pub fn proxy_address(&self, port: u16) -> Url {
        let mut endpoint = Url::parse("http://127.0.0.1").expect("loopback URL is valid");
        if let Some(host) = self.base.host_str() {
            let _ = endpoint.set_host(Some(host));
        }
        let _ = endpoint.set_port(Some(port));
        endpoint
    }

    pub fn endpoint(&self, segments: &[&str]) -> Url {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("HTTP URLs are hierarchical")
            .pop_if_empty()
            .extend(segments);
        url
    }

    fn request(&self, method: Method, path: &[&str]) -> RequestBuilder {
        let request = self.client.request(method, self.endpoint(path));
        if self.secret.is_empty() {
            request
        } else {
            request.bearer_auth(&self.secret)
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &[&str]) -> Result<T> {
        get_json(self.request(Method::GET, path), DEADLINE).await
    }

    pub async fn version(&self) -> Result<String> {
        #[derive(Deserialize)]
        struct Version {
            version: String,
        }
        self.get::<Version>(&["version"])
            .await
            .map(|value| value.version)
    }

    pub async fn write(&self, method: Method, path: &[&str], body: Option<Value>) -> Result<()> {
        let timeout = match method {
            Method::PUT | Method::POST => Duration::from_secs(30),
            _ => DEADLINE,
        };
        let mut request = self.request(method, path).timeout(timeout);
        if let Some(body) = body {
            request = request.json(&body);
        }
        checked(request).await.map(drop)
    }

    pub async fn apply(&self, config: &str) -> Result<()> {
        let request = self
            .request(Method::PUT, &["configs"])
            .timeout(Duration::from_secs(20))
            .query(&[("force", "true")])
            .json(&json!({"payload": config}));
        checked(request).await.map(drop)
    }

    pub async fn select(&self, group: &str, node: &str) -> Result<()> {
        self.write(
            Method::PUT,
            &["proxies", group],
            Some(json!({"name": node})),
        )
        .await
    }

    pub async fn delay(&self, name: &str, url: &str, timeout: u16) -> Result<u64> {
        #[derive(Deserialize)]
        struct Delay {
            delay: u64,
        }
        let request = self
            .request(Method::GET, &["proxies", name, "delay"])
            .query(&[("url", url), ("timeout", &timeout.to_string())]);
        get_json::<Delay>(request, delay_deadline(timeout))
            .await
            .map(|response| response.delay)
    }

    pub async fn group_delays(
        &self,
        group: &str,
        url: &str,
        timeout: u16,
    ) -> Result<BTreeMap<String, u64>> {
        let request = self
            .request(Method::GET, &["group", group, "delay"])
            .query(&[("url", url), ("timeout", &timeout.to_string())]);
        get_json(request, delay_deadline(timeout)).await
    }

    pub async fn rules(&self) -> Result<Vec<Rule>> {
        let mut response: BTreeMap<String, Vec<Rule>> = self.get(&["rules"]).await?;
        response
            .remove("rules")
            .ok_or_else(|| Fault::new("内核未返回规则", "Core returned no rules"))
    }

    pub async fn toggle_rule(&self, previous: &Rule, disabled: bool) -> Result<Vec<Rule>> {
        let index = previous.index.ok_or_else(rule_controls_unavailable)?;
        let same = |rule: &Rule| {
            rule.index == Some(index)
                && rule.kind == previous.kind
                && rule.payload == previous.payload
                && rule.proxy == previous.proxy
        };
        if !self
            .rules()
            .await?
            .iter()
            .any(|rule| same(rule) && rule.extra.is_some())
        {
            return Err(Fault::new(
                "规则已变化，请刷新后重试",
                "Rule changed. Refresh and try again",
            ));
        }
        self.write(
            Method::PATCH,
            &["rules", "disable"],
            Some(json!({index.to_string(): disabled})),
        )
        .await?;
        let after = self.rules().await?;
        if !after.iter().any(|rule| {
            same(rule)
                && rule
                    .extra
                    .as_ref()
                    .is_some_and(|stats| stats.disabled == disabled)
        }) {
            return Err(Fault::new(
                "内核未确认规则状态",
                "Core did not confirm the rule state",
            ));
        }
        Ok(after)
    }

    pub async fn dns(&self, name: &str, record: &str) -> Result<Value> {
        let request = self
            .request(Method::GET, &["dns", "query"])
            .query(&[("name", name), ("type", record)]);
        get_json(request, DEADLINE).await
    }

    pub async fn catalog(&self) -> Catalog {
        let (proxies, providers, rule_providers, rules) = tokio::join!(
            self.get::<BTreeMap<String, Proxies>>(&["proxies"]),
            self.get::<BTreeMap<String, BTreeMap<String, Provider>>>(&["providers", "proxies"]),
            self.get::<BTreeMap<String, BTreeMap<String, Provider>>>(&["providers", "rules"]),
            self.get::<BTreeMap<String, Vec<Rule>>>(&["rules"]),
        );
        Catalog {
            proxies: proxies.ok().and_then(|mut value| value.remove("proxies")),
            providers: providers
                .ok()
                .and_then(|mut value| value.remove("providers")),
            rule_providers: rule_providers
                .ok()
                .and_then(|mut value| value.remove("providers")),
            rules: rules.ok().and_then(|mut value| value.remove("rules")),
        }
    }

    pub fn workers(&self, sender: mpsc::Sender<Update>) -> Vec<JoinHandle<()>> {
        vec![
            tokio::spawn(poll(self.clone(), sender.clone())),
            tokio::spawn(catalog_poll(self.clone(), sender.clone())),
            tokio::spawn(stream::<Traffic>(
                self.clone(),
                sender.clone(),
                "traffic",
                Update::Traffic,
            )),
            tokio::spawn(stream::<Log>(self.clone(), sender, "logs", Update::Log)),
        ]
    }
}

pub fn rule_controls_unavailable() -> Fault {
    Fault::new(
        "此内核未提供该规则的运行时控制",
        "This core does not expose runtime controls for this rule",
    )
}

fn managed_address_error() -> Fault {
    Fault::new(
        "托管内核需要带端口的 HTTP 回环地址",
        "A managed core requires an HTTP loopback address with a port",
    )
}

async fn poll(api: Api, sender: mpsc::Sender<Update>) {
    let mut ticker = time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut version = None;
    loop {
        ticker.tick().await;
        let (config, connections) = tokio::join!(api.get(&["configs"]), api.get(&["connections"]));
        let result = match (config, &version) {
            (Ok(config), Some(version)) => Ok((config, String::clone(version))),
            (Ok(config), None) => api.version().await.map(|version| (config, version)),
            (Err(error), _) => Err(error),
        };
        let update = match result {
            Ok((config, release)) => {
                version = Some(release.clone());
                Update::Live {
                    version: release,
                    config,
                    connections: connections.ok(),
                }
            }
            Err(error) => {
                version = None;
                Update::Offline(error)
            }
        };
        if sender.send(update).await.is_err() {
            break;
        }
    }
}

async fn catalog_poll(api: Api, sender: mpsc::Sender<Update>) {
    loop {
        let catalog = api.catalog().await;
        if sender.send(Update::Catalog(catalog)).await.is_err() {
            break;
        }
        time::sleep(Duration::from_secs(5)).await;
    }
}

async fn stream<T: DeserializeOwned>(
    api: Api,
    sender: mpsc::Sender<Update>,
    path: &str,
    update: fn(T) -> Update,
) {
    let window = if path == "logs" {
        Duration::from_secs(90)
    } else {
        DEADLINE
    };
    loop {
        let mut request = api.request(Method::GET, &[path]);
        if path == "logs" {
            request = request.query(&[("level", "debug")]);
        }
        if let Ok(Ok(mut response)) = time::timeout(window, checked(request)).await {
            let mut pending = Vec::new();
            while let Ok(Ok(Some(chunk))) = time::timeout(window, response.chunk()).await {
                if pending.len() + chunk.len() > STREAM_LIMIT {
                    break;
                }
                pending.extend_from_slice(&chunk);
                let mut consumed = 0;
                for (index, byte) in pending.iter().enumerate() {
                    if *byte == b'\n' {
                        if let Ok(value) = serde_json::from_slice::<T>(&pending[consumed..index])
                            && sender.send(update(value)).await.is_err()
                        {
                            return;
                        }
                        consumed = index + 1;
                    }
                }
                pending.drain(..consumed);
            }
        }
        if sender.is_closed() {
            break;
        }
        time::sleep(Duration::from_secs(1)).await;
    }
}

fn delay_deadline(timeout_ms: u16) -> Duration {
    Duration::from_millis(u64::from(timeout_ms)) + Duration::from_secs(3)
}

async fn get_json<T: DeserializeOwned>(request: RequestBuilder, timeout: Duration) -> Result<T> {
    let response = checked(request.timeout(timeout)).await?;
    let bytes = bounded(response, MAX_PROFILE).await?;
    serde_json::from_slice(&bytes).map_err(|error| {
        Fault::with(
            "内核返回了无法解析的数据",
            "Core returned an invalid response",
            error,
        )
    })
}

async fn checked(request: RequestBuilder) -> Result<Response> {
    let response = request.send().await.map_err(network)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let detail = if status == StatusCode::BAD_REQUEST || status == StatusCode::INTERNAL_SERVER_ERROR
    {
        let body = bounded(response, 8192).await.ok();
        body.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|json| json.get("message")?.as_str().map(str::to_owned))
            .map_or_else(
                || format!("HTTP {}", status.as_u16()),
                |message| {
                    format!(
                        "HTTP {} · {}",
                        status.as_u16(),
                        message.chars().take(300).collect::<String>()
                    )
                },
            )
    } else {
        format!("HTTP {}", status.as_u16())
    };
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(Fault::with(
            "控制器拒绝访问，请检查密钥",
            "Controller denied access. Check the secret",
            detail,
        ));
    }
    Err(Fault::with("服务请求失败", "Request failed", detail))
}

fn network(error: reqwest::Error) -> Fault {
    if error.is_timeout() {
        Fault::new("请求超时", "Request timed out")
    } else {
        Fault::with(
            "网络请求失败",
            "Network request failed",
            error.without_url(),
        )
    }
}

async fn bounded(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(model::too_large(limit));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if bytes.len() + chunk.len() > limit {
            return Err(model::too_large(limit));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub async fn import(input: String) -> Result<Profile> {
    let text = input.trim();
    if let Some((name, yaml)) = crate::shares::import(text)? {
        return Profile::new(name, yaml, Source::Links);
    }
    if let Some(url) = source_url(text)? {
        let name = url.host_str().unwrap_or("HTTP").to_owned();
        let downloaded = download_profile(url.clone()).await?;
        let mut profile = Profile::new(name, downloaded.yaml, Source::Subscription(url.into()))?;
        profile.usage = downloaded.usage;
        return Ok(profile);
    }
    let filename = Path::new(text);
    let bytes = model::read_bounded(filename, MAX_PROFILE)?;
    let name = filename
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("YAML")
        .to_owned();
    Profile::new(name, profile_document(bytes)?, Source::File)
}

fn profile_document(bytes: Vec<u8>) -> Result<String> {
    let text = String::from_utf8(bytes)
        .map_err(|_| Fault::new("配置必须为 UTF-8 文本", "Profile must be UTF-8 text"))?;
    let text = text.trim_start_matches('\u{feff}').to_owned();
    match model::parse_yaml(&text) {
        Ok(_) => Ok(text),
        Err(fault) => {
            if let Some((_, yaml)) = crate::shares::import(&text)? {
                Ok(yaml)
            } else {
                crate::shares::decode_list(&text)?.ok_or(fault)
            }
        }
    }
}

pub struct Subscription {
    pub yaml: String,
    pub usage: Option<Usage>,
}

pub async fn download_profile(url: Url) -> Result<Subscription> {
    let client = Client::builder()
        .timeout(Duration::from_secs(25))
        .redirect(Policy::limited(5))
        .build()
        .map_err(network)?;
    let response = checked(client.get(url).header("User-Agent", "mihomo/TClash")).await?;
    let usage = response
        .headers()
        .get("subscription-userinfo")
        .and_then(|header| header.to_str().ok())
        .and_then(Usage::from_header);
    let yaml = profile_document(bounded(response, MAX_PROFILE).await?)?;
    Ok(Subscription { yaml, usage })
}

pub async fn webdav(url: &str, bytes: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let url = http_url(url)?;
    let client = Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(network)?;
    let mut request = if let Some(bytes) = bytes {
        client
            .put(url)
            .header("Content-Type", "application/json")
            .body(bytes)
    } else {
        client.get(url)
    };
    if let Ok(user) = std::env::var("TCLASH_WEBDAV_USERNAME") {
        let password = std::env::var("TCLASH_WEBDAV_PASSWORD").ok();
        request = request.basic_auth(user, password);
    }
    let response = checked(request).await?;
    bounded(response, MAX_STATE).await
}

pub struct Probe {
    pub status: u16,
    pub milliseconds: u128,
    pub body: String,
}

pub async fn probe(proxy: Url, destination: Url, capture_body: bool) -> Result<Probe> {
    let proxy = reqwest::Proxy::all(proxy.as_str()).map_err(network)?;
    let client = Client::builder()
        .proxy(proxy)
        .redirect(Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(network)?;
    let start = Instant::now();
    let response = client.get(destination).send().await.map_err(network)?;
    let status = response.status().as_u16();
    let body = if capture_body {
        let bytes = bounded(response, 64 * 1024).await?;
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        String::new()
    };
    Ok(Probe {
        status,
        milliseconds: start.elapsed().as_millis(),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_names_are_encoded_as_a_single_url_segment() {
        let api = Api::new(
            Url::parse("http://127.0.0.1:9090/clash/").unwrap(),
            String::new(),
        )
        .unwrap();
        let endpoint = api.endpoint(&["proxies", "A/B ?%", "delay"]);
        assert_eq!(
            endpoint.as_str(),
            "http://127.0.0.1:9090/clash/proxies/A%2FB%20%3F%25/delay"
        );
    }

    #[test]
    fn only_dial_error_logs_become_failed_requests() {
        let mut log = Log {
            level: "warning".into(),
            payload: "[TCP] dial DIRECT (match Match/) 127.0.0.1:9001 --> example.com:443 error: connection refused".into(),
            at: 10,
        };
        let failure = log.dial_failure().unwrap();
        assert_eq!(failure.destination, "example.com:443");
        assert_eq!(failure.reason, "connection refused");
        assert_eq!(failure.rule, "Match");
        assert_eq!(failure.exit, "DIRECT");
        log.level = "info".into();
        assert!(log.dial_failure().is_none());
    }
}
