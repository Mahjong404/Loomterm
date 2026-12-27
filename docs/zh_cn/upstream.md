# Loomterm 上游与依赖

简体中文 · [English](../en_us/upstream.md)

上游功能与依赖取自 [ELYTerminal 0.2.8](https://github.com/ELY-Open-Source/ELYTerminal/releases/tag/v0.2.8) 的 `e088a7b8d52a07018373a7f3eecfb7f0f949b718`。Loomterm 初始化提交直接继承 0.2.7 的 `f62f081f3f2cad6b779a9a9678be513739206933`。0.2.8 改动按 Client、Daemon 与 Runtime 的职责移植，发布提交不属于 Loomterm 的 Git 祖先。保留 Loomterm 的发布流程、数据目录及本地 Alacritty 修改。上游网站、更新服务及宠物功能不随这次移植启用。

Loomterm 产品版本由 Cargo Workspace 统一声明。Windows EXE 元数据和发行脚本使用同一版本。

当前 Workspace 有 15 个成员。R6 未更改 Rust 工具链或固定的 ELY、GPUI、Alacritty 与 VTE 基线。新增无头 `loom-updater` 提供签名清单验证、固定文件库存、SHA-256 检查及 Windows 更新状态机；`loomterm-updater` 为独立替换程序。桌面可使用版本检查 API，但 updater 两个成员均不依赖 GPUI。成员与边界见[架构](architecture.md#22-workspace-与无头依赖闭包)。

| 依赖 | 固定版本或来源 |
| --- | --- |
| Ely-GPUI-Components | 0.2.0，[0cc3a837e1759833d2e7f5a12fba0c20a087bfba](https://github.com/ELY-Open-Source/Ely-GPUI-Components/commit/0cc3a837e1759833d2e7f5a12fba0c20a087bfba) |
| GPUI / GPUI Platform | 官方 `=0.3.0` 基线，`gpui_platform` 使用 crates.io |
| GPUI 统一补丁 | [ely-gpui-pre ade769f7d412d659060cad217ebc63d29b592494](https://github.com/ELY-Open-Source/ely-gpui-pre/commit/ade769f7d412d659060cad217ebc63d29b592494) |
| Alacritty Terminal | 0.26.0，源自 `a322b1b279168222bcad4b211dcdb04315524bcf`，由 `vendor/alacritty_terminal` 提供 |
| VTE | 0.15.0，`8fa83a9b51cadcad3269e1ef3ab059672d875983` |
| ConPTY 与 OpenConsole | Microsoft.Windows.Console.ConPTY 1.24.261001001 |
| OpenConsoleProxy | Windows Terminal 1.25.3131.0 |
| Windows MSVC | Visual Studio Build Tools 2022 17.14.45，v143 14.44.35207，Windows SDK 10.0.26100.0 |

保留 `font-kit`、`wayland` 和 `x11`。根 [Cargo.toml](../../Cargo.toml) 的 `[patch.crates-io]` 与 Ely 的固定提交一致。以下五个包一起升级和回退。

- `gpui` 修正嵌套弹层和窗口控件命中顺序，同步 AccessKit 接口。
- `gpui_platform_windows` 处理文件剪贴板、透明窗口边框、键位和 DirectWrite 回退。`gpui_renderer_d3d11` 补充 Basic Render Driver 识别。
- `gpui_platform_linux` 覆盖 Wayland 输入与选区、X11 剪贴板和 XIM。`gpui_platform_macos` 覆盖混合 Pasteboard、窗口和辅助功能。

组件库使用同一套 GPUI。复核时检查 `cargo tree --locked -i gpui --target all`，并在移除补丁前回归文件混合复制和嵌套弹层点击。

## 本地修改与工具链

Alacritty 的本地源码沿用固定 ELY Fork。Loomterm 维护 Worker 退出结果、Windows PTY 句柄所有权、管道排水与回收、历史行维护和保留协议状态的实时默认值更新。代码及许可见 [本地 Alacritty](../../vendor/alacritty_terminal)。

默认工具链由 [rust-toolchain.toml](../../rust-toolchain.toml) 固定为 Rust 1.100.1。根包要求 Rust 1.100，Runtime 和 Daemon 的最低版本声明仍为 1.98。Windows 首选 MSVC，GNU 与 MinGW 为后备。在 [开发指南](develop.md) 查看构建、打包及原生验证入口。

默认 Terminal 由 Loomterm 自己的 COM 激活与 Provider 接管实现。Desktop 设置解析平台发布资产 URL 和 GitHub SHA-256，显示哈希并打开直接下载链接。Windows 用户下载并核对 ZIP 后手动解压，再由明确的 Apply 操作选择软件包目录并启动整包 updater。安装侧固定 Ed25519 公钥，updater 在请求排水前验证新版 `loom-install.json` 原始 UTF-8 字节的签名、版本和文件库存。macOS/Linux 仅提供手动下载和 SHA-256 核对引导，不执行应用替换。

Windows MSVC 打包脚本未配置生产密钥时会生成一次性 Ed25519 密钥，并将其公钥与对应签名写入包。此类 ZIP 和 NSIS 输入仅用于开发候选，不能作为受信的正式自动更新包。macOS/Linux 更新入口不执行应用替换，下载文件和 SHA-256 必须来自已核实的发行元数据。

## 许可

- ELYTerminal 及 Ely-GPUI-Components 采用 MIT。保留根 LICENSE、LICENSE-GHOSTTY，以及上游资产版权。
- GPUI 各平台 Fork、Alacritty Terminal 采用 Apache-2.0。VTE 为 Apache-2.0 OR MIT。完整依赖来源及版本见 Cargo.lock，发行包随附对应的第三方许可通知。
- Windows 原生文件、SHA-256 与 MIT 许可见 [ConPTY 来源](../../vendor/conpty/README.md) 和 [Windows 原生文件许可](../../vendor/conpty/LICENSE)。
- 上游随资源附带 JetBrains Mono、Nerd Font、Ely 组件嵌入字体及图标许可。保留相应的文本和版权声明。
