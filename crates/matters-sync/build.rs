//! Which libcrux backends this build compiles in, for the backend
//! equivalence tests (#300, `src/backend_equivalence.rs`). This mirrors the
//! build scripts of libcrux-ml-kem and libcrux-ml-dsa 0.0.11: NEON
//! (`simd128`) on every aarch64 build and AVX2 (`simd256`) on every x86_64
//! build, unless `LIBCRUX_DISABLE_SIMD128` or `LIBCRUX_DISABLE_SIMD256` is
//! set (or forced on by the matching `LIBCRUX_ENABLE_*`). Production code
//! does not read these: libcrux picks its backend at run time.
//!
//! libcrux's own build scripts do not declare those variables, so a build
//! with another setting needs its own target directory, as CI uses.

use std::env;

fn main() {
    for var in [
        "LIBCRUX_DISABLE_SIMD128",
        "LIBCRUX_DISABLE_SIMD256",
        "LIBCRUX_ENABLE_SIMD128",
        "LIBCRUX_ENABLE_SIMD256",
    ] {
        println!("cargo::rerun-if-env-changed={var}");
    }
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(libcrux_simd128)");
    println!("cargo::rustc-check-cfg=cfg(libcrux_simd256)");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let set = |var: &str| matches!(env::var(var).as_deref(), Ok("1" | "y" | "Y"));
    if (arch == "aarch64" || set("LIBCRUX_ENABLE_SIMD128")) && !set("LIBCRUX_DISABLE_SIMD128") {
        println!("cargo::rustc-cfg=libcrux_simd128");
    }
    if (arch == "x86_64" || set("LIBCRUX_ENABLE_SIMD256")) && !set("LIBCRUX_DISABLE_SIMD256") {
        println!("cargo::rustc-cfg=libcrux_simd256");
    }
}
