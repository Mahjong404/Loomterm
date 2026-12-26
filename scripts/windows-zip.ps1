# Package a matching Client, Daemon, Handoff host and ConPTY payload.
param(
    [ValidateSet('x86_64-pc-windows-msvc','aarch64-pc-windows-msvc')][string]$Target,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Join-Path $PSScriptRoot '..')
$cargoArgs = @('build','--release','--locked','-p','loomterm','-p','loomterm-daemon')
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if ($Target) {
    $cargoArgs += @('--target',$Target)
    $targetDir = Join-Path $targetDir $Target
}
if (!$SkipBuild) {
    cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "windows-zip: cargo build failed" }
}
$version = ((cargo pkgid --locked -p loomterm) -split '[#@]')[-1]
if ($LASTEXITCODE -ne 0) { throw "windows-zip: cargo pkgid failed" }
if ($version -notmatch '^[0-9]') { throw "windows-zip: cargo pkgid names no version" }
$triple = if ($Target) { $Target } else { (rustc -vV | Where-Object { $_ -like 'host: *' }) -replace '^host: ' }
if ($triple -notmatch '^(x86_64|aarch64)-pc-windows-') {
    throw "windows-zip: unsupported Rust target ($triple)"
}
$arch = $Matches[1]
$out = (Resolve-Path -LiteralPath (Join-Path $targetDir 'release')).Path
$zip = Join-Path $out "Loomterm-$version-windows-$arch.zip"
# Keep the v0.1 Service relay in Cargo output intact. Only the staged legacy
# package uses the historical COM host filename, for both ZIP and NSIS.
$stage = Join-Path $out 'legacy-package'
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $out 'loomterm-legacy-handoff.exe') -Destination (Join-Path $stage 'loomterm-handoff.exe')
foreach ($file in 'loomterm.exe', 'loomterm-daemon.exe', 'conpty.dll', 'OpenConsole.exe', 'OpenConsoleProxy.dll') {
    Copy-Item -LiteralPath (Join-Path $out $file) -Destination $stage
}
Copy-Item -LiteralPath 'LICENSE' -Destination (Join-Path $stage 'LICENSE')
Copy-Item -LiteralPath 'vendor/conpty/LICENSE' -Destination (Join-Path $stage 'LICENSE-conpty')
python scripts/release-licenses.py $triple (Join-Path $stage 'THIRD-PARTY-LICENSES.txt')
if ($LASTEXITCODE -ne 0) { throw 'windows-zip: dependency license generation failed' }
$files = 'loomterm.exe', 'loomterm-daemon.exe', 'loomterm-handoff.exe', 'conpty.dll', 'OpenConsole.exe', 'OpenConsoleProxy.dll', 'LICENSE', 'LICENSE-conpty', 'THIRD-PARTY-LICENSES.txt' |
    ForEach-Object { Join-Path $stage $_ }
Compress-Archive -Force -LiteralPath $files -DestinationPath $zip
Write-Output "windows-zip: $zip"
