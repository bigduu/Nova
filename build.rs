use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(nova_desktop)");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    if matches!(os.as_str(), "macos" | "windows")
        || (os == "linux" && env::var_os("CARGO_FEATURE_LINUX_DESKTOP").is_some())
    {
        println!("cargo:rustc-cfg=nova_desktop");
    }
    if os != "macos" {
        return;
    }
    // ScreenCaptureKit and the voice bridge use the OS Swift runtime.
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("unsupported macOS architecture {other}"),
    };
    let voice = "src/overlay/mac/Voice.swift";
    println!("cargo:rerun-if-changed={voice}");
    let object = out.join("Voice.o");
    let status = Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "swiftc",
            "-parse-as-library",
            "-O",
            "-target",
        ])
        .arg(format!("{arch}-apple-macosx14.0"))
        .args(["-emit-object", voice, "-o"])
        .arg(&object)
        .status()
        .expect("compile the Nova voice bridge with swiftc");
    assert!(status.success(), "Nova voice bridge compilation failed");
    println!("cargo:rustc-link-arg-bin=nova={}", object.display());

    // The standalone CLI has no .app wrapper. macOS also requires usage
    // descriptions in its Mach-O before either permission can be requested.
    println!("cargo:rerun-if-changed=packaging/macos/Info.plist");
    let plist = out.join("Info.plist");
    let version = env!("CARGO_PKG_VERSION");
    let info = include_str!("packaging/macos/Info.plist")
        .replace("@VERSION@", version)
        .replace("@BUNDLE_VERSION@", version)
        .replace("@SHORT_VERSION@", version);
    fs::write(&plist, info).expect("write standalone privacy descriptions");
    println!(
        "cargo:rustc-link-arg-bin=nova=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );
}
