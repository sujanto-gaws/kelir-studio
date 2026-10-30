//! Phase 0's exit demo: the repository builds a `kelir` that names its version.

use std::process::Command;

#[test]
fn kelir_version_prints_the_binary_name_and_the_workspace_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_kelir"))
        .arg("--version")
        .output()
        .expect("the kelir binary runs");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        format!("kelir {}", env!("CARGO_PKG_VERSION"))
    );
}
