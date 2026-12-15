use std::{env, fs, path::PathBuf};

include!("../../windows/ico_to_res.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest_dir =
            PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"));
        let windows_dir = manifest_dir.join("../../windows");
        let manifest_path = windows_dir.join("we-layerd.manifest");
        let ico_path = windows_dir.join("we-gui.ico");
        let ico_helper_path = windows_dir.join("ico_to_res.rs");

        println!("cargo:rerun-if-changed={}", manifest_path.display());
        println!("cargo:rerun-if-changed={}", ico_path.display());
        println!("cargo:rerun-if-changed={}", ico_helper_path.display());

        let ico_bytes = fs::read(&ico_path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", ico_path.display()));
        let res_bytes = compile_ico_to_res(&ico_bytes)
            .unwrap_or_else(|err| panic!("failed to compile {}: {err}", ico_path.display()));
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
        let res_path = out_dir.join("we-gui-icon.res");
        fs::write(&res_path, res_bytes)
            .unwrap_or_else(|err| panic!("failed to write {}: {err}", res_path.display()));

        println!("cargo:rustc-link-arg-bin=we-gui={}", res_path.display());
        println!("cargo:rustc-link-arg-bin=we-gui=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=we-gui=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
    }
}
