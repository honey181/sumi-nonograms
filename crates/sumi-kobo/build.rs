fn main() {
    println!("cargo:rerun-if-changed=csrc/fbink_shim.c");

    // Link static FBInk + our C shim ONLY when targeting ARM Linux (Kobo Libra Colour).
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    if target_os == "linux" && target_arch == "arm" {
        let lib_dir = std::env::var("SUMI_FBINK_LIBDIR").unwrap_or_else(|_| {
            // Default to workspace `.toolchain/FBInk/arm_obj`
            let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            manifest
                .parent()
                .and_then(|p| p.parent())
                .unwrap()
                .join(".toolchain")
                .join("FBInk")
                .join("arm_obj")
                .to_string_lossy()
                .into_owned()
        });
        println!("cargo:rustc-link-search=native={}", lib_dir);
        println!("cargo:rustc-link-lib=static=fbink_shim");
        println!("cargo:rustc-link-lib=static=fbink");
    }
}
