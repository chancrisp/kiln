//! Prints the native Convert to menu's table (`crates/kiln-shell/src/formats.rs`)
//! from the format registry and the wheel's rings. It reads no files.
//!
//! cargo run -p kiln-app --example convert_menu_table > crates/kiln-shell/src/formats.rs

fn main() {
    print!(
        "{}",
        kiln_app::convert_menu::rust_table(&kiln_core::Registry::builtin())
    );
}
