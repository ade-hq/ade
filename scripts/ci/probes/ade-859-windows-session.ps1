param([Parameter(Mandatory)][string]$Fixture)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'This probe requires a disposable GitHub-hosted Windows runner'
}

$runInfo = Get-Process -Id $PID
$started = Get-Date
$user = 'ade859test'
$localUser = "$env:COMPUTERNAME\$user"
$target = '127.0.0.2'
$rdp = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server'
Write-Host 'Read the current RDP listener and firewall configuration'
$port = (Get-ItemProperty "$rdp\WinStations\RDP-Tcp" -Name PortNumber).PortNumber
$oldDeny = (Get-ItemProperty $rdp -Name fDenyTSConnections).fDenyTSConnections
$firewall = Get-NetFirewallProfile
$serviceWasRunning = (Get-Service TermService).Status -eq 'Running'
$task = 'ADE859-ListenForLogoff'
$root = Join-Path $env:PUBLIC "ade-859-$env:GITHUB_RUN_ID"
$marker = Join-Path $root 'core.marker'
$sessionInfo = Join-Path $root 'session.json'
$folder = Join-Path $env:RUNNER_TEMP 'ade-859-diagnostics'
New-Item -ItemType Directory $folder | Out-Null
$ruleNames = @()
$client = $null
$userCreated = $false

function Find-TestSession {
    $rows = query.exe session 2>$null
    foreach ($row in $rows) {
        if ($row -match "^\s*(?<name>rdp-tcp#\d+)\s+$user\s+(?<id>\d+)\s+Active\b") {
            return [pscustomobject]@{ Id = [int]$Matches.id; Name = $Matches.name; Row = $row }
        }
    }
}

function Find-TestUserId {
    $rows = query.exe user 2>$null
    foreach ($row in $rows) {
        if ($row -match "^\s*$user\s+(?:\S+\s+)?(?<id>\d+)\s+(Active|Disc)\b") {
            return [int]$Matches.id
        }
    }
}

function Wait-For([int]$Seconds, [scriptblock]$Check) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $result = & $Check
        if ($result) { return $result }
        Start-Sleep -Milliseconds 300
    } while ($timer.Elapsed.TotalSeconds -lt $Seconds)
}

function Print-RdpEvents {
    foreach ($log in @(
        'Microsoft-Windows-TerminalServices-RDPClient/Operational',
        'Microsoft-Windows-TerminalServices-RemoteConnectionManager/Operational',
        'Microsoft-Windows-TerminalServices-LocalSessionManager/Operational'
    )) {
        Write-Host $log
        Get-WinEvent -FilterHashtable @{ LogName = $log; StartTime = $started } -MaxEvents 12 -ErrorAction SilentlyContinue |
            ForEach-Object { Write-Host "$($_.Id) $($_.Message)" }
    }
}

