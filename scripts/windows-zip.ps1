# windows-zip.ps1: the release build with icon and ConPTY, zipped.
Set-Location (Join-Path $PSScriptRoot '..') -ErrorAction Stop
cargo build --release --locked -p loomterm -p loomterm-daemon
if ($LASTEXITCODE -ne 0) { throw "windows-zip: cargo build failed" }
$version = ((cargo pkgid) -split '[#@]')[-1]
if ($version -notmatch '^[0-9]') { throw "windows-zip: cargo pkgid names no version" }
$hostLine = rustc -vV | Where-Object { $_ -like 'host: *' }
if ($hostLine -notmatch '^host: (x86_64|aarch64)-pc-windows-') {
    throw "windows-zip: unsupported Rust host ($hostLine)"
}
$arch = $Matches[1]
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$out = Join-Path $target 'release'
$zip = Join-Path $out "Loomterm-$version-windows-$arch.zip"
Copy-Item 'vendor/conpty/LICENSE' (Join-Path $out 'LICENSE-conpty') -ErrorAction Stop
$files = 'loomterm.exe', 'loomterm-daemon.exe', 'loomterm-handoff.exe', 'conpty.dll', 'OpenConsole.exe', 'OpenConsoleProxy.dll', 'LICENSE-conpty' | ForEach-Object { Join-Path $out $_ }
Compress-Archive -Force -Path $files -DestinationPath $zip -ErrorAction Stop
Write-Output "windows-zip: $zip"
