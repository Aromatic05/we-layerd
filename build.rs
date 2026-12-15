use std::{
    env, fs,
    path::{Path, PathBuf},
};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use std::process::Command;

include!("windows/ico_to_res.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-env-changed=WE_LAYERD_INSTALL_PREFIX");
        println!("cargo:rerun-if-changed=windows/we-layerd.manifest");
        println!("cargo:rerun-if-changed=windows/we-gui.ico");
        println!("cargo:rerun-if-changed=windows/ico_to_res.rs");
        let manifest_dir =
            PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"));
        let manifest_path = manifest_dir.join("windows/we-layerd.manifest");
        let ico_path = manifest_dir.join("windows/we-gui.ico");
        let ico_bytes = fs::read(&ico_path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", ico_path.display()));
        let res_bytes = compile_ico_to_res(&ico_bytes)
            .unwrap_or_else(|err| panic!("failed to compile {}: {err}", ico_path.display()));
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
        let res_path = out_dir.join("we-layerd-icon.res");
        fs::write(&res_path, res_bytes)
            .unwrap_or_else(|err| panic!("failed to write {}: {err}", res_path.display()));

        println!("cargo:rustc-link-arg-bin=we-layerd={}", res_path.display());
        println!("cargo:rustc-link-arg-bin=we-layerd=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=we-layerd=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
        let install_prefix = configured_install_prefix();
        println!("cargo:rustc-env=WE_LAYERD_INSTALL_PREFIX={}", install_prefix.display());
        return;
    }

    #[cfg(target_os = "macos")]
    {
        println!("cargo:rerun-if-changed=src/backend/web_bridge.js");
        println!("cargo:rerun-if-changed=src/backend/macos/bridge.mm");
        println!("cargo:rerun-if-changed=src/backend/macos/audio_macos.mm");
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
        generate_web_bridge_header(&out_dir);
        cc::Build::new()
            .cpp(true)
            .include(&out_dir)
            .file("src/backend/macos/bridge.mm")
            .file("src/backend/macos/audio_macos.mm")
            .flag("-std=c++17")
            .flag("-fobjc-arc")
            .compile("we_macos_bridge");
        println!("cargo:rustc-link-lib=framework=Cocoa");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=CoreAudio");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=WebKit");
        let install_prefix = configured_install_prefix();
        println!("cargo:rustc-env=WE_LAYERD_INSTALL_PREFIX={}", install_prefix.display());
        return;
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
    println!("cargo:rerun-if-changed=.gitmodules");
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_DIR");
    println!("cargo:rerun-if-env-changed=CEF_ROOT");
    println!("cargo:rerun-if-env-changed=CMAKE_BUILD_PARALLEL_LEVEL");
    println!("cargo:rerun-if-env-changed=WE_LAYERD_INSTALL_PREFIX");
    println!("cargo:rerun-if-env-changed=WE_LAYERD_PREBUILT_RENDERER_ROOT");

    let workspace_root =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"));
    let target_dir = cargo_target_dir(&workspace_root);
    let install_prefix = configured_install_prefix();
    if let Some(install_root) = env::var_os("WE_LAYERD_PREBUILT_RENDERER_ROOT").map(PathBuf::from) {
        validate_renderer_install(&install_root);
        if env::var("PROFILE").as_deref() == Ok("debug") {
            println!("cargo:rustc-env=WE_LAYERD_RENDERER_INSTALL_ROOT={}", install_root.display());
        }
        println!("cargo:rustc-env=WE_LAYERD_INSTALL_PREFIX={}", install_prefix.display());
        persist_install_prefix(&target_dir, &install_prefix)
            .expect("failed to persist configured install prefix");
        return;
    }

    let upstream_root = workspace_root.join("third_party/wallpaper-engine-renderer");
    if !upstream_root.exists() {
        panic!("missing upstream renderer repository at {}", upstream_root.display());
    }
    emit_upstream_rerun_hints(&upstream_root);

    let build_root = target_dir.join("we-renderer-upstream/build");
    let install_root = target_dir.join("we-renderer-upstream/install");
    ensure_recursive_submodules(&upstream_root);
    reset_cmake_cache_if_source_changed(&build_root, &upstream_root)
        .expect("failed to reset stale cmake cache");

    run(
        Command::new("cmake")
            .arg("-S")
            .arg(&upstream_root)
            .arg("-B")
            .arg(&build_root)
            .arg("-DCMAKE_BUILD_TYPE=Release")
            .arg(format!("-DCMAKE_INSTALL_PREFIX={}", install_root.display()))
            .arg("-DCMAKE_INSTALL_LIBDIR=lib")
            .arg("-DBUILD_WEWEB=ON"),
        "configure upstream wallpaper-engine-renderer",
    );

    ensure_cmake_cache_value(&build_root.join("CMakeCache.txt"), "BUILD_WEWEB:BOOL", "ON")
        .expect("failed to verify BUILD_WEWEB in CMakeCache.txt");

    let parallel_jobs = env::var("CMAKE_BUILD_PARALLEL_LEVEL").unwrap_or_else(|_| "1".into());
    for target in ["wallpaper-engine-renderer", "we-cef-helper"] {
        run(
            Command::new("cmake")
                .arg("--build")
                .arg(&build_root)
                .arg("--target")
                .arg(target)
                .arg("--parallel")
                .arg(&parallel_jobs),
            &format!("build upstream target {target}"),
        );
    }

    run(
        Command::new("cmake").arg("--install").arg(&build_root),
        &format!("install upstream wallpaper-engine-renderer into {}", install_root.display()),
    );

    let install_lib_dir = install_root.join("lib");
    let renderer_library = install_lib_dir.join("libwallpaper-engine-renderer.so");
    let cef_helper = install_lib_dir.join("we-cef-helper");

    for artifact in [&renderer_library, &cef_helper] {
        if !artifact.is_file() {
            panic!(
                "expected installed artifact at {}, but it was not produced",
                artifact.display()
            );
        }
    }

    for artifact in [&renderer_library, &cef_helper] {
        run(
            Command::new("strip").arg("--strip-unneeded").arg(artifact),
            &format!("strip {}", artifact.display()),
        );
    }

    if env::var("PROFILE").as_deref() == Ok("debug") {
        println!("cargo:rustc-env=WE_LAYERD_RENDERER_INSTALL_ROOT={}", install_root.display());
    }
    println!("cargo:rustc-env=WE_LAYERD_INSTALL_PREFIX={}", install_prefix.display());
    persist_install_prefix(&target_dir, &install_prefix)
        .expect("failed to persist configured install prefix");
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn validate_renderer_install(install_root: &Path) {
    for relative in ["lib/libwallpaper-engine-renderer.so", "lib/we-cef-helper"] {
        let artifact = install_root.join(relative);
        if !artifact.is_file() {
            panic!("missing prebuilt renderer artifact at {}", artifact.display());
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn emit_upstream_rerun_hints(upstream_root: &Path) {
    for path in [
        upstream_root.join("CMakeLists.txt"),
        upstream_root.join("src"),
        upstream_root.join("include"),
        upstream_root.join("standalone_layer_view"),
    ] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn run(command: &mut Command, description: &str) {
    let status = command.status().unwrap_or_else(|err| {
        panic!("failed to {}: {}", description, err);
    });
    if !status.success() {
        panic!("failed to {}: {}", description, status);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn reset_cmake_cache_if_source_changed(
    build_root: &Path,
    upstream_root: &Path,
) -> std::io::Result<()> {
    let cache_path = build_root.join("CMakeCache.txt");
    if !cache_path.exists() {
        return Ok(());
    }

    let cache = fs::read_to_string(&cache_path)?;
    let expected = upstream_root.display().to_string();
    let has_expected_source = cache
        .lines()
        .find(|line| line.starts_with("CMAKE_HOME_DIRECTORY:INTERNAL="))
        .map(|line| line.ends_with(&expected))
        .unwrap_or(false);
    if !has_expected_source {
        fs::remove_dir_all(build_root)?;
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn ensure_recursive_submodules(upstream_root: &Path) {
    run(
        Command::new("git")
            .arg("-C")
            .arg(upstream_root)
            .arg("submodule")
            .arg("update")
            .arg("--init")
            .arg("--recursive"),
        "initialize wallpaper-engine-renderer recursive submodules",
    );
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn ensure_cmake_cache_value(cache_path: &Path, key: &str, expected: &str) -> std::io::Result<()> {
    let cache = fs::read_to_string(cache_path)?;
    let prefix = format!("{key}=");
    let value = cache.lines().find_map(|line| line.strip_prefix(&prefix)).unwrap_or("");
    if value != expected {
        panic!("expected {key}={expected} in {}, got {:?}", cache_path.display(), value);
    }
    Ok(())
}

fn configured_install_prefix() -> PathBuf {
    let default_prefix = expand_tilde(PathBuf::from("~/.local"));
    let expanded = match env::var_os("WE_LAYERD_INSTALL_PREFIX") {
        Some(value) if !value.is_empty() => expand_tilde(PathBuf::from(value)),
        _ => default_prefix,
    };
    if !expanded.is_absolute() {
        panic!(
            "unsupported install prefix {}; expected an absolute path (for example ~/.local or /usr)",
            expanded.display()
        );
    }
    expanded
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn cargo_target_dir(workspace_root: &Path) -> PathBuf {
    match env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => {
            let path = PathBuf::from(dir);
            if path.is_absolute() { path } else { workspace_root.join(path) }
        }
        _ => workspace_root.join("target"),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn persist_install_prefix(target_dir: &Path, install_prefix: &Path) -> std::io::Result<()> {
    let path = target_dir.join("we-renderer-upstream/install-prefix.txt");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, install_prefix.display().to_string())
}

#[cfg(target_os = "macos")]
fn generate_web_bridge_header(out_dir: &Path) {
    use std::fmt::Write;

    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"));
    let js_path = manifest_dir.join("src/backend/web_bridge.js");
    let bytes = fs::read(&js_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", js_path.display()));
    let mut header = String::with_capacity(bytes.len() * 6 + 128);
    header.push_str("// Auto-generated from src/backend/web_bridge.js by build.rs.\n");
    header.push_str("#pragma once\n");
    header.push_str("static const char kWeWebBridgeInitScriptUtf8[] = {\n");
    for chunk in bytes.chunks(16) {
        header.push_str("    ");
        for &byte in chunk {
            let _ = write!(&mut header, "{}, ", byte as i8);
        }
        header.push('\n');
    }
    header.push_str("    0\n};\n");
    fs::write(out_dir.join("we_web_bridge_js.h"), header)
        .expect("failed to write generated we_web_bridge_js.h");
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .expect("HOME or USERPROFILE must be set")
}

fn expand_tilde(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        return home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    path
}
