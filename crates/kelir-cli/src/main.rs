//! The `kelir` command. Phase 0 ships `--version` and nothing else (plan §5).

use clap::Parser;

/// Build Kelir applications as code.
#[derive(Parser)]
#[command(name = "kelir", version)]
struct Cli {}

fn main() {
    Cli::parse();
}
