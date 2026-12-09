// SPDX-License-Identifier: AGPL-3.0-or-later

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "bundled-core")]
    bundle();
}

// Cargo never downloads executable code. Even an explicitly supplied file must
// match the reviewed binary hash for the *target*, not the host.
#[cfg(feature = "bundled-core")]
fn bundle() {
    use ring::digest::{SHA256, digest};
    use std::{env, fs, path::PathBuf};
    println!("cargo:rerun-if-changed=packaging/mihomo.lock");
    println!("cargo:rerun-if-env-changed=TCLASH_MIHOMO_BIN");
    let target = env::var("TARGET").unwrap();
    let mut rows = include_str!("packaging/mihomo.lock").lines();
    let version = rows.next().unwrap().split_whitespace().next().unwrap();
    let raw_hash = rows
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .find(|fields| fields.first().copied() == Some(target.as_str()))
        .and_then(|fields| fields.get(3).map(|s| s.to_string()))
        .unwrap_or_else(|| {
            panic!("no bundled mihomo pin for {target}; build without --features bundled-core")
        });
    let path = env::var_os("TCLASH_MIHOMO_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from("target")
                .join("mihomo")
                .join(&target)
                .join("core")
        });
    println!("cargo:rerun-if-changed={}", path.display());
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!(
        "missing bundled core for {target} at {}: {e}; run: python3 scripts/bundle.py fetch {target}", path.display()));
    let actual: String = digest(&SHA256, &bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        actual, raw_hash,
        "wrong mihomo binary for {target}; refusing to embed"
    );
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("mihomo.bin"),
        bytes,
    )
    .unwrap();
    println!("cargo:rustc-env=TCLASH_CORE_VERSION={version}");
    println!("cargo:rustc-env=TCLASH_CORE_SHA256={raw_hash}");
}
