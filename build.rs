//! Compile the C shim and link the system MuPDF (Ubuntu: `libmupdf-dev`).
//! `MUPDF_INCLUDE_DIR` and `MUPDF_LIB_DIR` point elsewhere if needed.

fn main() {
    println!("cargo:rerun-if-changed=csrc/shim.c");
    println!("cargo:rerun-if-env-changed=MUPDF_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=MUPDF_LIB_DIR");
    let mut shim = cc::Build::new();
    shim.file("csrc/shim.c").warnings(true);
    // fz_try uses setjmp. Locals that must survive it are marked with fz_var,
    // which the compiler cannot see, so it still warns.
    shim.flag_if_supported("-Wno-clobbered");
    if let Ok(dir) = std::env::var("MUPDF_INCLUDE_DIR") {
        shim.include(dir);
    }
    shim.compile("ghostpdf_shim");
    if let Ok(dir) = std::env::var("MUPDF_LIB_DIR") {
        println!("cargo:rustc-link-search=native={dir}");
    }
    println!("cargo:rustc-link-lib=mupdf");
}
