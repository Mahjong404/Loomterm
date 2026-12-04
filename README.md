# Loomterm

English · [简体中文](README_zh.md)

Loomterm is a native terminal workspace for developers and AI coding workflows. It builds on ELYTerminal and currently provides its GPUI interface, shell profiles, split panes, and Files and Git panels. The independent daemon and detachable GUI are part of the development architecture.

## Build on Windows

Use the pinned Rust 1.98.1 MSVC toolchain, Visual Studio 2022 C++ Build Tools, and a Windows SDK. Run these commands from the repository root.

```powershell
./scripts/loomterm-msvc.ps1 -Action Build
./target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe
```

[Documentation](docs/README.md) · [Architecture](docs/en_us/architecture.md) · [Fixed dependencies and validation](docs/en_us/upstream.md)

Loomterm builds on ELYTerminal, Ely-GPUI-Components, GPUI, Alacritty Terminal, and VTE. [ELYTerminal](https://github.com/ELY-Open-Source/ELYTerminal) · [MIT license](LICENSE) · [Upstream notices](docs/en_us/upstream.md#licenses)
