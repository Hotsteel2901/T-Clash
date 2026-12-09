// SPDX-License-Identifier: AGPL-3.0-or-later

mod api;
mod app;
mod bundled_core;
mod core;
mod demo;
mod lang;
mod model;
mod release_cli;
mod runtime;
mod shares;
mod ui;

use api::{Api, Config};
use core::Managed;
use lang::{Fault, Lang, Result};
use model::{Mode, Profile, Source, Store, default_root, http_url};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};
use uuid::Uuid;

enum Command {
    Tui,
    Help,
    Version,
    Status,
    Profiles,
    CoreVersion,
    Daemon(DaemonCommand),
    Shell,
    Exec(Vec<OsString>),
    Mode(Mode),
    Import(String),
}

#[derive(Clone, Copy)]
enum DaemonCommand {
    Start,
    Status,
    Stop,
    Recover,
}

struct Options {
    command: Command,
    lang: Option<Lang>,
    root: PathBuf,
    core: Option<PathBuf>,
    controller: String,
    controller_explicit: bool,
    bookmark: Option<String>,
    no_mouse: bool,
    ascii: bool,
    demo: bool,
    json: bool,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut options = Self {
            command: Command::Tui,
            lang: None,
            root: default_root(),
            core: None,
            controller: env::var("TCLASH_CONTROLLER")
                .unwrap_or_else(|_| "http://127.0.0.1:9090".into()),
            controller_explicit: env::var_os("TCLASH_CONTROLLER").is_some(),
            bookmark: None,
            no_mouse: false,
            ascii: false,
            demo: false,
            json: false,
        };
        let mut args = env::args_os().skip(1);
        while let Some(arg) = args.next() {
            let arg = utf8_arg(arg)?;
            let missing = || Fault::with("参数缺少值", "Missing argument value", &arg);
            match arg.as_str() {
                "--lang" => {
                    options.lang = Some(
                        Lang::parse(&utf8_arg(args.next().ok_or_else(missing)?)?).ok_or_else(
                            || Fault::new("语言可选 zh 或 en", "Choose zh or en for language"),
                        )?,
                    );
                }
                "--controller" => {
                    options.controller = utf8_arg(args.next().ok_or_else(missing)?)?;
                    options.controller_explicit = true;
                }
                "--bookmark" => {
                    options.bookmark = Some(utf8_arg(args.next().ok_or_else(missing)?)?)
                }
                "--data-dir" => options.root = args.next().ok_or_else(missing)?.into(),
                "--core" => options.core = Some(args.next().ok_or_else(missing)?.into()),
                "--no-mouse" => options.no_mouse = true,
                "--ascii" => options.ascii = true,
                "--demo" => options.demo = true,
                "--json" => options.json = true,
                "exec" => {
                    if !matches!(options.command, Command::Tui) {
                        return Err(Fault::new("请只指定一条命令", "Specify one command"));
                    }
                    if args.next().as_deref() != Some(std::ffi::OsStr::new("--")) {
                        return Err(Fault::new(
                            "用法为 tclash exec -- 命令 [参数]",
                            "Use tclash exec -- COMMAND [ARGS]",
                        ));
                    }
                    let child = args.collect::<Vec<_>>();
                    if child.is_empty() {
                        return Err(missing());
                    }
                    options.command = Command::Exec(child);
                    break;
                }
                "--help" | "-h" | "help" | "--version" | "-V" | "version" | "profiles"
                | "status" | "env" | "mode" | "import" | "daemon" | "core-version" => {
                    if !matches!(options.command, Command::Tui) {
                        return Err(Fault::new("请只指定一条命令", "Specify one command"));
                    }
                    options.command = match arg.as_str() {
                        "--help" | "-h" | "help" => Command::Help,
                        "--version" | "-V" | "version" => Command::Version,
                        "profiles" => Command::Profiles,
                        "core-version" => Command::CoreVersion,
                        "daemon" => Command::Daemon(
                            match utf8_arg(args.next().ok_or_else(missing)?)?.as_str() {
                                "start" => DaemonCommand::Start,
                                "status" => DaemonCommand::Status,
                                "stop" => DaemonCommand::Stop,
                                "recover" => DaemonCommand::Recover,
                                _ => {
                                    return Err(Fault::new(
                                        "后台命令可选 start、status、stop 或 recover",
                                        "Choose daemon start, status, stop, or recover",
                                    ));
                                }
                            },
                        ),
                        "status" => Command::Status,
                        "env" => Command::Shell,
                        "import" => Command::Import(utf8_arg(args.next().ok_or_else(missing)?)?),
                        "mode" => {
                            let value = utf8_arg(args.next().ok_or_else(missing)?)?;
                            let mode = Mode::ALL
                                .into_iter()
                                .find(|mode| mode.api() == value)
                                .ok_or_else(|| {
                                    Fault::new(
                                        "出站模式可选 rule、global 或 direct",
                                        "Choose rule, global or direct",
                                    )
                                })?;
                            Command::Mode(mode)
                        }
                        _ => unreachable!(),
                    };
                }
                _ => {
                    return Err(Fault::new(
                        "无法识别参数，请查看 --help",
                        "Unrecognized argument; see --help",
                    ));
                }
            }
        }
        let interactive = matches!(options.command, Command::Tui);
        if options.json && matches!(options.command, Command::Tui | Command::Exec(_)) {
            return Err(Fault::new(
                "--json 不能用于交互界面或 exec",
                "--json cannot be used with the TUI or exec",
            ));
        }
        let daemon_start = matches!(options.command, Command::Daemon(DaemonCommand::Start));
        if (!interactive && options.demo)
            || (!interactive && !daemon_start && options.core.is_some())
        {
            return Err(Fault::new(
                "--demo 仅用于交互界面；--core 也可用于 daemon start",
                "--demo is for the TUI; --core is also supported with daemon start",
            ));
        }
        if options.bookmark.is_some() && matches!(options.command, Command::Daemon(_)) {
            return Err(Fault::new(
                "后台内核不能使用外部控制器书签",
                "Daemon commands cannot use an external controller bookmark",
            ));
        }
        if options.demo && options.core.is_some() {
            return Err(Fault::new(
                "演示模式无法同时托管内核",
                "Demo mode cannot manage a core",
            ));
        }
        if options.bookmark.is_some() && options.core.is_some() {
            return Err(Fault::new(
                "--bookmark 适用于外部控制器",
                "--bookmark is for external controllers",
            ));
        }
        if options.root.is_relative() {
            options.root = env::current_dir().map_err(Fault::io)?.join(options.root);
        }
        Ok(options)
    }
}

