# Loomterm upstream and builds

[简体中文](../zh_cn/upstream.md) · English

The Git baseline inherits ELYTerminal 0.2.7 at `f62f081f3f2cad6b779a9a9678be513739206933`. The local `upstream` remote points to the public ELYTerminal repository, and the initial Loomterm commit directly descends from the pinned commit. [Pinned ELYTerminal source](https://github.com/ELY-Open-Source/ELYTerminal/tree/f62f081f3f2cad6b779a9a9678be513739206933)

Loomterm's internal product version is 0.0.1, declared once in the Cargo workspace and shared by the Client, Daemon, and Runtime packages.

| Dependency | Pin or source |
| --- | --- |
| Ely-GPUI-Components | 0.1.1, `54d80b58ab78619cac552e7f88fa4f3172e39bcd`, primary UI components |
| gpui-kit | 0.7.2, `c61937007769b0d09158b4c175368a392489e637`, supplemental UI components |
| GPUI and GPUI Platform | `=0.3.8`, retaining ELY's platform features and patches |
| Windows GPUI fork | `0b74ab730f360e83b0aa914c25d95a088e24da4f` |
| macOS GPUI fork | `b3e25d5c00b0e97c5c8f2e3fe0c22da16aa293bb` |
| Linux GPUI fork | `785b93aef6cf9e71a56dc4212a57315953f0d21a` |
| Alacritty Terminal | 0.26.0 from `a322b1b279168222bcad4b211dcdb04315524bcf`, in `vendor/alacritty_terminal` |
| VTE | 0.15.0, `8fa83a9b51cadcad3269e1ef3ab059672d875983` |
| ConPTY and OpenConsole | Microsoft.Windows.Console.ConPTY 1.24.261001001 |
| OpenConsoleProxy | Windows Terminal 1.25.3131.0 |
| Windows MSVC | Visual Studio Build Tools 2022 17.14.45, v143 14.44.35207, Windows SDK 10.0.26100.0 |

Kit enables `component` and `assets` with default features off. Its sibling crates share the same Git revision. ELY's `font-kit`, `wayland`, `x11`, and upstream platform forks remain in use. The application currently loads Ely's UI and assets. Kit-specific initialization follows the first Kit component.

## Validation

The vendored Alacritty source retains the pinned ELY fork and Apache-2.0 license. Loomterm adds the Worker exit outcome, fixes Windows PTY startup handle ownership, pipe drain, and thread cleanup, and provides a live defaults update that preserves protocol state. Other dependency resolutions remain pinned in Cargo.lock. [Alacritty license](../../vendor/alacritty_terminal/LICENSE-APACHE) · [Microsoft's pseudoconsole shutdown contract](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)

The pinned host toolchain is Rust 1.95.0 `x86_64-pc-windows-msvc`. The initial Windows run passed locked Cargo metadata and dependency tree, rustfmt, check, build, test, Clippy, minimal C/SDK and Rust MSVC probes, and an isolated native-window, ConPTY shell, renderer, and normal shutdown smoke test. It reported 520 passed, 1 ignored, and 4 filtered tests. Filtered tests write user registry entries or modify Explorer/PATH. Clippy reported one inherited unused test helper. The developer environment put the MSVC linker ahead of Git's `link.exe` on PATH. The host needed no restart. [Rust toolchain](../../rust-toolchain.toml)

`scripts/loomterm-msvc.ps1` locates Build Tools with `vswhere.exe` and loads the x64 environment via `VsDevCmd.bat` in the current PowerShell process. Its output is under `target/msvc`.

```powershell
./scripts/loomterm-msvc.ps1 -Action All
python scripts/loomterm-smoke.py 'target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe' "$env:TEMP/loomterm-msvc-smoke"
```

The fallback uses Rust 1.96.1 Windows GNU and MinGW GCC 13.1.0. The output path passed to `windres` uses a space-free path or an 8.3 alias. The `StateRoot` argument sets isolated build paths.

```powershell
./scripts/loomterm-windows.ps1 -RustBin 'C:/toolchains/rust-gnu/bin' -MinGwBin 'C:/toolchains/mingw/bin' -StateRoot 'C:/loomterm-build' -Action All
python scripts/loomterm-smoke.py 'C:/loomterm-build/target/debug/loomterm.exe' 'C:/loomterm-build/smoke-01'
```

The test runners retain registry-writing cases and skip them in the default scan. The smoke uses a separate `LOOMTERM_ROOT` and reads shell output and renderer logs through the isolated control endpoint and process. The product places its `Loomterm` config, data, and cache under the corresponding platform directories. In-app upstream updates, default Terminal, and Explorer/PATH registration are currently disabled. Original release and installation scripts serve as upstream references.

## Licenses

- ELYTerminal and Ely-GPUI-Components use MIT. Preserve the root LICENSE, LICENSE-GHOSTTY, and upstream asset notices.
- gpui-kit, the GPUI platform forks, and Alacritty Terminal use Apache-2.0. VTE is Apache-2.0 OR MIT. Use Cargo.lock for exact sources and versions and generate notices from the dependencies enabled for release.
- The Windows binaries ship with Microsoft MIT licensing. [ConPTY provenance and SHA-256](../../vendor/conpty/README.md) · [Windows binary license](../../vendor/conpty/LICENSE)
- JetBrains Mono, Nerd Fonts, and the relevant Ely fonts and icons carry asset-specific notices. Kit includes icons under Lucide's license.
