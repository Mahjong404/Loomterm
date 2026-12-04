# Loomterm

[English](README.md) · 简体中文

Loomterm 是面向开发者和 AI 编程工作流的原生终端工作区。当前基于 ELYTerminal 提供 GPUI 界面、Shell 配置、分割窗格、文件与 Git 面板。独立 Daemon 和可分离的原生客户端属于开发中的架构。

## Windows 构建

使用固定的 Rust 1.98.1 MSVC、Visual Studio 2022 C++ Build Tools 和 Windows SDK。在仓库根目录运行以下命令。

```powershell
./scripts/loomterm-msvc.ps1 -Action Build
./target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe
```

[文档入口](docs/README.md) · [架构](docs/zh_cn/architecture.md) · [固定依赖与验证](docs/zh_cn/upstream.md)

Loomterm 基于 ELYTerminal、Ely-GPUI-Components、GPUI、Alacritty Terminal 和 VTE 开发。[ELYTerminal](https://github.com/ELY-Open-Source/ELYTerminal) · [MIT 许可证](LICENSE) · [上游许可声明](docs/zh_cn/upstream.md#许可)
