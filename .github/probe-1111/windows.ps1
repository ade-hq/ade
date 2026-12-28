$ErrorActionPreference = 'Stop'
$root = Join-Path $env:RUNNER_TEMP 'ade-1111'
$scratch = Join-Path $env:TEMP 'ade-1111-scratch'
$group = 'ADE1111 loopback fixture'
$rules = @()
$isolated = @{
    v4 = @('0.0.0.0-126.255.255.255', '128.0.0.0-255.255.255.255')
    v6 = @('::/128', '::2-ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff')
}
New-Item -ItemType Directory -Force $scratch, "$scratch\home", "$scratch\tmp",
    "$scratch\roaming", "$scratch\local" | Out-Null
$info = [System.Diagnostics.ProcessStartInfo]::new()
$info.FileName = (Get-Command node.exe).Source
$info.UseShellExecute = $false
$info.Environment.Clear()
foreach ($name in @('SystemRoot', 'WINDIR', 'ProgramFiles', 'ProgramData', 'ComSpec',
    'PATH', 'OS', 'PATHEXT', 'SystemDrive')) {
    $value = [Environment]::GetEnvironmentVariable($name)
    if ($null -ne $value) { $info.Environment[$name] = $value }
}
$info.Environment['HOME'] = "$scratch\home"
$info.Environment['USERPROFILE'] = "$scratch\home"
$info.Environment['TEMP'] = "$scratch\tmp"
$info.Environment['TMP'] = "$scratch\tmp"
$info.Environment['APPDATA'] = "$scratch\roaming"
$info.Environment['LOCALAPPDATA'] = "$scratch\local"
foreach ($argument in @(
    (Join-Path $env:GITHUB_WORKSPACE '.github\probe-1111\run-group.mjs'),
    $env:CASES, (Join-Path $root 'claude.exe'), $env:VERSION, $env:GROUP, $scratch
)) { $info.ArgumentList.Add($argument) }
try {
    # The hosted VM is disposable. A host-wide block covers descendants even
    # when a CLI executable is copied into the enrolled account's directory.
    if (@(Get-NetFirewallProfile -PolicyStore ActiveStore | Where-Object Enabled -ne 'True').Count -ne 0) {
        throw 'The active firewall profiles must be enabled'
    }
    foreach ($family in @('v4', 'v6')) {
        $name = "ADE1111-$family"
        New-NetFirewallRule -Name $name -DisplayName $name -Group $group -Profile Any `
            -Direction Outbound -Action Block -RemoteAddress $isolated[$family] | Out-Null
        $rules += $name
        $rule = Get-NetFirewallRule -PolicyStore ActiveStore -Name $name
        if ($rule.Enabled -ne 'True' -or $rule.Action -ne 'Block' -or $rule.Direction -ne 'Outbound') {
            throw 'The loopback-only firewall rule is not active'
        }
    }
    $process = [System.Diagnostics.Process]::Start($info)
    if (!$process.WaitForExit(470000)) {
        $process.Kill($true)
        throw 'The bounded observation group did not exit'
    }
    $probeExit = $process.ExitCode
} finally {
    foreach ($name in $rules) {
        Remove-NetFirewallRule -Name $name
    }
}
exit $probeExit
