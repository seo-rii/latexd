//! Sets the size of the stack in linear memory. TeX recurses deeply, and the
//! default of 1 MiB would end long before the stack of the browser does.

const STACK_BYTES: u32 = 16 << 20;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("wasm") {
        println!("cargo:rustc-cdylib-link-arg=-zstack-size={STACK_BYTES}");
    }
}
