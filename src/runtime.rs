// SPDX-License-Identifier: AGPL-3.0-or-later
//! Opt-in, per-data-directory core supervision. No login items or system services.
//! PIDs are never persisted or trusted for signalling; a stop request is scoped to
//! one random generation and only its supervisor can stop the child it created.
mod proxy;
pub use proxy::{SystemProxy, recover_proxy};

use crate::{
    api::Api,
    core::Managed,
    lang::{Fault, Lang, Result},
    model::{self, CORE_FILE, Store, http_url, private_dir, read_bounded, write_private},
};
use fs2::FileExt;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
use tokio::time::{Instant, sleep, timeout};
use url::Url;
use uuid::Uuid;

#[derive(Serialize)]
pub struct Status {
    pub running: bool,
    pub controller: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Session {
    generation: Uuid,
    controller: String,
    secret: String,
}

fn lease(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(Fault::io)
}

fn try_lock(file: &File) -> Result<bool> {
    match FileExt::try_lock_exclusive(file) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(false),
        Err(e) => Err(Fault::io(e)),
    }
}

fn lock(path: &Path) -> Result<File> {
    let lock = lease(path)?;
    if !try_lock(&lock)? {
        return Err(Fault::new(
            "此资源正由另一个 TClash 进程管理",
            "Already managed by another TClash process",
        ));
    }
    Ok(lock)
}

const MAX_METADATA: usize = 256 * 1024;

fn json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let data = serde_json::to_vec(value).map_err(Fault::io)?;
    if data.len() > MAX_METADATA {
        return Err(Fault::new(
            "恢复记录过大，未写入",
            "Recovery metadata is too large to persist",
        ));
    }
    write_private(path, &data, true)?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(parent) = path.parent() {
        // The temp file was already synced; persist its rename before allowing
        // external GSettings writes that could outlive an OS/power failure.
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(Fault::io)?;
    }
    Ok(())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read_bounded(path, MAX_METADATA)?).map_err(Fault::io)
}

fn runtime(root: &Path) -> PathBuf {
    root.join("daemon")
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Fault::io(e)),
    }
}

fn own_file(dir: &Path, generation: Uuid, kind: &str) -> PathBuf {
    dir.join(format!("{generation}.{kind}"))
}

fn session(root: &Path) -> Result<Option<Session>> {
    let dir = runtime(root);
    // The short registry lock gives readers a coherent pair (metadata + lease).
    // If the daemon dies ungracefully, the OS releases its generation-specific
    // lease, so old credentials will never be offered to a new listener.
    if !dir.try_exists().map_err(Fault::io)? {
        return Ok(None);
    }
    let registry = lease(&dir.join("registry.lock"))?;
    FileExt::lock_shared(&registry).map_err(Fault::io)?;
    let path = dir.join("session.json");
    if !path.try_exists().map_err(Fault::io)? {
        return Ok(None);
    }
    let s: Session = read_json(&path)?;
    let live = own_file(&dir, s.generation, "lease");
    if !live.try_exists().map_err(Fault::io)? {
        return Ok(None);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(live)
        .map_err(Fault::io)?;
    if try_lock(&file)? {
        return Ok(None);
    }
    Ok(Some(s))
}

pub fn connection(root: &Path) -> Result<Option<(Url, String)>> {
    session(root)?
        .map(|s| {
            let url = http_url(&s.controller)?;
            // Never send these private credentials to a non-loopback HTTP endpoint.
            Api::new(url.clone(), String::new())?.managed_address()?;
            Ok((url, s.secret))
        })
        .transpose()
}

pub fn status(root: &Path) -> Result<Status> {
    let controller = session(root)?.map(|s| s.controller);
    Ok(Status {
        running: controller.is_some(),
        controller,
    })
}

const SERVICE: &str = "--__tclash-supervise";
const GUARD: &str = "--__tclash-core-guard";
const PROXY_WATCH: &str = "--__tclash-proxy-watch";

fn helper(kind: &str) -> Result<Command> {
    let mut cmd = Command::new(env::current_exe().map_err(Fault::io)?);
    cmd.arg(kind)
        .env("TOKIO_WORKER_THREADS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and only affects the new process.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        cmd.creation_flags(0x8 | 0x200);
    }
    Ok(cmd)
}

fn reply(error: Option<&Fault>) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &error.map(|e| e.display(Lang::En))).map_err(Fault::io)?;
    out.write_all(b"\n")
        .and_then(|()| out.flush())
        .map_err(Fault::io)
}

