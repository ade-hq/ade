#requires -Version 7.4
# ADE-1206 proof, branch real/ade-1206-window-drop-x11 only. Hosted runners only: it refuses
# without CI.
#
#   pwsh windows.ps1 -Desktop <ade-desktop.exe with the e2e feature> -Core <ade-core.exe>
#
# Drags a real file on the runner's desktop from a WinForms window that calls DoDragDrop, with the
# pointer moved by SendInput, first onto the control's own WinForms drop target (arm A: this
# runner carries a real OLE drop), then onto the adehq window with the product's shell (arm P).
# After the drop it clicks at the point it let go at. page.js compares the point the shell gave
# the page for the drop with the point of that click, and the cell of its grid under each. No
# agent runs and no file is read.
# Arm S does the same after asking Windows for the next display scale above the recommended one
# (SPI_SETLOGICALDPIOVERRIDE). The page's ratio in its line says whether the runner took it: with
# a ratio of 1 the arm says "scale=unsupported" and proves nothing more than arm P.
# One "ARM windows ..." line per arm.
#
# The modes `source` and `target` are the two helper windows; the driver starts them from this
# same file, since DoDragDrop holds its own process until the drop.
[CmdletBinding()]
param(
    [ValidateSet('driver', 'source', 'target')] [string] $Mode = 'driver',
    [string] $Desktop,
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

# Real pixels in this process whatever the display scale becomes: -4 is per-monitor aware, v2.
# Without it Windows converts the coordinates of arm S, and a press misses its window.
Add-Type -Namespace Ade -Name Dpi -MemberDefinition @'
[DllImport("user32.dll", SetLastError = true)]
public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
'@
$realPixels = [Ade.Dpi]::SetProcessDpiAwarenessContext([IntPtr]::new(-4))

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
foreach ($program in $Desktop, $Core) {
    if (-not $program -or -not (Test-Path -LiteralPath $program)) {
        Write-Error 'Usage: windows.ps1 -Desktop <exe> -Core <exe>'
        exit 2
    }
}
$Desktop = (Resolve-Path -LiteralPath $Desktop).Path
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
[DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out RECT rect);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
[StructLayout(LayoutKind.Sequential)]
public struct POINT { public int X; public int Y; }
[DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT point);
// SPI_SETLOGICALDPIOVERRIDE is 0x009F: the display scale, in steps from the recommended one.
[DllImport("user32.dll")] public static extern bool SystemParametersInfo(uint action, int step, IntPtr unused, uint flags);
// MOVE | ABSOLUTE is 0x8001, LEFTDOWN 0x0002, LEFTUP 0x0004.
public static uint Mouse(int x, int y, uint flags) {
    var input = new INPUT { type = 0 };
    input.mi.dx = (int)Math.Round(x * 65535.0 / (GetSystemMetrics(0) - 1));
    input.mi.dy = (int)Math.Round(y * 65535.0 / (GetSystemMetrics(1) - 1));
    input.mi.dwFlags = flags;
    return SendInput(1, new[] { input }, Marshal.SizeOf(typeof(INPUT)));
}
'@
Say "driver real-pixels=$realPixels"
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
    $line = Read-Log $log | Where-Object { $_.Contains('drop-position verdict ') } | Select-Object -First 1
    if (-not $line) {
        Say "ARM windows $arm position=unknown"
        return 'unknown'
    }
    $ratio = Get-Field $line 'ratio'
    if ($arm -eq 'S' -and $ratio -eq '1') {
        Say "ARM windows S scale=unsupported ratio=1 $($line.Substring($line.IndexOf('position=')))"
        return 'unsupported'
    }
    Say "ARM windows $arm $($line.Substring($line.IndexOf('position=')))"
    return (Get-Field $line 'position')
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
        Say 'ARM windows P adehq=not-started reason=no-test-core'
        exit 1
    }

    foreach ($arm in 'P', 'S') {
        Say "--- arm ${arm}: the adehq window"
        if ($arm -eq 'S') {
            $scaled = [Ade.Pointer]::SystemParametersInfo(0x009F, 1, [IntPtr]::Zero, 1)
            Start-Sleep -Seconds 3
            Say "display scale one step up: asked=$scaled screen=$([Ade.Pointer]::GetSystemMetrics(0))x$([Ade.Pointer]::GetSystemMetrics(1))"
        }
        $notes = Join-Path $out "notes-$arm"
        $null = New-Item -ItemType Directory -Force -Path (Join-Path $notes 'lan')
        $env:ADE_E2E_ROOT = $root
        $env:ADE_E2E_INSTANCE = $suffix
        $env:ADE_E2E_OUT = $notes
        $env:ADE_E2E_SCRIPT = Join-Path $PSScriptRoot 'page.js'
        $window = Start-Logged "adehq-$arm" $Desktop @()
        if (-not (Wait-Line $window.Log 'drop-position ready' 120)) {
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
        $presses = @(Read-Log $source.Log | Where-Object { $_ -eq 'SOURCE mouse-down' }).Count
        Invoke-Drag ($sourceX + 90) ($sourceY + 90) $toX $toY "adehq-$arm"
        $begun = @(Read-Log $source.Log | Where-Object { $_ -eq 'SOURCE mouse-down' }).Count -gt $presses
        Say "drag begun=$begun"
        Start-Sleep -Seconds 1
        # A click where the file was let go: the web view's own word for that point. Twice, since
        # the first click on a window that is not the active one may only bring it forward.
        foreach ($press in 1, 2) {
            $null = [Ade.Pointer]::Mouse($toX, $toY, 0x8001)
            Start-Sleep -Milliseconds 200
            $null = [Ade.Pointer]::Mouse($toX, $toY, 0x8003)
            Start-Sleep -Milliseconds 100
            $null = [Ade.Pointer]::Mouse($toX, $toY, 0x8005)
            Start-Sleep -Milliseconds 700
        }
        Set-Content -LiteralPath (Join-Path $notes 'lan/drop-done.tmp') -Value 'driver'
        Move-Item -LiteralPath (Join-Path $notes 'lan/drop-done.tmp') (Join-Path $notes 'lan/drop-done')
        $null = $window.Process.WaitForExit(30000)
        Stop-Process -Id $window.Process.Id -Force -ErrorAction SilentlyContinue
        Read-Log $window.Log | Where-Object { $_.StartsWith('ADE_E2E ') } | ForEach-Object { Say $_ }
        $position = Write-Verdict $arm $window.Log
        # Arm S may say that the runner has no second scale. Once it took one, only a match passes.
        if ($position -ne 'match' -and -not ($arm -eq 'S' -and $position -eq 'unsupported')) { $status = 1 }
    }
    Read-Log $source.Log | ForEach-Object { Say $_ }
} finally {
    # The recommended display scale again.
    $null = [Ade.Pointer]::SystemParametersInfo(0x009F, 0, [IntPtr]::Zero, 1)
    foreach ($process in $started) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    }
}
exit $status
