//! The stub as a program, for the studio's browser tests. It prints its
//! address and serves a tenant the signed-in account owns, until it is stopped.

use kelir_stub::{Stub, ours};

fn main() {
    let mut state = ours();
    state.roles = vec!["ROLE-ADMIN".into(), "ROLE-BUYER".into()];
    let stub = Stub::start(state);
    println!("{}", stub.url);
    loop {
        std::thread::park();
    }
}
