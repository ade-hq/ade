#requires -Version 7.4
# A probe, never merged (ADE-472): the real installer page by page, then the installed ADE with
# Claude Code and Codex from npm, as a standard account on a GitHub-hosted machine.
#
#   pwsh scripts/ci/windows/start-check.ps1 -Setup <exe> -Evidence <folder>
#
# The runner's own account orchestrates: it makes the standard account, presses the installer's
# buttons, takes the frames from the desktop and presses the keys of the Windows keyboard.
# start-drive.mjs presses ADE's own buttons through WebView2's debugging port. Nobody signs in.
[CmdletBinding()]
param(
    [string] $Setup,
    [string] $Evidence,
    # Internal: a step as the standard account.
    [string] $User,
    # Internal: as SYSTEM, signs the standard account in; the file with what that needs.
    [string] $SignIn,
    # Internal: a request of start-drive.mjs.
    [ValidateSet('', 'frame', 'click', 'type', 'press', 'tree')] [string] $Do = '',
    [string] $Name,
    [int] $X,
    [int] $Y
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$Account = 'adeuser'
$Shared = "$($env:PUBLIC ?? "$env:SystemDrive\Users\Public")\ade-start-check"
$Port = 9333
# What the core did to its terminals, as the core itself counts it: no content (platform.md 1.7).
$Trace = "$Shared\core-trace.jsonl"

# ---- as the standard account ----

function Invoke-Tool([string] $program, [string[]] $arguments) {
    & $program @arguments 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) { throw "$program ended with exit code $LASTEXITCODE" }
}

