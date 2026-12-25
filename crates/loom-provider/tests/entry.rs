// Like the Service entry test, this makes Cargo stage the real binary for
// the CLI's sibling-process tests during workspace and headless CI.
#[test]
fn local_harness_requires_an_explicit_root() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_loom-local-harness"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing_root"));
}
