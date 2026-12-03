# Loomterm upstream and builds

[简体中文](../zh_cn/upstream.md) · English

The feature and dependency baseline is [ELYTerminal 0.2.8](https://github.com/ELY-Open-Source/ELYTerminal/releases/tag/v0.2.8) at `e088a7b8d52a07018373a7f3eecfb7f0f949b718`. The initial Loomterm commit descends from ELYTerminal 0.2.7 at `f62f081f3f2cad6b779a9a9678be513739206933`. The 0.2.8 changes were ported to the Client, Daemon, and Runtime layers without adding the release commit to Loomterm's Git ancestry. Loomterm retains its own release workflow, data directories, and Alacritty changes. The upstream website, update service, and pet feature are outside this integration.

Loomterm's internal product version is 0.0.1, declared once in the Cargo workspace and shared by the Client, Daemon, and Runtime packages.

| Dependency | Pin or source |
| --- | --- |
| Ely-GPUI-Components | 0.2.0, `b1c64203be48be77df70c26ee89efeb66fbca043`, primary UI components |
| gpui-kit | 0.11.0, `e97fe438129c5e4ccab504f2e6fafd9a4e396bba`, supplemental UI components |
| GPUI and GPUI Platform | `=0.3.14`, retaining ELY's platform features and patches |
| Windows GPUI fork | `6bf3f0f6df98194042cc63ca1f15c23fbc08f8bb` |
| macOS GPUI fork | `e43b723425b0f9574cd64ba9428da3e80d2dcbdc` |
| Linux GPUI fork | `f2b1f3c3bb843750d585bddf611ff587dc4f55e3` |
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
