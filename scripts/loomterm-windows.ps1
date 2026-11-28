param(
    [Parameter(Mandatory)][string]$RustBin,
    [Parameter(Mandatory)][string]$MinGwBin,
    [Parameter(Mandatory)][string]$StateRoot,
    [ValidateSet('Metadata','Check','Build','Test','Clippy','All')][string]$Action = 'All'
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Split-Path -Parent $PSScriptRoot)).Path
$rustRoot = (Resolve-Path -LiteralPath $RustBin).Path
$gccRoot = (Resolve-Path -LiteralPath $MinGwBin).Path
if (![IO.Path]::IsPathFullyQualified($StateRoot)) { throw 'StateRoot must be an absolute path' }
[void][IO.Directory]::CreateDirectory($StateRoot)
$state = (Resolve-Path -LiteralPath $StateRoot).Path
$short = python -c 'import ctypes,sys; out=ctypes.create_unicode_buffer(4096); assert ctypes.windll.kernel32.GetShortPathNameW(ctypes.c_wchar_p(sys.argv[1]),out,len(out)); print(out.value)' $state
if ($LASTEXITCODE -ne 0 -or !$short -or $short.Contains(' ')) { throw 'MinGW windres requires a space-free absolute build output path' }

$env:CARGO_HOME = Join-Path $state 'cargo'
$env:CARGO_TARGET_DIR = Join-Path $short 'target'
$env:TEMP = Join-Path $short 'tmp'
$env:TMP = $env:TEMP
[void][IO.Directory]::CreateDirectory($env:TEMP)
$env:CARGO = Join-Path $rustRoot 'cargo.exe'
$env:RUSTC = Join-Path $rustRoot 'rustc.exe'
$env:PATH = "$rustRoot;$gccRoot;$env:PATH"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = Join-Path $gccRoot 'gcc.exe'
$env:LOOMTERM_ROOT = Join-Path $state 'test-product-root'
$env:OS = 'Windows_NT'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'

function Invoke-LoomtermCargo([string[]]$Arguments) {
    & $env:CARGO @Arguments
    if ($LASTEXITCODE -ne 0) { throw "cargo $Arguments exited $LASTEXITCODE" }
}

Push-Location -LiteralPath $repoRoot
try {
    if ($Action -in 'Metadata','All') {
        Invoke-LoomtermCargo @('metadata','--locked','--format-version','1','--filter-platform','x86_64-pc-windows-gnu')
        Invoke-LoomtermCargo @('tree','--locked','--target','x86_64-pc-windows-gnu','-e','normal,build')
    }
    if ($Action -in 'Check','All') { Invoke-LoomtermCargo @('check','--locked','--all-targets') }
    if ($Action -in 'Build','All') { Invoke-LoomtermCargo @('build','--locked') }
    if ($Action -in 'Test','All') {
        Invoke-LoomtermCargo @('test','--locked','--','--test-threads=1','--skip','defterm::tests::the_default_is_made_read_and_restored_under_its_keys','--skip','defterm::tests::restore_leaves_another_terminal_chosen','--skip','registry::','--skip','explorer::tests::the_menu_and_path_are_added_read_and_removed_under_their_keys','--skip','explorer::tests::an_expandable_entry_naming_the_folder_is_the_folder')
    }
    if ($Action -in 'Clippy','All') {
        & (Join-Path $rustRoot 'cargo-clippy.exe') clippy --locked --all-targets
        if ($LASTEXITCODE -ne 0) { throw "Clippy exited $LASTEXITCODE" }
    }
} finally {
    Pop-Location
}
