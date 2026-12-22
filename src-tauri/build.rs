fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    println!("cargo:rustc-env=TARGET_TRIPLE={target}");
    // Whisper lyrics: the `whisper` feature, where whisper-rs is built (not
    // Windows ARM64, where ggml refuses MSVC).
    println!("cargo::rustc-check-cfg=cfg(tarn_whisper)");
    if std::env::var_os("CARGO_FEATURE_WHISPER").is_some() && target != "aarch64-pc-windows-msvc" {
        println!("cargo:rustc-cfg=tarn_whisper");
    }
    println!("cargo::rustc-check-cfg=cfg(tarn_vulkan)");
    if std::env::var_os("CARGO_FEATURE_VULKAN").is_some() && !target.contains("apple") {
        println!("cargo:rustc-cfg=tarn_vulkan");
    }
    // oboe (audio) is C++ and is built without a C++ runtime; Android's libc
    // does not provide one, so link libc++ statically or the .so fails to
    // load (`cannot locate symbol "__cxa_pure_virtual"`).
    if target.contains("android") {
        println!("cargo:rustc-link-arg-cdylib=-lc++_static");
        println!("cargo:rustc-link-arg-cdylib=-lc++abi");
    }
    // The GPUI build links gpui's own Windows manifest (DPI awareness,
    // Common Controls v6). Two MANIFEST resources fail the MSVC link
    // (CVT1100), so Tauri leaves its manifest out when `native` is on.
    if target.contains("windows") && std::env::var_os("CARGO_FEATURE_NATIVE").is_some() {
        let win = tauri_build::WindowsAttributes::new_without_app_manifest();
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(win))
            .expect("tauri build");
    } else {
        tauri_build::build();
    }
}

