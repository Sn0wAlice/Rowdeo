//! Without the feature `bundled`, links the DuckDB that its authors compiled, found in
//! `DUCKDB_LIB_DIR`: compiling it takes most of the time of a package. `scripts/duckdb.ts` of the
//! extension downloads it and checks it.

use std::env;

fn main() {
    println!("cargo:rerun-if-changed=src/extensions.cpp");
    println!("cargo:rerun-if-env-changed=DUCKDB_LIB_DIR");
    if env::var_os("CARGO_FEATURE_BUNDLED").is_some() {
        return;
    }
    let folder = env::var("DUCKDB_LIB_DIR").expect("DUCKDB_LIB_DIR, or the feature `bundled`");
    // Whole, or the linker drops it: nothing calls it.
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file("src/extensions.cpp")
        .link_lib_modifier("+whole-archive")
        .compile("rowdeo_duckdb_extensions");
    println!("cargo:rustc-link-search=native={folder}");
    // Not bundled in the library of this crate, which comes before the file above: some linkers only
    // look for a name in what comes after.
    for name in ["core_functions", "icu", "json", "parquet"] {
        println!("cargo:rustc-link-lib=static:-bundle={name}_extension");
    }
    if env::var("CARGO_CFG_WINDOWS").is_ok() {
        for name in ["bcrypt", "rstrtmgr", "ws2_32"] {
            println!("cargo:rustc-link-lib=dylib={name}");
        }
    }
}
