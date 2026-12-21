//! 在 macOS 上编译 Objective-C shim 并链接系统框架；其他平台不做任何事。

fn main() {
    println!("cargo:rerun-if-changed=src/shim.m");
    println!("cargo:rerun-if-changed=src/shim.h");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    cc::Build::new()
        .file("src/shim.m")
        .include("src")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .flag_if_supported("-Wno-unused-parameter")
        .compile("wencode_macos_shim");

    // 系统框架（系统自带，不需要第三方库）。
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=WebKit");
    println!("cargo:rustc-link-lib=framework=QuartzCore");
    println!("cargo:rustc-link-lib=objc");
}
