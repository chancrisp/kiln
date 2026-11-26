//! Guarded zip reading and deterministic zip writing.

use std::io::{Cursor, Read, Write};

use zip::result::ZipError;

use crate::error::{Error, Result};
use crate::limits::{MAX_ARCHIVE_BYTES, MAX_DIRECTORY_WALK, MAX_ENTRIES, MAX_ENTRY_BYTES};

/// A zip file held in memory. Nothing is extracted to disk.
pub struct Archive<'a> {
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    total: u64,
}

fn zip_error(e: ZipError) -> Error {
    match e {
        ZipError::Io(e) => Error::Io(e),
        ZipError::UnsupportedArchive(m) if m.to_ascii_lowercase().contains("password") => {
            Error::Protected
        }
        ZipError::UnsupportedArchive(m) => Error::Unsupported(m.to_string()),
        other => Error::Damaged(other.to_string()),
    }
}

/// Whether `name` may be looked up: no `..` part, no drive letter, and no
/// leading slash.
fn safe_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.starts_with('\\') {
        return false;
    }
    let mut chars = name.chars();
    if let (Some(first), Some(':')) = (chars.next(), chars.next()) {
        if first.is_ascii_alphabetic() {
            return false;
        }
    }
    !name.split(['/', '\\']).any(|part| part == "..")
}

const EOCD: [u8; 4] = [0x50, 0x4B, 0x05, 0x06];
const EOCD64: [u8; 4] = [0x50, 0x4B, 0x06, 0x06];
const LOCATOR64: [u8; 4] = [0x50, 0x4B, 0x06, 0x07];
const CDFH: [u8; 4] = [0x50, 0x4B, 0x01, 0x02];

/// The position of the first `sig` that lies wholly in `bytes[from..to]`.
fn find(bytes: &[u8], sig: &[u8; 4], from: usize, to: usize) -> Option<usize> {
    let part = bytes.get(from..to.min(bytes.len()))?;
    Some(from + part.windows(4).position(|w| w == sig)?)
}

fn le16(bytes: &[u8], at: usize) -> u64 {
    u64::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

fn le32(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()))
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

/// How many central directory headers there are from `start`, as the zip
/// reader would read them: at most `declared`, ending at the first header that
/// has no signature or runs past the end of the file, and never counting past
/// one more than [`MAX_ENTRIES`]. Nothing is allocated.
fn walk(bytes: &[u8], start: u64, declared: u64) -> u64 {
    let limit = declared.min(MAX_ENTRIES as u64 + 1);
    let Ok(mut at) = usize::try_from(start) else {
        return 0;
    };
    let mut walked = 0;
    while walked < limit {
        let Some(head) = at.checked_add(46).and_then(|end| bytes.get(at..end)) else {
            break;
        };
        if head[..4] != CDFH {
            break;
        }
        let next =
            at + 46 + le16(head, 28) as usize + le16(head, 30) as usize + le16(head, 32) as usize;
        if next > bytes.len() {
            break;
        }
        walked += 1;
        at = next;
    }
    walked
}

