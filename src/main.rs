// SPDX-License-Identifier: AGPL-3.0-or-later

mod api;
mod app;
mod core;
mod demo;
mod lang;
mod model;
mod shares;
mod ui;

use api::{Api, Config};
use core::Managed;
use lang::{Fault, Lang, Result};
use model::{Mode, Store, default_root, http_url};
use reqwest::Method;
use serde_json::json;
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
    Shell,
    Exec(Vec<OsString>),
    Mode(Mode),
    Import(String),
}

struct Options {
    command: Command,
    lang: Option<Lang>,
    root: PathBuf,
    core: Option<PathBuf>,
    controller: String,
    bookmark: Option<String>,
    no_mouse: bool,
    ascii: bool,
    demo: bool,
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
            bookmark: None,
            no_mouse: false,
            ascii: false,
            demo: false,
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
                "--controller" => options.controller = utf8_arg(args.next().ok_or_else(missing)?)?,
                "--bookmark" => {
                    options.bookmark = Some(utf8_arg(args.next().ok_or_else(missing)?)?)
                }
                "--data-dir" => options.root = args.next().ok_or_else(missing)?.into(),
                "--core" => options.core = Some(args.next().ok_or_else(missing)?.into()),
                "--no-mouse" => options.no_mouse = true,
                "--ascii" => options.ascii = true,
                "--demo" => options.demo = true,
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
                "--help" | "-h" | "--version" | "-V" | "status" | "env" | "mode" | "import" => {
                    if !matches!(options.command, Command::Tui) {
                        return Err(Fault::new("请只指定一条命令", "Specify one command"));
                    }
                    options.command = match arg.as_str() {
                        "--help" | "-h" => Command::Help,
                        "--version" | "-V" => Command::Version,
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
                _ => return Err(Fault::with("无法识别参数", "Unrecognized argument", arg)),
            }
        }
        let interactive = matches!(options.command, Command::Tui);
        if !interactive && (options.demo || options.core.is_some()) {
            return Err(Fault::new(
                "--core 与 --demo 仅用于交互界面",
                "--core and --demo are interactive options",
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

#[tokio::main]
async fn main() -> ExitCode {
    let requested = env::args_os()
        .skip(1)
        .take_while(|value| value != "exec")
        .collect::<Vec<_>>()
        .windows(2)
        .find(|pair| pair[0] == "--lang")
        .and_then(|pair| pair[1].to_str().and_then(Lang::parse));
    let mut lang = requested.unwrap_or_else(Lang::detect);
    match run(&mut lang).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("TClash · {}", error.display(lang));
            ExitCode::FAILURE
        }
    }
}

async fn run(lang: &mut Lang) -> Result<()> {
    let options = Options::parse()?;
    match options.command {
        Command::Help => {
            print_help(*lang);
            return Ok(());
        }
        Command::Version => {
            println!("TClash {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    if matches!(options.command, Command::Tui)
        && !(io::stdin().is_terminal() && io::stdout().is_terminal())
    {
        return Err(Fault::new(
            "交互界面需要终端。请运行 tclash --help 查看命令行功能",
            "The TUI needs a terminal. Run tclash --help for command-line features",
        ));
    }
    let writable = matches!(options.command, Command::Tui | Command::Import(_));
    let mut store = Store::open(options.root, writable, options.demo)?;
    *lang = options
        .lang
        .or(store.data.preferences.language)
        .unwrap_or(*lang);

    if let Command::Import(source) = options.command {
        let profile = api::import(source).await?;
        let name = profile.name.clone();
        let mut data = store.data.clone();
        data.profiles.push(profile);
        store.commit(data)?;
        println!(
            "{} · {}",
            lang.pick("已导入", "Imported"),
            lang::clean(&name)
        );
        return Ok(());
    }

    let (address, secret) = if let Some(name) = &options.bookmark {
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
        let secret = if options.core.is_some() {
            Uuid::new_v4().simple().to_string()
        } else {
            env::var("TCLASH_SECRET").unwrap_or_default()
        };
        (http_url(&options.controller)?, secret)
    };
    let api = Api::new(address, secret.clone())?;
    match options.command {
        Command::Tui => {
            let managed = match options.core {
                Some(binary) => Some(Managed::new(
                    binary,
                    store.core_dir(),
                    api.managed_address()?,
                    secret,
                )),
                None => None,
            };
            let linux_console = matches!(env::var("TERM").as_deref(), Ok("linux" | "dumb"));
            let ascii = options.ascii || linux_console;
            let mouse = !options.no_mouse && !linux_console;
            let mut app = app::App::new(store, api, managed, *lang);
            app.current_controller = options.bookmark;
            ui::run(app, mouse, ascii, lang).await
        }
        Command::Status => {
            let (version, config) =
                tokio::try_join!(api.version(), api.get::<Config>(&["configs"]))?;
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
            println!(
                "{} · {}",
                lang.pick("已设置出站模式", "Outbound mode updated"),
                mode.name(*lang)
            );
            Ok(())
        }
        _ => unreachable!(),
    }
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

fn print_help(lang: Lang) {
    println!(
        "{}",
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
  -h, --help          显示帮助
  -V, --version       显示版本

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
  -h, --help          Show help
  -V, --version       Show version

  status              Show core version, mode and ports
  mode MODE           Change outbound mode (rule, global, direct)
  env                 Print POSIX shell proxy environment variables
  import SOURCE       Import YAML, a subscription, install link, or share links
  exec -- CMD [ARGS]  Set proxy environment variables for a single command

External controllers support TCLASH_CONTROLLER and TCLASH_SECRET.
Press ? in the TUI for keyboard shortcuts or l to change language."#
        )
    );
}
