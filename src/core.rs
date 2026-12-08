// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{
    api::Api,
    lang::{Fault, Result},
    model::{CORE_FILE, Data, Profile, parse_yaml, private_dir, write_private},
};
use serde_yaml_ng::Value;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::{Child, Command};

pub struct Managed {
    binary: PathBuf,
    directory: PathBuf,
    address: String,
    secret: String,
    child: Option<Child>,
}

impl Managed {
    pub fn new(binary: PathBuf, directory: PathBuf, address: String, secret: String) -> Self {
        Self {
            binary,
            directory,
            address,
            secret,
            child: None,
        }
    }

    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    pub fn start(&mut self, data: &Data) -> Result<Option<String>> {
        if self.child.is_some() {
            return Ok(None);
        }
        let config = payload(data, data.active(), Some(self))?;
        private_dir(&self.directory)?;
        let config_path = self.directory.join(CORE_FILE);
        write_private(&config_path, config.as_bytes(), true)?;

        let log_path = self.directory.join("core.log");
        write_private(&log_path, b"", true)?;
        let log = File::options()
            .append(true)
            .open(log_path)
            .map_err(Fault::io)?;
        let stderr = log.try_clone().map_err(Fault::io)?;
        let mut command = Command::new(&self.binary);
        command
            .arg("-d")
            .arg(&self.directory)
            .arg("-f")
            .arg(config_path)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(stderr);
        self.child = Some(command.spawn().map_err(|error| {
            Fault::with(
                "启动 mihomo 失败，请检查可执行文件路径",
                "Could not start mihomo. Check the executable path",
                error,
            )
        })?);
        Ok(Some(config))
    }

    pub fn check(&mut self) -> Option<Fault> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => {
                self.child = None;
                let tail = tail(&self.directory.join("core.log"));
                Some(Fault::with(
                    "mihomo 已退出",
                    "mihomo exited",
                    format!("{status} {tail}"),
                ))
            }
            Err(error) => Some(Fault::io(error)),
        }
    }

    pub fn prepare_check(&self, yaml: &str) -> Result<(Command, tempfile::NamedTempFile)> {
        private_dir(&self.directory)?;
        let mut input = tempfile::NamedTempFile::new_in(&self.directory).map_err(Fault::io)?;
        input.write_all(yaml.as_bytes()).map_err(Fault::io)?;
        let mut command = Command::new(&self.binary);
        command
            .arg("-t")
            .arg("-d")
            .arg(&self.directory)
            .arg("-f")
            .arg(input.path())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .env("NO_COLOR", "1");
        Ok((command, input))
    }

    pub async fn stop(&mut self) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            if child.try_wait().map_err(Fault::io)?.is_some() {
                return Ok(());
            }
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                // Give mihomo a chance to clean up TUN routes and other resources.
                let _ = Command::new("kill")
                    .arg("-TERM")
                    .arg(pid.to_string())
                    .status()
                    .await;
                if let Ok(result) = tokio::time::timeout(Duration::from_secs(2), child.wait()).await
                {
                    result.map_err(Fault::io)?;
                    return Ok(());
                }
            }
            child.kill().await.map_err(Fault::io)?;
        }
        Ok(())
    }
}

fn tail(path: &Path) -> String {
    let text = (|| -> std::io::Result<String> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(4096)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes)
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .join(" · "))
    })();
    text.unwrap_or_default()
}

pub fn payload(
    data: &Data,
    profile: Option<&Profile>,
    managed: Option<&Managed>,
) -> Result<String> {
    let mut config = parse_yaml(&data.config(profile)?)?;
    for key in [
        "external-controller",
        "external-controller-tls",
        "external-controller-unix",
        "external-controller-pipe",
        "external-controller-cors",
        "external-doh-server",
        "secret",
        "external-ui",
        "external-ui-url",
        "external-ui-name",
    ] {
        config.remove(key);
    }
    if let Some(managed) = managed {
        config.insert(
            Value::from("external-controller"),
            Value::from(managed.address.as_str()),
        );
        config.insert(Value::from("secret"), Value::from(managed.secret.as_str()));
    }
    serde_yaml_ng::to_string(&config).map_err(Fault::yaml)
}

pub fn check_tun(api: &Api, enable: bool) -> Result<()> {
    if cfg!(target_os = "linux") && api.is_local() && enable && !Path::new("/dev/net/tun").exists()
    {
        return Err(Fault::new(
            "没有 /dev/net/tun，无法启用 TUN",
            "Cannot enable TUN without /dev/net/tun",
        ));
    }
    Ok(())
}

#[derive(Default)]
pub struct SystemProxy {
    saved: Vec<(&'static str, &'static str, String)>,
}

impl SystemProxy {
    pub fn enabled(&self) -> bool {
        !self.saved.is_empty()
    }

    pub fn enable(&mut self, endpoint: &url::Url, bypass: &str, mixed: bool) -> Result<()> {
        if !cfg!(target_os = "linux") || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return Err(Fault::new(
                "此会话没有 GNOME 设置服务。命令行可用 tclash env",
                "No GNOME settings service in this session. Use tclash env for a shell",
            ));
        }
        let host = endpoint
            .host_str()
            .unwrap_or("127.0.0.1")
            .trim_matches(['[', ']']);
        let port = endpoint.port_or_known_default().unwrap_or(80).to_string();
        let ignore = bypass
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(gvariant_string)
            .collect::<Vec<_>>()
            .join(", ");
        let host = gvariant_string(host);
        let mut settings = vec![
            (
                "org.gnome.system.proxy",
                "ignore-hosts",
                format!("[{ignore}]"),
            ),
            ("org.gnome.system.proxy.http", "host", host.clone()),
            ("org.gnome.system.proxy.http", "port", port.clone()),
            ("org.gnome.system.proxy.https", "host", host.clone()),
            ("org.gnome.system.proxy.https", "port", port.clone()),
            (
                "org.gnome.system.proxy.socks",
                "host",
                if mixed { host } else { "''".into() },
            ),
            (
                "org.gnome.system.proxy.socks",
                "port",
                if mixed { port } else { "0".into() },
            ),
            ("org.gnome.system.proxy", "mode", "'manual'".into()),
        ];
        let saved = settings
            .iter()
            .map(|(schema, key, _)| {
                settings_command("get", schema, key, None).map(|value| (*schema, *key, value))
            })
            .collect::<Result<Vec<_>>>()?;
        self.saved = saved;
        for (schema, key, value) in settings.drain(..) {
            if let Err(error) = settings_command("set", schema, key, Some(&value)) {
                let _ = self.restore();
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn restore(&mut self) -> Result<()> {
        let mut failure = None;
        self.saved.retain(|(schema, key, value)| {
            if let Err(error) = settings_command("set", schema, key, Some(value)) {
                failure = Some(error);
                true
            } else {
                false
            }
        });
        failure.map_or(Ok(()), Err)
    }
}

impl Drop for SystemProxy {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn settings_command(action: &str, schema: &str, key: &str, value: Option<&str>) -> Result<String> {
    let mut command = std::process::Command::new("gsettings");
    command.args([action, schema, key]);
    if let Some(value) = value {
        command.arg(value);
    }
    let output = command.output().map_err(Fault::io)?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(Fault::with(
            "无法更新 GNOME 系统代理",
            "Could not update GNOME system proxy",
            String::from_utf8_lossy(&output.stderr).trim(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

fn gvariant_string(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}
