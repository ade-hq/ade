$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$failures = 0
function Invoke-AdeCases([string[]] $Arguments) {
    & cargo test --locked @Arguments
    if ($LASTEXITCODE -ne 0) { $script:failures += 1 }
}

$core = @('-p', 'ade-core', '--features', 'test-loopback,sandbox')
$roleTabs = $core + @('--test', 'claude_adapter', 'role_tabs::', '--')
foreach ($child in @('codex', 'qwen', 'control_approvals', 'limit_gates', 'move_by_hand',
                     'memory', 'window_close', 'role_recovery', 'wait', 'mail')) {
    $roleTabs += @('--skip', "role_tabs::${child}::")
}
Invoke-AdeCases $roleTabs
Invoke-AdeCases ($core + @('--test', 'conformance', 'accounts_registry::catalogue_sources::'))
Invoke-AdeCases ($core + @('--test', 'conformance', 'accounts_registry::claude_models::',
                         '--', '--skip', 'windows_registry_policy'))
Invoke-AdeCases ($core + @('--lib', 'ipc::control::tests::account_plan::model_window::'))
Invoke-AdeCases ($core + @('--lib', 'ipc::control::tests::account_plan::model_rows::'))
Invoke-AdeCases @('-p', 'ade-platform', '--lib',
                  'windows::policy::tests::policy_value_checks_existence_and_treats_denied_as_present',
                  '--', '--exact')
Invoke-AdeCases @('-p', 'ade-platform', '--test', 'windows_paths_shell_secrets',
                  'windows_shells_start', '--', '--exact')

foreach ($state in @('set', 'absent', 'unreadable')) {
    $root = 'Software\ADE-863-' + [guid]::NewGuid().ToString('N')
    $user = [Microsoft.Win32.Registry]::CurrentUser
    $owned = $user.CreateSubKey($root)
    $key = $null
    $aclKey = $null
    $restricted = $null
    $prepared = $false
    try {
        $policyPath = 'SOFTWARE\Policies\ClaudeCode'
        if ($state -ne 'absent') {
            $key = $owned.CreateSubKey($policyPath)
            $key.SetValue('Settings', '{"availableModels":["opus"]}', [Microsoft.Win32.RegistryValueKind]::String)
        }
        if ($state -eq 'unreadable') {
            $aclKey = $owned.OpenSubKey(
                $policyPath,
                [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree,
                [Security.AccessControl.RegistryRights]'ReadPermissions, ChangePermissions'
            )
            $restricted = [Microsoft.Win32.RegistryAclExtensions]::GetAccessControl($aclKey)
            $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
            $rule = [Security.AccessControl.RegistryAccessRule]::new(
                $sid, [Security.AccessControl.RegistryRights]::QueryValues,
                [Security.AccessControl.AccessControlType]::Deny
            )
            $restricted.AddAccessRule($rule)
            [Microsoft.Win32.RegistryAclExtensions]::SetAccessControl($aclKey, $restricted)
            $prepared = $true
        }
        $env:ADE_863_REGISTRY_ROOT = $root
        Invoke-AdeCases ($core + @('--test', 'conformance',
                                   "accounts_registry::claude_models::windows_registry_policy_$state",
                                   '--', '--exact', '--nocapture'))
    } finally {
        try {
            if ($prepared) {
                $restricted.RemoveAccessRuleSpecific($rule)
                [Microsoft.Win32.RegistryAclExtensions]::SetAccessControl($aclKey, $restricted)
            }
        } finally {
            if ($aclKey) { $aclKey.Dispose() }
            if ($key) { $key.Dispose() }
            $owned.Dispose()
            $user.DeleteSubKeyTree($root)
            Remove-Item Env:ADE_863_REGISTRY_ROOT -ErrorAction SilentlyContinue
        }
    }
}
if ($failures -ne 0) { throw "$failures ADE-863 test commands failed" }
