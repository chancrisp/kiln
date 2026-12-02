//! Explorer's Convert to menu: for each file type, the formats its
//! right-click submenu lists, and the installer's list of them.
//!
//! The formats are the common ones for the file's kind, the ones the side
//! pane lists above Other formats and the wheel puts on its ring
//! ([`Order::ring`]): the ring's formats the file can become, in the ring's
//! order, its own format never among them. A kind with no ring of its own
//! gets its first [`RING_FORMATS`] formats, most popular first, as the pane
//! does. A format wears the name the app shows: the extension in capitals.
//!
//! The MSI's `packaging/convert-menu.wxs` is this module's output
//! ([`wxs`]), written by `cargo run -p kiln-app --example convert_menu_wxs`
//! and kept in step by a test. The Microsoft Store package's native menu
//! (`crates/kiln-shell`, which links neither this crate nor kiln-core) has
//! the same lists as a Rust table ([`rust_table`]), written by
//! `cargo run -p kiln-app --example convert_menu_table`, likewise kept in
//! step by a test.

use kiln_core::{Kind, Registry};

use crate::wheel::{Order, RING_FORMATS};

/// Inputs left out of the menu, as Open with leaves them out: TypeScript
/// files share the `.ts` extension with MPEG-TS video.
pub const NOT_OFFERED: &[&str] = &["ts"];

/// The parent entry's text.
pub const PARENT: &str = "Convert to";

/// The key under each extension's `shell` that holds the submenu.
pub const VERB: &str = "KilnConvert";

/// The formats the menu lists for a file with extension `ext`, in order:
/// lower-case extensions. Empty for an extension Kiln doesn't read.
pub fn formats(registry: &Registry, ext: &str) -> Vec<String> {
    let Some(from) = registry.format(ext) else {
        return vec![];
    };
    let mut targets: Vec<String> = registry
        .targets(from)
        .into_iter()
        // A subtitle format is offered to a subtitle file alone.
        .filter(|t| t.ext != from.ext && (t.kind != Kind::Subtitle || from.kind == Kind::Subtitle))
        .map(|t| t.ext.clone())
        .collect();
    let order = Order::of_formats([(from.ext.as_str(), from.kind)]);
    order.sort(&mut targets);
    let ring = order.ring();
    if ring.is_empty() {
        targets.truncate(RING_FORMATS);
    } else {
        targets.retain(|t| ring.contains(&t.as_str()));
    }
    targets
}

/// Every extension that gets the menu, sorted, with its formats: those
/// Kiln reads that have a common format to offer.
pub fn entries(registry: &Registry) -> Vec<(String, Vec<String>)> {
    registry
        .input_extensions()
        .into_iter()
        .filter(|ext| !NOT_OFFERED.contains(&ext.as_str()))
        .map(|ext| {
            let list = formats(registry, &ext);
            (ext, list)
        })
        .filter(|(_, list)| !list.is_empty())
        .collect()
}

/// The text a format's entry has: its name, as the app shows it.
pub fn label(ext: &str) -> String {
    ext.to_ascii_uppercase()
}

/// The command a format's entry runs: Kiln, told the format and the file.
pub fn command(ext: &str) -> String {
    format!(
        "\"[INSTALLFOLDER]kiln-app.exe\" {}{ext} \"%1\"",
        crate::autostart::TO
    )
}

