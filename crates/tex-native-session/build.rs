use std::{env, path::PathBuf};

/// The shim is a freestanding shared object that is embedded in the crate and
/// preloaded into the TeX engine, so it is built here rather than linked.
fn main() {
    println!("cargo:rerun-if-changed=shim/forkserver.c");
    println!("cargo:rustc-check-cfg=cfg(native_checkpoints)");
    // Lets the tests cover what other systems do.
    println!("cargo:rerun-if-env-changed=LATEXD_WITHOUT_CHECKPOINTS");
    if env::var_os("LATEXD_WITHOUT_CHECKPOINTS").is_some() {
        return;
    }
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env_abi = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "linux" || env_abi != "gnu" {
        return;
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("forkserver.so");
    let status = cc::Build::new()
        .get_compiler()
        .to_command()
        .args(["-std=gnu11", "-O2", "-Wall", "-Wextra", "-fPIC", "-shared"])
        .args(["-fvisibility=hidden", "-o"])
        .arg(&output)
        .arg("shim/forkserver.c")
        .arg("-ldl")
        .status();
    match status {
        Ok(status) if status.success() => println!("cargo:rustc-cfg=native_checkpoints"),
        // Every document still builds without checkpoints, only cold.
        failure => println!("cargo:warning=native engine checkpoints disabled: {failure:?}"),
    }
}
