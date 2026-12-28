# Loomterm upstream and dependencies

[简体中文](../zh_cn/upstream.md) · English

The feature and dependency baseline is [ELYTerminal 0.2.8](https://github.com/ELY-Open-Source/ELYTerminal/releases/tag/v0.2.8) at `e088a7b8d52a07018373a7f3eecfb7f0f949b718`. The initial Loomterm commit descends from ELYTerminal 0.2.7 at `f62f081f3f2cad6b779a9a9678be513739206933`. The 0.2.8 changes were ported to the Client, Daemon, and Runtime layers without adding the release commit to Loomterm's Git ancestry. Loomterm retains its own release workflow, data directories, and Alacritty changes. The upstream website, update service, and pet feature are outside this integration.

The Cargo workspace defines the Loomterm product version. Windows executable metadata and release scripts use that version.

The workspace has 15 members. R6 has not changed Rust or the pinned ELY, GPUI, Alacritty, or VTE baselines. The headless `loom-updater` provides signed-manifest verification, fixed inventory, SHA-256 checks, and the Windows update state machine. `loomterm-updater` is the standalone replacement program. Desktop can use release discovery, but neither updater member depends on GPUI. See the [architecture member and dependency boundaries](architecture.md#21-workspace-and-headless-dependency-closure).

| Dependency | Pin or source |
| --- | --- |
| Ely-GPUI-Components | 0.2.0, [0cc3a837e1759833d2e7f5a12fba0c20a087bfba](https://github.com/ELY-Open-Source/Ely-GPUI-Components/commit/0cc3a837e1759833d2e7f5a12fba0c20a087bfba) |
| GPUI / GPUI Platform | Upstream `=0.3.0` baseline with `gpui_platform` from crates.io |
| GPUI patches | [ely-gpui-pre ade769f7d412d659060cad217ebc63d29b592494](https://github.com/ELY-Open-Source/ely-gpui-pre/commit/ade769f7d412d659060cad217ebc63d29b592494) |
| Alacritty Terminal | 0.26.0 from `a322b1b279168222bcad4b211dcdb04315524bcf`, in `vendor/alacritty_terminal` |
| VTE | 0.15.0, `8fa83a9b51cadcad3269e1ef3ab059672d875983` |
| ConPTY and OpenConsole | Microsoft.Windows.Console.ConPTY 1.24.261001001 |
| OpenConsoleProxy | Windows Terminal 1.25.3131.0 |
| Windows MSVC | Visual Studio Build Tools 2022 17.14.45, v143 14.44.35207, Windows SDK 10.0.26100.0 |

Keep `font-kit`, `wayland` and `x11`. The root [Cargo.toml](../../Cargo.toml) mirrors Ely's pinned `[patch.crates-io]` entries. Upgrade or revert these five packages together.

- `gpui` corrects nested overlay and window control hit testing and aligns the AccessKit API.
- `gpui_platform_windows` covers file clipboard writes, transparent window borders, key mapping and DirectWrite fallback. `gpui_renderer_d3d11` recognizes the Basic Render Driver.
- `gpui_platform_linux` covers Wayland input and selections, X11 clipboard and XIM. `gpui_platform_macos` covers mixed pasteboard entries, windows and accessibility.

The components share the same GPUI. Check `cargo tree --locked -i gpui --target all` and retest mixed file copies and nested overlay clicks before removing the patches.

## Local patches and toolchain

The vendored Alacritty source retains the pinned ELY fork. Loomterm maintains Worker exit outcomes, Windows PTY handle ownership, pipe draining and cleanup, scrollback maintenance, and live updates of defaults that preserve protocol state. See the [local Alacritty source](../../vendor/alacritty_terminal) for implementation and licenses.

[rust-toolchain.toml](../../rust-toolchain.toml) pins Rust 1.100.1. The root package requires Rust 1.100. Runtime and Daemon still declare 1.98. Windows uses MSVC by default, with GNU and MinGW available as a fallback. See [Development](develop.md) for build, packaging, and native validation entry points.

Loomterm implements default Terminal selection through its own COM activation and Provider adoption path. Desktop Settings parses the platform release asset URL and GitHub SHA-256, displays the hash, and opens the direct download. Windows users download and verify the ZIP, then extract it manually. An explicit Apply action selects the package directory and starts the whole-package updater. The installed package pins an Ed25519 public key. Before requesting drain, the updater verifies the signature over the raw UTF-8 bytes of the new `loom-install.json` manifest, the version, and the file inventory. macOS and Linux provide manual download and SHA-256 guidance and do not replace applications.

When no production key is configured, the Windows MSVC packaging script generates a disposable Ed25519 key and includes its public key and matching signature in the package. Such ZIP and NSIS inputs are development candidates and cannot be used as trusted production auto-update packages. The macOS/Linux update entry point does not replace applications. Download files and their SHA-256 values must come from verified release metadata.

## Licenses

- ELYTerminal and Ely-GPUI-Components use MIT. Preserve the root LICENSE, LICENSE-GHOSTTY, and upstream asset notices.
- The GPUI platform forks and Alacritty Terminal use Apache-2.0. VTE is Apache-2.0 OR MIT. Use Cargo.lock for exact sources and versions and generate notices from the dependencies enabled for release.
- The Windows binaries ship with Microsoft MIT licensing. [ConPTY provenance and SHA-256](../../vendor/conpty/README.md) · [Windows binary license](../../vendor/conpty/LICENSE)
- JetBrains Mono, Nerd Fonts, and the relevant Ely fonts and icons carry asset-specific notices.
