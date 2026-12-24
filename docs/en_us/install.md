# Install Loomterm

[简体中文](../zh_cn/install.md) · English

Choose an asset for your OS and architecture from [GitHub Releases](https://github.com/Mahjong404/Loomterm/releases). Each release lists its available packages and SHA-256 checksums. Keep the Client and Daemon from the same package.

## Windows

Extract the entire ZIP and run `loomterm.exe`. Keep `loomterm-daemon.exe`, `loomterm-handoff.exe`, `conpty.dll`, `OpenConsole.exe`, and `OpenConsoleProxy.dll` beside it. The ZIP runs under a standard account and uses the current user's data directories for settings and layouts. If the release offers an installer, use the setup executable for your architecture. Windows default Terminal selection is a separate option in Settings.

To check the download in PowerShell, compare this result with the published SHA-256.

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath 'Loomterm-0.0.1-windows-x86_64.zip'
```

## Linux

Use a package your release and distribution support. Install DEB or RPM through the package manager, make the AppImage executable, or extract a tarball and run it with its companion files in place. Linux release builds require glibc 2.35 or later and a working X11 or Wayland desktop. See [Linux packaging](../../packaging/linux/README.md) for build and runtime dependencies.

```sh
sudo apt install ./loomterm_VERSION_amd64.deb
sudo dnf install ./loomterm-VERSION-1.x86_64.rpm
chmod +x Loomterm-VERSION-linux-x86_64.AppImage
```

Use the command for your package and substitute the published filename. The DEB registers a candidate for `x-terminal-emulator`.

## macOS

When a release supplies a disk image, open the DMG, drag `Loomterm.app` to Applications, and open it. The app bundles both the Client and the Daemon. See the release notes for the signing and notarization status of that build.

## Update and uninstall

Finish active work Terminals and let the Daemon exit before replacing the full application directory or installing an update. Closing the GUI leaves work Terminals running. If a new Client reports an incompatible background service, use the previous version to finish work in that instance.

Uninstall through the original installation method. For a ZIP, tarball or AppImage, remove the program files. Updates and uninstallers generally retain user settings and layout. The default configuration directories are `%APPDATA%\Loomterm` on Windows, `~/Library/Application Support/Loomterm` on macOS, and `${XDG_CONFIG_HOME:-~/.config}/Loomterm` on Linux. Preserve any file named in a startup read or format error before troubleshooting.