function Invoke-UserStep([string] $step) {
    switch ($step) {
        'prepare' {
            $me = [Security.Principal.WindowsIdentity]::GetCurrent()
            $groups = @($me.Claims | ForEach-Object Value)
            if ($groups -contains 'S-1-5-32-544') { throw 'the account is an administrator' }
            "account $($me.Name), not in the administrators' group; Windows' language $((Get-UICulture).Name)"
            # What the installer of Node.js sets up for a person; the hosted image points npm at a
            # folder of its own instead.
            $npm = "$env:APPDATA\npm"
            $null = New-Item -ItemType Directory -Force $npm
            $path = [Environment]::GetEnvironmentVariable('Path', 'User')
            [Environment]::SetEnvironmentVariable('Path', (@($path, $npm | Where-Object { $_ }) -join ';'), 'User')
            [Environment]::SetEnvironmentVariable('npm_config_prefix', $npm, 'User')
            [Environment]::SetEnvironmentVariable('npm_config_cache', "$env:LOCALAPPDATA\npm-cache", 'User')
        }
        'clients' {
            Invoke-Tool 'npm.cmd' @('install', '--global', '--no-fund', '--no-audit',
                '@anthropic-ai/claude-code', '@openai/codex')
            Invoke-Tool 'npm.cmd' @('ls', '--global', '--depth=0')
            "node $(& node.exe --version)"
            Invoke-Tool 'where.exe' @('claude', 'codex')
        }
        'project' {
            $folder = "$env:USERPROFILE\project\demo"
            $null = New-Item -ItemType Directory -Force $folder
            Set-Content "$folder\README.md" '# demo'
            Invoke-Tool 'git.exe' @('-C', $folder, 'init', '--quiet', '--initial-branch=main')
            Invoke-Tool 'git.exe' @('-C', $folder, 'add', 'README.md')
            Invoke-Tool 'git.exe' @('-C', $folder, '-c', 'user.name=demo', '-c', 'user.email=demo@example.com',
                'commit', '--quiet', '-m', 'demo')
            "a repository in $folder"
        }
        'install' {
            $process = Start-Process "$Shared\ade-setup.exe" -PassThru
            $null = $process.Handle
            $process.WaitForExit()
            "the installer ended with exit code $($process.ExitCode)"
            if ($process.ExitCode -ne 0) { throw 'the installer failed' }
        }
        { $_ -in 'start-link', 'start-link-log' } {
            $installed = "$env:LOCALAPPDATA\adehq\ade-desktop.exe"
            $stamp = { '{0:HH:mm:ss.fff}' -f [DateTime]::UtcNow }
            # What a person does not have: a port through which the driver presses ADE's buttons, and
            # the counts of the core. WebView2 reads its arguments from the environment.
            $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port"
            if ($step -eq 'start-link-log') {
                $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS += " --enable-logging --v=0 --log-file=$Shared\webview.log"
            }
            $env:ADE_PLATFORM_TRACE = $Trace
            $links = @(Get-ChildItem "$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter 'adehq.lnk')
            if ($links.Count -ne 1) { throw "the Start menu holds $($links.Count) entries of adehq" }
            $target = (New-Object -ComObject WScript.Shell).CreateShortcut($links[0].FullName).TargetPath
            if ($target -ne $installed) { throw "the Start menu entry leads to $target" }
            "$(& $stamp) the Start menu entry leads to $target"
            Start-Process $links[0].FullName
            $deadline = [DateTime]::UtcNow.AddSeconds(60)
            while (-not ($window = Get-Process ade-desktop -ErrorAction Ignore | Select-Object -First 1)) {
                if ([DateTime]::UtcNow -gt $deadline) { throw 'ade-desktop.exe was not seen' }
                Start-Sleep -Milliseconds 20
            }
            # With the handle open, the exit code can be read after the end.
            $null = $window.SafeHandle
            "$(& $stamp) ade-desktop.exe $($window.Id) runs from $($window.Path)"
            $began = $window.StartTime
            # The account's profile stays loaded while this process lives.
            $window.WaitForExit()
            '{0} ade-desktop.exe ended with exit code {1} (0x{1:X8}) after {2:N1} s' -f (& $stamp), $window.ExitCode, ($window.ExitTime - $began).TotalSeconds
        }
        # ADE's folders are closed to the runner's account, an administrator too.
        'look' {
            $desktop = "$env:LOCALAPPDATA\ADE\logs\desktop.log"
            if (Test-Path $desktop) { 'desktop.log:'; Get-Content $desktop -Tail 8 -Encoding utf8 }
            else { "there is no $desktop" }
            foreach ($log in @(Get-ChildItem "$env:LOCALAPPDATA\ADE" -Recurse -Filter '*.log' -ErrorAction Ignore | Where-Object Name -ne 'desktop.log')) {
                "$($log.Name), $($log.Length) bytes:"
                Get-Content $log.FullName -Tail 20 -Encoding utf8
            }
            # Names only: the web view's own files are its database.
            foreach ($folder in "$env:LOCALAPPDATA\ADE", "$env:LOCALAPPDATA\io.github.dxvsi.ade") {
                if (-not (Test-Path $folder)) { "there is no $folder"; continue }
                Get-ChildItem $folder -Recurse -Depth 1 | Select-Object -First 40 | ForEach-Object { '{0:HH:mm:ss} {1}' -f $_.LastWriteTimeUtc, $_.FullName }
            }
        }
        # Only when no start failed: the message as ADE's second process shows it.
        'message' {
            $process = Start-Process "$env:LOCALAPPDATA\adehq\ade-desktop.exe" -PassThru -ArgumentList '--start-failed', "`"$env:LOCALAPPDATA\ADE\logs\desktop.log`""
            $null = $process.SafeHandle
            $process.WaitForExit()
            "the process of the message ended with exit code $($process.ExitCode)"
        }
        'core' {
            $env:ADE_PLATFORM_TRACE = $Trace
            Start-Process "$env:LOCALAPPDATA\adehq\ade-core.exe" -ArgumentList '--service' -WorkingDirectory $env:TEMP -WindowStyle Hidden
            'the installed core was started by the check'
        }
        default { throw "no step $step" }
    }
}

if ($User) {
    if ($Name) {
        try { Invoke-UserStep $User *>&1 | ForEach-Object { Add-Content -LiteralPath $Name -Value "$_" -Encoding utf8 } }
        catch { Add-Content -LiteralPath $Name -Value "at line $($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)" -Encoding utf8; exit 1 }
        exit 0
    }
    try { Invoke-UserStep $User; exit 0 }
    catch { "at line $($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)"; exit 1 }
}

# ---- as SYSTEM ----

# "Run as another user" (CreateProcessWithLogonW) puts the program into a job that lets no child
# out, and ADE's core has to leave the job of its window. A person who signs in has no such job. So
# SYSTEM signs the account in, as Windows does, and starts the step on the runner's desktop.
if ($SignIn) {
    $given = Get-Content -LiteralPath $SignIn -Raw | ConvertFrom-Json
    Remove-Item -LiteralPath $SignIn -Force
    try {
        Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
public static class AdeLogon {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Profile { public int Size, Flags; public string User, Path, Default, Server, Policy; public IntPtr Key; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Startup {
        public int Size; public string Reserved, Desktop, Title;
        public int X, Y, Width, Height, Columns, Rows, Fill, Flags; public short Show, More;
        public IntPtr MoreData, Input, Output, Error;
    }
    [StructLayout(LayoutKind.Sequential)] struct Started { public IntPtr Process, Thread; public int ProcessId, ThreadId; }
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool LogonUserW(string user, string domain, string password, int type, int provider, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool SetTokenInformation(IntPtr token, int what, ref int value, int size);
    [DllImport("userenv.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool LoadUserProfileW(IntPtr token, ref Profile profile);
    [DllImport("userenv.dll", SetLastError = true)]
    static extern bool CreateEnvironmentBlock(out IntPtr block, IntPtr token, bool inherit);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessAsUserW(IntPtr token, string program, StringBuilder line, IntPtr a, IntPtr b, bool inherit,
        int flags, IntPtr environment, string folder, ref Startup startup, out Started started);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool inside);
    static void Need(bool done, string what) {
        if (!done) throw new Win32Exception(Marshal.GetLastWin32Error(), what + ": " + new Win32Exception(Marshal.GetLastWin32Error()).Message);
    }
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetTokenInformation(IntPtr token, int what, IntPtr buffer, int size, out int needed);
    static IntPtr token, block;
    // The answer is the SID of this very sign-in.
    public static string SignIn(string user, string password, int session) {
        Need(LogonUserW(user, ".", password, 2, 0, out token), "LogonUser");
        Need(SetTokenInformation(token, 12, ref session, 4), "the session of the token");
        var profile = new Profile { Size = Marshal.SizeOf<Profile>(), Flags = 1, User = user };
        Need(LoadUserProfileW(token, ref profile), "LoadUserProfile");
        var buffer = Marshal.AllocHGlobal(1024);
        int needed;
        Need(GetTokenInformation(token, 28, buffer, 1024, out needed), "the SID of the sign-in");
        return new System.Security.Principal.SecurityIdentifier(Marshal.ReadIntPtr(buffer, IntPtr.Size)).Value;
    }
    public static bool Start(string line, string folder) {
        Need(CreateEnvironmentBlock(out block, token, false), "CreateEnvironmentBlock");
        var startup = new Startup { Size = Marshal.SizeOf<Startup>(), Desktop = "winsta0\\default" };
        Started started;
        Need(CreateProcessAsUserW(token, null, new StringBuilder(line), IntPtr.Zero, IntPtr.Zero, false,
            0x08000400, block, folder, ref startup, out started), "CreateProcessAsUser");
        bool inside;
        Need(IsProcessInJob(started.Process, IntPtr.Zero, out inside), "IsProcessInJob");
        return inside;
    }
}
'@
        $sid = [AdeLogon]::SignIn($Account, $given.password, $given.session)
        Set-Content "$Shared\signin.sid" $sid
        # The profile stays loaded and the sign-in stays while this process lives.
        while (-not (Test-Path "$Shared\signin.stop")) {
            Start-Sleep -Milliseconds 200
            if (-not (Test-Path "$Shared\signin.ask")) { continue }
            $step, $out = (Get-Content "$Shared\signin.ask" -Raw).Trim() -split ' '
            Remove-Item "$Shared\signin.ask"
            if ("$step $out" -notmatch '^[a-z-]+ [a-z0-9-]+$') { throw 'an unknown request' }
            $line = '"{0}" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{1}\check.ps1" -User {2} -Name "{1}\{3}.out.txt"' -f `
                (Get-Process -Id $PID).Path, $Shared, $step, $out
            $inside = [AdeLogon]::Start($line, $Shared)
            Add-Content "$Shared\$out.out.txt" "started in the signed-in session; in a job: $inside" -Encoding utf8
        }
    }
    catch { Add-Content "$Shared\signin.err.txt" "$($_.Exception.Message)" -Encoding utf8; exit 1 }
    exit 0
}

# ---- as the runner's account ----

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This check makes an account and installs ADE; it runs on GitHub-hosted machines only'
}
if ($Evidence) { $env:ADE_EVIDENCE = [IO.Path]::GetFullPath($Evidence, $PWD.Path) }

Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
public static class AdeDesk {
    public struct Rect { public int Left, Top, Right, Bottom; }
    public struct Point { public int X, Y; }
    public class Item { public IntPtr Handle; public int Id; public string Class, Text; public bool Visible, Enabled; }
    delegate bool Each(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Each each, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr first, StringBuilder second, uint how, uint wait, out IntPtr result);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr first, IntPtr second);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref Point point);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int w, int h, uint flags);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, UIntPtr extra);
    [DllImport("user32.dll")] static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr GetProcessWindowStation();
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr GetThreadDesktop(uint thread);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool GetUserObjectSecurity(IntPtr handle, ref uint what, byte[] descriptor, uint size, out uint needed);
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool SetUserObjectSecurity(IntPtr handle, ref uint what, byte[] descriptor);

    static Item Read(IntPtr window) {
        var name = new StringBuilder(256);
        GetClassNameW(window, name, name.Capacity);
        var text = new StringBuilder(4096);
        IntPtr ignored;
        SendMessageTimeoutW(window, 0x000D, (IntPtr)text.Capacity, text, 2, 1000, out ignored); // WM_GETTEXT
        return new Item { Handle = window, Id = GetDlgCtrlID(window), Class = name.ToString(), Text = text.ToString(),
            Visible = IsWindowVisible(window), Enabled = IsWindowEnabled(window) };
    }
    // The visible windows of a process, the topmost first.
    public static List<Item> Windows(int process) {
        var found = new List<IntPtr>();
        EnumWindows((window, _) => {
            uint owner; GetWindowThreadProcessId(window, out owner);
            if (owner == process && IsWindowVisible(window)) found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found.ConvertAll(Read);
    }
    public static List<Item> Children(IntPtr parent) {
        var found = new List<IntPtr>();
        EnumChildWindows(parent, (window, _) => { found.Add(window); return true; }, IntPtr.Zero);
        return found.ConvertAll(Read);
    }
    // What a dialog gets from its own button.
    public static void Press(IntPtr dialog, Item button) { PostMessageW(dialog, 0x0111, (IntPtr)button.Id, button.Handle); }
    public static void Untick(Item box) { PostMessageW(box.Handle, 0x00F1, IntPtr.Zero, IntPtr.Zero); }
    public static Rect Place(IntPtr window) { Rect rect; GetWindowRect(window, out rect); return rect; }
    public static void Raise(IntPtr window) { SetWindowPos(window, (IntPtr)(-1), 0, 0, 0, 0, 0x0013); }
    public static void MoveTo(IntPtr window, int x, int y) { SetWindowPos(window, (IntPtr)(-1), x, y, 0, 0, 0x0011); }
    // A press of the mouse inside the window's content.
    public static void Click(IntPtr window, int x, int y) {
        var at = new Point { X = x, Y = y };
        ClientToScreen(window, ref at);
        SetCursorPos(at.X, at.Y);
        mouse_event(2, 0, 0, 0, UIntPtr.Zero); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
    }
    [DllImport("user32.dll")] static extern uint MapVirtualKeyW(uint code, uint how);
    // Keys of the Windows keyboard, for whichever window is in front; its process is the answer.
    public static int Keys(byte[] keys, bool arrow) {
        uint owner; GetWindowThreadProcessId(GetForegroundWindow(), out owner);
        foreach (var key in keys) {
            var scan = (byte)MapVirtualKeyW(key, 0);
            uint extended = arrow ? 1u : 0u;
            keybd_event(key, scan, extended, UIntPtr.Zero); System.Threading.Thread.Sleep(40);
            keybd_event(key, scan, extended | 2, UIntPtr.Zero); System.Threading.Thread.Sleep(40);
        }
        return (int)owner;
    }

    // As in installer-check.ps1: the window station and the desktop this process is on.
    // Windows itself gives these rights to the SID of a sign-in, not to the account.
    public static void AllowDesktop(SecurityIdentifier account) {
        Allow(GetProcessWindowStation(), 0xF037F, account);
        Allow(GetThreadDesktop(GetCurrentThreadId()), 0xF01FF, account);
    }
    [StructLayout(LayoutKind.Sequential)] struct Name { public ushort Length, Room; public IntPtr Text; }
    [StructLayout(LayoutKind.Sequential)]
    struct Attributes { public int Size; public IntPtr Root, Name; public uint Flags; public IntPtr Security, Quality; }
    [DllImport("ntdll.dll")] static extern int NtOpenDirectoryObject(out IntPtr handle, uint access, ref Attributes attributes);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetKernelObjectSecurity(IntPtr handle, uint what, byte[] descriptor, uint size, out uint needed);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool SetKernelObjectSecurity(IntPtr handle, uint what, byte[] descriptor);
    // The folder where a program of this session makes its named objects (the "Local" ones). The
    // answer is who had which rights to it before.
    public static string AllowNames(int session, SecurityIdentifier account) {
        var path = "\\Sessions\\" + session + "\\BaseNamedObjects";
        var name = new Name { Length = (ushort)(path.Length * 2), Room = (ushort)(path.Length * 2 + 2), Text = Marshal.StringToHGlobalUni(path) };
        var place = Marshal.AllocHGlobal(Marshal.SizeOf<Name>());
        Marshal.StructureToPtr(name, place, false);
        var attributes = new Attributes { Size = Marshal.SizeOf<Attributes>(), Name = place, Flags = 0x40 };
        IntPtr folder;
        var status = NtOpenDirectoryObject(out folder, 0x60000, ref attributes);
        if (status != 0) throw new InvalidOperationException("opening " + path + ": 0x" + status.ToString("X8"));
        uint size;
        GetKernelObjectSecurity(folder, 4, null, 0, out size);
        var bytes = new byte[size];
        if (size == 0 || !GetKernelObjectSecurity(folder, 4, bytes, size, out size)) throw new Win32Exception(Marshal.GetLastWin32Error());
        var descriptor = new RawSecurityDescriptor(bytes, 0);
        var before = descriptor.GetSddlForm(AccessControlSections.Access);
        if (descriptor.DiscretionaryAcl == null) return before;
        descriptor.DiscretionaryAcl.InsertAce(descriptor.DiscretionaryAcl.Count,
            new CommonAce(AceFlags.None, AceQualifier.AccessAllowed, 0x2000F, account, false, null));
        bytes = new byte[descriptor.BinaryLength];
        descriptor.GetBinaryForm(bytes, 0);
        if (!SetKernelObjectSecurity(folder, 4, bytes)) throw new Win32Exception(Marshal.GetLastWin32Error());
        return before;
    }
    static void Allow(IntPtr handle, int rights, SecurityIdentifier account) {
        uint dacl = 4, size;
        GetUserObjectSecurity(handle, ref dacl, null, 0, out size);
        var bytes = new byte[size];
        if (size == 0 || !GetUserObjectSecurity(handle, ref dacl, bytes, size, out size)) throw new Win32Exception(Marshal.GetLastWin32Error());
        var descriptor = new RawSecurityDescriptor(bytes, 0);
        var list = descriptor.DiscretionaryAcl;
        if (list == null) return;
        list.InsertAce(list.Count, new CommonAce(AceFlags.None, AceQualifier.AccessAllowed, rights, account, false, null));
        bytes = new byte[descriptor.BinaryLength];
        descriptor.GetBinaryForm(bytes, 0);
        if (!SetUserObjectSecurity(handle, ref dacl, bytes)) throw new Win32Exception(Marshal.GetLastWin32Error());
    }
}
'@

# One window as the desktop shows it, cut to the screen.
function Save-Frame([string] $name, [IntPtr] $window) {
    [AdeDesk]::Raise($window)
    Start-Sleep -Milliseconds 400
    $place = [AdeDesk]::Place($window)
    if ($place.Right -le $place.Left) { throw "no frame ${name}: the window is gone" }
    $left = [Math]::Max(0, $place.Left)
    $top = [Math]::Max(0, $place.Top)
    $bitmap = [Drawing.Bitmap]::new([Math]::Max(1, $place.Right - $left), [Math]::Max(1, $place.Bottom - $top))
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($left, $top, 0, 0, $bitmap.Size)
        $bitmap.Save("$env:ADE_EVIDENCE\$name.png", [Drawing.Imaging.ImageFormat]::Png)
    }
    finally { $graphics.Dispose(); $bitmap.Dispose() }
}

