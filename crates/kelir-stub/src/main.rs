//! The stub as a program, for the studio's browser tests. It prints its
//! address and serves a tenant the signed-in account owns, until it is stopped.

use kelir_stub::{Stub, ours};

fn main() {
    let mut state = ours();
    state.roles = vec!["ROLE-ADMIN".into(), "ROLE-BUYER".into()];
    // The action's tests ask for a Kelir the CLI does not support.
    if let Ok(version) = std::env::var("KELIR_STUB_VERSION") {
        state.version = version;
    }
    // And for an account that lacks a grant, so that a plan is blocked.
    if let Ok(without) = std::env::var("KELIR_STUB_WITHOUT") {
        state.permissions.retain(|p| *p != without);
    }
    let stub = Stub::start(state);
    println!("{}", stub.url);
    loop {
        std::thread::park();
    }
}