// Find the presentation flags even if parsing later fails. Option values (including
// OS paths named "--json") and the arguments of an exec child are not our flags.
fn output_preferences() -> (Lang, bool) {
    let mut args = env::args_os().skip(1);
    let mut lang = Lang::detect();
    let mut json = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => json = true,
            Some("--lang") => {
                if let Some(value) = args
                    .next()
                    .as_deref()
                    .and_then(|s| s.to_str())
                    .and_then(Lang::parse)
                {
                    lang = value;
                }
            }
            Some("exec") => break,
            Some(
                "--core" | "--controller" | "--bookmark" | "--data-dir" | "import" | "mode"
                | "daemon",
            ) => {
                args.next();
            }
            _ => {}
        }
    }
    (lang, json)
}

const SCHEMA_VERSION: u8 = 1;

fn print_json(command: &str, data: Value) {
    println!(
        "{}",
        json!({"schema_version": SCHEMA_VERSION, "ok": true, "command": command, "data": data})
    );
}

fn report_error(mut error: Fault, lang: Lang, json_output: bool, usage: bool) -> ExitCode {
    // Details can include subscription URLs, fragments of invalid profiles, or a
    // controller-provided error body. Never echo them into scripts' logs.
    if json_output {
        let http = error
            .detail
            .split(" · ")
            .next()
            .filter(|s| {
                s.len() == 8 && s.starts_with("HTTP ") && s[5..].bytes().all(|b| b.is_ascii_digit())
            })
            .map(str::to_owned);
        error.detail.clear();
        if let Some(status) = http {
            error.detail = status;
        }
        let code = if usage { "usage" } else { "operation_failed" };
        eprintln!(
            "{}",
            json!({"schema_version": SCHEMA_VERSION, "ok": false, "error": {"code": code, "message": error.display(lang)}})
        );
    } else {
        eprintln!("TClash · {}", error.display(lang));
    }
    if usage {
        ExitCode::from(2)
    } else {
        ExitCode::FAILURE
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let (mut lang, json_output) = output_preferences();
    if let Some(result) = runtime::internal().await {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_error(error, lang, false, false),
        };
    }
    let options = match Options::parse() {
        Ok(options) => options,
        Err(error) => return report_error(error, lang, json_output, true),
    };
    match run(options, &mut lang).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report_error(error, lang, json_output, false),
    }
}

