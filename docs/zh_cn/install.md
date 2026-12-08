# 安装 Loomterm

简体中文 · [English](../en_us/install.md)

从 [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases) 选择适合系统和架构的资产。每个版本的发行页列明可下载的包和 SHA-256 校验值。请让 Client 和 Daemon 始终来自同一个包。

## Windows

解压完整 ZIP，运行 `loomterm.exe`。将 `loomterm-daemon.exe`、`loomterm-handoff.exe`、`conpty.dll`、`OpenConsole.exe` 和 `OpenConsoleProxy.dll` 留在程序旁。ZIP 可在普通账户下运行，配置和工作区仍保存在当前用户的数据目录。发行页提供安装器时，也可运行对应架构的 setup 程序。默认 Terminal 由设置中的 Windows 集成入口单独选择。

下载后可用 PowerShell 核对校验值。

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath 'Loomterm-0.0.1-windows-x86_64.zip'
```

## Linux

使用发行页中适用于系统的包。DEB 和 RPM 由包管理器安装，AppImage 需要执行权限，tarball 解压后可从同一目录运行。Linux 发行构建需要 glibc 2.35 或更新版本和可用的 X11 或 Wayland 图形环境。打包及运行依赖见 [Linux 打包说明](../../packaging/linux/README.md)。

```sh
sudo apt install ./loomterm_VERSION_amd64.deb
sudo dnf install ./loomterm-VERSION-1.x86_64.rpm
chmod +x Loomterm-VERSION-linux-x86_64.AppImage
```

以上命令对应不同包格式，按发行资产替换文件名。DEB 提供 `x-terminal-emulator` 候选项。

## macOS

发行页提供磁盘映像时，打开 DMG，将 `Loomterm.app` 拖入 Applications，再打开应用。应用包同时包含 Client 和 Daemon。系统许可状态以该版本的发行说明为准。

## 更新和卸载

先结束工作 Terminal，等待 Daemon 退出，再替换完整应用目录或使用新版本安装包。关闭 GUI 会使工作 Terminal 继续运行。遇到后台服务不兼容错误时，请先通过原版本处理仍在运行的会话。

通过原安装方式卸载。ZIP、tarball 和 AppImage 可直接移除其程序文件。程序更新和卸载通常保留用户配置与共享布局。默认配置文件位于 Windows 的 `%APPDATA%\Loomterm`、macOS 的 `~/Library/Application Support/Loomterm` 和 Linux 的 `${XDG_CONFIG_HOME:-~/.config}/Loomterm`。遇到读盘或格式错误时，先保留出错文件，再依据启动错误排查。
