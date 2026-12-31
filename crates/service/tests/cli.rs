use std::process::Command;

#[test]
fn conflicting_sources_exit_with_a_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_apex-dsud"))
        .args(["--simulate", "--replay", "sample.txt"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("choose exactly one source"));
}
