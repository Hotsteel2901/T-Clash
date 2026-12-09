# 客户端性能基线 / Client performance baseline

TClash **0.3.0**，Linux x86_64，2026-12-09。测量在本机终端运行客户端要等多久：从进程启动到看到首屏，以及按键后新页面的输出何时完整到达终端。**不启动 mihomo，不测代理带宽、网络延迟或显示器刷新。**

| Operation / 操作 | Median / 中位数 | p95 |
| --- | ---: | ---: |
| CLI: launch `--help` and exit / 打印帮助并退出 | 6.912 ms | 18.905 ms |
| TUI: launch to first full Overview frame / 启动到完整概览首屏 | 23.875 ms | 49.542 ms |
| TUI: press `2` to full Proxies frame / 按键到完整代理页 | 3.724 ms | 15.985 ms |

[Raw observations + binary SHA-256 / 全部原始样本及二进制指纹](linux-x86_64.json) · [Measurement script / 测量脚本](../../scripts/benchmark_client.py)

- **Fixture:** Release build, default Cargo features (no bundled core). Rust 1.100.1, x86_64-unknown-linux-gnu, Debian 13, kernel 6.18.64, glibc 2.41, Python 3.12.16. AMD EPYC 9V74; 9 logical CPUs in the process affinity mask, not 9 dedicated cores.
- **Each sample:** Run `--help` to completion and check its output; start a new process with `--demo --no-mouse --lang en` in a 116 × 28 pseudo-terminal and a new empty temporary home; read the full Overview; send `2` and read the full Proxies page. The fixture contains the built-in mock nodes and requests. No user config, subscriptions, display server or live controller. Tokio worker threads fixed at 2.
- **Timing boundary:** Monotonic wall-clock. Launch measurements include process creation; the TUI includes controlling-terminal setup in the child. The navigation measurement begins immediately before sending the key. Both TUI measurements end on receipt of the cursor-hide sequence that the client writes **after** the requested frame, not the first output byte. This measures terminal output availability, not real display paint or SSH transport.
- **Sampling:** 5 warm-up iterations discarded, 50 retained; fresh processes and data directories, warm OS filesystem cache. The median is the midpoint; p95 is the 48th ordered value out of 50 (nearest rank). This is one shared cloud machine; scheduling contention affects tails. Results are a reference, not cross-platform promises or pass/fail thresholds.
- **Excluded:** core extraction/startup, daemon startup, proxy configuration, rule evaluation and network throughput. The memory/traffic shown in the demo is fixture data, not a client performance measurement.

## Reproduce / 复现

POSIX (Linux/macOS) with Python 3.10+; Python standard library only. Build and run from the repository root:

```sh
cargo build --locked --release
python3 scripts/benchmark_client.py ./target/release/tclash --warmup 5 --samples 50 > run.json
```

Compare `summary_ms` on the **same** machine with the same build profile, features, terminal dimensions and load. Inspect `samples_ms` before interpreting changes in p95. Different builds and hosts will produce different numbers; do not infer throughput, FPS or cold disk performance from this test.
