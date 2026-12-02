//! The two COM exports are marked PRIVATE: COM finds them by name with
//! GetProcAddress, so no import library needs them, and the linker stops
//! warning that they should be.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for name in ["DllGetClassObject", "DllCanUnloadNow"] {
            println!("cargo:rustc-cdylib-link-arg=/EXPORT:{name},PRIVATE");
        }
    }
}
