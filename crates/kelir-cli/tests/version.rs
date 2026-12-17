//! Phase 0's exit demo: the repository builds a `kelir` that names its version.

use std::process::Command;

#[test]
fn kelir_version_names_the_cli_the_format_and_the_kelir_range() {
    let output = Command::new(env!("CARGO_BIN_EXE_kelir"))
        .arg("--version")
        .output()
        .expect("the kelir binary runs");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        format!(
            "kelir {}\nKARF 1.0.0-draft\nKelir >=1.0.0 <2.0.0\nkelir-schema {}",
            env!("CARGO_PKG_VERSION"),
            studio_core::kelir_rules::schema_version()
        )
    );
}
