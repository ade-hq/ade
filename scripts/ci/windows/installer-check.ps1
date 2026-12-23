#requires -Version 7.4
# Builds the Windows installer and takes it through its life on a GitHub-hosted machine
# (platform.md 9.4): install, start, an update over the running core, a core that does not stop, a
# program in use during the copy, a move to another folder, removal, also without a core that runs.
# Every step has a time limit and prints one line, `ok` or `FAIL`.
#
#   pwsh scripts/ci/windows/installer-check.ps1                 builds first (needs what
#                                                               scripts/bundle-windows.ps1 needs)
#   pwsh scripts/ci/windows/installer-check.ps1 -Setup <exe>    checks an installer already built
#
# It runs twice. First as an account made here: without administrator rights, with a space and
# Cyrillic letters in its name and so in its profile folder; the core is started by itself. Then as
# the runner's own account, an administrator, with the window. A failure in one run does not skip
# the other. The script installs, removes and deletes ADE's data, so it refuses any other machine.
[CmdletBinding()]
param(
    [string] $Setup,
    # Internal: the run as the made account, and the file its lines go to.
    [string] $Log
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

[Console]::OutputEncoding = [Text.Encoding]::UTF8
$script:Limit = [DateTime]::MaxValue

function Say([string] $line) {
    if ($Log) { Add-Content -LiteralPath $Log -Value $line -Encoding utf8 } else { Write-Host $line }
}

# Milliseconds until the step's limit.
function Get-Left {
    $left = ($script:Limit - [DateTime]::UtcNow).TotalMilliseconds
    [int][Math]::Clamp($left, 1.0, 1e9)
}

# A block sees the variables of the functions it is called through, so a body must not use this
# one's names: `name`, `seconds`, `body`, `clock`, `note`.
function Step([string] $name, [int] $seconds, [scriptblock] $body) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $script:Limit = [DateTime]::UtcNow.AddSeconds($seconds)
    try {
        $note = & $body
        Say ('ok   {0} ({1:N0} s){2}' -f $name, $clock.Elapsed.TotalSeconds, ($note ? ": $($note -join '; ')" : ''))
    }
    catch {
        Say ('FAIL {0} ({1:N0} of {2} s): {3}' -f $name, $clock.Elapsed.TotalSeconds, $seconds, $_.Exception.Message)
        throw
    }
}

# Waits for a true answer until the step's limit; the last error or `$what` says what was missing.
function Wait-For([string] $what, [scriptblock] $probe) {
    $why = ''
    while ($true) {
        try {
            $answer = & $probe
            if ($answer) { return $answer }
        }
        catch { $why = " ($($_.Exception.Message))" }
        if ([DateTime]::UtcNow -ge $script:Limit) { throw "$what$why" }
        Start-Sleep -Milliseconds 250
    }
}

function Assert([bool] $holds, [string] $otherwise) { if (-not $holds) { throw $otherwise } }

# The arguments go as one string, because NSIS reads /D= to the end of the line, without quotes.
function Invoke-Bounded([string] $program, [string] $arguments, [switch] $Capture) {
    $start = [Diagnostics.ProcessStartInfo]::new($program, $arguments)
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $Capture
    $process = [Diagnostics.Process]::Start($start)
    $text = $Capture ? $process.StandardOutput.ReadToEndAsync() : $null
    if (-not $process.WaitForExit((Get-Left))) {
        $process.Kill($true)
        throw "$(Split-Path $program -Leaf) did not end in time"
    }
    [pscustomobject]@{ Code = $process.ExitCode; Text = $Capture ? $text.GetAwaiter().GetResult().Trim() : '' }
}

function Install([string] $folder) {
    $arguments = $folder ? "/S /D=$folder" : '/S'
    (Invoke-Bounded $Setup $arguments).Code
}

function Get-Running([string] $program) {
    $name = Split-Path $program -Leaf
    Get-CimInstance Win32_Process -Filter "Name='$name'" | Where-Object { $_.ExecutablePath -eq $program }
}

