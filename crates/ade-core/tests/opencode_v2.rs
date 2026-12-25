use ade_core::{
    clients::{ClientAdapter, ClientFamily},
    wire::accounts::AccountClient,
};

#[test]
fn opencode2_is_a_stored_client_that_starts_on_linux_alone() {
    let client = AccountClient::OpenCode2;
    let definition = client.definition();
    assert_eq!(definition.family, ClientFamily::OpenCode);
    assert_eq!(definition.adapter, ClientAdapter::OpenCode2V1);
    assert!(definition.description.en().contains("OpenCode 2 plugins"));
    assert!(definition.description.ru().contains("плагинов OpenCode 2"));
    assert_eq!(
        definition.launch_available,
        ade_platform::host_os() == ade_platform::HostOs::Linux
    );
    assert!(AccountClient::REGISTERED.contains(&client));
    assert!(!AccountClient::ALL.contains(&client));
}

#[test]
fn shell_hook_restores_default_and_explicit_owner_configuration_for_nested_tools() {
    use std::{path::Path, process::Command};

    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/opencode/v2/tool-env.mjs");
    for (pin, config) in [
        ("2.4.1", "default"),
        ("2.4.1", "explicit"),
        ("2.5.1", "default"),
        ("2.5.1", "explicit"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let status = Command::new("node")
            .current_dir(root.path())
            .arg(&script)
            .arg(root.path())
            .args([pin, config])
            .status()
            .unwrap();
        assert!(status.success(), "tool environment at {pin} ({config})");
    }
}

#[test]
fn a_persons_server_that_takes_no_connection_holds_the_clients_next_try() {
    use std::{path::Path, process::Command};

    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/opencode/v2/retry-hold.mjs");
    let status = Command::new("node").arg(&script).status().unwrap();
    assert!(status.success(), "the plugin's hook on retries");
}
