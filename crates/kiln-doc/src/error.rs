//! The error type of the document engine.

use thiserror::Error;

/// Why a document could not be read or written.
#[derive(Debug, Error)]
pub enum Error {
    /// The file is damaged or is not the kind of file it claims to be.
    #[error("the file is damaged: {0}")]
    Damaged(String),
    /// The file is protected by a password or by copy protection.
    #[error("the file is protected")]
    Protected,
    /// The file goes past one of the limits in `limits`; the text names it.
    #[error("the file is too large: {0}")]
    TooLarge(&'static str),
    /// The file uses a feature that Kiln does not read.
    #[error("not supported: {0}")]
    Unsupported(String),
    /// The job was cancelled.
    #[error("cancelled")]
    Cancelled,
    /// The disk or the file system failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The result type of the document engine.
pub type Result<T> = std::result::Result<T, Error>;
