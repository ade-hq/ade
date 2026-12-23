#requires -Version 7.4
# The Windows installer: the desktop window with the core beside it, for the current user, unsigned
# (platform.md 9.4). The default tauri.conf.json declares no core; only this script stages one and
# passes the file that declares it, app/src-tauri/tauri.nsis.conf.json.
#
#   pwsh scripts/bundle-windows.ps1      after `bun install --frozen-lockfile`, with
#                                        ADE_BUILD_RELEASE set
#
# Writes artifacts/desktop/ADE-windows-x64-setup.exe. The Tauri command downloads NSIS 3.13 and its
# own NSIS plugin, both checked against hashes it carries, and Microsoft's WebView2 bootstrapper,
# which Microsoft offers only as its newest version.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Invoke-Tool([string] $program, [string[]] $arguments) {
    & $program @arguments
    if ($LASTEXITCODE -ne 0) { throw "$program ended with exit code $LASTEXITCODE" }
}

# A program that needs vcruntime140.dll does not start on a Windows without Visual C++'s package.
function Assert-NoRuntimeDll([string] $program) {
    $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($program))
    if ($text.Contains('VCRUNTIME140', [StringComparison]::Ordinal)) {
        throw "$program needs vcruntime140.dll; does RUSTFLAGS override the static runtime?"
    }
}

if (-not $IsWindows) { throw 'This script builds on Windows only' }
if ($env:ADE_BUILD_RELEASE -notmatch '^[1-9][0-9]{0,8}$') {
    throw 'Set ADE_BUILD_RELEASE to a positive integer that grows with every build (CI: the run number)'
}

$target = 'x86_64-pc-windows-msvc'
$overlay = 'app/src-tauri/tauri.nsis.conf.json'
$staged = 'app/src-tauri/binaries'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    # The build id compiled into the core and the window (crates/ade-platform/src/build_id.rs).
    if (-not $env:ADE_BUILD_COMMIT) {
        $env:ADE_BUILD_COMMIT = Invoke-Tool git @('rev-parse', 'HEAD')
    }
    $output = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR ? $env:CARGO_TARGET_DIR : 'target', $PWD.Path)
    $built = Join-Path $output "$target/release"

    Invoke-Tool node @(
        'node_modules/vite/bin/vite.js', 'build', '--config', 'ui/vite.config.ts', '--logLevel', 'warn')
    # Tauri links the runtime into the window by itself; the core is a plain cargo build.
    Invoke-Tool cargo @(
        'build', '--locked', '--release', '-p', 'ade-core', '--bin', 'ade-core',
        '--target', $target, '--target-dir', $output,
        '--config', "target.$target.rustflags=['-C', 'target-feature=+crt-static']")
    Assert-NoRuntimeDll "$built/ade-core.exe"

    New-Item -ItemType Directory -Force $staged | Out-Null
    Copy-Item "$built/ade-core.exe" "$staged/ade-core-$target.exe"
    # An installer of an earlier build must not pass for this one.
    Remove-Item "$built/bundle/nsis/*-setup.exe" -ErrorAction Ignore

    $env:CARGO_TARGET_DIR = $output
    Invoke-Tool node @(
        'node_modules/@tauri-apps/cli/tauri.js', 'build', '--ci', '--target', $target,
        '--bundles', 'nsis', '--config', $overlay, '--', '--locked')
    Assert-NoRuntimeDll "$built/ade-desktop.exe"

    $setup = @(Get-ChildItem "$built/bundle/nsis/*-setup.exe")
    if ($setup.Count -ne 1) { throw "The bundler made $($setup.Count) installers, not one" }
    New-Item -ItemType Directory -Force 'artifacts/desktop' | Out-Null
    $result = Copy-Item $setup[0] 'artifacts/desktop/ADE-windows-x64-setup.exe' -PassThru
    foreach ($file in "$built/ade-desktop.exe", "$built/ade-core.exe", $result.FullName) {
        '{0}: {1:N1} MB' -f (Split-Path $file -Leaf), ((Get-Item $file).Length / 1MB)
    }
    "SHA-256: $((Get-FileHash $result.FullName -Algorithm SHA256).Hash.ToLowerInvariant())"
}
finally {
    Remove-Item $staged -Recurse -Force -ErrorAction Ignore
    Pop-Location
}
