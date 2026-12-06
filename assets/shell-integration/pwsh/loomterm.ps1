# Loomterm: wrap the prompt to report folder and title and to mark prompts and commands.
$global:LoomtermPrompt = $function:prompt
$global:LoomtermRan = $false
$global:LoomtermCmdBack = $null
function global:prompt {
    # First: every statement sets $? again.
    $ok = $?
    LoomtermCmdBack
    $esc, $bel = [char]27, [char]7
    if ($global:LoomtermRan) {
        $code = 0
        if (-not $ok) {
            # Each native run sets a new $LASTEXITCODE, equal or not; strict mode refuses an unset one.
            $exit = Get-Variable LASTEXITCODE -Scope Global -ValueOnly -ErrorAction Ignore
            $ran = $null -ne $exit -and -not [object]::ReferenceEquals($exit, $global:LoomtermExit)
            $code = if (-not $global:LoomtermShell -and $ran -and $exit -ne 0) { $exit } else { 1 }
        }
        [Console]::Write("$esc]133;D;$code;aid=loomterm$bel")
        $global:LoomtermRan = $false
    }
    [Console]::Write("$esc]133;A;aid=loomterm$bel")
    # The user's prompt sees a failed command's $? still.
    if (-not $ok) { Write-Error '' -ErrorAction Ignore }
    $text = & $global:LoomtermPrompt
    $folder = $executionContext.SessionState.Path.CurrentLocation
    if ($folder.Provider.Name -eq 'FileSystem') {
        $parts = $folder.ProviderPath.Replace('\', '/') -split '/'
        $path = ($parts | ForEach-Object { [Uri]::EscapeDataString($_) }) -join '/'
        if (-not $path.StartsWith('/')) { $path = "/$path" }
        $leaf = (Split-Path -Leaf $folder.ProviderPath) -replace '\p{Cc}', ''
        [Console]::Write("$esc]7;file://$path$bel$esc]2;$leaf$bel")
    }
    "$text$esc]133;B$bel"
}
# Git Bash's /e/x is E:\x where nothing lies at \e\x here.
function global:LoomtermDrivePath([string]$line) {
    # One line, one plain token: no quote of any kind.
    $token = '^([ \t]*cd[ \t]+)/([A-Za-z])(/[\w.\-/*?\[\]+@#%!,=~]*)?([ \t]*)$'
    if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or $line -match '[\r\n]' -or $line -notmatch $token) { return $line }
    $lead, $letter, $rest, $tail = $Matches[1], $Matches[2], "$($Matches[3])", $Matches[4]
    $cd = Get-Command cd -ErrorAction Ignore
    $own = -not ($cd -is [System.Management.Automation.AliasInfo] -and
        $cd.ResolvedCommand -is [System.Management.Automation.CmdletInfo] -and
        $cd.ResolvedCommand.Name -eq 'Set-Location')
    # A cd of the user's own, or a path that exists, stays as typed.
    if ($own -or (Test-Path -Path "/$letter$rest" -ErrorAction Ignore) -or
        -not (Test-Path -LiteralPath "${letter}:\" -ErrorAction Ignore)) { return $line }
    "$lead$($letter.ToUpperInvariant()):\$($rest.TrimStart('/').Replace('/', '\'))$tail"
}
# A bare cmd typed here starts with Loomterm's marked prompt.
function global:LoomtermCmd([string]$line) {
    if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or -not $env:LOOMTERM_CMD_PROMPT -or $line -notmatch '^[ \t]*(cmd(\.exe)?)[ \t]*$') { return $line }
    # A cmd of the user's own stays as typed.
    if ((Get-Command $Matches[1] -ErrorAction Ignore) -isnot [System.Management.Automation.ApplicationInfo]) { return $line }
    # Through the environment, unparsed; the typed line keeps its status.
    $global:LoomtermCmdBack = @{ Prompt = $env:PROMPT }
    $env:PROMPT = $env:LOOMTERM_CMD_PROMPT
    $line
}
# The next prompt gives PowerShell its own PROMPT back.
function global:LoomtermCmdBack {
    if ($global:LoomtermCmdBack) {
        $env:PROMPT = $global:LoomtermCmdBack.Prompt
        $global:LoomtermCmdBack = $null
    }
}
# A command starts once PSReadLine hands over a line that is not blank.
if (Test-Path Function:\PSConsoleHostReadLine) {
    $global:LoomtermReadLine = $function:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
        $line = LoomtermCmd (LoomtermDrivePath (& $global:LoomtermReadLine))
        if (-not [string]::IsNullOrWhiteSpace($line)) {
            $global:LoomtermRan = $true
            $global:LoomtermExit = Get-Variable LASTEXITCODE -Scope Global -ValueOnly -ErrorAction Ignore
            # A program's code is the line's, unless the line surely ends in PowerShell: a cmdlet, a name not found, or no command.
            $ast = [System.Management.Automation.Language.Parser]::ParseInput($line, [ref]$null, [ref]$null)
            # Strict mode refuses .Count on one statement alone, so the statements stay a list.
            $statements = @(if ($ast.EndBlock) { $ast.EndBlock.Statements })
            $last = if ($statements.Count) { $statements[$statements.Count - 1] }
            if ($last -is [System.Management.Automation.Language.PipelineAst]) {
                $elements = $last.PipelineElements
                $last = $elements[$elements.Count - 1]
            }
            $name = if ($last -is [System.Management.Automation.Language.CommandAst]) { $last.GetCommandName() }
            $global:LoomtermShell = if ($name) {
                $pattern = [System.Management.Automation.WildcardPattern]::Escape($name)
                $info = Get-Command -Name $pattern -ErrorAction Ignore | Select-Object -First 1
                while ($info -and $info.CommandType -eq 'Alias') { $info = $info.ResolvedCommand }
                $null -eq $info -or $info.CommandType -eq 'Cmdlet'
            } else {
                $null -eq $last -or -not $last.Find({ $args[0] -is [System.Management.Automation.Language.CommandAst] }, $true)
            }
            [Console]::Write("$([char]27)]133;C;aid=loomterm$([char]7)")
        }
        $line
    }
} else {
    [Console]::Error.WriteLine('Loomterm: PowerShell marks no command without PSReadLine')
}
