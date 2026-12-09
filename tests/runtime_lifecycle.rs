// SPDX-License-Identifier: AGPL-3.0-or-later
/// Exercise the actual PTY, child processes and kernel locks. GSettings and the
/// HTTP core are private test doubles; the user's session is never accessed.
#[cfg(target_os = "linux")]
#[test]
fn hard_exit_recovery_and_detached_core() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/runtime-fixtures/lifecycle.py"
        ))
        .arg(env!("CARGO_BIN_EXE_tclash"))
        .output()
        .expect("Linux PTY regression test requires python3 (standard library only)");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
