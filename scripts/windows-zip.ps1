# Stage the v0.1.0 Windows Client/Service package from one locked build.
param(
    [ValidateSet('x86_64-pc-windows-msvc','aarch64-pc-windows-msvc')][string]$Target,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Join-Path $PSScriptRoot '..')
$packages = @('loomterm-desktop','loomterm-service','loomterm-handoff','loomterm-updater','loomterm-cli')
$cargoArgs = @('build','--release','--locked') + ($packages | ForEach-Object { @('-p',$_) })
$targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if ($Target) { $cargoArgs += @('--target',$Target); $targetRoot = Join-Path $targetRoot $Target }
if (!$SkipBuild) {
    cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw 'windows-zip: release build failed' }
}
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
if ($version -ne '0.1.0') { throw "windows-zip: expected v0.1.0, found $version" }
$triple = if ($Target) { $Target } else { (rustc -vV | Where-Object { $_ -like 'host: *' }) -replace '^host: ' }
if ($triple -notmatch '^(x86_64|aarch64)-pc-windows-') { throw "windows-zip: unsupported Rust target ($triple)" }
$arch = $Matches[1]
$out = (Resolve-Path -LiteralPath (Join-Path $targetRoot 'release')).Path
$stage = Join-Path $out 'loomterm-v0.1.0-package'
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
New-Item -ItemType Directory -Path (Join-Path $stage 'bin') -Force | Out-Null
$mapping = @{
    'loomterm-desktop.exe' = 'loomterm-desktop.exe'
    'loomterm-service.exe' = 'loomterm-service.exe'
    'loomterm-handoff.exe' = 'loomterm-handoff.exe'
    'loomterm-updater.exe' = 'loomterm-updater.exe'
    'conpty.dll' = 'conpty.dll'
    'OpenConsole.exe' = 'OpenConsole.exe'
    'OpenConsoleProxy.dll' = 'OpenConsoleProxy.dll'
}
foreach ($name in $mapping.Keys) {
    $source = Join-Path $out $name
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw "windows-zip: missing build output $source" }
    Copy-Item -LiteralPath $source -Destination (Join-Path $stage $mapping[$name])
}
Copy-Item -LiteralPath (Join-Path $out 'loomterm-cli.exe') -Destination (Join-Path $stage 'bin/loomterm.exe')
Copy-Item -LiteralPath 'LICENSE' -Destination (Join-Path $stage 'LICENSE')
Copy-Item -LiteralPath 'vendor/conpty/LICENSE' -Destination (Join-Path $stage 'LICENSE-conpty')
python scripts/release-licenses.py $triple (Join-Path $stage 'THIRD-PARTY-LICENSES.txt')
if ($LASTEXITCODE -ne 0) { throw 'windows-zip: dependency license generation failed' }
$files = @{}
Get-ChildItem -LiteralPath $stage -File -Recurse | ForEach-Object {
    $relative = $_.FullName.Substring($stage.Length + 1).Replace('\','/')
    if ($relative -in @('loomterm-desktop.exe','loomterm-service.exe','loomterm-handoff.exe','loomterm-updater.exe','OpenConsole.exe','OpenConsoleProxy.dll','conpty.dll','bin/loomterm.exe')) {
        $files[$relative] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}
$manifest = [ordered]@{ version = $version; files = [ordered]@{} }
foreach ($key in ($files.Keys | Sort-Object)) { $manifest.files[$key] = $files[$key] }
$manifestBytes = [System.Text.UTF8Encoding]::new($false).GetBytes(($manifest | ConvertTo-Json -Depth 4))
[System.IO.File]::WriteAllBytes((Join-Path $stage 'loom-install.json'), $manifestBytes)
$manifestHash = (Get-FileHash -LiteralPath (Join-Path $stage 'loom-install.json') -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath (Join-Path $stage 'loom-install.sha256') -Value $manifestHash -Encoding ascii -NoNewline
$validationRoot = Join-Path (Get-Location) 'target/runs/r6-validation'
if ($env:LOOM_RELEASE_PRIVATE_KEY) {
    $seed = (Resolve-Path -LiteralPath $env:LOOM_RELEASE_PRIVATE_KEY).Path
    Write-Output 'windows-zip: signing with LOOM_RELEASE_PRIVATE_KEY'
} else {
    New-Item -ItemType Directory -Path $validationRoot -Force | Out-Null
    $seed = Join-Path $validationRoot 'test-release.seed'
    if (!(Test-Path -LiteralPath $seed -PathType Leaf)) {
        $seedBytes = [byte[]]::new(32)
        [Security.Cryptography.RandomNumberGenerator]::Fill($seedBytes)
        [IO.File]::WriteAllBytes($seed,$seedBytes)
    }
    Write-Warning 'windows-zip: signing with an isolated test seed. This CI package cannot accept future production updates.'
}
if ((Get-Item -LiteralPath $seed).Length -ne 32) { throw 'windows-zip: LOOM_RELEASE_PRIVATE_KEY must reference a raw 32-byte Ed25519 seed file' }
$sealArgs = @('run','--locked','-p','loom-updater','--example','seal-package','--',$stage,$seed,(Join-Path $stage 'loom-release.pub'))
cargo @sealArgs
if ($LASTEXITCODE -ne 0) { throw 'windows-zip: package signing helper failed' }
foreach ($signedFile in @('loom-install.sig','loom-release.pub')) {
    if (!(Test-Path -LiteralPath (Join-Path $stage $signedFile) -PathType Leaf)) { throw "windows-zip: signer did not create $signedFile" }
}
$signatureLength = (Get-Item -LiteralPath (Join-Path $stage 'loom-install.sig')).Length
if ($signatureLength -ne 64) { throw "windows-zip: Ed25519 signature has invalid length $signatureLength" }
$zip = Join-Path $out "Loomterm-$version-windows-$arch.zip"
Compress-Archive -Force -Path (Join-Path $stage '*') -DestinationPath $zip
$zipHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -LiteralPath "$zip.sha256" -Value $zipHash -Encoding ascii -NoNewline
Write-Output "windows-zip: $zip"
