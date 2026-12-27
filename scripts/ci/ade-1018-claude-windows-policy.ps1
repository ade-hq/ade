param(
    [Parameter(Mandatory)][string]$Claude,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][AllowEmptyCollection()][Collections.Generic.List[string]]$Failures
)

$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or
    $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$env:RUNNER_TEMP) {
    throw 'Run this probe on its disposable hosted Windows job'
}

$root = Join-Path $env:RUNNER_TEMP "ade-1018-policy-$([guid]::NewGuid().ToString('N'))"
$work = Join-Path $root 'empty-work'
$git = (Get-Command git.exe).Source
$bash = Join-Path (Split-Path (Split-Path $git)) 'bin/bash.exe'
if (!(Test-Path -LiteralPath $bash) -or !$env:SystemRoot) { throw 'The runner lacks Git Bash or SystemRoot' }
$nodeDir = Split-Path (Get-Command node.exe).Source
$sysBin = Join-Path $env:SystemRoot 'System32'
$policyKey = 'SOFTWARE\Policies\ClaudeCode'
$marker = 'ade-1018-synthetic-policy'

function New-ProbeEnvironment([string]$Label) {
    $isolatedHome = Join-Path $root $Label
    $app = Join-Path $isolatedHome 'appdata'
    $local = Join-Path $isolatedHome 'localappdata'
    $temp = Join-Path $isolatedHome 'temp'
    $config = Join-Path $isolatedHome '.claude'
    $null = New-Item -ItemType Directory -Path $app, $local, $temp, $config -Force
    @{
        SystemRoot = $env:SystemRoot
        PATH = "$sysBin;$(Split-Path $git);$nodeDir"
        HOME = $isolatedHome
        USERPROFILE = $isolatedHome
        APPDATA = $app
        LOCALAPPDATA = $local
        CLAUDE_CONFIG_DIR = $config
        TEMP = $temp
        TMP = $temp
        LANG = 'C.UTF-8'
        CI = '1'
        DISABLE_AUTOUPDATER = '1'
        DISABLE_TELEMETRY = '1'
        DISABLE_ERROR_REPORTING = '1'
        CLAUDE_CODE_DISABLE_TERMINAL_TITLE = '1'
        ENABLE_CLAUDEAI_MCP_SERVERS = 'false'
        CLAUDE_CODE_GIT_BASH_PATH = $bash
    }
}

function Invoke-ProbeClient(
    [string[]]$Arguments, [hashtable]$Environment, [switch]$Usage
) {
    # ProcessStartInfo supplies an explicit environment block. Node/libuv can put
    # SystemRoot back when it was omitted from the child environment.
    $start = [Diagnostics.ProcessStartInfo]::new($Claude)
    $start.WorkingDirectory = $work
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.Environment.Clear()
    foreach ($entry in $Environment.GetEnumerator()) {
        $start.Environment[$entry.Key] = $entry.Value
    }
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    $child = [Diagnostics.Process]::new()
    $child.StartInfo = $start
    $started = $false
    try {
        $started = $child.Start()
        $null = $child.StandardError.ReadToEndAsync()
        if (!$Usage) {
            $child.StandardInput.Close()
            $output = $child.StandardOutput.ReadToEndAsync()
            if (!$child.WaitForExit(25000) -or !$output.Wait(2000)) {
                throw 'Client command timed out'
            }
            return @{ Code = $child.ExitCode; Output = $output.Result }
        }

        # One control frame and zero user messages. Leave input open for its reply.
        $child.StandardInput.WriteLine('{"type":"control_request","request_id":"ade-usage","request":{"subtype":"get_usage","skip_behaviors":true}}')
        $child.StandardInput.Flush()
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while ($timer.ElapsedMilliseconds -lt 25000) {
            $read = $child.StandardOutput.ReadLineAsync()
            $remaining = [Math]::Max(1, 25000 - [int]$timer.ElapsedMilliseconds)
            if (!$read.Wait($remaining)) { return 'timeout' }
            if ($null -eq $read.Result) { return 'exit-without-reply' }
            try {
                $frame = ConvertFrom-Json -InputObject $read.Result -AsHashtable
            } catch {
                continue
            }
            if ($frame.type -in 'user', 'assistant', 'result') {
                return 'unexpected-conversation-frame'
            }
            if ($frame.type -eq 'control_response' -and $frame.response.request_id -eq 'ade-usage') {
                if ($frame.response.subtype -in 'success', 'error') {
                    return "matched-$($frame.response.subtype)"
                }
                return 'matched-other'
            }
        }
        return 'timeout'
    } finally {
        if ($started -and !$child.HasExited) {
            $child.Kill($true)
            if (!$child.WaitForExit(3000)) { throw 'The probe child did not exit' }
        }
        $child.Dispose()
    }
}