async fn run(options: Options, lang: &mut Lang) -> Result<()> {
    match options.command {
        Command::Help => {
            if options.json {
                print_json("help", json!({"text": help_text(*lang)}));
            } else {
                println!("{}", help_text(*lang));
            }
            return Ok(());
        }
        Command::Version => {
            if options.json {
                print_json(
                    "version",
                    json!({"name": "TClash", "version": env!("CARGO_PKG_VERSION")}),
                );
            } else {
                println!("TClash {}", env!("CARGO_PKG_VERSION"));
            }
            return Ok(());
        }
        Command::CoreVersion => {
            let (pinned, version) = release_cli::embedded_version().await?;
            if options.json {
                print_json(
                    "core-version",
                    json!({"pinned_version": pinned, "core_version": version}),
                );
            } else {
                println!("{}", lang::clean(&version));
            }
            return Ok(());
        }
        Command::Daemon(command) => return run_daemon(&options, command, *lang).await,
        _ => {}
    }
    let interactive = matches!(options.command, Command::Tui);
    if interactive && !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return Err(Fault::new(
            "交互界面需要终端。请运行 tclash --help 查看命令行功能",
            "The TUI needs a terminal. Run tclash --help for command-line features",
        ));
    }
    // Starting from a bare TTY or over SSH must not depend on GNOME.
    // A pending journal can be recovered in the original desktop session.
    if interactive
        && !options.demo
        && cfg!(target_os = "linux")
        && env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
    {
        runtime::recover_proxy()?;
    }
    let local_default = !options.controller_explicit
        && options.bookmark.is_none()
        && options.core.is_none()
        && env::var_os("TCLASH_SECRET").is_none()
        && !options.demo;
    let mut foreground_core = options.core.clone();

    let writable = matches!(options.command, Command::Tui | Command::Import(_));
    let mut store = Store::open(options.root.clone(), writable, options.demo)?;
    *lang = options
        .lang
        .or(store.data.preferences.language)
        .unwrap_or(*lang);

    if matches!(options.command, Command::Profiles) {
        if options.json {
            let profiles: Vec<_> = store
                .data
                .profiles
                .iter()
                .map(|p| profile_summary(p, store.data.active.as_deref() == Some(p.id.as_str())))
                .collect();
            print_json("profiles", json!({"profiles": profiles}));
        } else {
            for p in &store.data.profiles {
                let marker = if store.data.active.as_deref() == Some(p.id.as_str()) {
                    "*"
                } else {
                    "-"
                };
                println!("{marker} {} · {}", lang::clean(&p.id), lang::clean(&p.name));
            }
        }
        return Ok(());
    }
    if let Command::Import(source) = options.command {
        let profile = api::import(source).await?;
        let summary = profile_summary(&profile, false);
        let name = profile.name.clone();
        let mut data = store.data.clone();
        data.profiles.push(profile);
        store.commit(data)?;
        if options.json {
            print_json("import", json!({"profile": summary}));
        } else {
            println!(
                "{} · {}",
                lang.pick("已导入", "Imported"),
                lang::clean(&name)
            );
        }
        return Ok(());
    }

    let daemon = if local_default {
        runtime::connection(&options.root)?
    } else {
        None
    };
    if interactive && local_default && daemon.is_none() {
        foreground_core = release_cli::embedded_path()?;
    }
    let daemon_attached = daemon.is_some();
    let (address, secret) = if let Some(connection) = daemon {
        connection
    } else if let Some(name) = &options.bookmark {
        let bookmark = store
            .data
            .controllers
            .iter()
            .find(|entry| entry.name == *name)
            .ok_or_else(|| {
                Fault::with("找不到控制器书签", "Controller bookmark not found", name)
            })?;
        (bookmark.validate()?, bookmark.secret()?)
    } else {
        let secret = if foreground_core.is_some() {
            Uuid::new_v4().simple().to_string()
        } else {
            env::var("TCLASH_SECRET").unwrap_or_default()
        };
        (http_url(&options.controller)?, secret)
    };
    let api = Api::new(address, secret.clone())?;
    match options.command {
        Command::Tui => {
            let managed = match foreground_core {
                Some(binary) => Some(Managed::new(
                    binary,
                    store.core_dir(),
                    api.managed_address()?,
                    secret.clone(),
                )),
                None => None,
            };
            let linux_console = matches!(env::var("TERM").as_deref(), Ok("linux" | "dumb"));
            let ascii = options.ascii || linux_console;
            let mouse = !options.no_mouse && !linux_console;
            let mut app = app::App::new(store, api, managed, *lang);
            if daemon_attached {
                app.set_daemon_secret(secret)?;
            }
            app.current_controller = options.bookmark;
            ui::run(app, mouse, ascii, lang).await
        }
        Command::Status => {
            let (version, config) =
                tokio::try_join!(api.version(), api.get::<Config>(&["configs"]))?;
            if options.json {
                print_json(
                    "status",
                    json!({
                        "core_version": version,
                        "mode": config.mode.map(Mode::api),
                        "mixed_port": config.mixed_port,
                        "http_port": config.port,
                        "socks_port": config.socks_port
                    }),
                );
                return Ok(());
            }
            let version = lang::clean(&version);
            let mode = config.mode.map_or("—", |mode| mode.name(*lang));
            println!(
                "mihomo {version} · {} {mode} · {} {}",
                lang.pick("出站", "Outbound"),
                lang.pick("混合端口", "Mixed port"),
                config.mixed_port
            );
            Ok(())
        }
        Command::Shell => {
            let (proxy, bypass) = proxy_environment(&api, &store.data.preferences.bypass).await?;
            if options.json {
                print_json(
                    "env",
                    json!({"http_proxy": proxy, "https_proxy": proxy, "no_proxy": bypass}),
                );
                return Ok(());
            }
            let escaped = bypass.replace('\'', "'\"'\"'");
            println!(
                "export http_proxy='{}' https_proxy='{}' no_proxy='{escaped}'",
                proxy.as_str(),
                proxy.as_str()
            );
            println!(
                "export HTTP_PROXY=\"$http_proxy\" HTTPS_PROXY=\"$https_proxy\" NO_PROXY=\"$no_proxy\""
            );
            Ok(())
        }
        Command::Exec(args) => {
            let (proxy, bypass) = proxy_environment(&api, &store.data.preferences.bypass).await?;
            let mut child = std::process::Command::new(&args[0]);
            child.args(&args[1..]);
            for key in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"] {
                child.env(key, &proxy);
            }
            child.env("no_proxy", &bypass).env("NO_PROXY", &bypass);
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                Err(Fault::io(child.exec()))
            }
            #[cfg(not(unix))]
            std::process::exit(child.status().map_err(Fault::io)?.code().unwrap_or(1));
        }
        Command::Mode(mode) => {
            api.write(
                Method::PATCH,
                &["configs"],
                Some(json!({"mode": mode.api()})),
            )
            .await?;
            if options.json {
                print_json("mode", json!({"mode": mode.api()}));
            } else {
                println!(
                    "{} · {}",
                    lang.pick("已设置出站模式", "Outbound mode updated"),
                    mode.name(*lang)
                );
            }
            Ok(())
        }
        _ => unreachable!(),
    }
}

