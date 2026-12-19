//! Compiles `native/ear.swift` (microphone + Apple speech recognition) into a
//! static library and links it, with the Swift runtime, into the binary.

use std::path::PathBuf;
use std::process::Command;

fn xcrun(args: &[&str]) -> String {
    let out = Command::new("xcrun")
        .args(args)
        .output()
        .expect("xcrun (install the Xcode command line tools)");
    assert!(out.status.success(), "xcrun {args:?} failed");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native/ear.swift");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        other => other,
    }
    .to_string();
    // Older macOS still runs; the speech code is behind availability checks
    // and the app falls back to the cloud transcriber.
    let target = format!("{arch}-apple-macos14.0");
    let lib = out.join("libletmedive_ear.a");
    // `--sdk macosx` keeps the SDK from the selected Xcode; without it xcrun
    // can return the Command Line Tools SDK, whose newer Swift stubs the
    // selected linker can't read.
    let status = Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "swiftc",
            "-emit-library",
            "-static",
            "-parse-as-library",
        ])
        .args(["-swift-version", "5", "-O", "-module-name", "LetmediveEar"])
        .args(["-target", &target, "native/ear.swift", "-o"])
        .arg(&lib)
        .status()
        .expect("swiftc");
    assert!(status.success(), "compiling native/ear.swift failed");

    let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-path"]);
    let swiftc = PathBuf::from(xcrun(&["-f", "swiftc"]));
    let toolchain_lib = swiftc.parent().unwrap().join("../lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=letmedive_ear");
    println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    println!("cargo:rustc-link-search=native={}", toolchain_lib.display());
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    for framework in [
        "Speech",
        "AVFoundation",
        "AVFAudio",
        "CoreMedia",
        "Foundation",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