function Observe-Policy([string]$Label) {
    Write-Host "Policy scene $Label"
    $isolated = New-ProbeEnvironment $Label
    $observed = Join-Path $isolated.HOME 'marker.txt'
    $isolated.ADE_1018_OBSERVATION = $observed
    $result = Invoke-ProbeClient @('--init-only', '--settings', $observer) $isolated
    if ($result.Code -ne 0 -or !(Test-Path -LiteralPath $observed)) {
        throw "${Label}: startup observer did not return (code $($result.Code))"
    }
    $seen = Get-Content -Raw -LiteralPath $observed
    if ($seen -notin 'absent', $marker) { throw "${Label}: unexpected marker state" }
    $present = $seen -eq $marker
    Write-Host "Policy scene ${Label}: marker present=$present"
    return $present
}

function Measure-Registry($Hive, $View) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($Hive, $View)
    try {
        $key = $base.CreateSubKey($policyKey)
        try {
            # The preflight confirmed that this policy key did not exist in either view.
            $key.SetValue('Settings', $policy, [Microsoft.Win32.RegistryValueKind]::String)
            $otherView = if ($View -eq 'Registry64') { 'Registry32' } else { 'Registry64' }
            $other = [Microsoft.Win32.RegistryKey]::OpenBaseKey($Hive, $otherView)
            try {
                $visible = $other.OpenSubKey($policyKey)
                try {
                    $mirrored = $null -ne $visible -and $visible.GetValueNames() -contains 'Settings'
                    Write-Host "Registry ${Hive}/${View}: visible from ${otherView}=$mirrored"
                } finally {
                    if ($null -ne $visible) { $visible.Dispose() }
                }
            } finally {
                $other.Dispose()
            }
            return (Observe-Policy "$Hive-$View")
        } finally {
            $key.Dispose()
            $base.DeleteSubKeyTree($policyKey, $false)
        }
    } finally {
        $base.Dispose()
    }
}

function Measure-PolicyFile([string]$Label, [string]$Folder, [string]$File) {
    $target = Join-Path $Folder $File
    try {
        $null = New-Item -ItemType Directory -Path (Split-Path $target) -Force
        Set-Content -LiteralPath $target -Value $policy -Encoding utf8NoBOM
        return (Observe-Policy $Label)
    } finally {
        if (Test-Path -LiteralPath $Folder) {
            Remove-Item -LiteralPath $Folder -Recurse -Force
        }
    }
}

function Add-Failure([string]$Message) {
    $failure = "Claude Code ${Version}: $Message"
    $Failures.Add($failure)
    Write-Host $failure
}

function Assert-CleanPolicy {
    foreach ($hive in $hives) {
        foreach ($view in $views) {
            $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, $view)
            try {
                $existing = $base.OpenSubKey($policyKey)
                if ($null -ne $existing) {
                    $existing.Dispose()
                    throw "Policy key already exists on runner: $hive/$view"
                }
            } finally {
                $base.Dispose()
            }
        }
    }

    if ((Test-Path -LiteralPath $machine) -or (Test-Path -LiteralPath $legacy)) {
        throw 'A machine policy folder already exists on the runner'
    }
}

function Read-PolicyScene([string]$Label, [scriptblock]$Measure) {
    try {
        return (& $Measure)
    } catch {
        Add-Failure "${Label}: observer failed ($($_.Exception.GetType().Name))"
        return $null
    } finally {
        Assert-CleanPolicy
    }
}

