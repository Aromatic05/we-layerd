use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest_path = PathBuf::from(
            env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
        )
        .join("../../windows/we-layerd.manifest");
        println!("cargo:rerun-if-changed={}", manifest_path.display());
        println!("cargo:rustc-link-arg-bin=we-gui=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=we-gui=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
    }
}