# A failed start shows its message from a second process of the same program (ADE-480).
function Test-Message([int] $id) {
    [bool]((Get-CimInstance Win32_Process -Filter "ProcessId=$id" -ErrorAction Ignore)?.CommandLine -match '--start-failed')
}

function Get-AdeWindow {
    Get-Process ade-desktop -ErrorAction Ignore |
        Where-Object { $_.MainWindowHandle -ne 0 -and -not (Test-Message $_.Id) } | Select-Object -First 1
}

# Every process of the standard account, whoever its parent is.
function Get-AccountProcesses {
    $owner = "$env:COMPUTERNAME\$Account"
    $ids = @(Get-Process -IncludeUserName | Where-Object { $_.UserName -eq $owner } | ForEach-Object Id)
    Get-CimInstance Win32_Process | Where-Object { $ids -contains [int]$_.ProcessId } | Sort-Object CreationDate | ForEach-Object {
        [pscustomobject]@{
            id = [int]$_.ProcessId; parent = [int]$_.ParentProcessId; name = $_.Name
            created = $_.CreationDate.ToUniversalTime().ToString('HH:mm:ss.ffffff')
        }
    }
}

if ($Do) {
    if ($Do -eq 'tree') { ConvertTo-Json @(Get-AccountProcesses) -Compress; exit 0 }
    $ade = Get-AdeWindow
    if (-not $ade) { throw 'ADE has no window' }
    if ($Do -eq 'frame') { Save-Frame $Name $ade.MainWindowHandle }
    elseif ($Do -eq 'click') {
        [AdeDesk]::Raise($ade.MainWindowHandle)
        [AdeDesk]::Click($ade.MainWindowHandle, $X, $Y)
    }
    else {
        # An error here is an answer too: the driver then sees no key arrive and takes its next way.
        try {
            $keys = switch -CaseSensitive ($Do -eq 'type' ? 'letters' : $Name) {
                'letters' {
                    if ($Name -cnotmatch '^[a-z]+$') { throw 'only small letters are typed' }
                    , [byte[]][char[]]$Name.ToUpperInvariant()
                }
                'Enter' { , [byte[]]0x0D }
                'Up' { , [byte[]]0x26 }
                'Down' { , [byte[]]0x28 }
                default { throw "no key $Name" }
            }
            $front = [AdeDesk]::Keys($keys, ($Name -cin 'Up', 'Down'))
            "$Name on the Windows keyboard, the window in front belongs to $((Get-Process -Id $front).ProcessName)"
        }
        catch { "$Name was not pressed: $($_.Exception.Message)" }
    }
    exit 0
}

