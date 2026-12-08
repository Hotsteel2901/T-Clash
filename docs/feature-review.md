# Clash 客户端功能对照

对照 FlClash v0.9.5 的更新日志和界面模块，并查看 Clash Verge Rev、MetaCubeXD、Clash Party、Yacd 与 GUI.for.Clash 的公开实现或文档。运行时接口以 mihomo v1.19.34 为准。 [FlClash 更新日志](https://github.com/concord-net/FlClash/blob/v0.9.5/CHANGELOG.md) · [FlClash 页面目录](https://github.com/concord-net/FlClash/tree/v0.9.5/lib/views) · [mihomo 控制器](https://github.com/MetaCubeX/mihomo/tree/v1.19.34/hub/route)

| 功能模块 | TClash 0.2.0 |
| --- | --- |
| 内核运行与流量接管 | 托管与重启 mihomo，连接外部控制器，Rule / Global / Direct，TUN、LAN 和 GNOME 系统代理。SSH 或裸 TTY 可通过 `tclash exec --` 为单个命令启用代理。 |
| 代理与策略组 | Selector、URLTest、Fallback、LoadBalance 等组由 mihomo 执行。TClash 提供选点、单组测速、名称与延迟排序、收藏置顶、收藏筛选和恢复自动选点。 |
| 配置与订阅 | 本地文件、HTTP(S) 订阅、安装链接、六种节点分享协议、Base64 链接列表、供应商配额与到期信息。支持编辑、批量同步、定时更新和可选的活跃订阅热加载。 |
| 覆写与分流 | 全局和单配置 YAML 映射覆写、前置规则、预览、导出、托管内核原生校验。DNS、NTP、Hosts 与 Sniffer 通过 YAML 配置。提供运行时规则开关和命中统计。 |
| 请求与诊断 | 速率、连接趋势、失败原因、应用与路由过滤、时间线、按下载/上传/速率/时长排序及 JSON 导出。DNS 使用主动查询及核心日志，提供 DNS/Fake-IP 缓存清理、连通性与出口 IP。 |
| 资源与备份 | 代理和规则提供者维护、地理库更新、本地 JSON 与 WebDAV 备份。备份包含配置、收藏和控制器书签。控制器密钥由连接时指定的环境变量提供。 |
| 界面与平台 | 响应式 TUI、鼠标、键盘、TTY 兼容模式和中英文。FlClash 的原生模块还包括 Android VPN/分应用控制、桌面托盘/全局热键、PAC、HTTP/MITM 捕获与应用内更新。当前 TClash 的范围见上表。 |

Clash Verge Rev 和 Clash Party 的配置合并与订阅工作流用于设计单配置覆写和批量刷新。MetaCubeXD 的连接排序、导出、规则开关和多控制器入口用于设计对应终端操作。Yacd 的连接参数和 GUI.for.Clash 的配置工作流也在对照中。 [Clash Verge Rev 功能](https://github.com/clash-verge-rev/clash-verge-rev/blob/main/docs/README_en.md#features) · [Clash Party](https://github.com/mihomo-party-org/clash-party) · [MetaCubeXD](https://github.com/MetaCubeX/metacubexd/tree/main/packages/ui) · [Yacd](https://github.com/haishanh/yacd) · [GUI.for.Clash](https://github.com/GUI-for-Cores/GUI.for.Clash)

## Upstream feature comparison

This comparison covers FlClash v0.9.5's release notes and UI modules, with references to Clash Verge Rev, MetaCubeXD, Clash Party, Yacd, and GUI.for.Clash. Runtime behavior uses the mihomo v1.19.34 controller. [FlClash release notes](https://github.com/concord-net/FlClash/blob/v0.9.5/CHANGELOG.md) · [FlClash views](https://github.com/concord-net/FlClash/tree/v0.9.5/lib/views) · [mihomo controller](https://github.com/MetaCubeX/mihomo/tree/v1.19.34/hub/route)

| Area | TClash 0.2.0 |
| --- | --- |
| Core and traffic takeover | Managed startup and restart, external controllers, Rule / Global / Direct, TUN, LAN, GNOME proxy, and command-scoped proxy variables for SSH and terminals. |
| Policies and nodes | Core policy groups, node and group latency tests, name and latency sorting, pinned favorites, and automatic-selection reset. |
| Profiles and subscriptions | Files, URLs, install links, six node protocols, Base64 share lists, quota and expiry, editing, batch and scheduled sync, and optional live reload of the active subscription. |
| Overrides and rules | Global and profile YAML overlays, prepended rules, preview and export, and validation using a managed core. DNS, NTP, Hosts, and Sniffer are configured in YAML. Live routing includes toggles and hit counters. |
| Requests and diagnostics | Rates, connection activity, dial failures, combined filters, timelines, transfer/rate/duration sorting, JSON export, DNS queries and core messages, cache flushing, connectivity, and exit IP checks. |
| Resources and backup | Proxy and rule providers, geo updates, local and WebDAV backups. Backups include profiles, favorites, and bookmarks. Controller secrets come from environment variables at connection time. |
| Interface and platforms | Responsive TUI, mouse and keyboard navigation, TTY compatibility, English, and Simplified Chinese. FlClash's native modules also include Android VPN and app control, desktop trays and global hotkeys, PAC, HTTP/MITM capture, and in-app updating. The table describes TClash's current coverage. |

Profile overlays and batch sync drew on the configuration workflows in Clash Verge Rev and Clash Party. MetaCubeXD supplied references for connection sorting and export, runtime rule toggles, and multiple controller entries. The review also covered Yacd's connection options and GUI.for.Clash's configuration workflow. [Clash Verge Rev features](https://github.com/clash-verge-rev/clash-verge-rev/blob/main/docs/README_en.md#features) · [Clash Party](https://github.com/mihomo-party-org/clash-party) · [MetaCubeXD](https://github.com/MetaCubeX/metacubexd/tree/main/packages/ui) · [Yacd](https://github.com/haishanh/yacd) · [GUI.for.Clash](https://github.com/GUI-for-Cores/GUI.for.Clash)
