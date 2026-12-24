# Develop Loomterm

[简体中文](../zh_cn/develop.md) · English

Use the Rust version pinned in [rust-toolchain.toml](../../rust-toolchain.toml) and dependencies in `Cargo.lock`. Read the [engineering rules](../../AGENTS.md) and [Architecture](architecture.md) before editing.

## Build and check

Prefer MSVC on Windows. Install Visual Studio 2022 C++ Build Tools and a Windows SDK, and have PowerShell 7 available for shell tests. The script uses `vswhere.exe` to locate Build Tools and initializes its developer environment in the current PowerShell process.

```powershell
cargo fmt --all -- --check
./scripts/loomterm-msvc.ps1 -Action All
python scripts/loomterm-smoke.py 'target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe' "$env:TEMP/loomterm-msvc-smoke"
```

The same script supports `Metadata`, `Check`, `Build`, `Test`, and `Clippy` actions, and accepts `-RustBin` to select a toolchain. Set `LOOMTERM_TEST_POWERSHELL` to an absolute PowerShell 7 path for native shell integration tests. Run `cargo test --locked -p loomterm-runtime` for Runtime-only tests. The Windows GNU fallback uses MinGW and the pinned Rust toolchain. See [loomterm-windows.ps1](../../scripts/loomterm-windows.ps1).

Use `scripts/check.sh` on macOS and Linux. On Linux, install X11 and Wayland, Fontconfig, and FreeType development libraries. The platform workflow also lists its shell and native test dependencies. On Debian or Ubuntu, run:

```sh
sudo apt-get install pkg-config libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libx11-xcb-dev libfontconfig-dev libfreetype-dev
./scripts/check.sh
```

Filter logs with `RUST_LOG=loomterm=debug,ely_gpui_component=info`. Redirect stderr to capture logs from the Windows release GUI.

## Native checks

Set an absolute `LOOMTERM_ROOT` to isolate configuration, data, cache, and the Daemon endpoint. The `loomterm-smoke.py` script checks the in-process reference entry point. For the default Client–Daemon path, run this command with `RELEASE_BIN_DIR` set to the extracted package directory.

```powershell
python scripts/remote-windows-smoke.py RELEASE_BIN_DIR --production --default
```

For Windows Handoff changes, run the [Handoff smoke script](../../scripts/windows-handoff-smoke.ps1) in an isolated test account. Verify registration and restoration, cold start, routing to an existing Daemon, and GUI activation. For user-visible changes, check the isolated build on the user's Windows desktop, including the affected keyboard, mouse, IME, or window interactions.

## Package and contribute

- On Windows, run `scripts/windows-zip.ps1` to build a complete ZIP. Then run `scripts/windows-installer.ps1` if you need an NSIS installer. Build both for the same target and with matching runtime files.
- On Linux x64, the [packaging scripts](../../packaging/linux/README.md) create a DEB, RPM, AppImage, and tarball from one build.
- On macOS, `scripts/mac-app.sh` builds an app bundle and DMG, with ad hoc signing by default.

Deliver feature branches through pull requests and Squash and Merge. Ready PRs with build changes run four-platform CI. Documentation PRs run lightweight checks. See the [project record policy](../README.md#project-records) and [AGENTS.md](../../AGENTS.md).
