//! Builds the thin Objective-C ScreenCaptureKit bridge on macOS. Other
//! platforms and cross `cargo check` runs skip the native compile.

fn main() {
    println!("cargo:rerun-if-changed=native/macos_capture.m");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }
    let host = std::env::var("HOST").unwrap_or_default();
    if !host.contains("apple-darwin") {
        // Cross `cargo check` on a non-macOS host: type-check the Rust side
        // without invoking a missing Apple SDK.
        return;
    }
    cc::Build::new()
        .file("native/macos_capture.m")
        .flag("-fobjc-arc")
        .warnings(false)
        .compile("palmpad_macos_capture");
    for framework in [
        "Foundation",
        "CoreGraphics",
        "CoreMedia",
        "CoreVideo",
        "ScreenCaptureKit",
        "VideoToolbox",
        "CoreAudio",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
