//! The `kelir` command. Phase 0 ships `--version` and nothing else (plan §5).

use clap::Parser;

/// What `--version` reports (CLI Specification, global options). `kelir-schema`
/// joins it with K1 in Phase 1.
const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "\nKARF 1.0.0-draft\nKelir >=1.0.0 <2.0.0"
);

/// Build Kelir applications as code.
#[derive(Parser)]
#[command(name = "kelir", version, long_version = LONG_VERSION)]
struct Cli {}

fn main() {
    Cli::parse();
}
