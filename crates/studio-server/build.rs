//! With the `ui` feature the pages go into the binary, so they must be built.

fn main() {
    println!("cargo::rerun-if-changed=../../packages/studio-ui/dist");
    let wanted = std::env::var_os("CARGO_FEATURE_UI").is_some();
    if wanted && !std::path::Path::new("../../packages/studio-ui/dist/index.html").is_file() {
        println!(
            "cargo::error=the `ui` feature needs the built pages: \
             run scripts/wasm.sh, then `npm ci && npm run build` in packages/studio-ui"
        );
    }
}
