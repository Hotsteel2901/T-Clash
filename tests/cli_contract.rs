// SPDX-License-Identifier: AGPL-3.0-or-later

//! Black-box CLI contract. The only service used is a loopback HTTP fixture.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

const TOKEN: &str = "sentinel-not-for-output";

fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tclash"));
    command
        .args(["--lang", "en", "--data-dir"])
        .arg(root)
        .env("TOKIO_WORKER_THREADS", "1")
        .env_remove("TCLASH_CONTROLLER")
        .env("TCLASH_SECRET", TOKEN);
    command
}

fn single_json(bytes: &[u8]) -> Value {
    let text = std::str::from_utf8(bytes).unwrap();
    assert_eq!(text.lines().count(), 1, "{text:?}");
    assert!(!text.contains(TOKEN));
    serde_json::from_str(text).unwrap()
}

fn success(output: Output, command: &str) -> Value {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let obj = single_json(&output.stdout);
    assert_eq!(obj["schema_version"], 1);
    assert_eq!(obj["ok"], true);
    assert_eq!(obj["command"], command);
    obj["data"].clone()
}

fn failure(output: Output, exit: i32, category: &str) -> String {
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let obj = single_json(&output.stderr);
    assert_eq!(obj["schema_version"], 1);
    assert_eq!(obj["ok"], false);
    assert_eq!(obj["error"]["code"], category);
    obj["error"]["message"].as_str().unwrap().to_owned()
}

// Bound accept/read waits so a CLI regression fails the test instead of hanging CI.
fn fixture(
    count: usize,
    respond: impl Fn(&str, &[u8]) -> (&'static str, &'static str) + Send + 'static,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let thread = thread::spawn(move || {
        for _ in 0..count {
            let deadline = Instant::now() + Duration::from_secs(12);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("fixture did not receive expected request: {e}"),
                }
            };
            // Winsock can inherit the listening socket's nonblocking mode.
            // The fixture's buffered HTTP parser needs a blocking stream with a timeout.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                lines.push(line.trim_end().to_owned());
            }
            assert!(
                lines
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&format!("authorization: bearer {TOKEN}")))
            );
            let len = lines
                .iter()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .map(|(_, len)| len.trim().parse::<usize>().unwrap())
                .unwrap_or(0);
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let (status, body) = respond(&lines[0], &body);
            write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (address, thread)
}

#[test]
fn offline_metadata_and_argument_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("uncreated");
    for flag in ["--version", "-V", "version"] {
        let data = success(
            cli(&root).args([flag, "--json"]).output().unwrap(),
            "version",
        );
        assert_eq!(data["version"], env!("CARGO_PKG_VERSION"));
    }
    for (lang, needle) in [("zh", "用法"), ("en", "Usage")] {
        let data = success(
            cli(&root)
                .args(["--json", "--lang", lang, "-h"])
                .output()
                .unwrap(),
            "help",
        );
        assert!(data["text"].as_str().unwrap().contains(needle));
    }
    for args in [
        vec![TOKEN, "--json"],
        vec!["--json", "mode", "invalid"],
        vec!["--json", "exec", "--", "never-invoked"],
        vec!["--json"],
    ] {
        failure(cli(&root).args(args).output().unwrap(), 2, "usage");
    }
    assert!(
        !root.exists(),
        "metadata or invalid usage wrote to the data directory"
    );
}

#[test]
fn profile_metadata_is_allowlisted_and_offline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    let profile = dir.path().join("Example.yaml");
    fs::write(&profile, format!("secret: {TOKEN}\nproxies: []\n")).unwrap();
    let imported = success(
        cli(&root)
            .args(["--json", "import"])
            .arg(profile)
            .output()
            .unwrap(),
        "import",
    );
    assert_eq!(imported["profile"]["name"], "Example");
    assert_eq!(imported["profile"]["source_type"], "file");
    // Exercise stored subscription credentials as well as raw YAML.
    let path = root.join("state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let profile = &mut state["profiles"][0];
    profile["source"] =
        json!({"type":"subscription", "url":format!("https://example.invalid/path?token={TOKEN}")});
    state["active"] = imported["profile"]["id"].clone();
    fs::write(path, state.to_string()).unwrap();
    let profiles = success(
        cli(&root)
            .args(["--controller", "not-a-url", "profiles", "--json"])
            .output()
            .unwrap(),
        "profiles",
    );
    assert_eq!(
        profiles["profiles"],
        json!([{
            "id": imported["profile"]["id"], "name":"Example", "source_type":"subscription", "active":true
        }])
    );
}