/// Refuses a zip file whose central directory the zip reader would spend too
/// long on, before the reader sees it. The reader holds the whole directory,
/// about 350 bytes an entry, before it can say how many there are, and tries
/// every end record it finds, last to first, until one reads. So this takes
/// the same end records, drops those the reader cannot use (the directory it
/// points at has no header signature where the reader looks, or the ZIP64
/// records disagree), and for each other one walks the headers that are
/// really there, as many as the reader would read. A declared count is not
/// believed, only bounded: a stray end record in compressed data, or one that
/// claims millions of entries over a short directory, costs nothing. The file
/// is refused when one end record walks more than [`MAX_ENTRIES`] headers, or
/// all together walk more than [`MAX_DIRECTORY_WALK`], or the scans for header
/// signatures, and the end record comments and ZIP64 records that the reader
/// copies before it checks them, add up to more than a few times the file's
/// length. A ZIP64 record that declares more than [`MAX_ENTRIES`] makes the
/// reader reserve room for them all when its directory starts after that many
/// bytes, so it is refused whatever the directory holds. The walk is cheap and
/// bounded by those limits, so it does not poll for cancel: `Archive::open`
/// has no cancel check to poll.
fn check_directory(bytes: &[u8]) -> Result<()> {
    let refuse = || Error::TooLarge("the file holds too many parts");
    let mut walked_total = 0u64;
    let mut scan_budget = (bytes.len() as u64)
        .saturating_mul(8)
        .saturating_add(1 << 20);
    let mut scan = |n: u64| -> Result<()> {
        scan_budget = scan_budget.checked_sub(n).ok_or_else(refuse)?;
        Ok(())
    };
    let mut from = 0;
    'ends: while let Some(at) = find(bytes, &EOCD, from, bytes.len()) {
        from = at + 1;
        let Some(rec) = bytes.get(at..at + 22) else {
            continue;
        };
        // The reader copies the comment, as far as the file goes, before it
        // checks that the comment fits, so it is charged either way.
        let comment = le16(rec, 20);
        scan(comment.min((bytes.len() - at - 22) as u64))?;
        if at as u64 + 22 + comment > bytes.len() as u64 {
            continue;
        }
        let on_disk = le16(rec, 8);
        let count = le16(rec, 10);
        let offset = le32(rec, 16);
        let (start, declared) = 'record: {
            let locator = at
                .checked_sub(20)
                .filter(|_| count == 0xFFFF || offset == 0xFFFF_FFFF)
                .filter(|&l| bytes[l..l + 4] == LOCATOR64);
            if let Some(locator) = locator {
                // The reader looks for the ZIP64 record from where the
                // locator points to the locator, and uses the first that is
                // consistent.
                let disk = le32(bytes, locator + 4);
                let from64 = le64(bytes, locator + 8);
                if from64 >= locator as u64 || le32(bytes, locator + 16) > 1 {
                    continue 'ends;
                }
                scan(locator as u64 - from64)?;
                let mut hit_from = from64 as usize;
                while let Some(hit) = find(bytes, &EOCD64, hit_from, locator) {
                    hit_from = hit + 1;
                    let Some(r) = bytes.get(hit..hit + 56) else {
                        continue;
                    };
                    let size = le64(r, 4);
                    let files = le64(r, 32);
                    // The reader copies `size - 44` bytes before it checks
                    // the record against the locator.
                    if size >= 44 && size.saturating_add(12) <= (locator - hit) as u64 {
                        scan(size - 44)?;
                    }
                    if size < 44
                        || size.saturating_add(12) != (locator - hit) as u64
                        || le32(r, 20) != disk
                        || le64(r, 24) > files
                        || (hit as u64) < files.saturating_mul(46).saturating_add(le64(r, 48))
                    {
                        continue;
                    }
                    let start = le64(r, 48).saturating_add(hit as u64 - from64);
                    // The reader reserves room for every entry the record
                    // declares when the directory starts after that many
                    // bytes, however few headers there are.
                    if files > MAX_ENTRIES as u64 && files <= start {
                        return Err(refuse());
                    }
                    break 'record (start, files);
                }
                continue 'ends;
            }
            if count == 0 {
                // An empty directory: nothing is checked, and the headers
                // that the reader tries are where this record is.
                break 'record (offset.max(at as u64), on_disk);
            }
            if offset >= at as u64 {
                continue 'ends;
            }
            // The first header at or after the offset sets where the
            // directory starts, which lets files with data in front read.
            let found = find(bytes, &CDFH, offset as usize, at);
            scan(found.unwrap_or(at) as u64 - offset)?;
            match found {
                Some(found) => (found as u64, on_disk),
                None => continue 'ends,
            }
        };
        let walked = walk(bytes, start, declared);
        walked_total += walked;
        if walked > MAX_ENTRIES as u64 || walked_total > MAX_DIRECTORY_WALK as u64 {
            return Err(refuse());
        }
    }
    Ok(())
}