$null = New-Item -ItemType Directory -Force $env:ADE_EVIDENCE
$RunLog = "$env:ADE_EVIDENCE\run.log"

function Say([string] $line) {
    $line = '{0:HH:mm:ss} {1}' -f [DateTime]::UtcNow, $line
    Write-Host $line
    Add-Content -LiteralPath $RunLog -Value $line -Encoding utf8
}

function Wait-For([string] $what, [int] $seconds, [scriptblock] $probe) {
    $deadline = [DateTime]::UtcNow.AddSeconds($seconds)
    while ($true) {
        $answer = & $probe
        if ($answer) { return $answer }
        if ([DateTime]::UtcNow -ge $deadline) { throw "$what within $seconds s" }
        Start-Sleep -Milliseconds 250
    }
}

function Start-AsUser([string] $step) {
    Set-Content "$Shared\$step.in.txt" '' -NoNewline
    $shell = Start-Process (Get-Process -Id $PID).Path -Credential $Credential -LoadUserProfile -PassThru `
        -UseNewEnvironment -RedirectStandardInput "$Shared\$step.in.txt" `
        -RedirectStandardOutput "$Shared\$step.out.txt" -RedirectStandardError "$Shared\$step.err.txt" `
        -WorkingDirectory $Shared -ArgumentList '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
    '-File', "$Shared\check.ps1", '-User', $step
    $null = $shell.Handle
    $shell
}

function Show-User([string] $step) {
    foreach ($kind in 'out', 'err') {
        foreach ($line in @(Get-Content "$Shared\$step.$kind.txt" -Encoding utf8 -ErrorAction Ignore)) {
            if ($line) { Say "  [$step] $line" }
        }
    }
}

function Invoke-AsUser([string] $step, [int] $seconds) { Wait-User $step (Start-AsUser $step) $seconds }

function Wait-User([string] $step, [Diagnostics.Process] $shell, [int] $seconds) {
    $ended = $shell.WaitForExit($seconds * 1000)
    if (-not $ended) { $shell.Kill($true); $null = $shell.WaitForExit(10000) }
    Show-User $step
    if (-not $ended) { throw "$step did not end within $seconds s" }
    if ($shell.ExitCode -ne 0) { throw "$step ended with exit code $($shell.ExitCode)" }
}

# A program that is no real service: Windows starts it as SYSTEM, outside every job, and then reports
# that it did not answer. By that time `start` has left the shell behind it running.
function Start-SignedIn([string] $password) {
    $given = "$env:RUNNER_TEMP\ade-start-check.json"
    Set-Content $given '' -NoNewline
    $null = & "$env:SystemRoot\System32\icacls.exe" $given /inheritance:r /grant '*S-1-5-18:F' '*S-1-5-32-544:F'
    if ($LASTEXITCODE -ne 0) { throw "icacls ended with exit code $LASTEXITCODE" }
    @{ password = $password; session = (Get-Process -Id $PID).SessionId } | ConvertTo-Json | Set-Content $given
    $line = '{0}\System32\cmd.exe /c start "" /b "{1}" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{2}" -SignIn "{3}"' -f `
        $env:SystemRoot, (Get-Process -Id $PID).Path, $PSCommandPath, $given
    $null = New-Service -Name 'ade-start-check' -BinaryPathName $line -StartupType Manual
    try { Start-Service 'ade-start-check' -ErrorAction Stop } catch { }
    try {
        $null = Wait-For 'the account was not signed in' 60 {
            if (Test-Path "$Shared\signin.err.txt") { throw 'the sign-in failed' }
            Test-Path "$Shared\signin.sid"
        }
    }
    finally { Show-User 'signin'; Remove-Item $given -Force -ErrorAction Ignore }
}

