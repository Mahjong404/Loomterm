# Loomterm 上游与构建

简体中文 · [English](../en_us/upstream.md)

Git 基线使用 [ELYTerminal 0.2.7](https://github.com/ELY-Open-Source/ELYTerminal/tree/f62f081f3f2cad6b779a9a9678be513739206933) 的 `f62f081f3f2cad6b779a9a9678be513739206933`。本地 `upstream` 指向公开上游。Loomterm 初始化提交直接继承该提交。

Loomterm 的内部产品版本为 0.0.1，在 Cargo Workspace 中统一声明，由 Client、Daemon 和 Runtime 软件包使用。

| 依赖 | 固定版本或来源 |
| --- | --- |
| Ely-GPUI-Components | 0.1.1，`54d80b58ab78619cac552e7f88fa4f3172e39bcd`，首选 UI 组件 |
| gpui-kit | 0.7.2，`c61937007769b0d09158b4c175368a392489e637`，补充 UI 组件 |
| GPUI / GPUI Platform | `=0.3.8`，保留 ELY 的平台 Features 和 Patch |
| Windows GPUI Fork | `0b74ab730f360e83b0aa914c25d95a088e24da4f` |
| macOS GPUI Fork | `b3e25d5c00b0e97c5c8f2e3fe0c22da16aa293bb` |
| Linux GPUI Fork | `785b93aef6cf9e71a56dc4212a57315953f0d21a` |
| Alacritty Terminal | 0.26.0，源自 `a322b1b279168222bcad4b211dcdb04315524bcf`，由 `vendor/alacritty_terminal` 提供 |
| VTE | 0.15.0，`8fa83a9b51cadcad3269e1ef3ab059672d875983` |
| ConPTY 与 OpenConsole | Microsoft.Windows.Console.ConPTY 1.24.261001001 |
| OpenConsoleProxy | Windows Terminal 1.25.3131.0 |
| Windows MSVC | Visual Studio Build Tools 2022 17.14.45，v143 14.44.35207，Windows SDK 10.0.26100.0 |

Kit 开启 `component`、`assets`，关闭默认 Features。Kit 同仓库组件由同一 Git 修订锁定。保留 ELY 原本的 `font-kit`、`wayland`、`x11` 及上游平台 Fork。当前程序从 Ely 加载界面及资产，采用 Kit 组件时再接入其必要初始化。

## 验证

Alacritty 的本地源码沿用固定 ELY Fork 和 Apache-2.0 许可。Loomterm 在该源码上增加 Worker 退出结果，修复 Windows PTY 启停中的句柄所有权、管道排水和线程回收，并提供保留协议状态的实时默认值更新。其余依赖解析沿用锁文件。[Alacritty 许可证](../../vendor/alacritty_terminal/LICENSE-APACHE) · [Microsoft 的伪控制台关闭契约](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)

上游 [rust-toolchain.toml](../../rust-toolchain.toml) 固定 Rust 1.95.0。Windows 首选 MSVC，使用 Rust 1.95.0 `x86_64-pc-windows-msvc` 主机工具链、Visual Studio Build Tools 2022 17.14.45、v143 14.44.35207 和 Windows SDK 10.0.26100.0。Cargo Check、Build、Test、Clippy、锁定依赖 Metadata/Tree、格式检查、C/Windows SDK 与 Rust MSVC 最小编译运行探针，以及隔离数据根的原生窗口、ConPTY Shell、Renderer 和正常退出 Smoke 均已通过。测试结果为 520 passed、1 ignored、4 filtered，过滤项会写用户注册表或修改 Explorer/PATH。Clippy 保留一项上游测试辅助函数未使用的 warning。MSVC 正常链接器路径由 `VsDevCmd.bat` 置于 PATH 首位，Git 的同名 `link.exe` 未参与构建。本机无需重启。GNU 仍作为后备，并已有 Rust 1.96.1 Windows GNU 和 MinGW GCC 13.1.0 验证路径。GNU `windres` 对输出目录使用无空格路径或 8.3 别名。

Windows 首选 `x86_64-pc-windows-msvc`。`scripts/loomterm-msvc.ps1` 使用 `vswhere.exe` 定位 Build Tools，并在当前 PowerShell 进程中调用 `VsDevCmd.bat` 初始化 x64 环境；它不会永久修改系统 `PATH`。项目工具链仍由 `rust-toolchain.toml` 固定为 Rust 1.95.0。

```powershell
./scripts/loomterm-msvc.ps1 -Action All
python scripts/loomterm-smoke.py 'target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe' "$env:TEMP/loomterm-msvc-smoke"
```

若 MSVC 因已确认且无法解决的技术阻塞不可用，可使用既有 GNU 后备路径。该路径使用 Rust 1.96.1 Windows GNU 和 MinGW GCC 13.1.0。

```powershell
./scripts/loomterm-windows.ps1 -RustBin 'C:/toolchains/rust-gnu/bin' -MinGwBin 'C:/toolchains/mingw/bin' -StateRoot 'C:/loomterm-build' -Action All
python scripts/loomterm-smoke.py 'C:/loomterm-build/target/debug/loomterm.exe' 'C:/loomterm-build/smoke-01'
```

MSVC 脚本使用 `target/msvc`。GNU 脚本使用 `StateRoot` 指定的隔离构建目录。测试跳过会写用户注册表的上游用例，保留源码和断言。Smoke 通过独立 `LOOMTERM_ROOT` 启动原生目标，采集私有控制端点的 Shell 输出和 Renderer 日志。程序默认用各平台数据根下的 `Loomterm` 子目录，测试覆盖路径再按 config、data、cache 分开。应用内上游更新、默认 Terminal 和 Explorer/PATH 注册暂时禁用。原始发布和安装脚本保留为上游参考。

## 许可

- ELYTerminal 及 Ely-GPUI-Components 采用 MIT。保留根 LICENSE、LICENSE-GHOSTTY，以及上游资产版权。
- gpui-kit、GPUI 各平台 Fork、Alacritty Terminal 采用 Apache-2.0。VTE 为 Apache-2.0 OR MIT。完整依赖来源及版本见 Cargo.lock，并在实际发布前按启用依赖生成通知清单。
- Windows 原生文件、SHA-256 与 MIT 许可见 [ConPTY 来源](../../vendor/conpty/README.md) 和 [Windows 原生文件许可](../../vendor/conpty/LICENSE)。
- 上游随资源附带 JetBrains Mono、Nerd Font、Ely 组件嵌入字体及图标许可。Kit 的图标含 Lucide 的独立许可。保留相应的文本和版权声明。
