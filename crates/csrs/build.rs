//! Records the compiler version, which `plugin!` embeds in every plugin
//! (see `csrs_abi::manifest::BUILD_SYMBOL`).
fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    println!("cargo:rustc-env=CSRS_RUSTC={version}");
    println!("cargo:rerun-if-env-changed=RUSTC");
}
