use std::{env, path::PathBuf, process::Command};

fn main() {
    let target = env::var("TARGET").unwrap();
    if matches!(
        env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("windows" | "linux")
    ) {
        return;
    }
    assert_eq!(
        target, "aarch64-apple-darwin",
        "Supported targets are Apple Silicon macOS, Windows and Linux."
    );
    let sources = [
        "native/Audio.swift",
        "native/Playback.swift",
        "native/Shortcut.swift",
        "native/Window.swift",
        "native/Device.swift",
    ];
    for source in sources {
        println!("cargo:rerun-if-changed={source}");
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let library = output.join("libCueNative.a");
    let compiler = xcrun(&["--find", "swiftc"]);
    let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-path"]);
    // Invalidate the cached linker path when Xcode replaces a versioned SDK.
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!(
        "cargo:rerun-if-changed={}",
        sdk.join("SDKSettings.plist").display()
    );
    let status = Command::new(&compiler)
        .args([
            "-emit-library",
            "-static",
            "-parse-as-library",
            "-O",
            "-swift-version",
            "5",
            "-target",
            "arm64-apple-macosx26.0",
            "-module-name",
            "CueNative",
            "-module-cache-path",
        ])
        .arg(output.join("swift-cache"))
        .arg("-sdk")
        .arg(&sdk)
        .arg("-o")
        .arg(&library)
        .args(sources)
        .status()
        .expect("Unable to run swiftc");
    assert!(status.success(), "Native macOS adapters failed to build");
    let swift_libs = compiler.parent().unwrap().join("../lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-search=native={}", swift_libs.display());
    let clang_runtime =
        xcrun(&["clang", "-print-resource-dir"]).join("lib/darwin/libclang_rt.osx.a");
    println!("cargo:rustc-link-arg={}", clang_runtime.display());
    println!("cargo:rustc-link-arg=-isysroot");
    println!("cargo:rustc-link-arg={}", sdk.display());
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-arg=-mmacosx-version-min=26.0");
    println!("cargo:rustc-link-lib=static=CueNative");
    for framework in [
        "AppKit",
        "Carbon",
        "CoreGraphics",
        "Foundation",
        "WebKit",
        "CoreAudio",
        "Metal",
        "AudioToolbox",
        "AVFoundation",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn xcrun(arguments: &[&str]) -> PathBuf {
    let output = Command::new("xcrun")
        .args(arguments)
        .output()
        .expect("Xcode command line tools are required");
    assert!(output.status.success(), "xcrun failed for {arguments:?}");
    PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
}