impl<'a> Archive<'a> {
    /// Opens a zip file. More than 10,000 entries is `TooLarge`, and a file
    /// whose directory holds more is refused before the zip reader sees it.
    pub fn open(bytes: &'a [u8]) -> Result<Archive<'a>> {
        check_directory(bytes)?;
        let zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
        if zip.len() > MAX_ENTRIES {
            return Err(Error::TooLarge("the file holds too many parts"));
        }
        Ok(Archive { zip, total: 0 })
    }

    /// Reads one entry. A missing entry, or a name that is not a safe lookup
    /// key, gives `None`. An encrypted entry is `Protected`. An entry that
    /// goes past the per-entry cap, or takes the running total past the
    /// archive cap, is `TooLarge`, whatever its header claims.
    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        if !safe_name(name) {
            return Ok(None);
        }
        let entry = self.zip.by_name(name);
        let mut entry = match entry {
            Ok(entry) => entry,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(zip_error(e)),
        };
        if entry.encrypted() {
            return Err(Error::Protected);
        }
        // The size the entry declares, up to 16 MiB, since a header may lie.
        let mut out = Vec::with_capacity(entry.size().min(16 * 1024 * 1024) as usize);
        let read = (&mut entry)
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut out)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::InvalidData
                | std::io::ErrorKind::InvalidInput
                | std::io::ErrorKind::UnexpectedEof => Error::Damaged(e.to_string()),
                _ => Error::Io(e),
            })?;
        if read as u64 > MAX_ENTRY_BYTES {
            return Err(Error::TooLarge("a part of the file is too large"));
        }
        if self.total + read as u64 > MAX_ARCHIVE_BYTES {
            return Err(Error::TooLarge("the file's parts are too large together"));
        }
        self.total += read as u64;
        Ok(Some(out))
    }

    /// Reads a picture. It behaves as [`Archive::read`], except that an entry
    /// that is damaged (it does not decompress, or its checksum is wrong)
    /// gives `None`, so that one bad picture does not fail the file.
    pub fn read_picture(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        match self.read(name) {
            Err(Error::Damaged(_)) => Ok(None),
            other => other,
        }
    }

    /// The names of all entries, in archive order.
    pub fn names(&self) -> Vec<String> {
        self.zip.file_names().map(str::to_owned).collect()
    }
}

/// A zip file written in memory. Every entry has the date 1980-01-01, so the
/// same entries always give the same bytes.
pub struct Writer {
    zip: zip::ZipWriter<Cursor<Vec<u8>>>,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Writer {
    /// Starts an empty zip file.
    pub fn new() -> Writer {
        Writer {
            zip: zip::ZipWriter::new(Cursor::new(Vec::new())),
        }
    }

    fn add(&mut self, name: &str, bytes: &[u8], method: zip::CompressionMethod) {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(zip::DateTime::default());
        // Writing to memory fails only for a name used twice, which is a bug
        // in the writer that called this.
        self.zip
            .start_file(name, options)
            .expect("zip entry names are unique");
        self.zip
            .write_all(bytes)
            .expect("writing to memory cannot fail");
    }

    /// Adds an entry without compression.
    pub fn stored(&mut self, name: &str, bytes: &[u8]) {
        self.add(name, bytes, zip::CompressionMethod::Stored);
    }

    /// Adds a deflated entry.
    pub fn deflated(&mut self, name: &str, bytes: &[u8]) {
        self.add(name, bytes, zip::CompressionMethod::Deflated);
    }

    /// Ends the zip file and returns its bytes.
    pub fn finish(self) -> Vec<u8> {
        self.zip
            .finish()
            .expect("writing to memory cannot fail")
            .into_inner()
    }
}
