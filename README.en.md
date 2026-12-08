# TClash

[简体中文文档](README.md)

TClash is a Rust terminal client for mihomo. It supports mouse clicks, wheel navigation, and keyboard-only use. The interface, settings, messages, errors, and help are available in English and Simplified Chinese.

Version 0.2.0 adds share-link import, profile overlays, subscription usage and live batch updates, node favorites, request sorting and export, and controller bookmarks. [Upstream feature comparison](docs/feature-review.md)

## Getting started

Build with Rust 1.88 or newer. The interactive demo uses sample data.

```sh
cargo build --release --locked
./target/release/tclash --demo --lang en
```

Install the mihomo build for your system from its official releases, then choose how to run it. [mihomo Releases](https://github.com/MetaCubeX/mihomo/releases)

**Manage a local core**

```sh
./target/release/tclash --core "$(command -v mihomo)"
```

TClash starts a mihomo child process and protects its controller at `127.0.0.1:9090` with a random secret. First launch uses mixed port `7890` and a sample direct/reject group. In **Profiles → Import**, enter a YAML path or subscription URL, then select **Apply**. Exiting the TUI stops the child. Use `--controller` to choose a different loopback port and set inbound proxy ports in YAML.

**Connect to an external core**

Set `TCLASH_SECRET` to the existing controller secret. The default controller is `http://127.0.0.1:9090` and can also be set with `TCLASH_CONTROLLER`.

```sh
./target/release/tclash --controller http://127.0.0.1:9090
```

Your existing service manages its process. TClash hot-loads profiles into the process. The service can continue to start from its original configuration file.

## Pages and controls

| Page | Features |
| --- | --- |
| Overview | Live upload and download rates and history, transfer totals, active connections, rule/global/direct mode, TUN, LAN, GNOME system proxy, and managed core restart |
| Proxies | Policy groups, node selection, search, sorting, timeout filtering, latency tests for a node or group, favorites, and automatic-selection reset |
| Requests | Per-minute activity and active connections, completed connections observed during the session, and dial failures reported by the core. Filter by app, exit, rule, or protocol. Pause the list, inspect details, close connections, sort by transfer or rate, and export to JSON. |
| Profiles | Local YAML, subscription URLs, and `clash://`, `clashmeta://`, and `flclash://` installation links, proxy share links, quota and expiration, merged previews, native validation, and batch sync. |
| Tools | Core logs, DNS queries, proxy and rule providers, routing rules, connectivity and public IP checks, geo data updates, DNS and Fake-IP cache, rule hit counters and toggles, and controller bookmarks |
| Settings | Language, theme, latency and subscription timing, proxy bypass, key-level YAML overrides, and local JSON or WebDAV backups |

- Press `1–6` to switch pages, `Tab` to move focus, arrow keys to navigate, and `Enter` to activate. You can click navigation, buttons, and rows. The wheel scrolls the panel under the pointer.
- Press `l` to switch languages, `?` for shortcuts, and `q` to quit. The YAML editor highlights keys and comments, shows line numbers, and supports undo and regular-expression search. Save with `Ctrl+S`, start a search with `Ctrl+F`, and move to the next match with `F3`.
- `TERM=linux` enables ASCII borders and basic colors. Use `--no-mouse` to disable mouse capture or `--ascii` to force the compatible display. Chinese display requires a UTF-8 terminal with CJK glyphs. Linux virtual consoles default to English and accept `--lang zh`.
- **Profiles** combines original YAML, the global overlay, the individual profile overlay, and prepended rules. Overlays recursively merge mappings and replace values and lists by key. Enter one prepended rule per line. Press `O` for the individual overlay, `R` for prepended rules, `P` to preview, `V` for validation with a managed mihomo, and `E` to export the effective YAML. mihomo resolves relative runtime assets in its data directory.
- **Profiles → Import** accepts one or more `ss://`, `vmess://`, `vless://`, `trojan://`, `hysteria2://`, or `tuic://` links. The `hy2://` alias is also available. HTTP(S) subscriptions may supply Clash YAML, a list of share links, or a Base64-encoded list. Profile details show usage, quota, and expiry from the provider's `Subscription-Userinfo` header.
- Press `U` to sync all subscriptions concurrently. **Settings → Auto-reload subscriptions** reloads a changed subscription that was activated during the current controller session. Use **Apply** to reload manual edits. If a live reload fails, TClash reports the failure and retains the download in its profile library.
- In **Tools → Controllers**, enter `Name | URL | secret environment variable` to save a bookmark. The variable is optional. Use a name starting with `TCLASH_`, for example `TCLASH_LAB_SECRET`. Bookmarks store the variable name and read its value when connecting. Switching refreshes nodes, requests, and logs from the selected core.
- **Tools → Routing rules** shows hit counts and state where the core exposes them. Press `x` to toggle a live rule. In **DNS queries**, `C` flushes DNS and `F` flushes Fake-IP. In **Requests**, `s` changes sorting and `E` exports the filtered view to a new JSON file. Timestamps use Unix seconds.
- Local export writes to a new file. For WebDAV, enter the full file URL and provide credentials through `TCLASH_WEBDAV_USERNAME` and `TCLASH_WEBDAV_PASSWORD` if required. Restore replaces local profiles and settings atomically. Apply a profile afterward to load it into the core.
- TUN requires the platform’s network device privileges. The GNOME system proxy requires a Linux D-Bus session. TClash restores the prior settings when it stops its core or exits. mihomo handles its geo data downloads and refreshes.

The default data directory is `${XDG_CONFIG_HOME:-$HOME/.config}/tclash`, or `%APPDATA%\tclash` on Windows. Use `--data-dir` to keep separate state for multiple cores.

## Noninteractive commands

```sh
tclash status
tclash mode direct
tclash import ./config.yaml
tclash --bookmark Lab status
tclash exec -- curl https://example.org
eval "$(tclash env)"
```

`tclash env` prints POSIX shell variables for the mixed or HTTP listener. This works in SSH sessions, bare terminals, and scripts. `tclash exec --` sets proxy and bypass variables for one command and preserves its exit status.

Requests uses mihomo snapshots and logs. Connections that finish between snapshots may be missed. DNS shows explicit query results and DNS messages emitted by the core. HTTP/MITM capture, desktop trays, Android VPN integration, and in-app updates are outside the current implementation.

## License

TClash is licensed under the GNU Affero General Public License, version 3 or any later version (AGPL-3.0-or-later). [Full license text](LICENSE)