fn ack(child: &mut Child) -> Result<()> {
    let stdout = child
        .stdout
        .take()
        .expect("helper startup uses piped stdout");
    let mut line = String::new();
    BufReader::new(stdout.take(128 * 1024))
        .read_line(&mut line)
        .map_err(Fault::io)?;
    if line.is_empty() {
        return Err(Fault::new(
            "后台进程在就绪前已退出",
            "Background process exited before signalling readiness",
        ));
    }
    match serde_json::from_str::<Option<String>>(&line).map_err(Fault::io)? {
        None => Ok(()),
        Some(message) => Err(Fault::with("启动失败", "Startup failed", message)),
    }
}

pub async fn start(root: &Path, binary: &Path, controller: &str) -> Result<Status> {
    let url = http_url(controller)?;
    Api::new(url, String::new())?.managed_address()?;
    let mut child = helper(SERVICE)?
        .arg(root)
        .arg(binary)
        .arg(controller)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(Fault::io)?;
    tokio::task::spawn_blocking(move || {
        let result = ack(&mut child);
        if result.is_err() {
            let _ = child.wait();
        }
        result
    })
    .await
    .map_err(Fault::io)??;
    let report = status(root)?;
    if !report.running {
        return Err(Fault::new(
            "后台内核已退出",
            "Background core exited after startup",
        ));
    }
    Ok(report)
}

pub async fn stop(root: &Path) -> Result<Status> {
    let Some(s) = session(root)? else {
        return status(root);
    };
    let request = own_file(&runtime(root), s.generation, "stop");
    write_private(&request, b"", true)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match session(root)? {
            Some(current) if current.generation == s.generation => {}
            _ => {
                remove(&request)?;
                return status(root);
            }
        }
        if Instant::now() >= deadline {
            return Err(Fault::new(
                "后台停止超时；未向任何 PID 发送信号",
                "Timed out stopping daemon; no PID was signalled",
            ));
        }
        sleep(Duration::from_millis(70)).await;
    }
}

fn registered<F, T>(dir: &Path, body: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    let registry = lease(&dir.join("registry.lock"))?;
    FileExt::lock_exclusive(&registry).map_err(Fault::io)?;
    body()
}

async fn supervise(root: &Path, binary: &Path, controller: &str) -> Result<()> {
    let dir = runtime(root);
    private_dir(&dir)?;
    let _service = lock(&dir.join("service.lock"))?;
    let state = dir.join("session.json");
    // Exclusive service ownership means a prior generation is definitely dead.
    registered(&dir, || {
        if state.try_exists().map_err(Fault::io)? {
            let old: Session = read_json(&state)?;
            remove(&own_file(&dir, old.generation, "stop"))?;
            remove(&own_file(&dir, old.generation, "lease"))?;
            remove(&state)?;
        }
        Ok(())
    })?;
    let store = Store::open(root.to_owned(), false, false)?;
    let s = Session {
        generation: Uuid::new_v4(),
        controller: controller.into(),
        secret: Uuid::new_v4().simple().to_string(),
    };
    let api = Api::new(http_url(controller)?, s.secret.clone())?;
    let address = api.managed_address()?;
    // Refuse to report another service's API as our own at startup.
    drop(TcpListener::bind(&address).map_err(|e| {
        Fault::with(
            "无法占用本地控制器端口",
            "Local controller port unavailable",
            e,
        )
    })?);
    let mut core = Managed::new(binary.into(), store.core_dir(), address, s.secret.clone());
    core.start(&store.data)?;
    let lease_path = own_file(&dir, s.generation, "lease");
    let request = own_file(&dir, s.generation, "stop");
    let lease_handle = lock(&lease_path)?;
    let result = async {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(error) = core.check() {
                return Err(error);
            }
            if matches!(
                timeout(Duration::from_millis(500), api.version()).await,
                Ok(Ok(_))
            ) {
                break;
            }
            if Instant::now() >= deadline {
                return Err(Fault::new(
                    "mihomo 控制器就绪超时，请查看 core/core.log",
                    "mihomo did not become ready; see core/core.log",
                ));
            }
            sleep(Duration::from_millis(80)).await;
        }
        registered(&dir, || json(&state, &s))?;
        reply(None)?;
        loop {
            if let Some(error) = core.check() {
                return Err(error);
            }
            if request.try_exists().map_err(Fault::io)? {
                return Ok(());
            }
            sleep(Duration::from_millis(100)).await;
        }
    }
    .await;
    let stopped = core.stop().await;
    let cleanup = registered(&dir, || {
        remove(&state)?;
        drop(lease_handle);
        remove(&lease_path)?;
        remove(&request)
    });
    result.and(stopped).and(cleanup)
}

