//! Prints the installer's Convert to menu (`packaging/convert-menu.wxs`)
//! from the format registry and the wheel's rings. It reads no files.
//!
//! cargo run -p kiln-app --example convert_menu_wxs > packaging/convert-menu.wxs

fn main() {
    print!(
        "{}",
        kiln_app::convert_menu::wxs(&kiln_core::Registry::builtin())
    );
}
