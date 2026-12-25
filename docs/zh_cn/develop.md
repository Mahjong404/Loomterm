# 开发 Loomterm

简体中文 · [English](../en_us/develop.md)

使用 [rust-toolchain.toml](../../rust-toolchain.toml) 固定的 Rust 1.100.1 和 `Cargo.lock`。修改前阅读 [工程规则](../../AGENTS.md) 和 [Architecture](architecture.md)。

## 构建与检查

Windows 首选 MSVC。安装 Visual Studio 2022 C++ Build Tools、Windows SDK，并按环境准备 PowerShell 7。脚本用 `vswhere.exe` 定位 Build Tools，并初始化同一 PowerShell 进程的开发环境。

```powershell
cargo fmt --all -- --check
./scripts/loomterm-msvc.ps1 -Action All
python scripts/loomterm-smoke.py 'target/msvc/x86_64-pc-windows-msvc/debug/loomterm.exe' "$env:TEMP/loomterm-msvc-smoke"
```

同一脚本支持 `Metadata`、`Check`、`Build`、`Test`、`Clippy`，并允许用 `-RustBin` 指定工具链。原生 Shell Integration 测试可用 `LOOMTERM_TEST_POWERSHELL` 指定 PowerShell 7 的绝对路径。`cargo test --locked -p loomterm-runtime` 单独测试 Runtime。Windows 的 GNU 脚本保留为后备，使用对应 MinGW 和固定 Rust 工具链，参见 [loomterm-windows.ps1](../../scripts/loomterm-windows.ps1)。

macOS 和 Linux 使用 `scripts/check.sh`。Linux 需要 X11／Wayland、Fontconfig 和 FreeType 开发库。Debian／Ubuntu 可安装以下依赖，平台 CI 也给出了 Shell 和其他原生测试依赖。

```sh
sudo apt-get install pkg-config libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libx11-xcb-dev libfontconfig-dev libfreetype-dev
./scripts/check.sh
```

日志可用 `RUST_LOG=loomterm=debug,ely_gpui_component=info` 过滤。Windows Release GUI 可用 stderr 重定向留存日志。

## 原生验收

为测试实例设置绝对路径 `LOOMTERM_ROOT`，以分离配置、数据、缓存和 Daemon 端点。`loomterm-smoke.py` 验证进程内对照入口。使用以下命令验收默认 Client–Daemon 路径，将 `RELEASE_BIN_DIR` 替换为解压后的发行目录。

```powershell
python scripts/remote-windows-smoke.py RELEASE_BIN_DIR --production --default
```

变更涉及 Windows Handoff 时，在隔离测试账户运行 [Handoff Smoke](../../scripts/windows-handoff-smoke.ps1)，核对注册接管及恢复、冷启动、已有 Daemon 和 GUI 激活。变更涉及可感知界面时，用实际 Windows 用户桌面的隔离构建验收，核对涉及的键鼠、IME 或窗口交互。

## 打包与贡献

- Windows 使用 `scripts/windows-zip.ps1` 构建完整 ZIP，再按需要运行 `scripts/windows-installer.ps1` 生成 NSIS 安装器。两者使用匹配的目标架构和运行文件。
- Linux x64 使用 [Linux 打包脚本](../../packaging/linux/README.md)，从同一构建生成 DEB、RPM、AppImage 和 tarball。
- macOS 使用 `scripts/mac-app.sh` 打包应用与 DMG，默认采用 ad hoc 签名。

功能分支通过 PR 和 Squash and Merge 交付。构建相关的 Ready PR 接受四平台 CI，文档 PR 使用轻量检查。提交、发布和版本记录规则见[文档入口](../README.md#项目记录)与 [AGENTS.md](../../AGENTS.md)。
