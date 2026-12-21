fn main() {
    println!("cargo:rerun-if-changed=src/query/icu.c");
    cc::Build::new().file("src/query/icu.c").compile("yax_icu");
    println!("cargo:rustc-link-lib=icui18n");
    println!("cargo:rustc-link-lib=icuuc");
}
