# typst-library 0.15.1, as changed for Kiln

This folder is `typst-library` 0.15.1 from crates.io (Apache-2.0), with the changes
below. Each one is marked `// KILN PATCH:` in the code. The published crate has no
LICENSE or NOTICE file; `LICENSE` here is the Apache-2.0 text that
typst-assets 0.15.1 ships, copied from it.

## Why

1. Kiln writes PDF files only and never uses bibliographies or citations.
   `typst-library` depended on `hayagriva` with its default `archive` feature, which
   compiles hayagriva's CSL citation styles and locales into the program. That data
   is CC-BY-SA-3.0, which is not compatible with GPL-3.0.
2. Size. Kiln's PDF markup (`crates/kiln-doc/src/pdf/`) calls none of `bibliography`,
   `cite`, `plugin`, `yaml`, `toml`, `cbor` or `csv`, never gives `raw` a language,
   a theme or a syntax file, and never reads a data file. Leaving their libraries
   out takes the following crates out of the program: hayagriva, citationberg,
   biblatex, serde_path_to_error, wasmi (with wasmi_core, wasmi_ir, wasmi_collections),
   wasmparser, syntect, two-face, fancy-regex, plist, bincode, serde_yaml,
   unsafe-libyaml, yaml-rust, ciborium (with ciborium-io, ciborium-ll), unic-langid,
   the ICU4X collator and locale crates, url and idna, strum and others.

Every removed function stays defined, so a call is a Typst error that says
"... not available in this build", never a crash. Elements that other Typst crates
(typst-layout, typst-realize, typst-html) name are kept as types.

## What changed

- `Cargo.toml`: the dependencies `hayagriva`, `wasmi`, `syntect`, `two-face`,
  `serde_yaml`, `ciborium`, `csv` and `toml` are removed. (`json` and `xml` stay: the
  `serde_json` and `roxmltree` crates are linked anyway, by Typst itself and by usvg.)
- `src/model/bibliography.rs`: the elements `bibliography`, `cite` group and the CSL
  helper elements are kept; everything that used hayagriva is gone. `Bibliography`,
  `CslStyle` and `ArchivedStyle` hold nothing, so no file loads and no style is
  known: `bibliography(..)` fails with "bibliographies are not available in this
  build", `cite(style: ..)` with "citation styles are not available in this build",
  and `Works::generate` (the only way citations or a bibliography are formatted)
  with "citations and bibliographies are not available in this build", so a `cite(..)`
  call fails when the document is laid out. `@label` references
  and `BibliographyElem::has` still work, but `has` is
  always false, so a reference to a missing label is the usual "label does not
  exist" error.
- `src/foundations/plugin.rs`: `plugin(..)` and `plugin.transition(..)` fail with
  "plugins are not available in this build". `PluginFunc` is kept as a type (it is
  named in `func.rs`) that can never be made. The WebAssembly interpreter is gone.
- `src/text/raw.rs`: `raw` never highlights: every line becomes plain text.
  `RawElem::languages()` is empty. `raw(syntaxes: ..)` fails with "syntax definitions
  are not available in this build", and `raw(theme: <file>)` with "themes are not
  available in this build" (`theme: none` and `auto` are still accepted). The
  default theme, the syntax set, the Typst highlighter and the style conversion are
  gone. `raw.line`, line numbers, tab expansion and `#show raw` rules work as before.
- `src/loading/yaml.rs`, `toml.rs`, `cbor.rs`, `csv.rs`: `yaml`, `toml`, `cbor`, `csv`
  and their `.encode` functions fail with "<format> is not available in this build".
  The `Delimiter` and `RowType` types of `csv` stay.

`typst-eval` still depends on `toml` itself (to read a package's `typst.toml`), so the
`toml` 0.8 crate stays in the program; only this crate's use of it is gone.

## Re-applying on a Typst update

1. Copy the new `typst-library-X.Y.Z` from `~/.cargo/registry/src/*/` over this
   folder (leave this file) and set `[patch.crates-io] typst-library` in the
   workspace `Cargo.toml` to it as before.
2. In `Cargo.toml`, delete the `[dependencies.X]` blocks for `hayagriva`, `wasmi`,
   `syntect`, `two-face`, `serde_yaml`, `ciborium`, `csv` and `toml`.
3. `cargo check -p typst-library`, and fix each error the same way as below:
   - `src/model/bibliography.rs`: keep the element definitions (the `BibliographyElem`
     struct and its docs, `CslLightElem`, `CslIndentElem`, `RenderedBibliography`,
     `RenderedEntry`, the `Works` struct with `citation` and `bibliography`, and
     `CslSource` with its `Reflect`/`FromValue`/`IntoValue` impls). Replace
     `Bibliography`, `CslStyle` and `ArchivedStyle` by the empty types above, make
     `Bibliography::load`, `CslStyle::load` and `Works::generate` return a
     `bail!(...)` error, make `BibliographyElem::keys` empty, and delete every
     function that used hayagriva, citationberg or biblatex (`prepare`, `render`,
     `show_*`, `decode_library`, the introspection helper and so on) and the tests.
   - `src/foundations/plugin.rs`: keep `plugin`, `plugin.transition` and `PluginFunc`
     (name and `call` only); make them return a `bail!(...)` error; delete `Plugin`,
     `PluginBase`, `PluginInstance` and the wasm host functions.
   - `src/text/raw.rs`: make `Packed<RawElem>::highlight` return one plain
     `RawLine` per line (the `non_highlighted_result` closure of the original);
     replace `RawSyntax` and `RawTheme` by empty types whose `load` fails; delete
     `ThemedHighlighter`, `styled`, `to_typst`, `to_syn`, `item`, `RAW_SYNTAXES`,
     `RAW_THEME` and the syntect imports; keep `preprocess`, `align_tabs` and `RawLine`.
   - `src/loading/{yaml,toml,cbor,csv}.rs`: keep the function and `encode`
     signatures and docs (the `#[func]` macros read the parameter names; keep the
     parameter called `engine`), make the bodies `bail!(span, "... not available in
     this build")`, delete the `format_*_error` helpers.
4. `cargo build --release`, then search `kiln.exe` for `Chicago Manual of Style`,
   `chicago-author-date`, `zotero.org/styles`, `wasm_minimal_protocol` and
   `sublime-syntax`: none may be found. Run `cargo tree -e normal -p kiln-cli -i
   hayagriva` (and `wasmi`, `syntect`, `serde_yaml`, `ciborium`): each must say the
   package is not in the tree.
5. Update the versions in `THIRD_PARTY_NOTICES.md` and `about.toml`, and run
   `packaging\licences.ps1` to rewrite `THIRD_PARTY_LICENSES`.

## Build profile (not a source change)

The workspace `Cargo.toml` builds this crate and 16 other Typst-stack crates at
`opt-level = "s"` in release (`[profile.release.package.*]`, one entry per crate).
That takes kiln.exe from 40,561,152 to 37,001,728 bytes. PDF output is within 7%
of opt-level 3 on every measured document. `"z"` would save another 1.1 MB but makes
a 4 MB PDF about 41% slower, so it is not used. On a Typst update, keep the list in step with the crates `cargo tree -p typst-pdf` shows that
only the document engine uses.