# What Windows wrote down about programs that failed.
function Show-Events([DateTime] $since) {
    foreach ($log in 'Application', 'System') {
        $events = @(Get-WinEvent -FilterHashtable @{ LogName = $log; StartTime = $since } -ErrorAction Ignore |
                Where-Object { $_.Level -in 1, 2, 3 -or $_.Message -match 'ade-|msedgewebview2|WebView2' } | Select-Object -First 12)
        if (-not $events) { Say "  [events] nothing in $log" }
        foreach ($event in $events) {
            $text = "$($event.Message)" -replace '\s+', ' '
            Say ('  [events] {0:HH:mm:ss.fff} {1} {2} {3}: {4}' -f $event.TimeCreated.ToUniversalTime(), $log, $event.ProviderName, $event.Id, $text.Substring(0, [Math]::Min(600, $text.Length)))
        }
    }
}

function Stop-Ade {
    Get-Process ade-desktop, ade-core -ErrorAction Ignore | Stop-Process -Force -ErrorAction Ignore
    $null = Wait-For 'ADE did not end' 20 { -not (Get-Process ade-desktop, ade-core -ErrorAction Ignore) }
}

# The message of a failed start: its words, its frame, its button. The program that failed waits
# for it, and so would the next start.
function Close-Message([Diagnostics.Process] $process, [string] $name) {
    try {
        $box = Wait-For "process $($process.Id) shows no message" 10 {
            [AdeDesk]::Windows($process.Id) | Where-Object Class -eq '#32770' | Select-Object -First 1
        }
        $items = @([AdeDesk]::Children($box.Handle))
        Say "  THE MESSAGE of process $($process.Id), title '$($box.Text)': $(@($items | Where-Object Text | ForEach-Object { $_.Text -replace '\s+', ' ' }) -join ' | ')"
        Start-Sleep -Milliseconds 500
        Save-Frame $name $box.Handle
        $button = $items | Where-Object Class -eq 'Button' | Select-Object -First 1
        if ($button) { [AdeDesk]::Press($box.Handle, $button) }
        if ($process.WaitForExit(5000)) { Say '  its button closed it' }
        else { Say '  its button did not close it, the check ends that process'; $process.Kill() }
    }
    catch { Say "  $($_.Exception.Message)"; Stop-Process -Id $process.Id -Force -ErrorAction Ignore }
}

