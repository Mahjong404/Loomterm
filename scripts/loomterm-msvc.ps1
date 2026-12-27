param(
    [string]$RustBin,
    [ValidateSet('Metadata','Check','Build','Test','Clippy','All')][string]$Action = 'All'
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Split-Path -Parent $PSScriptRoot)).Path

$manifest = Join-Path $repoRoot 'rust-toolchain.toml'
$channel = Select-String -LiteralPath $manifest -Pattern '^\s*channel\s*=\s*"(\d+\.\d+\.\d+)"\s*(?:#.*)?$'
if (@($channel).Count -ne 1) {
    throw "Expected one pinned Rust channel in $manifest"
}
$release = $channel.Matches[0].Groups[1].Value
$toolchain = "$release-x86_64-pc-windows-msvc"

if (!$RustBin) {
    $rustup = Get-Command rustup.exe -ErrorAction SilentlyContinue
    if ($rustup) {
        $cargoPath = & $rustup.Source which cargo --toolchain $toolchain
        if ($LASTEXITCODE -eq 0 -and $cargoPath) { $RustBin = Split-Path -Parent $cargoPath }
    }
    if (!$RustBin) {
        $RustBin = Join-Path $env:USERPROFILE ".rustup\toolchains\$toolchain\bin"
    }
}
$rustRoot = (Resolve-Path -LiteralPath $RustBin).Path
$cargo = Join-Path $rustRoot 'cargo.exe'
$rustc = Join-Path $rustRoot 'rustc.exe'
if (!(Test-Path -LiteralPath $cargo) -or !(Test-Path -LiteralPath $rustc)) {
    throw "Rust $release MSVC binaries were not found in $rustRoot"
}
$rustVersion = (& $rustc --version --verbose | Out-String)
if ($rustVersion -notmatch 'host: x86_64-pc-windows-msvc') {
    throw "The selected Rust compiler is not the x86_64-pc-windows-msvc host: $rustRoot"
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (!(Test-Path -LiteralPath $vswhere)) { throw 'vswhere.exe is missing. Install Visual Studio 2022 Build Tools first.' }
$vsPath = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or !$vsPath) { throw 'No Visual Studio instance with the x64 MSVC toolchain was found.' }
$vsDevCmd = Join-Path $vsPath 'Common7\Tools\VsDevCmd.bat'
if (!(Test-Path -LiteralPath $vsDevCmd)) { throw "VsDevCmd.bat is missing from $vsPath" }

$environment = & $env:ComSpec /d /s /c "call `"$vsDevCmd`" -no_logo -arch=x64 -host_arch=x64 && set"
if ($LASTEXITCODE -ne 0) { throw "VsDevCmd.bat exited $LASTEXITCODE" }
foreach ($line in $environment) {
    $separator = $line.IndexOf('=')
    if ($separator -gt 0) {
        [Environment]::SetEnvironmentVariable($line.Substring(0, $separator), $line.Substring($separator + 1), 'Process')
    }
}
$env:PATH = "$rustRoot;$env:PATH"
$env:CARGO = $cargo
$env:RUSTC = $rustc
if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
    $env:CARGO_TARGET_DIR = Join-Path $repoRoot 'target\msvc'
}
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = (Get-Command link.exe).Source
$env:OS = 'Windows_NT'

foreach ($tool in 'cl.exe','link.exe','lib.exe','rc.exe','mt.exe','MSBuild.exe') {
    $resolved = Get-Command $tool -ErrorAction SilentlyContinue
    if (!$resolved) { throw "$tool is not available in the Visual Studio x64 environment." }
}
if ((Get-Command link.exe).Source -notlike "$env:VCToolsInstallDir*\link.exe") {
    throw "The selected link.exe is not the MSVC linker: $((Get-Command link.exe).Source)"
}
if (!$env:INCLUDE -or !$env:LIB -or !$env:WindowsSdkDir) {
    throw 'The MSVC environment is missing INCLUDE, LIB, or WindowsSdkDir.'
}
if ($rustVersion -notlike "rustc $release *") { throw "The project requires Rust $release." }

function Invoke-LoomtermCargo([string[]]$Arguments) {
    & $cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "cargo $Arguments exited $LASTEXITCODE" }
}

Push-Location -LiteralPath $repoRoot
try {
    if ($Action -in 'Metadata','All') {
        Invoke-LoomtermCargo @('metadata','--locked','--format-version','1','--filter-platform','x86_64-pc-windows-msvc') | Out-Null
        Invoke-LoomtermCargo @('tree','--locked','--target','x86_64-pc-windows-msvc','-e','normal,build') | Out-Null
    }
    if ($Action -in 'Check','All') { Invoke-LoomtermCargo @('check','--locked','--all-targets','--target','x86_64-pc-windows-msvc') }
    if ($Action -in 'Build','All') { Invoke-LoomtermCargo @('build','--locked','--target','x86_64-pc-windows-msvc') }
    if ($Action -in 'Test','All') {
        # Local clipboard managers such as Pane race OpenClipboard. Windows CI runs this test.
        Invoke-LoomtermCargo @('test','--locked','--workspace','--target','x86_64-pc-windows-msvc','--','--test-threads=1','--skip','defterm::tests::the_default_is_made_read_and_restored_under_its_keys','--skip','defterm::tests::restore_leaves_another_terminal_chosen','--skip','registry::','--skip','explorer::tests::the_menu_and_path_are_added_read_and_removed_under_their_keys','--skip','explorer::tests::an_expandable_entry_naming_the_folder_is_the_folder','--skip','term::clipboard::serve::tests::a_clipboard_another_window_holds_is_busy')
    }
    if ($Action -in 'Clippy','All') {
        & (Join-Path $rustRoot 'cargo-clippy.exe') clippy --locked --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "Clippy exited $LASTEXITCODE" }
    }
} finally {
    Pop-Location
}
