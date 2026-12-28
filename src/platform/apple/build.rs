fn main() {
    // Non-Apple hosts can type-check Rust. Linking requires the native Xcode SDK.
    if !cfg!(target_os = "macos") {
        return;
    }
    if let Ok(os @ ("ios" | "macos")) = std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        compile_manager(os);
        link_manager(os);
    }
}

fn compile_manager(os: &str) {
    let mut build = cc::Build::new();
    build.file("../apple/import.mm");
    if os == "ios" {
        build.file("../ios/input.mm");
    }
    if cfg!(feature = "packet-tunnel") {
        build.files([
            "../apple/tunnel/manager.mm",
            "../apple/tunnel/control_socket.mm",
            "../apple/tunnel/activation.mm",
        ]);
    }
    build
        .cpp(true)
        .std("c++17")
        .flag("-fobjc-arc")
        .cargo_metadata(false)
        .compile("blazer-apple-host");
}

fn link_manager(os: &str) {
    let output = std::env::var("OUT_DIR").expect("Cargo sets OUT_DIR for the build script");
    println!("cargo:rustc-link-search=native={output}");
    println!("cargo:rustc-link-lib=static:+whole-archive=blazer-apple-host");
    println!("cargo:rustc-link-lib=c++");
    if cfg!(feature = "packet-tunnel") {
        println!("cargo:rustc-link-lib=framework=NetworkExtension");
    }
    link_ui(os);
    println!("cargo:rerun-if-changed=../apple/import.mm");
    println!("cargo:rerun-if-changed=../apple/import.h");
    println!("cargo:rerun-if-changed=../ios/input.mm");
    println!("cargo:rerun-if-changed=../apple/tunnel");
}

fn link_ui(os: &str) {
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=Vision");
    println!("cargo:rustc-link-lib=framework=ImageIO");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
    if os == "macos" {
        println!("cargo:rustc-link-lib=framework=AppKit");
        if cfg!(feature = "packet-tunnel") {
            println!("cargo:rustc-link-lib=framework=SystemExtensions");
        }
    } else {
        println!("cargo:rustc-link-lib=framework=UIKit");
        println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
        println!("cargo:rustc-link-lib=framework=PhotosUI");
    }
}