function Send-Ask([string] $step, [string] $out) {
    Set-Content "$Shared\signin.new" "$step $out"
    Move-Item "$Shared\signin.new" "$Shared\signin.ask"
}

# One start of ADE and all that can be seen of it. True: its window is there 20 s after it came.
$script:Trials = 0
$script:Told = $false
function Test-Start([string] $how, [string] $step, [bool] $signedIn) {
    $script:Trials++
    $out = "trial-$script:Trials"
    $copies = @(Get-Process ade-desktop -ErrorAction Ignore).Count
    Say "TRIAL $script:Trials ${how}: $step; copies of ade-desktop before it: $copies"
    $since = [DateTime]::Now
    if ($signedIn) { Send-Ask $step $out }
    else { $null = Start-AsUser $step; $out = $step }
    $seen = [Collections.Generic.HashSet[string]]::new()
    $isMessage = @{}
    $came = $null
    $told = $false
    $lives = $false
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    while (-not $lives -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 100
        $own = 0
        foreach ($process in @(Get-Process ade-desktop -ErrorAction Ignore)) {
            if (-not $isMessage.ContainsKey($process.Id)) { $isMessage[$process.Id] = Test-Message $process.Id }
            if ($isMessage[$process.Id]) {
                if (-not $told) { $told = $true; Close-Message $process "98-message-$script:Trials" }
                continue
            }
            $own++
            foreach ($window in [AdeDesk]::Windows($process.Id)) {
                if (-not $seen.Add("$($window.Class)|$($window.Text)")) { continue }
                if (-not $came -and $window.Class -ne '#32770') { $came = [DateTime]::UtcNow }
                $words = @([AdeDesk]::Children($window.Handle) | Where-Object Text | ForEach-Object Text) -join ' | '
                Say "  a window of ade-desktop $($process.Id): class $($window.Class), title '$($window.Text)', inside: $words"
            }
        }
        $lives = [bool]($own -and -not $told -and $came -and ([DateTime]::UtcNow - $came).TotalSeconds -ge 20)
        if (-not $own -and (Get-Content "$Shared\$out.out.txt" -Raw -ErrorAction Ignore) -match 'exit code|at line') { break }
    }
    if ($told) { $script:Told = $true }
    Start-Sleep -Seconds 1
    Show-User $out
    $browsers = @(Get-Process msedgewebview2 -ErrorAction Ignore).Count
    Say "TRIAL $script:Trials ${how}: the window $($lives ? 'lives' : ($came ? 'came and went' : 'never came')); $browsers processes of WebView2"
    Invoke-AsUser 'look' 60
    if (-not $lives) { Show-Events $since; Stop-Ade }
    $lives
}

