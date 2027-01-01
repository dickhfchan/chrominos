//! Builds the libavcodec shim for decoding on the GPU (ADR-0082) on Linux,
//! where the development files are installed. Without them the crate still
//! builds, and video is decoded in software.

fn main() {
    println!("cargo:rustc-check-cfg=cfg(vaapi)");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=csrc/vaapi.c");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    #[cfg(target_os = "linux")]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux") {
        vaapi();
    }
}

#[cfg(target_os = "linux")]
fn vaapi() {
    let probe = |lib: &str, version: &str| pkg_config::Config::new().atleast_version(version).cargo_metadata(false).probe(lib);
    // FFmpeg 6.1 and later.
    let (Ok(codec), Ok(util), Ok(va)) = (probe("libavcodec", "60.31"), probe("libavutil", "58.29"), probe("libva", "1.0")) else {
        return;
    };
    let built = cc::Build::new()
        .file("csrc/vaapi.c")
        .includes(codec.include_paths.iter().chain(&util.include_paths).chain(&va.include_paths))
        .std("c11")
        .cargo_warnings(false)
        .try_compile("chrominos_vaapi");
    if built.is_err() {
        println!("cargo:warning=the libavcodec shim does not build: video is decoded in software");
        return;
    }
    for path in codec.link_paths.iter().chain(&util.link_paths).chain(&va.link_paths) {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    println!("cargo:rustc-link-lib=avcodec");
    println!("cargo:rustc-link-lib=avutil");
    println!("cargo:rustc-link-lib=va");
    println!("cargo:rustc-cfg=vaapi");
}