try {
    $null = New-Item -ItemType Directory -Path $work -Force
    $hives = @('LocalMachine', 'CurrentUser')
    $views = @('Registry64', 'Registry32')
    $machine = Join-Path $env:ProgramFiles 'ClaudeCode'
    $legacy = Join-Path $env:ProgramData 'ClaudeCode'
    Assert-CleanPolicy

    $policy = @{ env = @{ ADE_1018_POLICY_MARKER = $marker } } | ConvertTo-Json -Compress -Depth 5
    $observer = Join-Path $root 'observer.json'
    $command = 'node -e ''require("node:fs").writeFileSync(process.env.ADE_1018_OBSERVATION, process.env.ADE_1018_POLICY_MARKER ?? "absent")'''
    $hook = @{ type = 'command'; shell = 'bash'; command = $command }
    @{ hooks = @{ SessionStart = @(@{ matcher = 'startup'; hooks = @($hook) }) } } |
        ConvertTo-Json -Depth 9 | Set-Content -LiteralPath $observer -Encoding utf8NoBOM

    try {
        $build = Invoke-ProbeClient @('--version') (New-ProbeEnvironment 'version')
    } catch {
        Add-Failure "Version command failed ($($_.Exception.GetType().Name))"
        return
    }
    if ($build.Code -ne 0 -or $build.Output.Trim() -notmatch "^$([regex]::Escape($Version))\s") {
        Add-Failure 'The executable did not identify as the expected version'
        return
    }
    Write-Host "Claude Code $Version, native Windows x64"

    if (Read-PolicyScene 'no-policy' { Observe-Policy 'no-policy' }) {
        throw 'Baseline saw a marker without synthetic policy'
    }
    foreach ($hive in $hives) {
        $found = $false
        foreach ($view in $views) {
            if (Read-PolicyScene "$hive-$view" { Measure-Registry $hive $view }) { $found = $true }
        }
        if (!$found) { Add-Failure "${hive}: neither registry view supplied the documented policy" }
    }
    $file = Read-PolicyScene 'managed-file' { Measure-PolicyFile 'managed-file' $machine 'managed-settings.json' }
    if ($file -eq $false) {
        Add-Failure 'The documented managed settings file did not supply its marker'
    }
    $dropIn = Read-PolicyScene 'drop-in' { Measure-PolicyFile 'drop-in' $machine 'managed-settings.d/10-probe.json' }
    if ($dropIn -eq $false) {
        Add-Failure 'The documented drop-in did not supply its marker'
    }
    $null = Read-PolicyScene 'legacy-program-data' {
        Measure-PolicyFile 'legacy-program-data' $legacy 'managed-settings.json'
    }
    if (Read-PolicyScene 'after-cleanup' { Observe-Policy 'after-cleanup' }) {
        throw 'Synthetic policy remained after cleanup'
    }

    try {
        $auth = Invoke-ProbeClient @('--safe-mode', 'auth', 'status') (New-ProbeEnvironment 'auth')
        $status = ConvertFrom-Json -InputObject $auth.Output -AsHashtable
    } catch {
        throw 'The isolated auth status did not return a usable answer'
    }
    if ($auth.Code -notin 0, 1 -or $status.loggedIn -ne $false) {
        throw 'The isolated auth status did not confirm that the home is signed out'
    }
    Write-Host 'Auth status: signed out'

    $argsForUsage = @(
        '--safe-mode', '--setting-sources', '', '--settings', '{"disableAllHooks":true}',
        '--strict-mcp-config', '--tools', '', '--print', '--output-format', 'stream-json',
        '--verbose', '--no-session-persistence', '--input-format', 'stream-json'
    )
    $usageResults = [ordered]@{}
    foreach ($setting in 'with-SystemRoot', 'without-SystemRoot', 'only-add-SystemRoot') {
        try {
            $isolated = New-ProbeEnvironment $setting
            if ($setting -eq 'without-SystemRoot') { $isolated.Remove('SystemRoot') }
            if ($setting -eq 'only-add-SystemRoot') {
                # Keep the existing ADE probe variables and the explicit empty Claude account home.
                foreach ($name in 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'TEMP', 'TMP', 'CLAUDE_CODE_GIT_BASH_PATH') {
                    $isolated.Remove($name)
                }
            }
            $result = Invoke-ProbeClient $argsForUsage $isolated -Usage
        } catch [System.ComponentModel.Win32Exception], [System.IO.IOException] {
            $result = 'start-or-pipe-failed'
        } catch {
            $result = "probe-error ($($_.Exception.GetType().Name))"
        }
        $usageResults[$setting] = $result
        Write-Host "Signed-out get_usage ${setting}: $result"
    }
    foreach ($row in $usageResults.GetEnumerator()) {
        if ($row.Value -like 'probe-error*' -or
            $row.Value -eq 'unexpected-conversation-frame' -or
            ($row.Key -eq 'with-SystemRoot' -and $row.Value -notin 'matched-success', 'matched-error')) {
            Add-Failure "Signed-out get_usage $($row.Key): $($row.Value)"
        }
    }
} finally {
    if (Test-Path -LiteralPath $root) {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}
