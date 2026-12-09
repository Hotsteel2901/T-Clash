# Build and package T-Clash

Plain development builds stay small: `cargo build --locked` needs no Go toolchain,
core binary, or mihomo download. For your own executable, use `--core PATH`.
Official packages are CLI/TUI programs, **always built with `bundled-core`**.

## Build a verified embedded package (Python 3.8+, curl, Rust and a target linker)

Run from the repository root. Replace the target with a row from
[`packaging/mihomo.lock`](../packaging/mihomo.lock); use `tclash.exe` on Windows.

```sh
target=x86_64-unknown-linux-gnu
python3 scripts/bundle.py fetch "$target"
cargo build --locked --release --features bundled-core --target "$target"
python3 scripts/bundle.py source
python3 scripts/bundle.py pack "$target" "target/$target/release/tclash"
```

The explicit Python fetches use only the official pinned HTTPS URLs and check
SHA-256. Cargo never downloads the core; the build script rejects the wrong
architecture/version via its target-specific raw hash. For offline Cargo use,
stage dependencies first and supply the verified raw file in
`target/mihomo/<target>/core` or via `TCLASH_MIHOMO_BIN`. Packaging additionally
needs the verified upstream source archive and cached core. The packer checks
the actual client bytes for that exact executable and rejects unbundled builds.

On first use the core is written to a per-user directory, `$HOME/.tclash-cores`
or `%LOCALAPPDATA%\.tclash-cores`. Existing bytes are verified, not blindly
executed; if validation fails remove the identified cached file and retry.
External controllers/demo mode do not require extraction. Run `tclash core-version`
to perform an offline extraction/version check without starting a server.

## Targets and distribution

| Target | Package / validation in Actions |
|---|---|
| Windows x64 (MSVC) | ZIP; native tests and extracted-core version smoke |
| macOS Intel and Apple Silicon | Separate tar.gz archives; native tests and smoke on each |
| Linux x86_64 and ARM64 (GNU libc) | Separate tar.gz archives; native tests and smoke on each |
| Android ARM64 | Termux CLI tar.gz, not an APK. NDK cross-build + ELF checks; test on a real device before release. |

The T-Clash Android executable is linked for API 24, but the upstream bundled
mihomo ELF declares API 34. Use Android 14+ for the bundled package; older
Android compatibility is not established. Neither ELF metadata nor a successful
cross-build substitutes for a Termux device test.

Keep Android executables in Termux's private, executable home/prefix, not shared
storage (`/sdcard` is generally noexec). No APK, JAR, root or system VPN service
is installed. Windows binaries are not Authenticode signed; macOS packages do
not claim Developer ID signing or notarization. Each archive includes a GPLv3
notice/license and the upstream mihomo source snapshot. SHA-256 sidecars allow
integrity checks, not publisher authentication.

## Publish only when requested

A push (including a tag push), PR, or **Run workflow** with the default
`release = false` only tests and builds; it never creates a tag or Release.
To publish, first merge/push the intended stable Cargo version to the default
`main` branch. In **Actions → Test and build T-Clash → Run workflow**, select
`main` and check **release**, or use:

```sh
gh workflow run build.yml --ref main -f release=true
```

Do **not** create the tag or a Release yourself beforehand. Once all six jobs
succeed, the release job derives `vX.Y.Z` from Cargo.toml, verifies the six
archives against their exact sidecars, verifies the triggering commit is
still the tip of main, and creates a new tag at that SHA. The job builds a
draft with GitHub-generated notes, uploads the six archives plus SHA256SUMS,
checks their remote names, upload states, sizes and SHA-256 digests, then
publishes. A manual run from a non-default branch/tag is build-only.

An existing tag, draft, published Release, or changed main tip stops publication.
No prior tag is moved, asset overwritten, or release deleted. A failure after
tag/draft creation may leave that tag or a partial **unpublished** draft for
a maintainer to inspect. If confirmation fails after the publish request,
inspect the Release before taking any action. A blind rerun will not replace it.