async fn run_daemon(options: &Options, command: DaemonCommand, lang: Lang) -> Result<()> {
    let (name, status) = match command {
        DaemonCommand::Start => {
            let binary = if let Some(path) = &options.core {
                path.clone()
            } else {
                release_cli::embedded_path()?.unwrap_or_else(|| PathBuf::from("mihomo"))
            };
            (
                "daemon.start",
                runtime::start(&options.root, &binary, &options.controller).await?,
            )
        }
        DaemonCommand::Status => ("daemon.status", runtime::status(&options.root)?),
        DaemonCommand::Stop => ("daemon.stop", runtime::stop(&options.root).await?),
        DaemonCommand::Recover => {
            runtime::recover_proxy()?;
            if options.json {
                print_json("daemon.recover", json!({"checked": true}));
            } else {
                println!(
                    "{}",
                    lang.pick(
                        "已检查待恢复的系统代理设置",
                        "Checked for pending system proxy restoration"
                    )
                );
            }
            return Ok(());
        }
    };
    if options.json {
        print_json(name, json!(status));
    } else {
        let state = if status.running {
            lang.pick("后台内核正在运行", "Background core is running")
        } else {
            lang.pick("后台内核未运行", "Background core is not running")
        };
        if let Some(controller) = &status.controller {
            println!("{state} · {}", lang::clean(controller));
        } else {
            println!("{state}");
        }
    }
    Ok(())
}

