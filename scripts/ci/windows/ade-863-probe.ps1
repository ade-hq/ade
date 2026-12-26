$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$cases = @(
  @{ Target = 'claude_adapter'; Name = 'role_tabs::model_options_follows_account_selection_without_starting_an_agent' },
  @{ Target = 'conformance'; Name = 'accounts_registry::catalogue_sources::an_unusable_claude_home_supplies_neither_default_nor_catalogue' }
)
$failures = 0
foreach ($case in $cases) {
    & cargo test --locked -p ade-core --features test-loopback,sandbox --test $case.Target $case.Name -- --exact --nocapture
    if ($LASTEXITCODE -ne 0) { $failures += 1 }
}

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
        & cargo test --locked -p ade-core --features test-loopback,sandbox --test conformance "accounts_registry::claude_models::windows_registry_policy_$state" -- --exact --nocapture
        if ($LASTEXITCODE -ne 0) { $failures += 1 }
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
