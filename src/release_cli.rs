// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::{
    bundled_core,
    lang::{Fault, Result},
};
use std::{path::PathBuf, process::Stdio, time::Duration};

pub fn embedded_path() -> Result<Option<PathBuf>> {
    bundled_core::materialize().map_err(Fault::io)
}

pub async fn embedded_version() -> Result<(&'static str, String)> {
    let missing = || Fault::new("此构建未内嵌 mihomo", "This build does not embed mihomo");
    let pinned = bundled_core::VERSION.ok_or_else(missing)?;
    let binary = embedded_path()?.ok_or_else(missing)?;
    let mut command = tokio::process::Command::new(binary);
    command.arg("-v").stdin(Stdio::null()).kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(10), command.output())
        .await
        .map_err(|_| {
            Fault::new(
                "读取内嵌内核版本超时",
                "Embedded core version check timed out",
            )
        })?
        .map_err(Fault::io)?;
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    let version = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| line.split_whitespace().any(|part| part == pinned))
        .filter(|_| result.status.success())
        .ok_or_else(|| {
            Fault::new(
                "内嵌内核版本与发布配置不符",
                "Embedded core did not report the pinned version",
            )
        })?;
    Ok((pinned, version.to_owned()))
}
