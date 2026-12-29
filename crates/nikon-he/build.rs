//! Compiles the C shim against a local LibRaw build (snapshot 202611 or later, the first with the Nikon HE decoder).
//! `LIBRAW_DIR` points at a LibRaw checkout built with `make -f Makefile.dist lib/libraw.a` (macOS/Linux) or
//! `nmake -f Makefile.msvc` (`lib\libraw_static.lib`, Windows MSVC); default `~/Documents/_vendor/LibRaw`.
//! LibRaw is LGPL-2.1 / CDDL-1.0 and never enters this repository.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=LIBRAW_DIR");
    println!("cargo:rerun-if-changed=shim.c");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let is_msvc = target_os == "windows" && target_env == "msvc";

    let dir = std::env::var_os("LIBRAW_DIR").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).expect("HOME or USERPROFILE");
        PathBuf::from(home).join("Documents").join("_vendor").join("LibRaw")
    });

    let lib = if is_msvc { dir.join("lib").join("libraw_static.lib") } else { dir.join("lib").join("libraw.a") };
    assert!(
        lib.is_file(),
        "nikon-he: {} not found; build LibRaw (snapshot 202611+) with `{}` or set LIBRAW_DIR",
        lib.display(),
        if is_msvc { "nmake -f Makefile.msvc" } else { "make -f Makefile.dist lib/libraw.a" }
    );
    println!("cargo:rerun-if-changed={}", lib.display());

    let mut build = cc::Build::new();
    build.file("shim.c").include(&dir).warnings(false);
    if is_msvc {
        build.define("LIBRAW_NODLL", None);
    } else {
        build.define("LIBRAW_NOTHREADS", None);
    }
    build.compile("lc_nikon_he_shim");

    println!("cargo:rustc-link-search=native={}", dir.join("lib").display());
    if is_msvc {
        println!("cargo:rustc-link-lib=static=libraw_static");
        println!("cargo:rustc-link-lib=ws2_32");
    } else {
        println!("cargo:rustc-link-lib=static=raw");
        println!("cargo:rustc-link-lib=z");
        println!("cargo:rustc-link-lib={}", if target_os == "macos" { "c++" } else { "stdc++" });
    }
}
