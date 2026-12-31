use std::process::Command;

#[test]
fn monitor_rejects_startup_options() {
    let output = Command::new(env!("CARGO_BIN_EXE_apex-dsuctl"))
        .args(["status", "--simulate"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("require start"));
}