# With the handle open, the exit code can be read after the end: 0 for an ordered stop, 1 for a
# terminated core.
function Get-CoreProcess([string] $folder) {
    $core = Get-Running "$folder\ade-core.exe" | Where-Object { $_.CommandLine -match '--service' } | Select-Object -First 1
    if (-not $core) { return $null }
    $process = [Diagnostics.Process]::GetProcessById([int]$core.ProcessId)
    $null = $process.SafeHandle
    $process
}

function Read-Exactly([IO.Stream] $stream, [int] $count) {
    $buffer = [byte[]]::new($count)
    $read = $stream.ReadExactlyAsync($buffer, 0, $count).AsTask()
    if (-not $read.Wait([Math]::Min(10000, (Get-Left)))) { throw 'the core did not answer in time' }
    , $buffer
}

# One frame is a length (four bytes, the high one first), a type (0 is JSON) and the payload.
function Send-Frame([IO.Stream] $stream, [hashtable] $message) {
    $payload = [Text.Encoding]::UTF8.GetBytes(($message | ConvertTo-Json -Compress -Depth 5))
    $length = [BitConverter]::GetBytes([uint32]($payload.Length + 1))
    [Array]::Reverse($length)
    $stream.Write([byte[]]($length + [byte]0 + $payload))
}

function Read-Until([IO.Stream] $stream, [scriptblock] $wanted) {
    while ($true) {
        $head = Read-Exactly $stream 5
        $length = [byte[]]$head[0..3]
        [Array]::Reverse($length)
        $payload = Read-Exactly $stream ([BitConverter]::ToUInt32($length, 0) - 1)
        if ($head[4] -ne 0) { continue }
        $message = [Text.Encoding]::UTF8.GetString($payload) | ConvertFrom-Json -AsHashtable
        if ($message['t'] -eq 'bye') { throw "the core said bye: $($message['code'])" }
        if (& $wanted $message) { return $message }
    }
}

# `core.status` over the pipe the window and the `ade` command use (platform.md 2.4, core-ipc.md).
function Get-CoreStatus {
    $level = [Security.Principal.TokenImpersonationLevel]::Identification
    $pipe = [IO.Pipes.NamedPipeClientStream]::new(
        '.', "ade-core-$Sid", [IO.Pipes.PipeDirection]::InOut, [IO.Pipes.PipeOptions]::Asynchronous, $level)
    try {
        $pipe.Connect([Math]::Min(2000, (Get-Left)))
        $pipe.Write([byte[]](0x41, 0x44, 0x45, 0x01))
        Send-Frame $pipe @{
            t = 'hello'; protocol = @{ versions = @(1) }; features = @(); auth = @{ scheme = 'peer' }
            client = @{ name = 'ade-installer-check'; version = '0.1.0' }
        }
        $welcome = Read-Until $pipe { param($m) $m['t'] -eq 'welcome' }
        Send-Frame $pipe @{ t = 'req'; id = 1; op = 'core.status'; args = @{} }
        $answer = Read-Until $pipe { param($m) $m['t'] -eq 'res' -and $m['id'] -eq 1 }
        if (-not $answer['ok']) { throw "core.status answered $($answer['error']['code'])" }
        [pscustomobject]@{ State = $answer['result']['core']['state']; Build = $welcome['core']['build'] }
    }
    finally { $pipe.Dispose() }
}

# How the core is registered: by the task, or by the login entry when Windows refused the task.
function Get-Registration {
    $task = Get-ScheduledTask -TaskPath '\ADE\' -TaskName "Core-$Sid" -ErrorAction Ignore
    $entry = (Get-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -ErrorAction Ignore)?.GetValue('ADE Core')
    $triggers = @(if ($task) { $task.Triggers | Where-Object { $_ -and $_.Enabled } })
    [pscustomobject]@{
        Task     = [bool]$task
        Entry    = [bool]$entry
        AtLogin  = [bool]$entry -or ($triggers.Count -gt 0 -and $task.Settings.Enabled)
        Programs = @(
            if ($task) { $task.Actions[0].Execute.Trim('"') }
            if ($entry) { $entry -replace '^"([^"]+)".*$', '$1' }
        )
    }
}

