# Included executable: mihomo v1.19.34

T-Clash is licensed under AGPL-3.0-or-later, see `LICENSE`. The embedded,
separately executed mihomo program is an **unmodified** binary from
[MetaCubeX/mihomo v1.19.34](https://github.com/MetaCubeX/mihomo/releases/tag/v1.19.34).
Its GPLv3 license is in `LICENSE-mihomo`. No warranty is provided.

Each official binary package includes the exact upstream source snapshot
`mihomo-v1.19.34-source.tar.gz`, including the upstream Makefile, CI build recipes,
`go.mod` and `go.sum`. Go dependencies are pinned there, not vendored here.
[Source commit](https://github.com/MetaCubeX/mihomo/tree/0455d0d28c4526937380505153e65a843d8612e8).
T-Clash source and its Cargo.lock/build scripts are available from the same
[T-Clash release tag](https://github.com/Hotsteel2901/T-Clash/releases).

In `mihomo.lock`, the first line records tag, source commit, and source archive
SHA-256. Subsequent lines record Rust target, upstream asset, GitHub release
asset SHA-256, and SHA-256 of the executable after decompression.