#[test]
fn status_and_mode_use_real_controller_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let (url, server) = fixture(3, |line, body| match line {
        "GET /version HTTP/1.1" => ("200 OK", r#"{"version":"v-fixture"}"#),
        "GET /configs HTTP/1.1" => (
            "200 OK",
            r#"{"mode":"global","mixed-port":7891,"port":7892,"socks-port":7893}"#,
        ),
        "PATCH /configs HTTP/1.1" => {
            assert_eq!(
                serde_json::from_slice::<Value>(body).unwrap(),
                json!({"mode":"rule"})
            );
            ("204 No Content", "")
        }
        _ => panic!("unexpected request: {line}"),
    });
    let data = success(
        cli(dir.path())
            .args(["--controller", &url, "--lang", "zh", "status", "--json"])
            .output()
            .unwrap(),
        "status",
    );
    assert_eq!(
        data,
        json!({"core_version":"v-fixture", "mode":"global", "mixed_port":7891, "http_port":7892, "socks_port":7893})
    );
    let data = success(
        cli(dir.path())
            .args(["mode", "rule", "--controller", &url, "--json"])
            .output()
            .unwrap(),
        "mode",
    );
    assert_eq!(data, json!({"mode":"rule"}));
    server.join().unwrap();
}

#[test]
fn errors_do_not_echo_controller_response_or_body() {
    let dir = tempfile::tempdir().unwrap();
    let (url, server) = fixture(1, |_, _| {
        (
            "400 Bad Request",
            r#"{"message":"private body sentinel-not-for-output"}"#,
        )
    });
    let message = failure(
        cli(dir.path())
            .args(["env", "--json", "--controller", &url])
            .output()
            .unwrap(),
        1,
        "operation_failed",
    );
    assert!(message.contains("400"));
    assert!(!message.contains("private body"));
    server.join().unwrap();
}

#[test]
fn env_has_shell_and_machine_formats() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("state.json"),
        json!({"schema":1, "preferences":{"bypass":"localhost, a'b"}}).to_string(),
    )
    .unwrap();
    let (url, server) = fixture(2, |line, _| {
        assert_eq!(line, "GET /configs HTTP/1.1");
        ("200 OK", r#"{"mixed-port":0,"port":4321}"#)
    });
    let data = success(
        cli(dir.path())
            .args(["env", "--controller", &url, "--json"])
            .output()
            .unwrap(),
        "env",
    );
    assert_eq!(
        data,
        json!({"http_proxy":"http://127.0.0.1:4321/", "https_proxy":"http://127.0.0.1:4321/", "no_proxy":"localhost,a'b"})
    );
    let shell = cli(dir.path())
        .args(["env", "--controller", &url])
        .output()
        .unwrap();
    assert!(shell.status.success());
    assert!(shell.stderr.is_empty());
    let shell = String::from_utf8(shell.stdout).unwrap();
    assert!(shell.contains("no_proxy='localhost,a'\"'\"'b'"));
    assert!(shell.contains("HTTP_PROXY=\"$http_proxy\""));
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
fn exec_passes_through_child_streams_flags_and_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let (url, server) = fixture(1, |_, _| ("200 OK", r#"{"mixed-port":8765}"#));
    let output = cli(dir.path())
        .args([
            "--controller",
            &url,
            "exec",
            "--",
            "sh",
            "-c",
            "printf '%s:%s' \"$1\" \"$HTTPS_PROXY\"; printf child-error >&2; exit 23",
            "sh",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(23));
    assert_eq!(output.stdout, b"--json:http://127.0.0.1:8765/");
    assert_eq!(output.stderr, b"child-error");
    server.join().unwrap();
}

#[cfg(windows)]
#[test]
fn exec_forwards_windows_child_output_and_exit_status() {
    let dir = tempfile::tempdir().unwrap();
    let (url, server) = fixture(2, |_, _| ("200 OK", r#"{"mixed-port":8765}"#));
    let output = cli(dir.path())
        .args([
            "--controller",
            &url,
            "exec",
            "--",
            env!("CARGO_BIN_EXE_tclash"),
            "--version",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        std::str::from_utf8(&output.stdout).unwrap().trim_end(),
        format!("TClash {}", env!("CARGO_PKG_VERSION"))
    );
    assert!(output.stderr.is_empty());
    let output = cli(dir.path())
        .args([
            "--controller",
            &url,
            "exec",
            "--",
            "cmd.exe",
            "/d",
            "/c",
            "exit",
            "23",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(23));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    server.join().unwrap();
}
