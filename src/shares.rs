// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{
    lang::{Fault, Result},
    model::{DEFAULT_CONFIG, MAX_PROFILE, parse_yaml, too_large},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use percent_encoding::percent_decode_str;
use serde_json::Value as Json;
use serde_yaml_ng::{Mapping, Value};
use std::collections::{HashMap, HashSet};
use url::Url;

const RESERVED: [&str; 8] = [
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "PASS",
    "GLOBAL",
    "OUTBOUND",
    "COMPATIBLE",
    "AUTO",
];

pub fn import(text: &str) -> Result<Option<(String, String)>> {
    let mut links = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(str::split_whitespace);
    let Some(first) = links.next().filter(|link| scheme(link).is_some()) else {
        return Ok(None);
    };
    if text.len() > MAX_PROFILE {
        return Err(too_large(MAX_PROFILE));
    }
    let mut assigned: HashSet<String> = RESERVED.into_iter().map(String::from).collect();
    let mut members = Vec::new();
    let mut proxies = Vec::new();
    let mut title = String::new();
    for (index, link) in std::iter::once(first).chain(links).enumerate() {
        let node = parse(link).ok_or_else(|| {
            Fault::with(
                "分享链接无效或使用了不支持的传输方式",
                "Invalid share link or unsupported transport",
                format!("#{}", index + 1),
            )
        })?;
        let base: String = node
            .name
            .chars()
            .filter(|ch| !ch.is_control())
            .take(100)
            .collect();
        let base = if base.trim().is_empty() {
            "Proxy".to_owned()
        } else {
            base
        };
        let mut name = base.clone();
        let mut suffix = 2;
        while !assigned.insert(name.clone()) {
            name = format!("{base} {suffix}");
            suffix += 1;
        }
        if index == 0 {
            title.clone_from(&name);
        }
        members.push(Value::from(name.clone()));
        let mut fields = node.fields;
        put(&mut fields, "name", name);
        proxies.push(Value::Mapping(fields));
    }
    if proxies.len() > 1 {
        title.push_str(&format!(" (+{})", proxies.len() - 1));
    }
    members.push(Value::from("DIRECT"));
    let mut config = Value::Mapping(parse_yaml(DEFAULT_CONFIG)?);
    config["proxies"] = Value::Sequence(proxies);
    config["proxy-groups"][0]["proxies"] = Value::Sequence(members);
    let yaml = serde_yaml_ng::to_string(&config).map_err(Fault::yaml)?;
    Ok(Some((title, yaml)))
}

pub fn decode_list(text: &str) -> Result<Option<String>> {
    let encoded = text.split_whitespace().collect::<String>();
    let Some(value) = decode(encoded.as_bytes()) else {
        return Ok(None);
    };
    import(&value).map(|result| result.map(|(_, yaml)| yaml))
}

fn scheme(link: &str) -> Option<&str> {
    link.split_once("://")
        .map(|(prefix, _)| prefix)
        .filter(|prefix| {
            matches!(
                *prefix,
                "ss" | "vmess" | "vless" | "trojan" | "hysteria2" | "hy2" | "tuic"
            )
        })
}

struct Node {
    name: String,
    fields: Mapping,
}

fn parse(link: &str) -> Option<Node> {
    let kind = scheme(link)?;
    match kind {
        "ss" => shadowsocks(link.strip_prefix("ss://")?),
        "vmess" => vmess(link.strip_prefix("vmess://")?),
        _ => standard(link, kind),
    }
}

