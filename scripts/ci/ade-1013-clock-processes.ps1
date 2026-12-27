param(
    [string]$TestProcess,
    [string]$Snapshot
)
$ErrorActionPreference = 'Stop'

if ($TestProcess) {
    $processId = [int]$TestProcess
    $chain = @()
    while ($processId -gt 0) {
        $entry = Get-CimInstance Win32_Process -Filter "ProcessId = $processId"
        if (-not $entry) { throw "Cannot find live process $processId before cutoff" }
        $chain += [pscustomobject]@{ name = $entry.Name; id = $entry.ProcessId }
        if ($entry.Name -eq 'node.exe') { break }
        $processId = $entry.ParentProcessId
    }
    foreach ($name in 'cargo.exe', 'bash.exe', 'node.exe') {
        if ($name -notin $chain.name) { throw "$name is missing from the test process chain" }
    }
    ConvertTo-Json -InputObject $chain | Set-Content -LiteralPath $Snapshot
    exit 0
}

function Confirm-Exited($Name, $ProcessId) {
    $running = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    Write-Host "$Name PID $ProcessId alive=$([bool]$running)"
    return [bool]$running
}

$survivors = @()
if ($Snapshot) {
    foreach ($process in (Get-Content -LiteralPath $Snapshot -Raw | ConvertFrom-Json)) {
        if (Confirm-Exited $process.name $process.id) { $survivors += $process.name }
    }
    $scenes = @('cutoff')
} else {
    $scenes = @('slow-red', 'breaks', 'hangs', 'green', 'known-only', 'known-and-new')
}

foreach ($scene in $scenes) {
    $first = Get-Content -LiteralPath "out/$scene/2-rust.disk.jsonl" -TotalCount 1 | ConvertFrom-Json
    if ($first.kind -ne 'start' -or -not $first.pid) { throw "Missing sampler PID in $scene" }
    if (Confirm-Exited "$scene sampler (node.exe)" $first.pid) { $survivors += "$scene sampler" }
}

if ($survivors.Count) { throw "Processes survived the test step: $survivors" }
