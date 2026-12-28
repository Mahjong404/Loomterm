param(
    [Parameter(Mandatory)][ValidateSet('Add','Remove')][string]$Action,
    [Parameter(Mandatory)][string]$InstallRoot,
    [string]$TestStateFile,
    [switch]$SkipBroadcast
)

$ErrorActionPreference = 'Stop'
$key = $null
if ($TestStateFile) {
    $state = Get-Content -LiteralPath $TestStateFile -Raw -ErrorAction Stop | ConvertFrom-Json
    $value = [string]$state.path
    $kind = [string]$state.kind
} else {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$true)
    if (!$key) { $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment') }
    $value = $key.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    try { $kind = $key.GetValueKind('Path').ToString() } catch { $kind = 'ExpandString' }
}
try {
    $entries = @()
    if ($value) { $entries = ([string]$value).Split(';') }
    $wanted = [Environment]::ExpandEnvironmentVariables($InstallRoot).TrimEnd('\')
    $same = { param($item) ([Environment]::ExpandEnvironmentVariables($item.Trim().TrimEnd('\')) -ieq $wanted) }
    $exists = @($entries | Where-Object { & $same $_ }).Count -gt 0
    if ($Action -eq 'Add' -and !$exists) { $entries += $InstallRoot }
    if ($Action -eq 'Remove') { $entries = @($entries | Where-Object { !(& $same $_) }) }
    if ($Action -eq 'Add' -or $exists) {
        $new = $entries -join ';'
        if ($TestStateFile) {
            $state.path = $new
            [IO.File]::WriteAllText($TestStateFile,($state | ConvertTo-Json -Depth 3),[Text.UTF8Encoding]::new($false))
        } else {
            $key.SetValue('Path',$new,[Enum]::Parse([Microsoft.Win32.RegistryValueKind],$kind))
        }
    }
} finally { if ($key) { $key.Dispose() } }

if (!$SkipBroadcast -and !$TestStateFile) {
    Add-Type -Namespace Loomterm -Name NativeMethods -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode, SetLastError=true)]
public static extern System.IntPtr SendMessageTimeout(System.IntPtr hWnd, uint msg, System.UIntPtr wParam, string lParam, uint flags, uint timeout, out System.UIntPtr result);
'@
    $result = [UIntPtr]::Zero
    [void][Loomterm.NativeMethods]::SendMessageTimeout([IntPtr]0xffff,0x001A,[UIntPtr]::Zero,'Environment',2,5000,[ref]$result)
}
if ($Action -eq 'Add' -and !$exists) { exit 0 }
if ($Action -eq 'Add') { exit 1 }
exit 0