fn standard(link: &str, kind: &str) -> Option<Node> {
    let url = Url::parse(link).ok()?;
    let host = url.host_str()?.trim_matches(['[', ']']).to_owned();
    let port = url.port().unwrap_or(443);
    let password = url.password().and_then(unescape);
    let user = unescape(url.username())?;
    if user.is_empty() || port == 0 {
        return None;
    }
    let opts: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let mut fields = base(if kind == "hy2" { "hysteria2" } else { kind }, &host, port);
    match kind {
        "vless" => {
            uuid::Uuid::parse_str(&user).ok()?;
            if opts.get("encryption").is_some_and(|v| v != "none") {
                return None;
            }
            put(&mut fields, "uuid", user);
            let security = opts.get("security").map_or("none", String::as_str);
            match security {
                "none" | "tls" | "reality" => put(&mut fields, "tls", security != "none"),
                _ => return None,
            }
            copy(
                &mut fields,
                &opts,
                &[
                    ("flow", "flow"),
                    ("sni", "servername"),
                    ("fp", "client-fingerprint"),
                ],
            );
            if security == "reality" {
                let public_key = opts.get("pbk").filter(|key| !key.is_empty())?;
                let mut reality = Mapping::new();
                put(&mut reality, "public-key", public_key.as_str());
                copy(&mut reality, &opts, &[("sid", "short-id")]);
                put(&mut fields, "reality-opts", Value::Mapping(reality));
            }
        }
        "trojan" | "hy2" | "hysteria2" => {
            put(
                &mut fields,
                "password",
                password.map_or(user.clone(), |part| format!("{user}:{part}")),
            );
            copy(
                &mut fields,
                &opts,
                &[("sni", "sni"), ("fp", "client-fingerprint")],
            );
            if kind != "trojan" {
                if let Some(obfs) = opts.get("obfs").filter(|mode| !mode.is_empty()) {
                    if obfs != "salamander" {
                        return None;
                    }
                    put(&mut fields, "obfs", obfs.as_str());
                    put(
                        &mut fields,
                        "obfs-password",
                        opts.get("obfs-password")?.as_str(),
                    );
                }
                copy(&mut fields, &opts, &[("mport", "ports")]);
            }
        }
        "tuic" => {
            uuid::Uuid::parse_str(&user).ok()?;
            put(&mut fields, "uuid", user);
            put(
                &mut fields,
                "password",
                password.filter(|text| !text.is_empty())?,
            );
            copy(
                &mut fields,
                &opts,
                &[
                    ("sni", "sni"),
                    ("congestion_control", "congestion-controller"),
                    ("udp_relay_mode", "udp-relay-mode"),
                ],
            );
        }
        _ => return None,
    }
    if opts
        .get("allowInsecure")
        .or_else(|| opts.get("insecure"))
        .is_some_and(|value| is_true(value))
    {
        put(&mut fields, "skip-cert-verify", true);
    }
    if let Some(alpn) = opts.get("alpn").filter(|value| !value.is_empty()) {
        put(&mut fields, "alpn", seq(alpn));
    }
    if kind == "vless" || kind == "trojan" {
        transport(&mut fields, &opts)?;
    } else if opts
        .get("type")
        .is_some_and(|value| value != "quic" && !value.is_empty())
    {
        return None;
    }
    Some(Node {
        name: name(url.fragment(), &host),
        fields,
    })
}

fn vmess(encoded: &str) -> Option<Node> {
    let config: Json = serde_json::from_str(&decode(encoded.as_bytes())?).ok()?;
    let value = |key| {
        config
            .get(key)
            .and_then(|json| {
                json.as_str()
                    .map(str::to_owned)
                    .or_else(|| json.as_u64().map(|value| value.to_string()))
            })
            .unwrap_or_default()
    };
    let host = value("add");
    let port = value("port").parse::<u16>().ok().filter(|port| *port > 0)?;
    let id = value("id");
    uuid::Uuid::parse_str(&id).ok()?;
    if host.is_empty() {
        return None;
    }
    let mut fields = base("vmess", &host, port);
    put(&mut fields, "uuid", id);
    put(
        &mut fields,
        "alterId",
        value("aid").parse::<u16>().unwrap_or(0),
    );
    let cipher = value("scy");
    put(
        &mut fields,
        "cipher",
        if cipher.is_empty() { "auto" } else { &cipher },
    );
    put(&mut fields, "tls", value("tls") == "tls");
    if is_true(&value("allowInsecure")) {
        put(&mut fields, "skip-cert-verify", true);
    }
    let mut opts = HashMap::new();
    for (from, into) in [
        ("net", "type"),
        ("type", "headerType"),
        ("host", "host"),
        ("path", "path"),
        ("sni", "sni"),
        ("fp", "fp"),
        ("alpn", "alpn"),
    ] {
        opts.insert(into.to_owned(), value(from));
    }
    if opts["type"] == "grpc" {
        opts.insert("serviceName".into(), value("path"));
    }
    copy(
        &mut fields,
        &opts,
        &[("sni", "servername"), ("fp", "client-fingerprint")],
    );
    if !opts["alpn"].is_empty() {
        put(&mut fields, "alpn", seq(&opts["alpn"]));
    }
    transport(&mut fields, &opts)?;
    let label = value("ps");
    Some(Node {
        name: if label.is_empty() { host } else { label },
        fields,
    })
}

