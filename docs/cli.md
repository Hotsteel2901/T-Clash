# TClash 0.3 CLI and scripting

## Managed background core

```sh
tclash daemon start
tclash daemon status --json
tclash status --json
tclash daemon stop
```

Run all commands with the same `--data-dir` if you change it. With no explicit external controller configured, the TUI and controller-based CLI commands reuse the running local background core. Closing the TUI does not stop that core. `daemon start` uses `--core PATH` when given, then the embedded release core if present, then `mihomo` on PATH. A daemon listener is limited to loopback. Explicit `--controller`, `--bookmark`, `TCLASH_CONTROLLER`, or `TCLASH_SECRET` are not silently overridden by discovery.

On Linux with a GNOME settings session, `tclash daemon recover` checks for pending system proxy restoration. This does not implement Windows, macOS, or Android system proxy settings. For ordinary CLI use, `tclash env` only prints exports; evaluating those exports affects the current shell. `tclash exec -- COMMAND` sets proxy variables just for that command and its descendants.

`tclash core-version` extracts and verifies the embedded program and asks it for its version. It works offline and fails on a plain build without an embedded core.

## JSON contract (schema version 1)

Pass `--json` with a noninteractive command. On success stdout has one compact JSON line and exit status 0. For example:

```json
{"schema_version":1,"ok":true,"command":"status","data":{"core_version":"v1.x.y","mode":"rule","mixed_port":7890,"http_port":0,"socks_port":0}}
```

| Command | `data` fields |
| --- | --- |
| `version` | `name`, `version` |
| `help` | `text` |
| `core-version` | `pinned_version`, `core_version` |
| `status` | `core_version`, `mode` (or null), `mixed_port`, `http_port`, `socks_port` |
| `mode` | `mode` |
| `env` | `http_proxy`, `https_proxy`, `no_proxy` |
| `profiles` | `profiles`, an array of profile summaries |
| `import` | `profile`, a profile summary |
| `daemon.start`, `daemon.status`, `daemon.stop` | `running`, `controller` (or null) |
| `daemon.recover` | `checked` |

A profile summary contains `id` (string), `name` (display label), `source_type` (`custom`, `file`, `subscription`, or `links`), and `active` (boolean). It does not serialize YAML, proxy credential fields, or subscription URLs. Names are shown as entered, so do not put secrets in display labels. `import` adds a profile; it does not activate it. Both `profiles` and local-file import work without a controller. Numeric port 0 means that specific listener is not configured.

On failure stdout is empty; stderr has one JSON error line. An invalid invocation exits 2 with code `usage`; an operation failure exits 1 with code `operation_failed`. The human-readable `message` may be localized and is not a stable key. Scripts should branch on the exit status and `error.code`, not the wording.

```json
{"schema_version":1,"ok":false,"error":{"code":"operation_failed","message":"..."}}
```

The TUI and `exec` reject JSON mode. By default `env` emits POSIX shell exports, and `exec --` preserves the child’s stdout, stderr and exit status. Arguments after `exec --` are forwarded without being interpreted by TClash.