pub(super) fn spawn_guard(binary: &Path, dir: &Path, input: &Path) -> Result<Child> {
    let mut child = helper(GUARD)?
        .arg(binary)
        .arg(dir)
        .arg(input)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(Fault::io)?;
    if let Err(error) = ack(&mut child) {
        drop(child.stdin.take());
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

fn guard(binary: &Path, dir: &Path, input: &Path) -> Result<()> {
    // Foreground TUI and daemon contend for the same lock before replacing YAML or logs.
    let _ownership = lock(&dir.join("managed.lock"))?;
    let config = dir.join(CORE_FILE);
    write_private(&config, &read_bounded(input, model::MAX_STATE)?, true)?;
    let log_path = dir.join("core.log");
    write_private(&log_path, b"", true)?;
    let log = File::options()
        .append(true)
        .open(log_path)
        .map_err(Fault::io)?;
    let mut cmd = Command::new(binary);
    cmd.arg("-d")
        .arg(dir)
        .arg("-f")
        .arg(&config)
        .stdin(Stdio::null())
        .stderr(log.try_clone().map_err(Fault::io)?)
        .stdout(log);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: only signal-safe syscalls and an errno check between fork/exec.
        // If the guard itself vanishes, do not leave a privileged routing process.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    let mut core = cmd
        .spawn()
        .map_err(|e| Fault::with("无法启动 mihomo", "Could not start mihomo", e))?;
    let (tx, rx) = mpsc::channel();
    let result = (|| {
        // EOF, not a rediscovered PID, proves that our particular owner disappeared.
        thread::Builder::new()
            .name("owner-pipe".into())
            .spawn(move || {
                let _ = io::stdin().read(&mut [0u8; 1]);
                let _ = tx.send(());
            })
            .map_err(Fault::io)?;
        reply(None)?;
        loop {
            if let Some(status) = core.try_wait().map_err(Fault::io)? {
                return Err(Fault::with("mihomo 已退出", "mihomo exited", status));
            }
            if !matches!(
                rx.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                return Ok(());
            }
        }
    })();
    let stopped = stop_child(&mut core);
    result.and(stopped)
}

fn stop_child(core: &mut Child) -> Result<()> {
    if core.try_wait().map_err(Fault::io)?.is_some() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        // SAFETY: this is our direct, unreaped child; its PID cannot be reused.
        unsafe {
            libc::kill(core.id() as libc::pid_t, libc::SIGTERM);
        }
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < until {
            if core.try_wait().map_err(Fault::io)?.is_some() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
    core.kill().map_err(Fault::io)?;
    core.wait().map(|_| ()).map_err(Fault::io)
}

pub async fn internal() -> Option<Result<()>> {
    let mut args = env::args_os().skip(1);
    let kind = args.next()?;
    let result = match kind.to_str()? {
        SERVICE | GUARD | PROXY_WATCH => {
            let rest: Vec<_> = args.collect();
            match (kind.to_str()?, rest.as_slice()) {
                (SERVICE, [root, bin, addr]) if addr.to_str().is_some() => {
                    supervise(Path::new(root), Path::new(bin), addr.to_str().unwrap()).await
                }
                (GUARD, [bin, dir, config]) => {
                    guard(Path::new(bin), Path::new(dir), Path::new(config))
                }
                (PROXY_WATCH, [id]) => proxy::watch(id.to_str().unwrap_or("")),
                _ => Err(Fault::new("无效的内部参数", "Invalid helper arguments")),
            }
        }
        _ => return None,
    };
    if let Err(e) = &result {
        let _ = reply(Some(e));
    }
    Some(result)
}
