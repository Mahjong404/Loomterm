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

R6 阶段收口前在固定 MSVC 工具链下依次核对格式、15 个成员的实际无头依赖闭包和完整工作区：

```powershell
cargo fmt --all -- --check
python scripts/ci_scope.py full
./scripts/loomterm-msvc.ps1 -Action All
```

阶段远端复核使用现有 CI workflow。手动打包验证额外触发 Linux Packages workflow：

```powershell
gh workflow run ci.yml -R Mahjong404/Loomterm --ref stage/r6 -f scope=full
gh workflow run linux-packages.yml -R Mahjong404/Loomterm --ref stage/r6
```

按 run ID 等待完成，并记录四个平台、CI gate 和 Linux packages 的终态。当前仓库没有单独的通用 Release workflow。提交 Windows 包候选时，可在已构建产物上运行 `scripts/windows-zip.ps1 -Target x86_64-pc-windows-msvc -SkipBuild`，随后运行 `scripts/windows-installer.ps1 -Target x86_64-pc-windows-msvc`。这只产生打包输入和安装器，不证明真实安装或签名发布通过。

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

Windows 安装器测试须使用隔离的每用户安装根。`scripts/windows-install-check.ps1 -Root <隔离安装根>` 可检查目录写入、文件占用和 Loomterm 进程归属。不要把这一检查当作安装/卸载、默认终端注册、全局 PATH 或签名密钥的权限。`scripts/r5-update.py <Debug 构建目录>` 只在 Windows x64 Debug 构建上运行隔离整包事务实验，所有模拟安装数据留在 `target/runs/r5-validation/`。Settings 显示平台 ZIP 的 SHA-256 并打开下载链接；用户需手动下载、核对哈希并解压。Windows Apply 由用户选择解压目录后启动带 `--drain` 的整包 updater。macOS/Linux 只提供下载和 SHA-256 引导，不执行静默整包替换。

`scripts/test_windows_package.ps1` 检查打包脚本语法、清单库存、文件共享错误分类及隔离测试键下的 PATH 往返。它不执行真实安装，也不验证 Windows 默认 Terminal 的系统选择和跨进程 COM 激活。后两项需要在隔离 Windows 账户进行专门验收。

功能分支通过 PR 和 Squash and Merge 交付。构建相关的 Ready PR 接受四平台 CI，文档 PR 使用轻量检查。提交、发布和版本记录规则见[文档入口](../README.md#项目记录)与 [AGENTS.md](../../AGENTS.md)。