try {
    Write-Host 'Create the temporary test user and grant Remote Desktop Users membership'
    $password = 'Z9!' + [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(24))
    Write-Host "::add-mask::$password"
    $newUser = New-LocalUser -Name $user -Password (ConvertTo-SecureString $password -AsPlainText -Force)
    $userCreated = $true
    Add-LocalGroupMember -SID 'S-1-5-32-555' -Member $newUser

    # Keep both RDP transports inaccessible from outside the host, even if the
    # image ships with an enabled RDP allow rule. The probe uses IPv4 loopback.
    Write-Host 'Enable and verify the firewall profiles'
    Set-NetFirewallProfile -Profile Domain,Private,Public -Enabled True
    if (Get-NetFirewallProfile -PolicyStore ActiveStore | Where-Object Enabled -ne 'True') {
        throw 'Could not establish effective firewall profiles before enabling RDP'
    }
    $loopback = Get-NetIPAddress -IPAddress '127.0.0.1' -AddressFamily IPv4
    $outside = @(Get-NetIPInterface |
        Where-Object InterfaceIndex -ne $loopback.InterfaceIndex |
        Select-Object -ExpandProperty InterfaceAlias -Unique)
    if ($outside.Count -eq 0) { throw 'Could not identify the external interfaces to block' }
    Write-Host "Block RDP on $($outside.Count) non-loopback interfaces"
    $rules = @(
        @{ Name = 'ADE859-BlockTcpRdp'; Protocol = 'TCP'; InterfaceAlias = $outside; Action = 'Block' },
        @{ Name = 'ADE859-BlockUdpRdp'; Protocol = 'UDP'; Action = 'Block' },
        @{ Name = 'ADE859-AllowLoopbackRdp'; Protocol = 'TCP'; LocalAddress = $target; RemoteAddress = @('127.0.0.1', $target); Action = 'Allow' }
    )
    foreach ($rule in $rules) {
        Write-Host "Install and verify firewall rule $($rule.Name)"
        New-NetFirewallRule @rule -DisplayName $rule.Name -Direction Inbound -LocalPort $port | Out-Null
        $ruleNames += $rule.Name
        $effective = Get-NetFirewallRule -Name $rule.Name -PolicyStore ActiveStore
        if ($effective.Enabled -ne 'True') { throw "Inactive firewall rule $($rule.Name)" }
    }
    Write-Host 'Enable the RDP listener after the loopback restrictions are in effect'
    Set-ItemProperty $rdp -Name fDenyTSConnections -Value 0
    Start-Service TermService
    Write-Host 'Check that the listener answers on IPv4 loopback'
    $listening = Wait-For 20 {
        $socket = [Net.Sockets.TcpClient]::new()
        try { $socket.Connect($target, $port); $true } catch { } finally { $socket.Dispose() }
    }
    if (-not $listening) { throw 'The protected loopback RDP listener did not start' }

    Write-Host 'Write an RDP connection file for the loopback endpoint'
    $connectionFile = Join-Path $folder 'proof.rdp'
    @"
full address:s:${target}:$port
username:s:$localUser
prompt for credentials:i:0
authentication level:i:0
enablecredsspsupport:i:1
autoreconnection enabled:i:0
"@ | Set-Content -LiteralPath $connectionFile -Encoding ascii

    # Try the inbox client first, without a desktop prompt.
    Write-Host 'RDP attempt 1: mstsc with the scoped Windows credential'
    cmdkey.exe "/generic:TERMSRV/$target" "/user:$localUser" "/pass:$password" | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Host "Could not store the mstsc credential (exit $LASTEXITCODE)"
    } else {
        try {
            $client = Start-Process mstsc.exe -ArgumentList ('"' + $connectionFile + '"') -PassThru
            $remote = Wait-For 24 { Find-TestSession }
        } catch {
            Write-Host "Could not launch mstsc: $($_.Exception.Message)"
        } finally {
            cmdkey.exe "/delete:TERMSRV/$target" | Out-Null
        }
    }

    if (-not $remote) {
        if ($client -and -not $client.HasExited) { Stop-Process -Id $client.Id }
        Write-Host 'Attempt 1 produced no Active session'
        Print-RdpEvents

        # Retry with an independent RDP client and explicit credentials via stdin.
        Write-Host 'RDP attempt 2: FreeRDP SDL'
        Write-Host 'Install the FreeRDP client from MSYS2'
        $msys = Join-Path $env:SystemDrive 'msys64'
        & "$msys\usr\bin\bash.exe" -lc 'pacman -S --noconfirm --needed mingw-w64-ucrt-x86_64-freerdp'
        if ($LASTEXITCODE -ne 0) { throw "FreeRDP install exited $LASTEXITCODE" }
        $start = [Diagnostics.ProcessStartInfo]::new("$msys\ucrt64\bin\sdl-freerdp.exe")
        $start.UseShellExecute = $false
        $start.RedirectStandardInput = $true
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        foreach ($argument in @("/v:${target}:$port", "/d:$env:COMPUTERNAME", "/u:$user", '/from-stdin:force', '/cert:ignore', '/sec:nla')) {
            $start.ArgumentList.Add($argument)
        }
        Write-Host 'Connect FreeRDP to the loopback listener'
        $client = [Diagnostics.Process]::Start($start)
        $out = $client.StandardOutput.ReadToEndAsync()
        $err = $client.StandardError.ReadToEndAsync()
        $client.StandardInput.WriteLine($password)
        $client.StandardInput.Close()
        $remote = Wait-For 24 { Find-TestSession }
        if (-not $remote) {
            if ($client -and -not $client.HasExited) { Stop-Process -Id $client.Id }
            $client.WaitForExit()
            Write-Host "FreeRDP exit $($client.ExitCode)"
            Write-Host ($out.GetAwaiter().GetResult())
            Write-Host ($err.GetAwaiter().GetResult())
            Print-RdpEvents
            throw 'Neither loopback RDP client produced an Active session'
        }
    }

    Write-Host "query session: $($remote.Row)"
    if ($remote.Id -eq $runInfo.SessionId -or $remote.Id -le 0) {
        throw 'The test session must be separate from the collector'
    }

    Write-Host 'Stage the existing platform fixture for the logged-on test user'
    New-Item -ItemType Directory $root | Out-Null
    icacls.exe $root /grant "${localUser}:(OI)(CI)(M)" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "icacls exited $LASTEXITCODE" }
    Copy-Item $Fixture (Join-Path $root 'fixture.exe')
    @'
