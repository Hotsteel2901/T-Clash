// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{
    api::{
        self, Config, Connection, Connections, DelaySample, Log, Metadata, Proxy, Traffic, Tun,
        Update,
    },
    app::App,
    model::{DEFAULT_CONFIG, Mode, Profile, Source, epoch},
};

pub fn populate(app: &mut App) {
    let main = Profile::new("Studio".into(), DEFAULT_CONFIG.into(), Source::Custom).unwrap();
    let second = Profile::new(
        "Travel".into(),
        DEFAULT_CONFIG.replace("OUTBOUND", "TRAVEL"),
        Source::File,
    )
    .unwrap();
    app.store.data.active = Some(main.id.clone());
    app.store.data.profiles = vec![main, second];

    let groups: [(&str, &str, &str, &[&str]); 3] = [
        (
            "OUTBOUND",
            "Selector",
            "AUTO",
            &[
                "AUTO",
                "Amsterdam",
                "Frankfurt",
                "Singapore",
                "Seattle",
                "DIRECT",
            ],
        ),
        (
            "AUTO",
            "URLTest",
            "Amsterdam",
            &["Amsterdam", "Frankfurt", "Singapore", "Seattle"],
        ),
        (
            "GLOBAL",
            "Selector",
            "OUTBOUND",
            &["OUTBOUND", "AUTO", "DIRECT", "REJECT"],
        ),
    ];
    for (name, kind, selected, members) in groups {
        app.proxies.insert(
            name.into(),
            Proxy {
                name: name.into(),
                kind: kind.into(),
                now: selected.into(),
                all: Some(members.iter().map(|name| (*name).into()).collect()),
                ..Proxy::default()
            },
        );
    }
    for (name, kind, delay) in [
        ("Amsterdam", "VLESS", 46),
        ("Frankfurt", "Shadowsocks", 63),
        ("Singapore", "Trojan", 119),
        ("Seattle", "Hysteria2", 0),
        ("DIRECT", "Direct", 8),
        ("REJECT", "Reject", 0),
    ] {
        app.proxies.insert(
            name.into(),
            Proxy {
                name: name.into(),
                kind: kind.into(),
                history: vec![DelaySample { delay }],
                ..Proxy::default()
            },
        );
    }

    app.providers.insert(
        "studio-nodes".into(),
        api::Provider {
            name: "studio-nodes".into(),
            kind: "Proxy".into(),
            vehicle_type: "HTTP".into(),
            proxies: ["Amsterdam", "Frankfurt", "Singapore"]
                .into_iter()
                .map(|name| app.proxies[name].clone())
                .collect(),
            ..Default::default()
        },
    );
    app.rules = [
        ("DomainSuffix", "example.org", "OUTBOUND"),
        ("IPCIDR", "192.168.0.0/16", "DIRECT"),
        ("Match", "", "OUTBOUND"),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (kind, payload, proxy))| api::Rule {
        kind: kind.into(),
        payload: payload.into(),
        proxy: proxy.into(),
        index: Some(index),
        extra: Some(api::RuleStats {
            hit_count: 253 / (index as u64 + 1),
            miss_count: 17,
            ..Default::default()
        }),
    })
    .collect();

    let now = epoch();
    let connections = [
        (
            "doc",
            "www.example.org",
            "firefox",
            "OUTBOUND",
            "DomainSuffix",
            118_204,
        ),
        (
            "pkg",
            "static.crates.io",
            "cargo",
            "Amsterdam",
            "Match",
            2_572_144,
        ),
        (
            "sync",
            "sync.example.net",
            "rclone",
            "DIRECT",
            "Match",
            724_845,
        ),
        (
            "api",
            "api.example.org",
            "curl",
            "OUTBOUND",
            "DomainSuffix",
            12_682,
        ),
        (
            "media",
            "media.example.net",
            "firefox",
            "Amsterdam",
            "Match",
            827_051,
        ),
    ]
    .into_iter()
    .map(|(id, host, process, exit, rule, download)| Connection {
        id: id.into(),
        metadata: Metadata {
            host: host.into(),
            source_ip: "127.0.0.1".into(),
            source_port: format!("{}", 50211 + download % 20),
            destination_port: "443".into(),
            network: "tcp".into(),
            inbound: "HTTP".into(),
            process: process.into(),
            ..Default::default()
        },
        download,
        upload: download / 22,
        chains: vec![exit.into()],
        rule: rule.into(),
        start: format!(
            "{} UTC",
            crate::model::clock(now.saturating_sub(download % 130))
        ),
        ..Default::default()
    })
    .collect();
    let config = Config {
        mode: Some(Mode::Rule),
        mixed_port: 7890,
        log_level: "info".into(),
        tun: Tun { enable: false },
        ..Default::default()
    };
    app.update(Update::Live {
        version: "v1.19.34".into(),
        config,
        connections: Some(Connections {
            connections,
            memory: 32_217_889,
            ..Default::default()
        }),
    });
    for (index, (level, payload)) in [
        ("info", "[TCP] 127.0.0.1:50216 --> www.example.org:443 match DomainSuffix(example.org) using OUTBOUND[Amsterdam]"),
        ("debug", "[DNS] www.example.org --> [192.0.2.40] A"),
        ("info", "[TCP] 127.0.0.1:50222 --> static.crates.io:443 match Match using OUTBOUND[Amsterdam]"),
        ("warning", "[TCP] dial DIRECT (match Match/) 127.0.0.1:50223 --> offline.example.org:443 error: i/o timeout"),
    ].into_iter().enumerate() {
        app.update(Update::Log(Log { level: level.into(), payload: payload.into(), at: now + index as u64 }));
    }

    for second in 0..50 {
        sample(app, second);
    }
}

pub fn tick(app: &mut App) {
    sample(app, epoch());
}

fn sample(app: &mut App, second: u64) {
    let pattern = [
        23, 41, 36, 66, 71, 51, 49, 65, 79, 94, 71, 60, 45, 48, 64, 89, 65, 54, 42, 32, 29, 51, 64,
        73, 61, 55, 70, 88, 93, 82, 67,
    ];
    let down = pattern[(second as usize) % pattern.len()] * 32_768;
    let up = pattern[(second as usize + 8) % pattern.len()] * 1_537;
    app.update(Update::Traffic(Traffic {
        up,
        down,
        up_total: app.traffic.up_total.max(20_381_229) + up,
        down_total: app.traffic.down_total.max(1_082_051_546) + down,
    }));
}
