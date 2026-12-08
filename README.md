# TClash

[English documentation](README.en.md)

TClash 是使用 Rust 编写的 mihomo 终端客户端，支持鼠标点击、滚轮和纯键盘操作。界面、设置项、操作提示、错误信息与帮助均提供简体中文和英文。

0.2.0 新增分享链接导入、单配置覆写、订阅用量与批量热加载、节点收藏、请求排序和导出，以及控制器书签。 [上游功能对照](docs/feature-review.md)

## 快速开始

使用 Rust 1.88 或更新版本构建。交互演示使用样例数据，可直接查看界面。

```sh
cargo build --release --locked
./target/release/tclash --demo --lang zh
```

先从官方发布页安装适合当前系统的 mihomo，然后选择一种运行方式。 [mihomo Releases](https://github.com/MetaCubeX/mihomo/releases)

**托管本地内核**

```sh
./target/release/tclash --core "$(command -v mihomo)" --lang zh
```

TClash 启动 mihomo 子进程，默认在 `127.0.0.1:9090` 提供带随机密钥的控制器。首次启动时使用混合端口 `7890` 和直连/拒绝示例策略。在 **配置 → 导入** 中选择 YAML 文件或订阅，再选择 **应用**。退出界面会停止该子进程。可用 `--controller` 指定其他回环端口，并在 YAML 中配置代理入站端口。

**连接外部内核**

将 `TCLASH_SECRET` 设置为现有 mihomo 的控制器密钥，然后运行以下命令。默认控制器为 `http://127.0.0.1:9090`，也可通过 `TCLASH_CONTROLLER` 指定。

```sh
./target/release/tclash --controller http://127.0.0.1:9090 --lang zh
```

外部进程由现有服务管理。TClash 中应用的 YAML 会热加载到该进程。外部服务可继续用原有配置文件启动。

## 页面与操作

| 页面 | 功能 |
| --- | --- |
| 概览 | 实时上传、下载和速率历史，流量累计，活跃连接，规则/全局/直连切换，TUN、LAN、GNOME 系统代理与托管内核重启 |
| 代理 | 查看策略组和当前节点、选择节点、搜索与排序、隐藏超时节点、单节点和整组测速、收藏和恢复自动选点 |
| 请求 | 每分钟趋势、活跃连接、会话内结束记录与内核日志报告的拨号失败，按应用、出口、规则和协议筛选，暂停、详情、断开连接、按流量与速率排序及 JSON 导出 |
| 配置 | 本地 YAML、订阅链接及 `clash://`、`clashmeta://`、`flclash://` 安装链接、节点分享链接、配额与到期、合并预览、原生校验、批量同步和应用 |
| 工具 | 内核日志、DNS 查询、策略与规则提供者、路由规则、代理连通性和出口 IP、地理库更新、DNS 和 Fake-IP 缓存、规则命中与暂停、控制器书签 |
| 设置 | 语言、主题、测速与同步设置、代理绕过、全局键级 YAML 覆写、本地 JSON 和 WebDAV 备份 |

- 按 `1–6` 切页，按 `Tab` 切换焦点，方向键移动，`Enter` 执行。可点击导航、按钮和列表行，滚轮操作指针所在的区域。
- 按 `l` 切换中英文，按 `?` 查看各页快捷键，按 `q` 退出。编辑器支持行号、YAML 键与注释着色、正则查找和撤销。用 `Ctrl+S` 保存，`Ctrl+F` 查找，`F3` 跳到下一处。
- `TERM=linux` 自动启用 ASCII 边框和基础颜色。可用 `--no-mouse` 关闭鼠标捕获、`--ascii` 强制兼容显示。中文显示需要终端支持 UTF-8 和 CJK 字形。Linux 虚拟控制台默认以英文启动，可用 `--lang zh` 指定中文。
- 在 **配置** 中依次应用原始 YAML、全局覆写、单配置覆写和前置规则。YAML 映射递归合并，数组和值按键替换。前置规则每行一条，优先于订阅规则匹配。`O` 编辑单配置覆写，`R` 编辑前置规则，`P` 预览，`V` 使用托管的 mihomo 校验，`E` 导出有效 YAML。相对资源路径由 mihomo 的数据目录解析。
- **配置 → 导入** 接受一条或多条 `ss://`、`vmess://`、`vless://`、`trojan://`、`hysteria2://` 或 `tuic://` 链接，也支持 `hy2://`。HTTP(S) 订阅可返回 Clash YAML、代理链接列表或 Base64 编码的代理链接列表。供应商通过 `Subscription-Userinfo` 返回的使用量、配额和到期信息在配置详情中显示。
- `U` 并发同步全部订阅。开启 **设置 → 订阅更新后热加载** 后，发生内容变化且已在当前会话启用的订阅会自动应用。手动编辑使用 **应用** 热加载。热加载失败时会显示结果，并把下载内容留在配置库。
- 在 **工具 → 控制器** 中填写 `名称 | URL | 密钥环境变量名` 保存书签。密钥变量可留空，填写时使用 `TCLASH_` 前缀，例如 `TCLASH_LAB_SECRET`。书签保存变量名，连接时读取当前进程的值。切换会重新读取当前内核的节点、请求和日志。
- **工具 → 路由规则** 显示内核公开的命中统计和规则状态。`x` 切换运行时规则。**工具 → DNS 查询** 的 `C` 和 `F` 分别清空 DNS 与 Fake-IP 缓存。**请求** 的 `s` 切换排序，`E` 导出当前筛选结果为 JSON。导出为新文件，时间字段使用 Unix 秒。
- 本地备份导出到新文件。WebDAV 设置需填写完整的文件 URL，支持用 `TCLASH_WEBDAV_USERNAME` 和 `TCLASH_WEBDAV_PASSWORD` 提供凭据。恢复会原子替换本地配置与设置，内核配置可随后手动应用。
- TUN 依赖内核和系统授予的网卡权限。GNOME 系统代理需要 Linux D-Bus 会话，停止或退出时会恢复 TClash 启用前的设置。地理库的下载和更新由 mihomo 执行。

默认数据目录为 `${XDG_CONFIG_HOME:-$HOME/.config}/tclash`，Windows 使用 `%APPDATA%\tclash`。可使用 `--data-dir` 为不同内核指定独立目录。

## 无交互命令

```sh
tclash --lang zh status
tclash mode direct
tclash import ./config.yaml
tclash --bookmark Lab status
tclash exec -- curl https://example.org
eval "$(tclash env)"
```

`tclash env` 输出当前内核混合端口或 HTTP 端口的 POSIX shell 代理变量，可用于 SSH、裸 TTY 和脚本。`tclash exec --` 为单次命令设置代理与绕过变量，并保留命令的退出状态。

请求页基于 mihomo 提供的连接快照和日志，短于采样间隔的连接可能没有记录。目前的 DNS 页面展示主动查询和内核输出的 DNS 日志。HTTP/MITM 抓包、桌面托盘、Android VPN 集成与应用内更新未实现。

## 许可证

TClash 采用 GNU Affero 通用公共许可证第 3 版或任何后续版本（AGPL-3.0-or-later）。[许可证全文](LICENSE)
