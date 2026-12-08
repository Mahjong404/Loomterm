# Loomterm

English · [简体中文](README_zh.md)

Loomterm is a native terminal workspace for developers and AI coding workflows. Organize shell profiles in tabs, groups, and split panes alongside Files and Git. A user-level Daemon owns the terminals, so you can close the GUI and reconnect to your running shells. Local CLI commands and events support automation.

## Download

See [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) for published builds, supported platforms, and SHA-256 checksums. On Windows, extract the complete ZIP and run `loomterm.exe`. [Installation guide](docs/en_us/install.md)

## Develop

Build with the toolchain pinned in `rust-toolchain.toml`. On Windows, use Visual Studio 2022 C++ Build Tools and the Windows SDK, then run from the repository root.

```powershell
./scripts/loomterm-msvc.ps1 -Action Build
./target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe
```

[Documentation](docs/README.md) · [Features](docs/en_us/features.md) · [Development](docs/en_us/develop.md)

Loomterm builds on ELYTerminal, Ely-GPUI-Components, GPUI, Alacritty Terminal, and VTE. [ELYTerminal](https://github.com/ELY-Open-Source/ELYTerminal) · [MIT license](LICENSE) · [Upstream notices](docs/en_us/upstream.md#licenses)
