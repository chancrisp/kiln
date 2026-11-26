//! The fonts that Windows has installed, as a Typst font book.
//!
//! The folders are scanned once per process. Each font file is read through a
//! memory map, so the scan touches only the tables it needs, and a font is
//! parsed again for use only when a document asks for it. Kiln bundles no
//! fonts.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use memmap2::Mmap;
use typst::foundations::Bytes;
use typst::text::{Font, FontBook, FontInfo};
use typst::utils::LazyHash;

/// A mapped font file, as the bytes that Typst reads.
struct Mapped(Arc<Mmap>);

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Where one font of the book lives.
struct Slot {
    path: PathBuf,
    /// The font's number inside its file, which is 0 unless the file is a
    /// collection.
    index: u32,
    font: OnceLock<Option<Font>>,
}

/// Every installed font, and the book that describes them.
pub(super) struct Fonts {
    book: LazyHash<FontBook>,
    slots: Vec<Slot>,
}

static FONTS: OnceLock<Fonts> = OnceLock::new();

/// The font set of this process, scanned on first use.
pub(super) fn installed() -> &'static Fonts {
    FONTS.get_or_init(|| scan(&font_folders()))
}

impl Fonts {
    /// Whether no font was found.
    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// A set with no font in it, for the tests of that case.
    #[cfg(test)]
    pub(super) fn none() -> Fonts {
        Fonts {
            book: LazyHash::new(FontBook::new()),
            slots: Vec::new(),
        }
    }

    /// The book of font descriptions.
    pub(super) fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }

    /// The font with this number in the book. A file that cannot be read
    /// again gives `None`.
    pub(super) fn font(&self, index: usize) -> Option<Font> {
        let slot = self.slots.get(index)?;
        slot.font
            .get_or_init(|| {
                let data = map(&slot.path)?;
                Font::new(data, slot.index)
            })
            .clone()
    }
}

fn font_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        folders.push(Path::new(&windir).join("Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        folders.push(Path::new(&local).join("Microsoft/Windows/Fonts"));
    }
    folders
}

fn map(path: &Path) -> Option<Bytes> {
    let file = File::open(path).ok()?;
    // SAFETY: the map is read-only and is used only to parse the font. A font
    // file that another program changes or truncates while it is mapped can
    // make a read fail, as it could with any other way of reading it, and
    // the parser checks every offset it follows.
    let map = unsafe { Mmap::map(&file) }.ok()?;
    Some(Bytes::new(Mapped(Arc::new(map))))
}

fn is_font_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "ttf" | "otf" | "ttc" | "otc"
        )
    })
}

fn scan(folders: &[PathBuf]) -> Fonts {
    let mut files: Vec<PathBuf> = Vec::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        files.extend(
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| is_font_file(p)),
        );
    }
    // The order of the folder is not promised, and the book's order decides
    // which of two equal fonts Typst picks.
    files.sort();

    let mut infos: Vec<FontInfo> = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();
    for path in files {
        let Some(data) = map(&path) else {
            continue;
        };
        for font in Font::iter(data) {
            infos.push(font.info().clone());
            slots.push(Slot {
                path: path.clone(),
                index: font.index(),
                font: OnceLock::new(),
            });
        }
    }
    Fonts {
        book: LazyHash::new(FontBook::from_infos(infos)),
        slots,
    }
}