fn shadowsocks(raw: &str) -> Option<Node> {
    let (raw, fragment) = raw
        .split_once('#')
        .map_or((raw, None), |(value, name)| (value, Some(name)));
    let (raw, query) = raw.split_once('?').unwrap_or((raw, ""));
    let (credentials, address) = if let Some((auth, address)) = raw.rsplit_once('@') {
        let auth = unescape(auth)?;
        let credentials = if auth.contains(':') {
            auth
        } else {
            decode(auth.as_bytes())?
        };
        (credentials, address.trim_end_matches('/').to_owned())
    } else {
        let decoded = decode(unescape(raw)?.as_bytes())?;
        let (credentials, address) = decoded.rsplit_once('@')?;
        (credentials.into(), address.into())
    };
    let (cipher, password) = credentials.split_once(':')?;
    let endpoint = Url::parse(&format!("ss://{address}")).ok()?;
    let host = endpoint.host_str()?.trim_matches(['[', ']']);
    let port = endpoint.port().filter(|port| *port > 0)?;
    if cipher.is_empty() || password.is_empty() || !endpoint.username().is_empty() {
        return None;
    }
    let mut fields = base("ss", host, port);
    put(&mut fields, "cipher", cipher);
    put(&mut fields, "password", password);
    if let Some((_, plugin)) =
        url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == "plugin")
    {
        let mut options = plugin.split(';');
        let mut plugin_opts = Mapping::new();
        let (plugin, pairs) = match options.next()? {
            "obfs-local" | "simple-obfs" => ("obfs", [("obfs", "mode"), ("obfs-host", "host")]),
            "v2ray-plugin" => ("v2ray-plugin", [("mode", "mode"), ("host", "host")]),
            _ => return None,
        };
        for option in options {
            if let Some((source, target)) = pairs
                .iter()
                .find(|(key, _)| option.starts_with(&format!("{key}=")))
            {
                put(&mut plugin_opts, target, &option[source.len() + 1..]);
            } else if plugin == "v2ray-plugin" {
                match option {
                    "tls" => put(&mut plugin_opts, "tls", true),
                    "mux" => put(&mut plugin_opts, "mux", true),
                    value if value.starts_with("path=") => {
                        put(&mut plugin_opts, "path", &value[5..])
                    }
                    "" => {}
                    _ => return None,
                }
            } else if !option.is_empty() {
                return None;
            }
        }
        if plugin == "v2ray-plugin" && !plugin_opts.contains_key("mode") {
            put(&mut plugin_opts, "mode", "websocket");
        }
        put(&mut fields, "plugin", plugin);
        put(&mut fields, "plugin-opts", Value::Mapping(plugin_opts));
    }
    Some(Node {
        name: name(fragment, host),
        fields,
    })
}

