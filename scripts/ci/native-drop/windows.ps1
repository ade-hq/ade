#requires -Version 7.4
# ADE-1206 probe, branch real/ade-1206-native-drop only. Hosted runners only: it refuses without CI.
#
#   pwsh windows.ps1 -DesktopB <ade-desktop.exe, current setting> `
#                    -DesktopC <ade-desktop.exe, dragDropEnabled false> -Core <ade-core.exe>
#
# Drags a real file on the runner's desktop from a WinForms window that calls DoDragDrop, with the
# pointer moved by SendInput, and reports what arrives:
#   A  on the control's own WinForms drop target: shows that this runner carries a real OLE drop;
#   B  on the adehq window built with the current setting;
#   C  on the adehq window built with dragDropEnabled false;
#   D  the page's own synthetic drop, dispatched by page.js after B and after C.
# One "ARM windows ..." line per arm. The log names the fixture by file name, size and hash only.
#
# The modes `source` and `target` are the two helper windows; the driver starts them from this
# same file, since DoDragDrop holds its own process until the drop.
[CmdletBinding()]
param(
    [ValidateSet('driver', 'source', 'target')] [string] $Mode = 'driver',
    [string] $DesktopB,
    [string] $DesktopC,
    [string] $Core,
    [string] $Fixture,
    [int] $X = 0,
    [int] $Y = 0
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

function Say([string] $line) {
    [Console]::Out.WriteLine($line)
    [Console]::Out.Flush()
}

if ($Mode -ne 'driver') {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $form = [Windows.Forms.Form]::new()
    $form.FormBorderStyle = 'None'
    $form.StartPosition = 'Manual'
    $form.Location = [Drawing.Point]::new($X, $Y)
    $form.Size = [Drawing.Size]::new(180, 180)
    $form.TopMost = $true
    $form.ShowInTaskbar = $false
    if ($Mode -eq 'source') {
        $form.BackColor = [Drawing.Color]::SteelBlue
        $form.Add_MouseDown({
                Say 'SOURCE mouse-down'
                $data = [Windows.Forms.DataObject]::new(
                    [Windows.Forms.DataFormats]::FileDrop, [string[]]@($Fixture))
                $effect = $form.DoDragDrop($data, [Windows.Forms.DragDropEffects]::Copy)
                Say "SOURCE drag-end effect=$effect"
            })
    } else {
        $form.BackColor = [Drawing.Color]::SeaGreen
        $form.AllowDrop = $true
        $form.Add_DragEnter({
                param($unused, $drag)
                Say 'CONTROL entered'
                $drag.Effect = [Windows.Forms.DragDropEffects]::Copy
            })
        $form.Add_DragDrop({
                param($unused, $drag)
                $files = @($drag.Data.GetData([Windows.Forms.DataFormats]::FileDrop) | Where-Object { $_ })
                foreach ($file in $files) {
                    $bytes = [IO.File]::ReadAllBytes($file)
                    $hash = [Convert]::ToHexString(
                        [Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
                    Say "CONTROL drop name=$([IO.Path]::GetFileName($file)) size=$($bytes.Length) sha256=$hash"
                }
                if (-not $files) { Say 'CONTROL drop without a file' }
            })
    }
    $form.Add_Shown({ Say "READY $Mode" })
    [Windows.Forms.Application]::Run($form)
    exit 0
}

if (-not $env:CI) {
    Write-Error 'This probe runs on hosted runners only'
    exit 2
}
foreach ($program in $DesktopB, $DesktopC, $Core) {
    if (-not $program -or -not (Test-Path -LiteralPath $program)) {
        Write-Error 'Usage: windows.ps1 -DesktopB <exe> -DesktopC <exe> -Core <exe>'
        exit 2
    }
}
$DesktopB = (Resolve-Path -LiteralPath $DesktopB).Path
$DesktopC = (Resolve-Path -LiteralPath $DesktopC).Path
$Core = (Resolve-Path -LiteralPath $Core).Path

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace Ade -Name Pointer -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)]
public struct MOUSEINPUT { public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
[StructLayout(LayoutKind.Sequential)]
public struct INPUT { public uint type; public MOUSEINPUT mi; }
[StructLayout(LayoutKind.Sequential)]
public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
[DllImport("user32.dll", SetLastError = true)]
public static extern uint SendInput(uint count, INPUT[] inputs, int size);
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out RECT rect);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
[StructLayout(LayoutKind.Sequential)]
public struct POINT { public int X; public int Y; }
[DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT point);
// MOVE | ABSOLUTE is 0x8001, LEFTDOWN 0x0002, LEFTUP 0x0004.
public static uint Mouse(int x, int y, uint flags) {
    var input = new INPUT { type = 0 };
    input.mi.dx = (int)Math.Round(x * 65535.0 / (GetSystemMetrics(0) - 1));
    input.mi.dy = (int)Math.Round(y * 65535.0 / (GetSystemMetrics(1) - 1));
    input.mi.dwFlags = flags;
    return SendInput(1, new[] { input }, Marshal.SizeOf(typeof(INPUT)));
}
'@
$null = [Ade.Pointer]::SetProcessDPIAware()
$screenWidth = [Ade.Pointer]::GetSystemMetrics(0)
$screenHeight = [Ade.Pointer]::GetSystemMetrics(1)
Say "screen ${screenWidth}x${screenHeight}"

$out = Join-Path (Get-Location) 'artifacts/native-drop'
$null = New-Item -ItemType Directory -Force -Path $out
$work = Join-Path ($env:RUNNER_TEMP ?? [IO.Path]::GetTempPath()) "ade-drop-$PID"
$null = New-Item -ItemType Directory -Force -Path $work
$started = [Collections.Generic.List[Diagnostics.Process]]::new()
$status = 0

function Shot([string] $name) {
    try {
        $bitmap = [Drawing.Bitmap]::new($screenWidth, $screenHeight)
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        $graphics.CopyFromScreen(0, 0, 0, 0, $bitmap.Size)
        $bitmap.Save((Join-Path $out "$name.png"), [Drawing.Imaging.ImageFormat]::Png)
        $graphics.Dispose()
        $bitmap.Dispose()
    } catch {
        Say "no picture ${name}: $($_.Exception.Message)"
    }
}
function Read-Log([string] $log) {
    if (Test-Path -LiteralPath $log) {
        # The writer still holds the file.
        $stream = [IO.File]::Open($log, 'Open', 'Read', 'ReadWrite')
        try { return @([IO.StreamReader]::new($stream).ReadToEnd() -split "`r?`n") } finally { $stream.Dispose() }
    }
    return @()
}
function Wait-Line([string] $log, [string] $wanted, [int] $seconds) {
    $end = [DateTime]::UtcNow.AddSeconds($seconds)
    while ([DateTime]::UtcNow -lt $end) {
        if (@(Read-Log $log | Where-Object { $_.Contains($wanted) }).Count) { return $true }
        Start-Sleep -Milliseconds 100
    }
    return $false
}
function Start-Logged([string] $name, [string] $program, [string[]] $arguments) {
    $log = Join-Path $out "$name.log"
    $options = @{
        FilePath               = $program
        RedirectStandardOutput = $log
        RedirectStandardError  = Join-Path $out "$name.err.log"
        PassThru               = $true
    }
    if ($arguments.Count) { $options.ArgumentList = $arguments }
    $process = Start-Process @options
    $started.Add($process)
    return [pscustomobject]@{ Process = $process; Log = $log }
}
function Start-Helper([string] $mode, [int] $x, [int] $y) {
    $arguments = @('-NoProfile', '-STA', '-File', $PSCommandPath, '-Mode', $mode, '-X', $x, '-Y', $y)
    if ($mode -eq 'source') { $arguments += @('-Fixture', $fixture) }
    return Start-Logged $mode (Get-Process -Id $PID).Path $arguments
}
# Press on the source, move as a hand does, and let go on the target.
function Invoke-Drag([int] $fromX, [int] $fromY, [int] $toX, [int] $toY, [string] $name) {
    $null = [Ade.Pointer]::Mouse($fromX, $fromY, 0x8001)
    Start-Sleep -Milliseconds 300
    $sent = [Ade.Pointer]::Mouse($fromX, $fromY, 0x8003)
    Start-Sleep -Milliseconds 300
    foreach ($step in 1..25) {
        $null = [Ade.Pointer]::Mouse(
            $fromX + ($toX - $fromX) * $step / 25, $fromY + ($toY - $fromY) * $step / 25, 0x8001)
        Start-Sleep -Milliseconds 40
    }
    foreach ($by in 4, -4, 2, 0) {
        $null = [Ade.Pointer]::Mouse($toX + $by, $toY + $by, 0x8001)
        Start-Sleep -Milliseconds 120
    }
    Start-Sleep -Milliseconds 500
    $point = [Ade.Pointer+POINT]::new()
    $null = [Ade.Pointer]::GetCursorPos([ref] $point)
    Say "pointer sent=$sent at=$($point.X),$($point.Y) wanted=$toX,$toY"
    Shot "$name-held"
    $null = [Ade.Pointer]::Mouse($toX, $toY, 0x8005)
    Start-Sleep -Milliseconds 500
    Shot "$name-after"
}
function Get-Field([string] $line, [string] $key) {
    if ($line -match " $key=(\S+)") { return $Matches[1] }
    return $null
}
function Write-Verdict([string] $arm, [string] $log) {
    $lines = @(Read-Log $log)
    $over = [Array]::FindIndex([string[]]$lines, [Predicate[string]] { param($line) $line.Contains('drop-probe native-phase-over') })
    $before = if ($over -lt 0) { $lines } else { @($lines | Select-Object -First $over) }
    $after = if ($over -lt 0) { @() } else { @($lines | Select-Object -Skip $over) }
    $native = 'no'; $dom = 'no'; $identity = 'none'; $trusted = 'n/a'
    $nativeDrop = $before | Where-Object { $_.Contains('ADE_E2E native-drop kind=drop') } | Select-Object -First 1
    if ($nativeDrop) {
        $native = 'yes'
        $hex = Get-Field $nativeDrop 'hex'
        $same = $false
        if ($hex -match '^[0-9a-f]+$') {
            $got = [Convert]::ToHexString(
                [Security.Cryptography.SHA256]::HashData([Convert]::FromHexString($hex))).ToLowerInvariant()
            $same = $got -eq $hash -and (Get-Field $nativeDrop 'name') -eq $name -and
                (Get-Field $nativeDrop 'size') -eq "$size"
        }
        $identity = if ($same) { 'match' } else { 'differs' }
    }
    $domDrop = $before | Where-Object { $_.Contains('drop-probe dom phase=native kind=drop ') } | Select-Object -First 1
    if ($domDrop) {
        $trusted = Get-Field $domDrop 'trusted'
        if ((Get-Field $domDrop 'files') -eq '0') { $dom = 'empty' } else {
            $dom = 'yes'
            $same = (Get-Field $domDrop 'name') -eq $name -and (Get-Field $domDrop 'size') -eq "$size" -and
                (Get-Field $domDrop 'sha256') -eq $hash
            $identity = if ($same -and $identity -ne 'differs') { 'match' } else { 'differs' }
        }
    }
    Say "ARM windows $arm native=$native dom=$dom identity=$identity trusted=$trusted"
    $synthetic = $after | Where-Object { $_.Contains('drop-probe dom phase=synthetic kind=drop ') } | Select-Object -First 1
    $late = if (@($after | Where-Object { $_.Contains('ADE_E2E native-drop') }).Count) { 'yes' } else { 'no' }
    $seen = if ($synthetic) { 'yes' } else { 'no' }
    $mark = if ($synthetic) { Get-Field $synthetic 'trusted' } else { 'n/a' }
    Say "ARM windows D(after $arm) synthetic native=$late dom=$seen trusted=$mark"
}

try {
    # The fixture: a 1x1 PNG from fixed bytes, made here and never committed.
    $bytes = [Convert]::FromBase64String(
        'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==')
    $fixture = Join-Path $work 'ade-1206-drop.png'
    [IO.File]::WriteAllBytes($fixture, $bytes)
    $name = [IO.Path]::GetFileName($fixture)
    $size = $bytes.Length
    $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
    Say "FIXTURE name=$name size=$size sha256=$hash"

    $sourceX = $screenWidth - 200
    $sourceY = 20
    $source = Start-Helper 'source' $sourceX $sourceY
    if (-not (Wait-Line $source.Log 'READY source' 30)) {
        Read-Log $source.Log | ForEach-Object { Say $_ }
        Read-Log (Join-Path $out 'source.err.log') | ForEach-Object { Say $_ }
        Say 'ARM windows A control=failed reason=no-drag-source'
        exit 1
    }

    Say '--- arm A: the control target'
    $control = Start-Helper 'target' $sourceX 260
    $null = Wait-Line $control.Log 'READY target' 30
    Start-Sleep -Milliseconds 500
    Invoke-Drag ($sourceX + 90) ($sourceY + 90) ($sourceX + 90) 350 'control'
    $null = Wait-Line $control.Log 'CONTROL drop' 10
    Read-Log $source.Log | ForEach-Object { Say $_ }
    Read-Log $control.Log | ForEach-Object { Say $_ }
    Stop-Process -Id $control.Process.Id -Force -ErrorAction SilentlyContinue
    if (@(Read-Log $control.Log) -notcontains "CONTROL drop name=$name size=$size sha256=$hash") {
        Say 'ARM windows A control=failed'
        Say 'The control received no drop: nothing is concluded about adehq on this system'
        exit 1
    }
    Say 'ARM windows A control=received identity=match'

    # A test core of its own, as scripts/desktop-e2e.sh starts one.
    $root = Join-Path $work 'root'
    $projects = Join-Path $work 'project'
    $null = New-Item -ItemType Directory -Force -Path (Join-Path $root 'config'), $projects
    Set-Content -LiteralPath (Join-Path $root 'config/config.toml') -Encoding utf8NoBOM -Value @(
        'config_version = 1'
        "projects_root = '$projects'"
        'relay_url = "http://127.0.0.1:47399"'
        'app_url = "http://127.0.0.1:47398"'
    )
    $suffix = "drop$PID"
    $port = Join-Path $root 'port.json'
    $service = Start-Logged 'core' $Core @(
        '--service', '--test-loopback', $port, '--test-origin', 'http://127.0.0.1',
        '--test-root', $root, '--test-instance', $suffix)
    $end = [DateTime]::UtcNow.AddSeconds(30)
    while ([DateTime]::UtcNow -lt $end -and -not (Test-Path -LiteralPath $port)) {
        Start-Sleep -Milliseconds 100
    }
    if (-not (Test-Path -LiteralPath $port)) {
        Read-Log $service.Log | Select-Object -Last 40 | ForEach-Object { Say $_ }
        Read-Log (Join-Path $out 'core.err.log') | Select-Object -Last 40 | ForEach-Object { Say $_ }
        Say 'ARM windows B adehq=not-started reason=no-test-core'
        exit 1
    }

    foreach ($each in @(@('B', $DesktopB), @('C', $DesktopC))) {
        $arm, $program = $each
        Say "--- arm ${arm}: the adehq window"
        $notes = Join-Path $out "notes-$arm"
        $null = New-Item -ItemType Directory -Force -Path (Join-Path $notes 'lan')
        $env:ADE_E2E_ROOT = $root
        $env:ADE_E2E_INSTANCE = $suffix
        $env:ADE_E2E_OUT = $notes
        $env:ADE_E2E_SCRIPT = Join-Path $PSScriptRoot 'page.js'
        $window = Start-Logged "adehq-$arm" $program @()
        if (-not (Wait-Line $window.Log 'drop-probe ready' 120)) {
            Read-Log $window.Log | Select-Object -Last 40 | ForEach-Object { Say $_ }
            Read-Log (Join-Path $out "adehq-$arm.err.log") | Select-Object -Last 40 | ForEach-Object { Say $_ }
            Say "ARM windows $arm adehq=not-started reason=page-not-ready"
            Shot "adehq-$arm-not-ready"
            Stop-Process -Id $window.Process.Id -Force -ErrorAction SilentlyContinue
            $status = 1
            continue
        }
        Start-Sleep -Seconds 1
        $window.Process.Refresh()
        $handle = $window.Process.MainWindowHandle
        if ($handle -eq [IntPtr]::Zero) {
            Say "ARM windows $arm adehq=not-started reason=no-window-on-screen"
            Stop-Process -Id $window.Process.Id -Force -ErrorAction SilentlyContinue
            $status = 1
            continue
        }
        # Left of the helper windows, whatever the runner's screen is. 0x0014: no z-order, no activation.
        $null = [Ade.Pointer]::SetWindowPos($handle, [IntPtr]::Zero, 0, 0, 800, 600, 0x0014)
        Start-Sleep -Seconds 1
        $rect = [Ade.Pointer+RECT]::new()
        $null = [Ade.Pointer]::GetWindowRect($handle, [ref] $rect)
        Say "adehq window: $($rect.Left),$($rect.Top) $($rect.Right - $rect.Left)x$($rect.Bottom - $rect.Top)"
        $toX = [Math]::Min([int](($rect.Left + $rect.Right) / 2), $sourceX - 120)
        $toY = [Math]::Min([int](($rect.Top + $rect.Bottom) / 2), $screenHeight - 100)
        Invoke-Drag ($sourceX + 90) ($sourceY + 90) $toX $toY "adehq-$arm"
        Start-Sleep -Seconds 3
        Set-Content -LiteralPath (Join-Path $notes 'lan/drop-done.tmp') -Value 'driver'
        Move-Item -LiteralPath (Join-Path $notes 'lan/drop-done.tmp') (Join-Path $notes 'lan/drop-done')
        $null = $window.Process.WaitForExit(30000)
        Stop-Process -Id $window.Process.Id -Force -ErrorAction SilentlyContinue
        $lines = @(Read-Log $window.Log)
        $lines | Where-Object { $_.StartsWith('ADE_E2E ') -and -not $_.Contains('native-drop kind=over') } |
            ForEach-Object { Say $_ }
        Say "over lines: $(@($lines | Where-Object { $_.Contains('native-drop kind=over') }).Count)"
        if ($lines -notcontains 'ADE_E2E finished failures=0') {
            Read-Log (Join-Path $out "adehq-$arm.err.log") | Select-Object -Last 20 | ForEach-Object { Say $_ }
            Say "ARM windows $arm adehq=unfinished"
            $status = 1
            continue
        }
        Write-Verdict $arm $window.Log
    }
    Read-Log $source.Log | ForEach-Object { Say $_ }
} finally {
    foreach ($process in $started) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    }
}
exit $status
