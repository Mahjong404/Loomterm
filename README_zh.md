# Loomterm

[English](README.md) · 简体中文

Loomterm 是面向开发者和 AI 编程工作流的原生终端工作区。可在标签页、分组和分屏中使用 Shell 配置，并打开文件与 Git 面板。用户级 Daemon 持有工作终端，关闭界面后，重新连接即可继续使用仍在运行的 Shell。本地 CLI 与事件接口支持自动化。

## 下载

在 [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) 查看正式构建、支持的平台和 SHA-256 校验值。在 Windows 上解压完整 ZIP，运行 `loomterm.exe`。[安装指南](docs/zh_cn/install.md)

## 开发

使用 `rust-toolchain.toml` 固定的工具链。在 Windows 上安装 Visual Studio 2022 C++ Build Tools 和 Windows SDK，再从仓库根目录运行以下命令。

```powershell
./scripts/loomterm-msvc.ps1 -Action Build
./target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe
```

[文档入口](docs/README.md) · [功能](docs/zh_cn/features.md) · [开发指南](docs/zh_cn/develop.md)

Loomterm 基于 ELYTerminal、Ely-GPUI-Components、GPUI、Alacritty Terminal 和 VTE 开发。[ELYTerminal](https://github.com/ELY-Open-Source/ELYTerminal) · [MIT 许可证](LICENSE) · [上游许可声明](docs/zh_cn/upstream.md#许可)
