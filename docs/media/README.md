# 终端实录 / Terminal captures

[中文概览](overview-zh.png) · [English overview](overview-en.png) · [Demo GIF](demo.gif)

两张截图和五帧动图来自运行中的 TClash，不是界面设计稿。动图前两帧记录内置样例的流量刷新；随后实际输入 `2`、`3`、`Enter`，依次打开代理页、请求页及一条请求的详情。流量、延迟、请求和内核版本标签均为演示数据；未运行 mihomo，也未连接远程控制器。

Captured from the same TClash 0.3.0 Linux release build used for the [client baseline](../benchmarks/README.md). These are captures of the running TUI, not mockups. The English GIF shows one live chart update, then real keypresses (`2`, `3`, `Enter`) to inspect a sample connection. Traffic, latency, requests and the displayed core version come from the fixture. No controller or core is required.

## Reproduce

On a Linux workstation with Python 3.10+, DejaVu Sans Mono and Noto Sans CJK installed:

```sh
cargo build --release --locked
python3 -m venv /tmp/tclash-capture-venv
/tmp/tclash-capture-venv/bin/pip install 'pyte==0.8.2' 'Pillow>=10'
/tmp/tclash-capture-venv/bin/python scripts/capture_demo.py ./target/release/tclash
```

The script starts `--demo --no-mouse --lang zh|en` in a 116 × 28 POSIX PTY, with temporary empty homes and no inherited controller settings. It decodes the application's ANSI output using pyte, renders the terminal cells (including their actual colors) and saves them as 1044 × 504 images. Frame holds in the GIF are chosen for readability, **not** for measuring speed. The traffic tick and displayed UTC times can vary. Use `--output DIR` for another destination, or `--mono-dir` / `--cjk-dir` to point at the installed fonts.
