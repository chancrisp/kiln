//! The Typst "world": everything the compiler may read.
//!
//! It serves the generated page at `/main.typ` and the document's own pictures
//! at `/media/<id>.<ext>`, and nothing else. It has no package access, no
//! other file and no clock.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

use super::fonts::Fonts;
use crate::model::{Media, MediaId};

/// The path of the generated page.
const MAIN_PATH: &str = "/main.typ";
/// The folder that holds the document's pictures.
const MEDIA_DIR: &str = "/media/";

fn library() -> &'static LazyHash<Library> {
    static LIBRARY: OnceLock<LazyHash<Library>> = OnceLock::new();
    LIBRARY.get_or_init(|| LazyHash::new(Library::default()))
}

fn path_id(path: &str) -> FileId {
    let vpath = VirtualPath::new(path).expect("a fixed path is valid");
    RootedPath::new(VirtualRoot::Project, vpath).intern()
}

/// The world of one compile.
pub(super) struct KilnWorld<'a> {
    fonts: &'static Fonts,
    main: Source,
    media: &'a Media,
    /// Pictures that were scaled down, by id, served in place of the media's.
    scaled: &'a HashMap<u32, Vec<u8>>,
    pictures: Mutex<HashMap<u32, Bytes>>,
}

impl<'a> KilnWorld<'a> {
    pub(super) fn new(
        source: String,
        media: &'a Media,
        scaled: &'a HashMap<u32, Vec<u8>>,
        fonts: &'static Fonts,
    ) -> Self {
        KilnWorld {
            fonts,
            main: Source::new(path_id(MAIN_PATH), source),
            media,
            scaled,
            pictures: Mutex::new(HashMap::new()),
        }
    }

    /// The picture that a `/media/<id>.<ext>` path names.
    fn picture(&self, path: &str) -> Option<Bytes> {
        let name = path.strip_prefix(MEDIA_DIR)?;
        let (stem, _ext) = name.rsplit_once('.')?;
        let id: u32 = stem.parse().ok()?;
        let mut cache = self.pictures.lock().ok()?;
        if let Some(bytes) = cache.get(&id) {
            return Some(bytes.clone());
        }
        let bytes = match self.scaled.get(&id) {
            Some(own) => Bytes::new(own.clone()),
            None => Bytes::new(self.media.get(MediaId(id))?.bytes.clone()),
        };
        cache.insert(id, bytes.clone());
        Some(bytes)
    }
}

impl World for KilnWorld<'_> {
    fn library(&self) -> &LazyHash<Library> {
        library()
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            Ok(self.main.clone())
        } else {
            Err(not_found(id))
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main.id() {
            return Ok(Bytes::from_string(self.main.text().to_string()));
        }
        // A file of a package is never served: the root is not the project's.
        if !matches!(id.root(), VirtualRoot::Project) {
            return Err(not_found(id));
        }
        self.picture(id.vpath().get_with_slash())
            .ok_or_else(|| not_found(id))
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        // A fixed date, so that the same document gives the same file.
        Datetime::from_ymd(2000, 1, 1)
    }
}

fn not_found(id: FileId) -> FileError {
    FileError::NotFound(id.vpath().get_with_slash().into())
}