# The web view's own words about its end.
function Show-WebView {
    $lines = @(Get-Content "$Shared\webview.log" -Encoding utf8 -ErrorAction Ignore | Where-Object { $_ -match 'ERROR|FATAL|Singleton' })
    if (-not $lines) { Say "  [webview.log] no error in it, there is a file: $(Test-Path "$Shared\webview.log")" }
    $lines | Select-Object -First 12 | ForEach-Object { Say "  [webview.log] $($_.Substring(0, [Math]::Min(400, $_.Length)))" }
    Remove-Item "$Shared\webview.log" -Force -ErrorAction Ignore
}

# Run 3: in the session made here WebView2 ended with 0x800700AA, the desktop open or not. The
# second start differs from the first in one thing; the first whose window stays goes on.
function Start-Ade([string] $password) {
    Start-SignedIn $password
    $sid = [Security.Principal.SecurityIdentifier]::new((Get-Content "$Shared\signin.sid" -Raw).Trim())
    [AdeDesk]::AllowDesktop($sid)
    $lives = Test-Start 'signed in' 'start-link-log' $true
    Show-WebView
    if ($lives) { return }
    try {
        Say "  the session's named objects before: $([AdeDesk]::AllowNames((Get-Process -Id $PID).SessionId, $sid))"
        $lives = Test-Start "signed in, the session's named objects open to the sign-in" 'start-link-log' $true
        Show-WebView
        if ($lives) { return }
    }
    catch { Say "  that start was not made: $($_.Exception.Message)" }
    if (-not (Test-Start 'as another user, as in run 1' 'start-link' $false)) { throw 'POINT 2 failed: no start keeps the window' }
}

# Goes through the installer as a person who changes nothing, but starts ADE from the Start menu
# and not from the last page. A frame of every page.
function Invoke-InstallerPages([Diagnostics.Process] $shell) {
    $seen = [Collections.Generic.HashSet[string]]::new()
    $page = 0
    $deadline = [DateTime]::UtcNow.AddSeconds(300)
    while (-not $shell.HasExited) {
        if ([DateTime]::UtcNow -ge $deadline) { throw 'the installer did not end within 300 s' }
        Start-Sleep -Milliseconds 300
        $setup = Get-Process ade-setup -ErrorAction Ignore | Select-Object -First 1
        if (-not $setup) { continue }
        $window = [AdeDesk]::Windows($setup.Id) | Where-Object { $_.Class -eq '#32770' } | Select-Object -First 1
        if (-not $window) { continue }
        $items = @([AdeDesk]::Children($window.Handle) | Where-Object Visible)
        # The frame that is left for a moment after the last page.
        if (-not $items -and -not $window.Text) { continue }
        $button = $items | Where-Object { $_.Class -eq 'Button' -and $_.Id -eq 1 } | Select-Object -First 1
        $ready = [bool]($button -and $button.Enabled)
        # The line of the installer's progress changes many times on one page.
        $texts = @($items | Where-Object Text | ForEach-Object { $_.Text -replace '\s+', ' ' })
        $still = @($items | Where-Object { $_.Text -and $_.Id -ne 1006 } | ForEach-Object Text)
        $key = "$($window.Handle)|$ready|$($still -join '|')"
        if (-not $seen.Add($key)) { continue }
        # A page draws its parts one after another.
        Start-Sleep -Milliseconds 700
        $page++
        if ($page -le 9) { Save-Frame "01-installer-$page" $window.Handle }
        Say "  page $page '$($window.Text)', ready: ${ready}: $($texts -join ' | ')"
        if (-not $ready) { continue }
        $run = $items | Where-Object { $_.Class -eq 'Button' -and $_.Text -match '^&?(Run|Запустить) ' } | Select-Object -First 1
        if ($run) { Say "  '$($run.Text)' is unticked"; [AdeDesk]::Untick($run); Start-Sleep -Milliseconds 300 }
        $now = @([AdeDesk]::Children($window.Handle) | Where-Object { $_.Visible -and $_.Id -eq 1 -and $_.Class -eq 'Button' })
        if ($now) { [AdeDesk]::Press($window.Handle, $now[0]) }
    }
    $page
}