// Deliberate allowlist: serializing Profile or Source directly would expose YAML,
// proxy credentials, and the full tokenized subscription URL.
fn profile_summary(profile: &Profile, active: bool) -> Value {
    let source_type = match &profile.source {
        Source::Custom => "custom",
        Source::File => "file",
        Source::Links => "links",
        Source::Subscription(_) => "subscription",
    };
    json!({"id": profile.id, "name": profile.name, "source_type": source_type, "active": active})
}

fn utf8_arg(value: OsString) -> Result<String> {
    value
        .into_string()
        .map_err(|_| Fault::new("此参数需要 UTF-8 文本", "This argument needs UTF-8 text"))
}

async fn proxy_environment(api: &Api, bypass: &str) -> Result<(String, String)> {
    let config = api.get::<Config>(&["configs"]).await?;
    let proxy = config
        .http_port()
        .map(|port| api.proxy_address(port))
        .ok_or_else(|| {
            Fault::new(
                "内核没有开放 HTTP 或混合端口",
                "Core has no HTTP or mixed listener",
            )
        })?;
    let bypass = bypass
        .split(',')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(",");
    Ok((proxy.to_string(), bypass))
}

fn help_text(lang: Lang) -> &'static str {
    lang.pick(
        r#"TClash — mihomo 终端客户端

用法  tclash [选项] [命令]

  --controller URL    控制器 URL，默认 http://127.0.0.1:9090
  --bookmark 名称     使用已保存的外部控制器
  --core 路径         启动并托管此 mihomo 可执行文件
  --data-dir 路径     配置与备份数据目录
  --lang zh|en        选择简体中文或英文
  --no-mouse          关闭鼠标捕获
  --ascii             使用 ASCII 边框和兼容配色
  --demo              打开交互演示
  --json              命令输出 JSON；错误写入 stderr（不适用于 TUI、exec）
  -h, --help          显示帮助
  -V, --version       显示版本

  daemon start        启动后台内核，TUI 退出后仍然运行
  daemon status       检查后台内核状态
  daemon stop         停止后台内核
  daemon recover      检查并恢复未清理的 GNOME 系统代理设置
  core-version        验证并显示内嵌 mihomo 版本
  profiles            列出已保存的本地配置（无需内核）
  status              显示内核版本、模式与端口
  mode 模式           切换出站（rule、global、direct）
  env                 输出 POSIX shell 代理环境变量
  import 来源         导入 YAML、订阅、安装链接或一组分享链接
  exec -- 命令 [参数]  只为该命令设置代理环境变量

外部控制器支持 TCLASH_CONTROLLER 和 TCLASH_SECRET 环境变量。
在界面中按 ? 查看键位，按 l 切换语言。"#,
        r#"TClash — a terminal interface for mihomo

Usage  tclash [options] [command]

  --controller URL    Controller URL (default http://127.0.0.1:9090)
  --bookmark NAME     Use a saved external controller
  --core PATH         Start and manage this mihomo executable
  --data-dir PATH     Directory for profiles and settings
  --lang zh|en        Choose Simplified Chinese or English
  --no-mouse          Disable mouse capture
  --ascii             Use ASCII borders and basic colors
  --demo              Open the interactive demo
  --json              Print JSON; errors go to stderr (not for TUI or exec)
  -h, --help          Show help
  -V, --version       Show version

  daemon start        Start a background core that survives leaving the TUI
  daemon status       Check background core status
  daemon stop         Stop the background core
  daemon recover      Recover pending GNOME system proxy changes
  core-version        Verify and show the embedded mihomo version
  profiles            List saved local profiles (no core required)
  status              Show core version, mode and ports
  mode MODE           Change outbound mode (rule, global, direct)
  env                 Print POSIX shell proxy environment variables
  import SOURCE       Import YAML, a subscription, install link, or share links
  exec -- CMD [ARGS]  Set proxy environment variables for a single command

External controllers support TCLASH_CONTROLLER and TCLASH_SECRET.
Press ? in the TUI for keyboard shortcuts or l to change language."#,
    )
}
