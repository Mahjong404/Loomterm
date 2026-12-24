# Loomterm 上游与依赖

简体中文 · [English](../en_us/upstream.md)

上游功能与依赖取自 [ELYTerminal 0.2.8](https://github.com/ELY-Open-Source/ELYTerminal/releases/tag/v0.2.8) 的 `e088a7b8d52a07018373a7f3eecfb7f0f949b718`。Loomterm 初始化提交直接继承 0.2.7 的 `f62f081f3f2cad6b779a9a9678be513739206933`。0.2.8 改动按 Client、Daemon 与 Runtime 的职责移植，发布提交不属于 Loomterm 的 Git 祖先。保留 Loomterm 的发布流程、数据目录及本地 Alacritty 修改。上游网站、更新服务及宠物功能不随这次移植启用。

Loomterm 产品版本由 Cargo Workspace 统一声明。Windows EXE 元数据和发行脚本使用同一版本。

| 依赖 | 固定版本或来源 |
| --- | --- |
| Ely-GPUI-Components | 0.2.0，`b1c64203be48be77df70c26ee89efeb66fbca043`，首选 UI 组件 |
| gpui-kit | 0.11.0，`e97fe438129c5e4ccab504f2e6fafd9a4e396bba`，补充 UI 组件 |
| GPUI / GPUI Platform | `=0.3.14`，保留 ELY 的平台 Features 和 Patch |
| Windows GPUI Fork | `6bf3f0f6df98194042cc63ca1f15c23fbc08f8bb` |
| macOS GPUI Fork | `e43b723425b0f9574cd64ba9428da3e80d2dcbdc` |
| Linux GPUI Fork | `f2b1f3c3bb843750d585bddf611ff587dc4f55e3` |
| Alacritty Terminal | 0.26.0，源自 `a322b1b279168222bcad4b211dcdb04315524bcf`，由 `vendor/alacritty_terminal` 提供 |
| VTE | 0.15.0，`8fa83a9b51cadcad3269e1ef3ab059672d875983` |
| ConPTY 与 OpenConsole | Microsoft.Windows.Console.ConPTY 1.24.261001001 |
| OpenConsoleProxy | Windows Terminal 1.25.3131.0 |
| Windows MSVC | Visual Studio Build Tools 2022 17.14.45，v143 14.44.35207，Windows SDK 10.0.26100.0 |

Kit 开启 `component`、`assets`，关闭默认 Features。Kit 同仓库组件由同一 Git 修订锁定。保留 ELY 原本的 `font-kit`、`wayland`、`x11` 及上游平台 Fork。当前程序从 Ely 加载界面及资产，采用 Kit 组件时再接入其必要初始化。

## 本地修改与工具链

Alacritty 的本地源码沿用固定 ELY Fork。Loomterm 维护 Worker 退出结果、Windows PTY 句柄所有权、管道排水与回收、历史行维护和保留协议状态的实时默认值更新。代码及许可见 [本地 Alacritty](../../vendor/alacritty_terminal)。

默认工具链由 [rust-toolchain.toml](../../rust-toolchain.toml) 固定为 Rust 1.98.1，Cargo 软件包声明最低版本 1.98。Windows 首选 MSVC，GNU 与 MinGW 为后备。在 [开发指南](develop.md) 查看构建、打包及原生验证入口。

默认 Terminal 由 Loomterm 自己的 COM 激活与 Daemon 接管实现。设置中的上游更新入口已移除，继承的后台更新实现由产品开关禁用。Loomterm 的正式发行从项目的 GitHub Releases 获取。

## 许可

- ELYTerminal 及 Ely-GPUI-Components 采用 MIT。保留根 LICENSE、LICENSE-GHOSTTY，以及上游资产版权。
- gpui-kit、GPUI 各平台 Fork、Alacritty Terminal 采用 Apache-2.0。VTE 为 Apache-2.0 OR MIT。完整依赖来源及版本见 Cargo.lock，发行包随附对应的第三方许可通知。
- Windows 原生文件、SHA-256 与 MIT 许可见 [ConPTY 来源](../../vendor/conpty/README.md) 和 [Windows 原生文件许可](../../vendor/conpty/LICENSE)。
- 上游随资源附带 JetBrains Mono、Nerd Font、Ely 组件嵌入字体及图标许可。Kit 的图标含 Lucide 的独立许可。保留相应的文本和版权声明。
