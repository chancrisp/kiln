use std::io;
use std::path::{Path, PathBuf};

/// Errors name the problem plainly. Messages are shown to users, so they
/// stay short, calm and free of exclamation marks.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{} doesn't exist.", .0.display())]
    InputNotFound(PathBuf),

    #[error("{} isn't a file.", .0.display())]
    InputNotAFile(PathBuf),

    #[error("{} isn't a {code} file.", path.display())]
    WrongContent { path: PathBuf, code: String },

    /// A file that stops before its end, as a copy or a download that
    /// didn't finish leaves it (D26). Only a JPG is judged so: it has an
    /// end marker to look for.
    #[error("{} looks cut short.", path.display())]
    CutShort { path: PathBuf, code: String },

    #[error("Kiln can't convert {} files.", if .0.is_empty() { "extensionless".to_owned() } else { .0.to_ascii_uppercase() })]
    UnsupportedInput(String),

    #[error("{} isn't a format Kiln knows.", .0.to_ascii_uppercase())]
    UnknownFormat(String),

    #[error("Can't convert {from} to {to}. Supported formats: {}.", supported.join(", "))]
    UnsupportedPair {
        from: String,
        to: String,
        supported: Vec<String>,
    },

    #[error("The output folder {} doesn't exist.", .0.display())]
    OutputDirNotFound(PathBuf),

    /// The output folder is there but takes no new files (read-only, or
    /// denied to this user), found before any work was done. Holds the
    /// folder; a row says its own name, the command line its whole path.
    #[error("Kiln can't save in {}.", .0.display())]
    CantSaveIn(PathBuf),

    #[error("Couldn't read the image in {}: {reason}", path.display())]
    Decode { path: PathBuf, reason: String },

    /// A document or workbook Kiln's own engine couldn't read. `unsupported`
    /// says the file is fine but uses something Kiln doesn't read, rather
    /// than being damaged. The message names the file, never its folder.
    #[error("Couldn't read {}: {reason}", file_name(path))]
    Unreadable {
        path: PathBuf,
        reason: String,
        unsupported: bool,
    },

    /// A document or workbook locked by a password or by copy protection.
    /// `code` is its type, such as "DOCX".
    #[error("{}", crate::plain::protected(code))]
    Protected { code: String },

    #[error("Couldn't write the {code}: {reason}")]
    Encode { code: String, reason: String },

    #[error("JPG and WebP quality must be between 1 and 100, got {0}.")]
    InvalidQuality(u8),

    /// `engine` is the helper's name ("FFmpeg"), or "audio-mf" for
    /// Windows' Media Foundation, which has a sentence of its own.
    #[error("{}", engine_missing(engine))]
    EngineMissing { engine: &'static str },

    /// A failure in Kiln's own sound engine, already one plain sentence:
    /// "This MP3 is damaged and can't be read."
    #[error("{0}")]
    Media(String),

    /// A file built to wear Kiln's readers out, refused before it is read:
    /// "This PDF's pages refer to themselves, so Kiln can't read its text."
    /// Already one plain sentence, whole.
    #[error("{0}")]
    Unsafe(String),

    /// Kiln's own engine needs one of Microsoft's Store extensions to read
    /// or write this video: "Needs Microsoft's HEVC Video Extensions to read
    /// HEVC video." `product` is the extension's Store product ID, for a
    /// Get it link (`ms-windows-store://pdp/?ProductId=` and the ID).
    #[error("{message}")]
    NeedsExtension {
        message: String,
        product: &'static str,
    },

    /// `summary` is the first line of the engine's stderr; `details` is
    /// all of it, for a "Show details" view.
    #[error("{engine} couldn't convert the file: {summary}")]
    EngineFailed {
        engine: &'static str,
        summary: String,
        details: String,
    },

    /// A tool that doesn't apply to these files. The message says why.
    #[error("{0}")]
    ToolUnavailable(String),

    /// A tool that applies but has nothing to do, such as cropping an
    /// image with no border.
    #[error("{0}")]
    NothingToDo(String),

    /// Make smaller couldn't get a file to `max_bytes` or under, so it
    /// saved nothing. `smallest` is the smallest it reached, in bytes.
    #[error(
        "Can't get this under {}. The smallest Kiln can make is about {}.",
        crate::suggest::about(*max_bytes),
        crate::suggest::about(*smallest)
    )]
    OutOfReach { max_bytes: u64, smallest: u64 },

    /// Microsoft Office's `app` ("Word") asked for a password Kiln
    /// doesn't have.
    #[error("{}", crate::plain::office_password(app))]
    OfficePassword { app: &'static str },

    /// Office's `app` didn't finish in time. Kiln stopped waiting and left
    /// it alone.
    #[error("{}", crate::plain::office_timeout(app))]
    OfficeTimeout { app: &'static str },

    /// Office's `app` was already open, so Kiln didn't use it (and LibreOffice
    /// wasn't there to do the work instead).
    #[error("{}", crate::plain::office_in_use(app))]
    OfficeInUse { app: &'static str },

    /// The first backend of a step leaves this file to LibreOffice, which
    /// does it when it is installed. Without it, the job needs LibreOffice:
    /// a step turns this into [`Error::EngineMissing`] for it.
    #[error("{}", engine_missing("LibreOffice"))]
    ForLibreOffice,

    #[error("Cancelled.")]
    Cancelled,

    #[error("formats.toml: {0}")]
    Registry(String),

    #[error("No free file name for {} after {attempts} tries.", base.display())]
    NoFreeName { base: PathBuf, attempts: u32 },

    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

/// The name of the file at `path`, without its folder.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// What [`Error::EngineMissing`] says.
fn engine_missing(engine: &str) -> String {
    match engine {
        "audio-mf" => media_feature_pack(),
        // No page to get it from, but another copy can be chosen (D35).
        _ if !crate::plain::has_download_page(engine) => format!(
            "{engine} isn't installed. Choose a copy in Settings > {}.",
            crate::plain::HELPER_APPS_TAB
        ),
        _ => format!(
            "{engine} isn't installed. Get it from Settings > {}.",
            crate::plain::HELPER_APPS_TAB
        ),
    }
}

/// The sentence for a PC without Media Foundation's codecs (an N edition
/// of Windows without the Media Feature Pack): kiln-media's own.
pub(crate) fn media_feature_pack() -> String {
    kiln_media::MediaError::NeedsMediaFoundation.to_string()
}

impl Error {
    /// Where a write ran out of room, when that is why this failed.
    pub fn no_room(&self) -> Option<&Path> {
        match self {
            Error::Io { path, source } if is_disk_full(source) => Some(path),
            _ => None,
        }
    }

    /// The Store product ID of the extension this failure needs, for a Get
    /// it link, when an extension is what is missing.
    pub fn store_product(&self) -> Option<&'static str> {
        match self {
            Error::NeedsExtension { product, .. } => Some(product),
            _ => None,
        }
    }

    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }
}

/// Whether `e` says the disk is full: on Windows ERROR_DISK_FULL (112)
/// or ERROR_HANDLE_DISK_FULL (39), elsewhere ENOSPC. Read from the OS
/// error code, which is what `StorageFull` is made from; that kind itself
/// is newer than the crate's minimum Rust.
pub fn is_disk_full(e: &io::Error) -> bool {
    const ERROR_HANDLE_DISK_FULL: i32 = 39;
    const ERROR_DISK_FULL: i32 = 112;
    const ENOSPC: i32 = 28;
    match e.raw_os_error() {
        Some(code) if cfg!(windows) => code == ERROR_DISK_FULL || code == ERROR_HANDLE_DISK_FULL,
        Some(code) => code == ENOSPC,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The OS's own "disk full" error.
    fn full() -> io::Error {
        io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 })
    }

    #[test]
    fn a_full_disk_is_told_apart() {
        assert!(is_disk_full(&full()));
        assert!(!is_disk_full(&io::Error::from(io::ErrorKind::NotFound)));
        // Access denied, on Windows and elsewhere.
        assert!(!is_disk_full(&io::Error::from_raw_os_error(5)));
        assert!(!is_disk_full(&io::Error::from_raw_os_error(13)));
        if cfg!(windows) {
            assert!(is_disk_full(&io::Error::from_raw_os_error(39)));
        }
    }

    #[test]
    fn a_missing_helper_with_no_download_page_sends_no_one_to_get_it() {
        // FFmpeg comes with Kiln: Settings has no Get it for it, but
        // another copy can be chosen there (D35).
        assert_eq!(
            Error::EngineMissing { engine: "FFmpeg" }.to_string(),
            "FFmpeg isn't installed. Choose a copy in Settings > Helper apps."
        );
        assert_eq!(
            Error::EngineMissing { engine: "Pandoc" }.to_string(),
            "Pandoc isn't installed. Get it from Settings > Helper apps."
        );
        // A file left to LibreOffice says the same when it never got there.
        assert_eq!(
            Error::ForLibreOffice.to_string(),
            "LibreOffice isn't installed. Get it from Settings > Helper apps."
        );
    }

    #[test]
    fn no_room_names_the_folder_the_write_failed_in() {
        let path = Path::new(r"C:\held\photo.jpg");
        assert_eq!(Error::io(path, full()).no_room(), Some(path));
        let other = Error::io(path, io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(other.no_room(), None);
        assert_eq!(Error::Cancelled.no_room(), None);
    }
}