function Assert-Registration([string] $folder, [bool] $atLogin) {
    $now = Get-Registration
    foreach ($program in $now.Programs) {
        Assert ($program -eq "$folder\ade-core.exe") "start at login names $program, not $folder\ade-core.exe"
    }
    Assert ($now.AtLogin -eq $atLogin) "start at login is $($now.AtLogin), not $atLogin"
    $now.Task ? 'through the task' : ($now.Entry ? 'the task was refused; through the login entry' : 'the task was refused')
}

function Get-Uninstall { Get-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\adehq' -ErrorAction Ignore }

function Get-Hashes([string] $folder) {
    (Get-ChildItem -LiteralPath $folder -File | Sort-Object Name |
        ForEach-Object { "$($_.Name) $((Get-FileHash -LiteralPath $_.FullName).Hash)" }) -join "`n"
}

function Assert-Programs([string] $folder) {
    $found = @(Get-ChildItem -LiteralPath $folder -Name -ErrorAction Ignore)
    foreach ($name in 'ade-desktop.exe', 'ade-core.exe', 'uninstall.exe') {
        Assert ($found -contains $name) "$name is not in $folder, which holds: $($found -join ', ')"
    }
}

# Starts what a person starts, and waits for the installed core to say it is ready.
function Start-Ade([string] $folder, [bool] $window) {
    if ($window) { Start-Process "$folder\ade-desktop.exe" -WorkingDirectory $env:TEMP }
    else { Start-Process "$folder\ade-core.exe" -ArgumentList '--service' -WorkingDirectory $env:TEMP -WindowStyle Hidden }
    $core = Wait-For "no core of $folder runs" { Get-CoreProcess $folder }
    $status = Wait-For 'the core is not ready' {
        $status = Get-CoreStatus
        if ($status.State -ne 'ready') { throw "its state is $($status.State)" }
        $status
    }
    $build = (Invoke-Bounded "$folder\ade-core.exe" '--version' -Capture).Text -replace '^ade-core ', ''
    Assert ($status.Build -eq $build) "a core of build $($status.Build) answered, not $build"
    if ($window) {
        $null = Wait-For 'the window did not appear' {
            Get-Process ade-desktop -ErrorAction Ignore | Where-Object { $_.MainWindowHandle -ne 0 }
        }
    }
    $core
}

# Makes a program of another build out of an installed one, by the commit it names.
function Set-OtherBuild([string] $program) {
    $before = (Invoke-Bounded $program '--version' -Capture).Text
    $commit = ($before -split '\+')[-1]
    $latin = [Text.Encoding]::Latin1
    $bytes = $latin.GetBytes($latin.GetString([IO.File]::ReadAllBytes($program)).Replace($commit, '0' * $commit.Length))
    # Windows lets go of a program a moment after its end.
    $null = Wait-For "$program could not be changed" { [IO.File]::WriteAllBytes($program, $bytes); $true }
    $after = (Invoke-Bounded $program '--version' -Capture).Text
    Assert ($after -match '^ade-core .*\+0+$' -and $after -ne $before) "the changed program names its build as '$after'"
    $after
}

# While a file is mapped, Windows lets others open it for writing but not cut it to nothing. So the
# installer finds the program free, and its copy fails, whatever the timing.
function Invoke-WithMapped([string] $file, [scriptblock] $action) {
    $read = [IO.MemoryMappedFiles.MemoryMappedFileAccess]::Read
    $stream = [IO.FileStream]::new($file, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    $map = $view = $null
    try {
        $map = [IO.MemoryMappedFiles.MemoryMappedFile]::CreateFromFile(
            $stream, [NullString]::Value, 0, $read, [IO.HandleInheritability]::None, $true)
        $view = $map.CreateViewAccessor(0, 0, $read)
        & $action
    }
    finally {
        if ($view) { $view.Dispose() }
        if ($map) { $map.Dispose() }
        $stream.Dispose()
    }
}

function Assert-Stopped([Diagnostics.Process] $core, [string] $folder) {
    Assert $core.HasExited 'the old core still runs'
    Assert ($core.ExitCode -eq 0) "the old core ended with exit code $($core.ExitCode): it was killed"
    Assert (-not (Get-Running "$folder\ade-desktop.exe")) 'the old window still runs'
}

function Remove-Ade([string] $folder, [string] $arguments) {
    # The uninstaller goes on in a copy of itself and returns at once, so its end is watched for.
    $null = Invoke-Bounded "$folder\uninstall.exe" $arguments
    $null = Wait-For "programs are left in $folder" { -not (Test-Path -LiteralPath $folder) }
    $null = Wait-For 'the entry in the list of installed apps is left' { -not (Get-Uninstall) }
    Assert (-not (Get-Running "$folder\ade-core.exe")) 'the core still runs'
    Assert (-not (Get-Running "$folder\ade-desktop.exe")) 'the window still runs'
    $left = Get-Registration
    Assert (-not $left.Task) 'the task is left'
    Assert (-not $left.Entry) 'the login entry is left'
}

function Test-Installer([bool] $window) {
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $data = "$local\ADE"
    $first = "$local\adehq"
    $second = "$local\Мои программы\adehq 2"
    $state = @{}

    Step 'nothing of ADE is here yet' 30 {
        Assert (-not (Test-Path $first) -and -not (Test-Path $data) -and -not (Get-Uninstall)) 'ADE is already installed'
        $before = Get-Registration
        Assert (-not $before.Task -and -not $before.Entry) 'a core of ADE is already registered'
        $me = [Security.Principal.WindowsIdentity]::GetCurrent()
        $admin = [Security.Principal.WindowsPrincipal]::new($me).IsInRole(
            [Security.Principal.WindowsBuiltInRole]::Administrator)
        # The claims also hold a group that Windows has only switched off for this process.
        $groups = @($me.Claims | ForEach-Object Value)
        Assert (-not $Log -or $groups -notcontains 'S-1-5-32-544') 'the standard account is an administrator'
        "profile folder $(Split-Path ([Environment]::GetFolderPath('UserProfile')) -Leaf)", "administrator: $admin"
    }
    Step 'silent install' 180 {
        $code = Install ''
        Assert ($code -eq 0) "exit code $code"
        Assert-Programs $first
        Assert ([bool](Get-Uninstall)) 'no entry in the list of installed apps'
        # Before anything here registers a core, so this task is the installer's own work.
        Assert (Get-Registration).Task 'the installer did not register the task'
        Assert-Registration $first $false
    }
    Step 'the core starts and answers status' 90 {
        $state.Core = Start-Ade $first $window
        'build ' + (Get-CoreStatus).Build
    }
    Step 'start at login is turned on' 30 {
        $code = (Invoke-Bounded "$first\ade-core.exe" '--installer register-at-login').Code
        Assert ($code -eq 0) "exit code $code"
        Assert-Registration $first $true
    }
    Step 'install again over the running core' 180 {
        $code = Install ''
        Assert ($code -eq 0) "exit code $code"
        Assert-Stopped $state.Core $first
        Assert-Programs $first
        Assert-Registration $first $true
    }
    Step 'the core starts again' 90 { $state.Core = Start-Ade $first $window }
    Step 'a core that does not stop: the installer gives up and changes nothing' 180 {
        $before = Get-Hashes $first
        Assert ([AdeCheck]::NtSuspendProcess($state.Core.Handle) -eq 0) 'the core could not be suspended'
        try { $code = Install '' } finally { $null = [AdeCheck]::NtResumeProcess($state.Core.Handle) }
        Assert ($code -eq 2) "exit code $code, not 2"
        Assert ((Get-Hashes $first) -eq $before) 'the programs changed'
        # Asked to stop while suspended, it does so now, by itself.
        Assert ($state.Core.WaitForExit((Get-Left))) 'the core did not end after it was resumed'
        Assert ($state.Core.ExitCode -eq 0) "the core ended with exit code $($state.Core.ExitCode): it was killed"
        Assert-Registration $first $true
    }
    Step 'a program in use during the copy: the installer says so and registers nothing' 180 {
        $program = "$first\ade-core.exe"
        $whole = (Get-FileHash $program).Hash
        # Gone before, so that a task or a login entry afterwards is this installer's work.
        $code = (Invoke-Bounded $program '--installer unregister').Code
        Assert ($code -eq 0) "unregister: exit code $code"
        $other = Set-OtherBuild $program
        $code = Invoke-WithMapped $program { Install '' }
        Assert ($code -eq 3) "exit code $code, not 3"
        $now = (Invoke-Bounded $program '--version' -Capture).Text
        Assert ($now -eq $other) "the core was replaced after all, by $now"
        $left = Get-Registration
        Assert (-not $left.Task -and -not $left.Entry) 'the core was registered'

        $code = Install ''
        Assert ($code -eq 0) "the installer run again: exit code $code"
        Assert ((Get-FileHash $program).Hash -eq $whole) 'the installer run again left another core'
        Assert-Registration $first $false
        $code = (Invoke-Bounded $program '--installer register-at-login').Code
        Assert ($code -eq 0) "register-at-login: exit code $code"
    }
    Step 'the core starts once more' 90 { $state.Core = Start-Ade $first $window }
    Step "install over the running core into another folder, $(Split-Path $second -NoQualifier)" 180 {
        $code = Install $second
        Assert ($code -eq 0) "exit code $code"
        Assert-Stopped $state.Core $first
        Assert-Programs $second
        Assert (-not (Test-Path $first)) "the old folder is left: $((Get-ChildItem $first -Name -ErrorAction Ignore) -join ', ')"
        Assert-Registration $second $true
    }
    Step 'the core starts from the other folder' 90 { $state.Core = Start-Ade $second $window }
    Step 'remove, and the data stays' 180 {
        Set-Content "$data\state\installer-check.txt" 'kept'
        Remove-Ade $second '/S'
        Assert-Stopped $state.Core $second
        Assert ((Get-Content "$data\state\installer-check.txt") -eq 'kept') 'a file in the data folder is gone'
        Assert ((Get-Item "$data\state\ade.sqlite3").Length -gt 0) 'the database is empty'
    }
    Step 'install once more, on top of the data' 180 {
        $code = Install $first
        Assert ($code -eq 0) "exit code $code"
        # Removed by the person, not for an update: start at login does not come back by itself.
        Assert-Registration $first $false
        $state.Core = Start-Ade $first $window
    }
    Step 'remove with the data, as asked' 180 {
        # A link inside the data must go without the folder it leads to.
        $own = New-Item -ItemType Directory "$local\ade-check-own"
        Set-Content "$own\file.txt" 'mine'
        $null = New-Item -ItemType Junction "$data\state\installer-check" -Target $own
        Remove-Ade $first '/S /DELETEAPPDATA'
        Assert (-not (Test-Path $data)) "the data is left: $((Get-ChildItem $data -Recurse -Name -ErrorAction Ignore | Select-Object -First 10) -join ', ')"
        Assert ((Get-Content "$own\file.txt") -eq 'mine') 'the folder behind a link was emptied'
        Remove-Item $own -Recurse -Force
    }
    Step 'remove with the data when the core is missing: the uninstaller says what stays' 180 {
        Test-RemovalWithoutCore $first $data $true { Remove-Item -LiteralPath "$first\ade-core.exe" -Force }
    }
    Step 'remove when the core is damaged: the uninstaller says what stays' 180 {
        Test-RemovalWithoutCore $first $data $false { [IO.File]::WriteAllText("$first\ade-core.exe", 'damaged') }
    }
}

# Installs, takes the core away, removes ADE and compares what the uninstaller says with what is
# there. Then does what it advises, which leaves the machine as it was before.
function Test-RemovalWithoutCore([string] $folder, [string] $data, [bool] $withData, [scriptblock] $spoil) {
    $code = Install $folder
    Assert ($code -eq 0) "exit code $code"
    $null = New-Item -ItemType Directory -Force "$data\state"
    Set-Content "$data\state\installer-check.txt" 'kept'
    # Windows lets go of a program a moment after its end.
    $null = Wait-For 'the core could not be spoiled' { $null = & $spoil; $true }

    # An uninstaller goes on in a copy of itself, whose caller has ended and with it the console for
    # its text. Started as such a copy, with `_?=`, it can be waited for and read.
    $copy = "$env:TEMP\ade-check-uninstall.exe"
    Copy-Item -LiteralPath "$folder\uninstall.exe" $copy -Force
    $told = Invoke-Bounded $copy "$($withData ? '/S /DELETEAPPDATA' : '/S') _?=$folder" -Capture
    $null = Wait-For 'the copy of the uninstaller could not be deleted' { Remove-Item -LiteralPath $copy; $true }
    Assert ($told.Code -eq 0) "the uninstaller ended with exit code $($told.Code): $($told.Text)"
    Assert (-not (Test-Path -LiteralPath $folder)) "programs are left in $folder"
    Assert (-not (Get-Uninstall)) 'the entry in the list of installed apps is left'

    Assert (Get-Registration).Task 'the task is gone, so this step proves nothing'
    Assert ((Get-Content "$data\state\installer-check.txt") -eq 'kept') 'a file in the data folder is gone'
    # The message about a task that Windows did not remove also names Task Scheduler.
    foreach ($words in 'ade-core.exe is missing or damaged', 'Task Scheduler') {
        Assert $told.Text.Contains($words) "the uninstaller does not say '$words': '$($told.Text)'"
    }
    $named = $told.Text.Contains('AppData\Local\ADE')
    Assert ($named -eq $withData) "asked to delete the data: $withData, the text names it: ${named}: '$($told.Text)'"

    $code = Install $folder
    Assert ($code -eq 0) "the install after it: exit code $code"
    Remove-Ade $folder '/S /DELETEAPPDATA'
    Assert (-not (Test-Path $data)) 'the data is left after the second removal'
}

# Why the other account's run ended, in every case: a child that dies before its first line leaves
# only its exit code. 0xC0000142 means that Windows refused it the window station or the desktop.
function Show-Child([Diagnostics.Process] $child, [string] $folder) {
    foreach ($file in 'lines', 'output', 'errors') {
        $text = @(Get-Content "$folder\$file.txt" -Tail 60 -Encoding utf8 -ErrorAction Ignore)
        if (-not $text) { Say "     ($file.txt is empty)" }
        foreach ($line in $text) { Say ($file -eq 'lines' ? "     $line" : "     ${file}: $line") }
    }
    $code = $child.HasExited ? ('{0} (0x{0:X8})' -f $child.ExitCode) : 'none, it still runs'
    Say "     exit code $code"
    $code
}

# As a standard account, on a machine where ADE never was: its folder in Task Scheduler is made here.
function Test-StandardAccount {
    $account = 'Имя ADE'
    $shared = "$env:PUBLIC\ade-installer-check"
    $lines = "$shared\lines.txt"
    # Random and gone with the account; net.exe asks a question about more than 14 characters.
    $password = 'Aa1!' + [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(5))
    try {
        Step 'make a standard account' 60 {
            $null = New-Item -ItemType Directory -Force $shared
            Copy-Item $Setup "$shared\setup.exe"
            Copy-Item $PSCommandPath "$shared\check.ps1"
            Set-Content $lines '' -NoNewline
            $code = (Invoke-Bounded "$env:SystemRoot\System32\net.exe" "user `"$account`" $password /add" -Capture).Code
            Assert ($code -eq 0) "net user ended with exit code $code"
            $code = (Invoke-Bounded "$env:SystemRoot\System32\icacls.exe" "`"$shared`" /grant `"${account}:(OI)(CI)M`"" -Capture).Code
            Assert ($code -eq 0) "icacls ended with exit code $code"
        }
        Step 'the run as the standard account' 1500 {
            $credential = [pscredential]::new($account, (ConvertTo-SecureString $password -AsPlainText -Force))
            # CreateProcessWithLogonW leaves this to its caller, and Start-Process does not do it.
            $sidOfAccount = ([Security.Principal.NTAccount]"$env:COMPUTERNAME\$account").Translate([Security.Principal.SecurityIdentifier])
            [AdeCheck]::AllowDesktop($sidOfAccount)
            Set-Content "$shared\input.txt" '' -NoNewline
            # -UseNewEnvironment gives the account its own variables; without it the runner's come
            # along, with a TEMP that the account cannot open.
            $shell = Start-Process (Get-Process -Id $PID).Path -Credential $credential -LoadUserProfile -PassThru `
                -UseNewEnvironment -RedirectStandardInput "$shared\input.txt" `
                -RedirectStandardOutput "$shared\output.txt" -RedirectStandardError "$shared\errors.txt" `
                -WorkingDirectory $shared -ArgumentList '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
            '-File', "$shared\check.ps1", '-Setup', "$shared\setup.exe", '-Log', $lines
            $ended = $shell.WaitForExit((Get-Left))
            if (-not $ended) {
                $shell.Kill($true)
                $null = $shell.WaitForExit(10000)
            }
            $code = Show-Child $shell $shared
            Assert $ended 'it did not end in time'
            Assert ((Get-Content $lines -Tail 1 -Encoding utf8) -eq 'done') "exit code $code, and the lines above"
        }
    }
    finally {
        $null = & "$env:SystemRoot\System32\net.exe" user $account /delete 2>&1
        Remove-Item $shared -Recurse -Force -ErrorAction Ignore
    }
}

Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
public static class AdeCheck {
    [DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr process);
    [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr process);
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr GetProcessWindowStation();
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr GetThreadDesktop(uint thread);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool GetUserObjectSecurity(IntPtr handle, ref uint what, byte[] descriptor, uint size, out uint needed);
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool SetUserObjectSecurity(IntPtr handle, ref uint what, byte[] descriptor);

    // Full access for one account to the window station and the desktop this process is on.
    public static void AllowDesktop(SecurityIdentifier account) {
        Allow(GetProcessWindowStation(), 0xF037F, account, "window station");
        Allow(GetThreadDesktop(GetCurrentThreadId()), 0xF01FF, account, "desktop");
    }

    static void Allow(IntPtr handle, int rights, SecurityIdentifier account, string name) {
        uint dacl = 4, size;
        GetUserObjectSecurity(handle, ref dacl, null, 0, out size);
        var bytes = new byte[size];
        if (size == 0 || !GetUserObjectSecurity(handle, ref dacl, bytes, size, out size)) throw Failed("read", name);
        var descriptor = new RawSecurityDescriptor(bytes, 0);
        var list = descriptor.DiscretionaryAcl;
        if (list == null) return; // No list at all lets everyone in.
        list.InsertAce(list.Count, new CommonAce(AceFlags.None, AceQualifier.AccessAllowed, rights, account, false, null));
        bytes = new byte[descriptor.BinaryLength];
        descriptor.GetBinaryForm(bytes, 0);
        if (!SetUserObjectSecurity(handle, ref dacl, bytes)) throw Failed("change", name);
    }

    static Exception Failed(string verb, string name) {
        var error = new Win32Exception(Marshal.GetLastWin32Error());
        return new InvalidOperationException("could not " + verb + " the rights of the " + name + ": " + error.Message);
    }
}
'@

$Sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value

if ($Log) {
    try {
        Say "started, with TEMP $env:TEMP"
        Test-Installer $false
        Say 'done'
        exit 0
    }
    catch {
        Say "at line $($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)"
        exit 1
    }
}

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This check removes ADE and its data; it runs on GitHub-hosted machines only'
}
if ($Setup) { $Setup = (Resolve-Path $Setup).Path }
else {
    $root = (Resolve-Path "$PSScriptRoot/../../..").Path
    Step 'build the installer' 3600 {
        $code = (Invoke-Bounded (Get-Process -Id $PID).Path "-NoProfile -File `"$root\scripts\bundle-windows.ps1`"").Code
        Assert ($code -eq 0) "exit code $code"
    }
    $Setup = "$root\artifacts\desktop\ADE-windows-x64-setup.exe"
}

$failed = @()
foreach ($run in @(
        @{ Name = 'standard account, the core alone'; Body = { Test-StandardAccount } }
        @{ Name = "the runner's account, with the window"; Body = { Test-Installer $true } })) {
    Say "== $($run.Name)"
    try { & $run.Body }
    catch {
        $failed += $run.Name
        Write-Host $_.ScriptStackTrace
    }
}
if ($failed) {
    Say "The installer check failed: $($failed -join '; ')"
    exit 1
}
Say 'The installer check passed'
