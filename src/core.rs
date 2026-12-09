// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{
    api::Api,
    lang::{Fault, Result},
    model::{Data, Profile, parse_yaml, private_dir},
};
use serde_yaml_ng::Value;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    time::Duration,
};
use tokio::process::Command;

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

    pub fn controller(&self) -> (&str, &str) {
        (&self.address, &self.secret)
    }

    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    pub fn start(&mut self, data: &Data) -> Result<Option<String>> {
        if self.child.is_some() {
            return Ok(None);
        }
        let config = payload(data, data.active(), Some(self.controller()))?;
        private_dir(&self.directory)?;
        // The helper owns the actual child handle. Closing our private stdin pipe
        // (including on a hard TUI/supervisor crash) asks it to stop and reap mihomo.
        let mut input = tempfile::NamedTempFile::new_in(&self.directory).map_err(Fault::io)?;
        input.write_all(config.as_bytes()).map_err(Fault::io)?;
        self.child = Some(crate::runtime::spawn_guard(
            &self.binary,
            &self.directory,
            input.path(),
        )?);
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
        if let Some(child) = &mut self.child {
            drop(child.stdin.take());
            let until = tokio::time::Instant::now() + Duration::from_secs(6);
            while child.try_wait().map_err(Fault::io)?.is_none() {
                if tokio::time::Instant::now() >= until {
                    return Err(Fault::new(
                        "等待内核退出超时",
                        "Timed out waiting for the core to stop",
                    ));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            self.child = None;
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
    controller: Option<(&str, &str)>,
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
    if let Some((address, secret)) = controller {
        config.insert(Value::from("external-controller"), Value::from(address));
        config.insert(Value::from("secret"), Value::from(secret));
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

// GNOME settings are shared by all TClash instances, not per data directory.
pub use crate::runtime::SystemProxy;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_owned_controller_credentials_survive_profile_reload() {
        let data = Data {
            overrides: "external-controller: 0.0.0.0:9999\nsecret: from-profile\nexternal-controller-unix: /tmp/example.sock\n".into(),
            ..Data::default()
        };
        let config =
            parse_yaml(&payload(&data, None, Some(("127.0.0.1:9090", "session-secret"))).unwrap())
                .unwrap();
        assert_eq!(
            config["external-controller"].as_str(),
            Some("127.0.0.1:9090")
        );
        assert_eq!(config["secret"].as_str(), Some("session-secret"));
        assert!(!config.contains_key("external-controller-unix"));
        let external = parse_yaml(&payload(&data, None, None).unwrap()).unwrap();
        assert!(!external.contains_key("external-controller"));
        assert!(!external.contains_key("secret"));
    }
}