/// One `RegistryValue` line. A value holding quotes goes in single quotes.
fn value(key: &str, name: Option<&str>, data: &str, key_path: bool) -> String {
    let name = name.map_or(String::new(), |n| format!(r#" Name="{n}""#));
    let quote = if data.contains('"') { '\'' } else { '"' };
    let key_path = if key_path { r#" KeyPath="yes""# } else { "" };
    format!(
        "        <RegistryValue Root=\"HKLM\" Key=\"{key}\"{name} Type=\"string\" Value={quote}{data}{quote}{key_path} />\n"
    )
}

/// The WiX fragment for `registry`: `packaging/convert-menu.wxs`.
pub fn wxs(registry: &Registry) -> String {
    let mut out = String::from(HEADER);
    let mut first = true;
    for (ext, list) in entries(registry) {
        let verb = format!(r"Software\Classes\SystemFileAssociations\.{ext}\shell\{VERB}");
        out.push_str(&value(&verb, Some("MUIVerb"), PARENT, first));
        first = false;
        out.push_str(&value(
            &verb,
            Some("Icon"),
            "\"[INSTALLFOLDER]kiln-app.exe\",0",
            false,
        ));
        out.push_str(&value(&verb, Some("SubCommands"), "", false));
        for (i, to) in list.iter().enumerate() {
            // Explorer lists the items by their key names, so the numbers
            // keep the order.
            let item = format!(r"{verb}\shell\{:02}{to}", i + 1);
            out.push_str(&value(&item, Some("MUIVerb"), &label(to), false));
            out.push_str(&value(
                &format!(r"{item}\command"),
                None,
                &command(to),
                false,
            ));
        }
        // Whatever the menu made under the extension goes with it.
        out.push_str(&format!(
            "        <RemoveRegistryKey Action=\"removeOnUninstall\" Root=\"HKLM\" Key=\"{verb}\" />\n"
        ));
    }
    out.push_str(FOOTER);
    out
}

/// Where the native menu's table lives, from this crate's folder.
pub const TABLE_FILE: &str = "/../kiln-shell/src/formats.rs";

/// The Rust source of `crates/kiln-shell/src/formats.rs`: the parent's text,
/// the most formats any one type lists, and every type with its formats.
/// It has no dependencies, so the DLL that holds it stays small.
pub fn rust_table(registry: &Registry) -> String {
    let entries = entries(registry);
    let most = entries.iter().map(|(_, l)| l.len()).max().unwrap_or(0);
    let mut out = String::from(TABLE_HEADER);
    out.push_str(&format!(
        "\n/// The parent entry's text.\npub const PARENT: &str = {PARENT:?};\n"
    ));
    out.push_str(&format!(
        "\n/// The most formats any one type lists.\npub const MOST_FORMATS: usize = {most};\n"
    ));
    out.push_str(concat!(
        "\n/// Every type that gets the menu, by lower-case extension without the dot,\n",
        "/// sorted, with its formats in menu order.\n",
        "#[rustfmt::skip]\n",
        "pub const TABLE: &[(&str, &[&str])] = &[\n",
    ));
    for (ext, list) in &entries {
        let list: Vec<String> = list.iter().map(|f| format!("{f:?}")).collect();
        out.push_str(&format!("    ({ext:?}, &[{}]),\n", list.join(", ")));
    }
    out.push_str("];\n");
    out
}

const TABLE_HEADER: &str = "//! The formats Explorer's Convert to menu lists for each file type.
//!
//! Generated from the format registry and the wheel's rings, the same lists
//! as the installer's classic menu. Don't edit it by hand: change the code,
//! then write this file again with kiln-app's convert_menu_table example
//! (crates/kiln-app/src/convert_menu.rs says how). A test fails while this
//! file differs from what the example prints.
";

const HEADER: &str = r#"<!--
  Explorer's Convert to menu: a submenu on each file type Kiln converts
  from, listing the common formats for the file's kind. Picking one starts
  Kiln with the format and the file (the to flag; an XML comment can't hold
  its two dashes), which converts the file at once.

  Generated from the format registry and the wheel's rings. Don't edit it
  by hand: change the code, then write this file again with kiln-app's
  convert_menu_wxs example (src/convert_menu.rs says how). A test fails
  while this file differs from what the example prints.

  Per machine, as Open with is (HKLM). MultiSelectModel is left at its
  default, Document: Explorer starts one Kiln per selected file, and the
  running window gathers them.
-->
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">
  <Fragment>
    <ComponentGroup Id="ConvertMenu" Directory="INSTALLFOLDER">
      <Component>
"#;

const FOOTER: &str = "      </Component>\n    </ComponentGroup>\n  </Fragment>\n</Wix>\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> Registry {
        Registry::builtin()
    }

    fn list(ext: &str) -> Vec<String> {
        formats(&reg(), ext)
    }

    #[test]
    fn a_photo_gets_the_images_ring_without_its_own_format() {
        assert_eq!(list("png"), ["jpg", "webp", "pdf", "avif", "gif", "tiff"]);
        assert_eq!(list("jpg")[0], "png");
        assert!(!list("jpg").contains(&"jpg".to_owned()));
    }

    #[test]
    fn a_pdf_has_its_own_ring_and_a_video_its_own() {
        assert_eq!(list("pdf"), ["docx", "png", "jpg", "txt"]);
        let mp4 = list("mp4");
        assert!(!mp4.contains(&"mp4".to_owned()));
        assert!(mp4.contains(&"mov".to_owned()) && mp4.contains(&"mp3".to_owned()));
    }

    #[test]
    fn a_kind_with_no_ring_gets_at_most_its_first_seven() {
        let ring_less: Vec<String> = reg()
            .input_extensions()
            .into_iter()
            .filter(|e| {
                reg().format(e).is_some_and(|f| {
                    Order::of_formats([(f.ext.as_str(), f.kind)])
                        .ring()
                        .is_empty()
                })
            })
            .collect();
        assert!(!ring_less.is_empty(), "some kind has no ring");
        for ext in ring_less {
            assert!(list(&ext).len() <= RING_FORMATS, "{ext}");
        }
    }

    #[test]
    fn the_formats_are_the_ones_the_side_pane_lists_first() {
        // The pane's common formats are the ring's, in the ring's order,
        // for a file that can become them.
        for ext in ["png", "jpg", "mp3", "wav", "docx", "pdf"] {
            let from = reg().format(ext).unwrap().clone();
            let order = Order::of_formats([(from.ext.as_str(), from.kind)]);
            let want: Vec<&str> = order
                .ring()
                .iter()
                .copied()
                .filter(|r| *r != from.ext && reg().targets(&from).iter().any(|t| t.ext == *r))
                .collect();
            assert_eq!(list(ext), want, "{ext}");
        }
    }

    #[test]
    fn every_listed_format_is_one_kiln_makes_from_that_type() {
        for (ext, list) in entries(&reg()) {
            let from = reg().format(&ext).unwrap().clone();
            let made: Vec<String> = reg().targets(&from).iter().map(|t| t.ext.clone()).collect();
            for to in &list {
                assert!(made.contains(to), "{ext} -> {to}");
            }
            let mut seen = list.clone();
            seen.dedup();
            assert_eq!(seen.len(), list.len(), "{ext}: a format twice");
        }
    }

    #[test]
    fn unknown_and_left_out_types_get_no_menu() {
        assert!(list("nosuchtype").is_empty());
        assert!(entries(&reg()).iter().all(|(e, _)| e != "ts"));
        assert!(
            entries(&reg()).iter().any(|(e, _)| e == "jpeg"),
            "aliases do"
        );
    }

    #[test]
    fn the_command_names_the_format_and_the_file_in_separate_arguments() {
        assert_eq!(
            command("jpg"),
            "\"[INSTALLFOLDER]kiln-app.exe\" --to=jpg \"%1\""
        );
        assert_eq!(label("webp"), "WEBP");
    }

    /// The native menu's table is what the code makes. To bring it up to
    /// date: `cargo run -p kiln-app --example convert_menu_table >
    /// crates/kiln-shell/src/formats.rs`.
    #[test]
    fn the_native_menus_table_matches_the_code() {
        let path = format!("{}{TABLE_FILE}", env!("CARGO_MANIFEST_DIR"));
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
            .replace("\r\n", "\n");
        let made = rust_table(&reg());
        if on_disk != made {
            let line = on_disk
                .lines()
                .zip(made.lines())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| on_disk.lines().count().min(made.lines().count()));
            panic!(
                "crates/kiln-shell/src/formats.rs is out of step with the code (first difference at line {}). Run: cargo run -p kiln-app --example convert_menu_table > crates/kiln-shell/src/formats.rs",
                line + 1
            );
        }
    }

    /// The installer's fragment is what the code makes. To bring it up to
    /// date: `cargo run -p kiln-app --example convert_menu_wxs >
    /// packaging/convert-menu.wxs`.
    #[test]
    fn the_installers_convert_menu_matches_the_code() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packaging/convert-menu.wxs"
        );
        let on_disk = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
            .replace("\r\n", "\n");
        let made = wxs(&reg());
        if on_disk != made {
            let line = on_disk
                .lines()
                .zip(made.lines())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| on_disk.lines().count().min(made.lines().count()));
            panic!(
                "packaging/convert-menu.wxs is out of step with the code (first difference at line {}). Run: cargo run -p kiln-app --example convert_menu_wxs > packaging/convert-menu.wxs",
                line + 1
            );
        }
    }
}
