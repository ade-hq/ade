#requires -Version 7.4
# ADE-77 (UI-4): times the start of the ADE window on a GitHub-hosted Windows machine, for
# ui-speed.yml. It starts the built window several times with `ADE_SMOKE_TEST=1`, so the window
# prints `ADE_UI_READY` once its interface is ready and quits, and takes each time here, from
# starting the process to the moment that line arrives: a time read off a log line is the time
# the line was read, not written. No `--enable-logging`: that opens a console, which takes the
# focus. The first start of a series is the cold one; the core it starts stays for the others.
#
#   pwsh scripts/ci/windows/ui-speed-start.ps1 -Program <ade-desktop.exe> -Name <label> [-Starts 5]
#   pwsh scripts/ci/windows/ui-speed-start.ps1 -Program <ade-desktop.exe> -Name warm-up -Warm
#
# -Warm makes one start that is not counted and writes nothing: ui-speed.yml runs it once before
# all the series, so no series pays for the machine's first start of WebView2 and every cold start
# opens a data folder that exists. Each series still begins without a core.
#
# It prints one line per start and the summary, writes <Out>/window-<label>.json and adds the
# summary to the job's summary. A start that does not reach the mark within its limit counts as
# failed; the script then ends with exit code 1, after all the starts. It measures only and
# judges no number.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Program,
    [Parameter(Mandatory)] [string] $Name,
    [int] $Starts = 5,
    # The limit of one start, in seconds.
    [int] $Seconds = 90,
    [string] $Out = 'out',
    [switch] $Warm
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$path = (Resolve-Path -LiteralPath $Program).Path
$folder = Split-Path -Parent $path
$null = New-Item -ItemType Directory -Force -Path $Out

# The cores this build started: a series begins without one, so its first start is cold.
function Stop-Core {
    Get-Process ade-core -ErrorAction Ignore |
        Where-Object { $_.Path -and $_.Path.StartsWith($folder, [StringComparison]::OrdinalIgnoreCase) } |
        Stop-Process -Force -ErrorAction Ignore
    Start-Sleep -Seconds 1
}

# One start: the milliseconds to `ADE_UI_READY`, or $null with the reason.
function Measure-Start {
    $info = [Diagnostics.ProcessStartInfo]::new($path)
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.WorkingDirectory = $env:TEMP
    $info.Environment['ADE_SMOKE_TEST'] = '1'
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $info
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $null = $process.Start()
    $errors = $process.StandardError.ReadToEndAsync()
    $ready = $null
    $why = "no ADE_UI_READY within $Seconds s"
    try {
        while ($true) {
            $left = [int][Math]::Max(1, $Seconds * 1000 - $clock.ElapsedMilliseconds)
            $line = $process.StandardOutput.ReadLineAsync()
            if (-not $line.Wait($left)) { break }
            if ($null -eq $line.Result) {
                $why = 'the window ended without ADE_UI_READY'
                break
            }
            if ($line.Result -eq 'ADE_UI_READY') {
                $ready = $clock.Elapsed.TotalMilliseconds
                break
            }
        }
        # The window quits by itself after the mark; one that hangs is stopped.
        if (-not $process.WaitForExit(15000)) { $process.Kill($true) }
    }
    finally {
        if (-not $process.HasExited) { $process.Kill($true) }
    }
    if ($null -eq $ready) {
        $tail = ($errors.IsCompleted ? $errors.Result : '') -split "`r?`n" |
            Where-Object { $_ } | Select-Object -Last 5
        return [pscustomobject]@{ Ms = $null; Why = (@($why) + $tail) -join ' | ' }
    }
    [pscustomobject]@{ Ms = [Math]::Round($ready); Why = '' }
}

if ($Warm) {
    Stop-Core
    $result = Measure-Start
    Stop-Core
    if ($null -eq $result.Ms) {
        Write-Host ('{0} start (not counted): FAIL {1}' -f $Name, $result.Why)
        exit 1
    }
    Write-Host ('{0} start (not counted): {1} ms' -f $Name, $result.Ms)
    exit 0
}

Stop-Core
$times = [Collections.Generic.List[double]]::new()
$cold = $null
$failed = 0
for ($start = 1; $start -le $Starts; $start++) {
    $result = Measure-Start
    $kind = $start -eq 1 ? 'cold' : 'warm'
    if ($null -eq $result.Ms) {
        $failed++
        Write-Host ('{0} start {1} ({2}): FAIL {3}' -f $Name, $start, $kind, $result.Why)
    }
    else {
        $times.Add($result.Ms)
        if ($start -eq 1) { $cold = $result.Ms }
        Write-Host ('{0} start {1} ({2}): {3} ms' -f $Name, $start, $kind, $result.Ms)
    }
    Start-Sleep -Seconds 2
}
Stop-Core

# The first start apart as the cold one; the median of the others. Not `$warm`: names are not
# case sensitive, and `$Warm` is the switch parameter, which cannot hold a list.
$others = @($times | Select-Object -Skip ($null -eq $cold ? 0 : 1) | Sort-Object)
$middle = [Math]::Floor($others.Count / 2)
$median = !$others.Count ? $null : $others.Count % 2 ? $others[$middle] : ($others[$middle - 1] + $others[$middle]) / 2
$summary = [ordered]@{
    build = $Name
    program = Split-Path -Leaf $path
    starts = $Starts
    failed = $failed
    times = @($times)
    cold = $cold
    warmMedian = $median
}
$summary | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Out "window-$Name.json") -Encoding utf8
$line = "{0}: every start {1} ms; cold {2} ms; median of the others {3} ms; failed {4}" -f `
    $Name, ($times -join ', '), $cold, $median, $failed
Write-Host $line
if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "- Window start, $line" }
if ($failed) { exit 1 }
