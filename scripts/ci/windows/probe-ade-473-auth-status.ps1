$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if ($env:GITHUB_ACTIONS -ne 'true' -or -not $env:RUNNER_TEMP) {
    throw 'This probe requires a disposable hosted runner.'
}

$root = Join-Path $env:RUNNER_TEMP ('ade-473-run-' + [Guid]::NewGuid())
$program = Join-Path $root 'program'
$probe = Join-Path $root 'probe.exe'
$client = Join-Path $program 'claude.exe'
$cmd = Join-Path ([Environment]::SystemDirectory) 'cmd.exe'
$rules = @()
$listener = $null
$controlPassed = $false
try {
    New-Item -ItemType Directory -Path $program | Out-Null
    Copy-Item -LiteralPath $env:ADE_473_PROBE_PATH -Destination $probe
    Copy-Item -LiteralPath $probe -Destination $client

    # The canaries only open TCP connections. They never send an HTTP request.
    $remoteIp = [Net.Dns]::GetHostAddresses('github.com') |
        Where-Object { $_.AddressFamily -eq 'InterNetwork' } |
        Select-Object -First 1
    if (-not $remoteIp -or [Net.IPAddress]::IsLoopback($remoteIp)) {
        throw 'No external IPv4 canary address.'
    }
    $remote = "${remoteIp}:443"
    $programs = @($probe, $client)
    foreach ($exe in $programs) {
        & $exe --connect-probe $remote
        if ($LASTEXITCODE -ne 0) {
            throw 'External canary could not connect before the block.'
        }
    }
    Write-Output 'ADE-473 egress_before_block=connected'

    # Cover IPv4 outside 127/8 and all IPv6 using nonzero prefix lengths.
    $outsideLoopback = @(
        '0.0.0.0/2', '64.0.0.0/3', '96.0.0.0/4', '112.0.0.0/5',
        '120.0.0.0/6', '124.0.0.0/7', '126.0.0.0/8', '128.0.0.0/1', '::/1', '8000::/1'
    )
    foreach ($exe in ($programs + $cmd)) {
        $name = 'ade-473-' + [Guid]::NewGuid()
        New-NetFirewallRule -Name $name -DisplayName $name -Direction Outbound -Action Block `
            -Enabled True -Profile Any -Program $exe -RemoteAddress $outsideLoopback | Out-Null
        $rules += $name
        $active = Get-NetFirewallRule -PolicyStore ActiveStore -Name $name
        $application = $active | Get-NetFirewallApplicationFilter
        if ($active.Action -ne 'Block' -or $active.Enabled -ne 'True' -or $application.Program -ine $exe) {
            throw 'The probe program has no active outbound block.'
        }
    }

    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $loopback = $listener.LocalEndpoint.ToString()
    foreach ($exe in $programs) {
        & $exe --connect-probe $remote
        if ($LASTEXITCODE -ne 4) {
            throw 'External canary was not blocked.'
        }
        & $exe --connect-probe $loopback
        if ($LASTEXITCODE -ne 0) {
            throw 'Loopback canary was not reachable.'
        }
    }
    $listener.Stop()
    $listener = $null
    Write-Output 'ADE-473 egress_after_block=denied loopback_after_block=connected'

    Copy-Item -LiteralPath $env:ADE_473_RELEASE_PATH -Destination $client -Force
    if ((Get-FileHash -LiteralPath $client -Algorithm SHA256).Hash -ine $env:ADE_473_RELEASE_SHA) {
        throw 'The staged executable differs from the verified release.'
    }
    $controlPassed = $true
    $env:ADE_473_ROOT = $root
    $env:ADE_473_NETWORK_PROVED = '1'
    & $probe
    $result = $LASTEXITCODE
} finally {
    Write-Output "ADE-473 network_control_passed=$($controlPassed.ToString().ToLowerInvariant())"
    if ($listener) {
        $listener.Stop()
    }
    try {
        Get-Process -Name claude -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -ieq $client } |
            Stop-Process -Force
        if (Test-Path -LiteralPath $root) {
            Remove-Item -LiteralPath $root -Force -Recurse
        }
    } finally {
        foreach ($name in $rules) {
            Remove-NetFirewallRule -Name $name
        }
    }
}
exit $result
