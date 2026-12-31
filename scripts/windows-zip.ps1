# Stage the Windows Client/Service package from one locked build.
param(
    [ValidateSet('x86_64-pc-windows-msvc','aarch64-pc-windows-msvc')][string]$Target,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'

function Invoke-LoomPackageSeal([string]$Stage, [string]$Key) {
    $temporary = $null
    $bytes = $null
    $invalid = 'windows-zip: LOOM_RELEASE_PRIVATE_KEY must be a raw 32-byte file, 64 hex digits or standard Base64 encoding of 32 bytes'
    try {
        if (!$Key) {
            $bytes = [Security.Cryptography.RandomNumberGenerator]::GetBytes(32)
            Write-Warning 'windows-zip: signing with an isolated test seed. This CI package cannot accept future production updates.'
        } else {
            $value = $Key.Trim()
            if ($value -cmatch '^[0-9A-Fa-f]{64}$') {
                $bytes = [Convert]::FromHexString($value)
            } elseif ($value -cmatch '^[A-Za-z0-9+/]{43}=$') {
                $bytes = [Convert]::FromBase64String($value)
                if ([Convert]::ToBase64String($bytes) -cne $value) { throw $invalid }
            } else {
                # Never emit a path resolution error containing malformed key text.
                try {
                    $seed = [IO.Path]::GetFullPath($value, $PWD.Path)
                    if (![IO.File]::Exists($seed) -or [IO.FileInfo]::new($seed).Length -ne 32) { throw $invalid }
                } catch { throw $invalid }
            }
            Write-Output 'windows-zip: signing with LOOM_RELEASE_PRIVATE_KEY'
        }
        if ($null -ne $bytes) {
            if ($bytes.Length -ne 32) { throw $invalid }
            $temporary = [IO.Path]::GetTempFileName()
            [IO.File]::WriteAllBytes($temporary, $bytes)
            $seed = $temporary
        }
        $sealArgs = @('run','--locked','-p','loom-updater','--example','seal-package','--',$Stage,$seed,(Join-Path $Stage 'loom-release.pub'))
        cargo @sealArgs
        if ($LASTEXITCODE -ne 0) { throw 'windows-zip: package signing helper failed' }
    } finally {
        if ($null -ne $bytes) { [Array]::Clear($bytes, 0, $bytes.Length) }
        if ($temporary) { Remove-Item -LiteralPath $temporary -Force -ErrorAction Stop }
    }
}

# The fixture imports the signer without invoking the release build.
if ($MyInvocation.InvocationName -eq '.') { return }

# Keep the secret out of the environment of build tools and their children.
$releaseKey = $env:LOOM_RELEASE_PRIVATE_KEY
try {
    $env:LOOM_RELEASE_PRIVATE_KEY = $null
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
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "windows-zip: invalid version $version" }
    $triple = if ($Target) { $Target } else { (rustc -vV | Where-Object { $_ -like 'host: *' }) -replace '^host: ' }
    if ($triple -notmatch '^(x86_64|aarch64)-pc-windows-') { throw "windows-zip: unsupported Rust target ($triple)" }
    $arch = $Matches[1]
    $out = (Resolve-Path -LiteralPath (Join-Path $targetRoot 'release')).Path
    $stage = Join-Path $out "loomterm-v$version-package"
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
    Invoke-LoomPackageSeal $stage $releaseKey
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
} finally {
    $env:LOOM_RELEASE_PRIVATE_KEY = $releaseKey
}