fn transport(fields: &mut Mapping, options: &HashMap<String, String>) -> Option<()> {
    let get = |key| options.get(key).map_or("", String::as_str);
    let network = get("type");
    let mut nested = Mapping::new();
    let path = get("path");
    let host = get("host");
    let (network, key) = match network {
        "" | "tcp" | "raw" if get("headerType") != "http" => {
            return matches!(get("headerType"), "" | "none").then_some(());
        }
        "" | "tcp" | "raw" | "http" => {
            put(
                &mut nested,
                "path",
                if path.is_empty() { seq("/") } else { seq(path) },
            );
            if !host.is_empty() {
                let mut headers = Mapping::new();
                put(&mut headers, "Host", seq(host));
                put(&mut nested, "headers", Value::Mapping(headers));
            }
            ("http", "http-opts")
        }
        "ws" | "httpupgrade" => {
            put(
                &mut nested,
                "path",
                if path.is_empty() { "/" } else { path },
            );
            if !host.is_empty() {
                let mut headers = Mapping::new();
                put(&mut headers, "Host", host);
                put(&mut nested, "headers", Value::Mapping(headers));
            }
            if network == "httpupgrade" {
                put(&mut nested, "v2ray-http-upgrade", true);
            }
            ("ws", "ws-opts")
        }
        "grpc" => {
            if matches!(get("mode"), "" | "gun") {
                copy(
                    &mut nested,
                    options,
                    &[("serviceName", "grpc-service-name")],
                );
            } else {
                return None;
            }
            ("grpc", "grpc-opts")
        }
        "h2" => {
            if !host.is_empty() {
                put(&mut nested, "host", seq(host));
            }
            if !path.is_empty() {
                put(&mut nested, "path", path);
            }
            ("h2", "h2-opts")
        }
        _ => return None,
    };
    put(fields, "network", network);
    put(fields, key, Value::Mapping(nested));
    Some(())
}

fn base(kind: &str, host: &str, port: u16) -> Mapping {
    let mut map = Mapping::new();
    put(&mut map, "type", kind);
    put(&mut map, "server", host);
    put(&mut map, "port", port);
    put(&mut map, "udp", true);
    map
}

fn put(map: &mut Mapping, key: &str, value: impl Into<Value>) {
    map.insert(Value::from(key), value.into());
}

fn copy(map: &mut Mapping, opts: &HashMap<String, String>, pairs: &[(&str, &str)]) {
    for (from, to) in pairs {
        if let Some(value) = opts.get(*from).filter(|value| !value.is_empty()) {
            put(map, to, value.as_str());
        }
    }
}

fn seq(value: &str) -> Value {
    Value::Sequence(
        value
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(Value::from)
            .collect(),
    )
}

fn decode(encoded: &[u8]) -> Option<String> {
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .into_iter()
        .find_map(|engine| engine.decode(encoded).ok())
        .and_then(|raw| String::from_utf8(raw).ok())
}

fn unescape(text: &str) -> Option<String> {
    percent_decode_str(text)
        .decode_utf8()
        .ok()
        .map(|text| text.into_owned())
}

fn name(label: Option<&str>, host: &str) -> String {
    label
        .and_then(unescape)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| host.to_owned())
}

fn is_true(value: &str) -> bool {
    matches!(value, "1" | "true")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_links_map_to_distinct_mihomo_nodes() {
        let id = "f90b876f-f48d-4fe8-94d1-02c8d87caf26";
        let content = format!(
            "vless://{id}@example.org:443?security=reality&pbk=sample&sid=aabb&type=grpc&serviceName=demo#%E8%8A%82%E7%82%B9\nss://{}@[2001:db8::1]:8388#%E8%8A%82%E7%82%B9",
            URL_SAFE_NO_PAD.encode("aes-256-gcm:pass+word")
        );
        let (title, yaml) = import(&content).unwrap().unwrap();
        let cfg = parse_yaml(&yaml).unwrap();
        assert_eq!(title, "节点 (+1)");
        assert_eq!(cfg["proxies"][0]["grpc-opts"]["grpc-service-name"], "demo");
        assert_eq!(cfg["proxies"][1]["password"], "pass+word");
        assert_eq!(cfg["proxies"][1]["server"], "2001:db8::1");
        assert_eq!(cfg["proxy-groups"][0]["proxies"][1], "节点 2");
    }

    #[test]
    fn invalid_link_errors_omit_credentials() {
        let failure = import("vless://private@example.org/?type=unsupported").unwrap_err();
        assert_eq!(failure.detail, "#1");
    }
}