$failed = $false
try {
    Say "Windows: $((Get-CimInstance Win32_OperatingSystem).Caption), build $([Environment]::OSVersion.Version)"
    Say "the installer's SHA-256: $((Get-FileHash $Setup).Hash.ToLowerInvariant())"
    $edge = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    Say "WebView2: $((Get-ItemProperty $edge -ErrorAction Ignore)?.pv ?? 'its version was not found')"
    Say "the runner's session is $((Get-Process -Id $PID).SessionId)"
    & powershell.exe -NoProfile -Command 'Set-DisplayResolution -Width 1920 -Height 1080 -Force' 2>&1 | Out-Null
    & powershell.exe -NoProfile -Command 'Add-Type -AssemblyName System.Windows.Forms; "screen: " + [Windows.Forms.Screen]::PrimaryScreen.Bounds' |
        ForEach-Object { Say $_ }

    $password = 'Aa1!' + [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(5))
    $null = & "$env:SystemRoot\System32\net.exe" user $Account $password /add
    if ($LASTEXITCODE -ne 0) { throw "net user ended with exit code $LASTEXITCODE" }
    $null = New-Item -ItemType Directory -Force $Shared
    Copy-Item $Setup "$Shared\ade-setup.exe"
    Copy-Item $PSCommandPath "$Shared\check.ps1"
    $null = & "$env:SystemRoot\System32\icacls.exe" $Shared /grant "${Account}:(OI)(CI)M"
    if ($LASTEXITCODE -ne 0) { throw "icacls ended with exit code $LASTEXITCODE" }
    $Credential = [pscredential]::new($Account, (ConvertTo-SecureString $password -AsPlainText -Force))
    [AdeDesk]::AllowDesktop(([Security.Principal.NTAccount]"$env:COMPUTERNAME\$Account").Translate([Security.Principal.SecurityIdentifier]))

    Invoke-AsUser 'prepare' 120
    # Beside the installer, to save the time.
    $clients = Start-AsUser 'clients'
    Invoke-AsUser 'project' 60

    Say 'the installer'
    $shell = Start-AsUser 'install'
    try { $pages = Invoke-InstallerPages $shell }
    catch {
        if (-not $shell.HasExited) { $shell.Kill($true) }
        throw
    }
    finally { $null = $shell.WaitForExit(10000); Show-User 'install' }
    if ($shell.ExitCode -ne 0) { throw "POINT 1 failed: the installer's exit code is above" }
    Say "POINT 1 proven: the installer went through $pages pages as a standard account"

    Wait-User 'clients' $clients 600
    Start-Ade $password
    $ade = Wait-For 'POINT 2 failed: ADE showed no window' 90 {
        Get-AdeWindow
    }
    [AdeDesk]::MoveTo($ade.MainWindowHandle, 0, 0)
    Start-Sleep -Seconds 1
    Save-Frame '02-first-screen' $ade.MainWindowHandle

    $env:ADE_START_CHECK = $PSCommandPath
    $env:ADE_DEBUG_PORT = "$Port"
    $env:ADE_CORE_TRACE = $Trace
    & node "$PSScriptRoot\start-drive.mjs" 2>&1 | ForEach-Object { Say "$_" }
    $code = $LASTEXITCODE
    if ($code -eq 3) {
        $failed = $true
        Say 'the check starts the installed core itself, so that the later points can be seen'
        Invoke-AsUser 'core' 60
        $env:ADE_CORE_BY_CHECK = '1'
        & node "$PSScriptRoot\start-drive.mjs" 2>&1 | ForEach-Object { Say "$_" }
        $code = $LASTEXITCODE
    }
    if ($code -ne 0) { $failed = $true }
    if (-not $script:Told) {
        Say 'no start failed, so the message is shown by itself'
        Send-Ask 'message' 'message'
        $message = Wait-For 'the message did not start' 30 {
            Get-Process ade-desktop -ErrorAction Ignore | Where-Object { Test-Message $_.Id } | Select-Object -First 1
        }
        Close-Message $message '98-message-8'
        Start-Sleep -Seconds 1
        Show-User 'message'
    }
}
catch {
    $failed = $true
    Say "at line $($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)"
}
finally {
    if ($failed) {
        $ade = Get-AdeWindow
        if ($ade) { try { Save-Frame '99-failure' $ade.MainWindowHandle } catch { Say "no frame: $($_.Exception.Message)" } }
        if (Test-Path "$Shared\check.ps1") { try { Invoke-AsUser 'look' 60 } catch { Say $_.Exception.Message } }
    }
    Get-Process ade-desktop, ade-core -ErrorAction Ignore | Stop-Process -Force -ErrorAction Ignore
    if (Test-Path $Shared) { Set-Content "$Shared\signin.stop" '' }
}
if ($failed) { Say 'the start check failed'; exit 1 }
Say 'the start check passed'