$ErrorActionPreference = 'Stop'
$session = (Get-Process -Id $PID).SessionId
$name = $env:SESSIONNAME
if (-not $name) {
    foreach ($line in (query.exe session $session)) {
        if ($line -match '^[\s>]*(rdp-tcp#\d+)\s') { $name = $Matches[1] }
    }
}
@{ id = $session; name = $name } | ConvertTo-Json -Compress |
    Set-Content -LiteralPath (Join-Path $PSScriptRoot 'session.json')
& (Join-Path $PSScriptRoot 'fixture.exe') --core-like --test-paths --suffix ade859logoff --root (Join-Path $PSScriptRoot 'data') --marker (Join-Path $PSScriptRoot 'core.marker')
exit $LASTEXITCODE
'@ | Set-Content -LiteralPath (Join-Path $root 'listen.ps1')

    $action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -Argument "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$root\listen.ps1`""
    $principal = New-ScheduledTaskPrincipal -UserId $localUser -LogonType Interactive
    Write-Host 'Register and start the listener task with the user''s interactive token'
    Register-ScheduledTask -TaskName $task -Action $action -Principal $principal | Out-Null
    Start-ScheduledTask -TaskName $task

    Write-Host 'Wait for the fixture to report its own session and readiness'
    $ready = Wait-For 18 {
        (Test-Path $sessionInfo) -and (Test-Path $marker) -and
            ((Get-Content $marker) -contains 'serving')
    }
    if (-not $ready) {
        if (Test-Path $marker) { Get-Content $marker }
        Get-ScheduledTaskInfo -TaskName $task | Format-List LastRunTime,LastTaskResult
        throw 'The fixture did not start on the interactive desktop'
    }
    $inside = Get-Content $sessionInfo -Raw | ConvertFrom-Json
    Write-Host "Interactive fixture SESSIONNAME=$($inside.name), session ID=$($inside.id)"
    if ($inside.id -ne $remote.Id -or $inside.name -ne $remote.Name) {
        throw 'The fixture did not report the Active RDP session'
    }

    $current = Find-TestSession
    if (-not $current -or $current.Id -ne $remote.Id) {
        throw 'The verified test session is no longer Active'
    }
    Write-Host 'Log off only the verified test session'
    logoff.exe $current.Id
    if ($LASTEXITCODE -ne 0) { throw "logoff exited $LASTEXITCODE" }
    Write-Host 'Read the SessionEnding marker from the collector session'
    $ended = Wait-For 12 { (Get-Content $marker) -contains 'stop-requested SessionEnding' }
    Get-Content $marker
    if (-not $ended) { throw 'A real logoff did not reach the core fixture as SessionEnding' }
    Write-Host 'Real Windows logoff delivered WM_ENDSESSION to the platform fixture'
} finally {
    Write-Host 'Collect the proof files and remove the task, user and temporary RDP rules'
    if (Test-Path $marker) { Copy-Item $marker $folder }
    if (Test-Path $sessionInfo) { Copy-Item $sessionInfo $folder }
    Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue
    if ($userCreated) {
        $remaining = Find-TestUserId
        if ($remaining -and $remaining -ne $runInfo.SessionId) { logoff.exe $remaining }
        Remove-LocalUser -Name $user
    }
    if ($client -and -not $client.HasExited) { Stop-Process -Id $client.Id -ErrorAction SilentlyContinue }
    cmdkey.exe "/delete:TERMSRV/$target" 2>$null | Out-Null
    Set-ItemProperty $rdp -Name fDenyTSConnections -Value $oldDeny
    if (-not $serviceWasRunning) { Stop-Service TermService -ErrorAction SilentlyContinue }
    foreach ($ruleName in $ruleNames) { Remove-NetFirewallRule -Name $ruleName -ErrorAction SilentlyContinue }
    foreach ($entry in $firewall) { Set-NetFirewallProfile -Profile $entry.Name -Enabled $entry.Enabled }
    if (Test-Path $root) { Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue }
}
