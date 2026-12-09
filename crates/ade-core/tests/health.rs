use std::process::Command;

#[test]
fn health_prints_json_and_exits_successfully() {
    let output = Command::new(env!("CARGO_BIN_EXE_ade-core"))
        .arg("--health")
        .output()
        .expect("start ade-core");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"{\"status\":\"ok\"}\n");
    assert!(output.stderr.is_empty());
}
