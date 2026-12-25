#[test]
fn service_requires_an_explicit_root() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_loomterm-service"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing_root"));
}
