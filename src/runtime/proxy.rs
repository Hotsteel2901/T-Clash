// SPDX-License-Identifier: AGPL-3.0-or-later
//! GNOME writes have a private write-ahead journal. The lease excludes other
//! TClash instances across --data-dir roots. Recovery only restores values
//! that still match this transaction's writes, including after partial failure.
use super::{PROXY_WATCH, ack, helper, json, lease, lock, read_json, remove, reply, try_lock};
use crate::{
    lang::{Fault, Result},
    model::{default_root, private_dir},
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
use uuid::Uuid;

const KEYS: [(&str, &str); 8] = [
    ("org.gnome.system.proxy", "ignore-hosts"),
    ("org.gnome.system.proxy.http", "host"),
    ("org.gnome.system.proxy.http", "port"),
    ("org.gnome.system.proxy.https", "host"),
    ("org.gnome.system.proxy.https", "port"),
    ("org.gnome.system.proxy.socks", "host"),
    ("org.gnome.system.proxy.socks", "port"),
    ("org.gnome.system.proxy", "mode"),
];

#[derive(Deserialize, Serialize)]
struct Entry {
    owned: bool,
    old: String,
    set: String,
}

#[derive(Deserialize, Serialize)]
struct Journal {
    owner: String,
    entries: Vec<Entry>,
}

struct Owner {
    dir: PathBuf,
    lease: File,
    watcher: Child,
}

#[derive(Default)]
pub struct SystemProxy {
    owner: Option<Owner>,
}

fn dir() -> PathBuf {
    default_root().join("system-proxy")
}
fn path(dir: &Path) -> PathBuf {
    dir.join("pending.json")
}

fn settings_available() -> Result<()> {
    if cfg!(target_os = "linux") && env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        Ok(())
    } else {
        Err(Fault::new(
            "此会话没有 GNOME 设置服务。命令行可用 tclash env",
            "No GNOME settings service in this session. Use tclash env for a shell",
        ))
    }
}

fn settings(index: usize, value: Option<&str>, lease: &File) -> Result<String> {
    let (schema, key) = KEYS[index];
    let mut command = Command::new("gsettings");
    command.args([if value.is_some() { "set" } else { "get" }, schema, key]);
    if let Some(value) = value {
        command.arg(value);
        // On a hard exit the already-spawned setter can outlive its parent. Keep
        // the very same flock alive until that setter has completed; otherwise
        // the watchdog might restore first and the orphaned setter write last.
        #[cfg(unix)]
        {
            use std::os::{fd::AsRawFd, unix::process::CommandExt};
            let fd = lease.as_raw_fd();
            // SAFETY: fcntl is async-signal-safe; duplicate only in the child.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_DUPFD, 3) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(not(unix))]
        let _ = lease;
    }
    let output = command.output().map_err(Fault::io)?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(Fault::with(
            "无法访问 GNOME 系统代理",
            "Could not access GNOME system proxy",
            String::from_utf8_lossy(&output.stderr).trim(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

fn same(a: &str, b: &str) -> bool {
    // GSettings prints a type annotation for an empty string array.
    a.strip_prefix("@as ").unwrap_or(a) == b.strip_prefix("@as ").unwrap_or(b)
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn restore(dir: &Path, expected_owner: Option<&str>, lease: &File) -> Result<()> {
    let path = path(dir);
    if !path.try_exists().map_err(Fault::io)? {
        return Ok(());
    }
    let mut j: Journal = read_json(&path)?;
    if expected_owner.is_some_and(|id| j.owner != id) {
        return Ok(());
    }
    if j.entries.len() != KEYS.len() {
        return Err(Fault::new(
            "系统代理恢复记录无效，未更改设置",
            "Invalid system proxy journal; settings were not changed",
        ));
    }
    settings_available()?;
    let mut error = None;
    // Restore mode first; preserve later edits, and keep the journal for retries
    // if the user session / gsettings backend is temporarily unavailable.
    for index in (0..j.entries.len()).rev() {
        let entry = &j.entries[index];
        if !entry.owned {
            continue;
        }
        let result = settings(index, None, lease).and_then(|current| {
            if same(&current, &entry.set) {
                settings(index, Some(&entry.old), lease)?;
            }
            Ok(())
        });
        if let Err(err) = result {
            error = Some(err);
        } else {
            // Relinquish restored and externally changed fields even if a different
            // key fails: a future retry must not undo a newer user decision.
            j.entries[index].owned = false;
            json(&path, &j)?;
        }
    }
    if let Some(err) = error {
        Err(err)
    } else {
        remove(&path)
    }
}

pub fn recover_proxy() -> Result<()> {
    let dir = dir();
    if !path(&dir).try_exists().map_err(Fault::io)? {
        return Ok(());
    }
    let lease = lease(&dir.join("proxy.lock"))?;
    // A live owner is not stale; leave both its settings and its journal alone.
    if try_lock(&lease)? {
        restore(&dir, None, &lease)?;
    }
    Ok(())
}

pub(super) fn watch(id: &str) -> Result<()> {
    Uuid::parse_str(id).map_err(Fault::io)?;
    reply(None)?;
    let _ = io::stdin().read(&mut [0u8; 1]);
    let dir = dir();
    let lease = lease(&dir.join("proxy.lock"))?;
    loop {
        if try_lock(&lease)? {
            return restore(&dir, Some(id), &lease);
        }
        if !path(&dir).try_exists().map_err(Fault::io)? {
            return Ok(());
        }
        // On a crash the kernel may close the pipe before releasing the lock.
        if read_json::<Journal>(&path(&dir)).is_ok_and(|j| j.owner != id) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

impl SystemProxy {
    pub fn enabled(&self) -> bool {
        self.owner.is_some()
    }

    pub fn enable(&mut self, endpoint: &url::Url, bypass: &str, mixed: bool) -> Result<()> {
        settings_available()?;
        if self.enabled() {
            return Ok(());
        }
        let dir = dir();
        private_dir(&dir)?;
        let lease = lock(&dir.join("proxy.lock"))?;
        restore(&dir, None, &lease)?;
        let host = quote(
            endpoint
                .host_str()
                .unwrap_or("127.0.0.1")
                .trim_matches(['[', ']']),
        );
        let port = endpoint.port_or_known_default().unwrap_or(80).to_string();
        let ignore = bypass
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(quote)
            .collect::<Vec<_>>()
            .join(", ");
        let values = [
            format!("[{ignore}]"),
            host.clone(),
            port.clone(),
            host.clone(),
            port.clone(),
            if mixed { host } else { "''".into() },
            if mixed { port } else { "0".into() },
            "'manual'".into(),
        ];
        let entries = values
            .into_iter()
            .enumerate()
            .map(|(i, set)| {
                Ok(Entry {
                    owned: false,
                    old: settings(i, None, &lease)?,
                    set,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut journal = Journal {
            owner: Uuid::new_v4().to_string(),
            entries,
        };
        let mut watcher = helper(PROXY_WATCH)?
            .arg(&journal.owner)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(Fault::io)?;
        if let Err(e) = ack(&mut watcher) {
            drop(watcher.stdin.take());
            let _ = watcher.wait();
            return Err(e);
        }
        self.owner = Some(Owner {
            dir: dir.clone(),
            lease,
            watcher,
        });
        let result = (|| {
            let lease = &self.owner.as_ref().expect("installed proxy guard").lease;
            json(&path(&dir), &journal)?;
            for i in 0..journal.entries.len() {
                let entry = &journal.entries[i];
                if !same(&entry.old, &entry.set) {
                    if !same(&settings(i, None, lease)?, &entry.old) {
                        return Err(Fault::new(
                            "系统代理已由其他程序修改",
                            "System proxy changed during setup",
                        ));
                    }
                    // Arm just this field immediately before its external write.
                    journal.entries[i].owned = true;
                    json(&path(&dir), &journal)?;
                    settings(i, Some(&journal.entries[i].set), lease)?;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            self.restore()?;
        }
        result
    }

    pub fn restore(&mut self) -> Result<()> {
        let Some(owner) = self.owner.as_ref() else {
            return Ok(());
        };
        restore(&owner.dir, None, &owner.lease)?;
        if let Some(Owner {
            lease, mut watcher, ..
        }) = self.owner.take()
        {
            drop(lease);
            drop(watcher.stdin.take());
            let _ = watcher.wait();
        }
        Ok(())
    }
}

impl Drop for SystemProxy {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}
