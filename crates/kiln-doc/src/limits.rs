//! Every cap the document engine applies to a file, in one place.

const MIB: u64 = 1024 * 1024;

/// Largest input file for a document, in bytes.
pub const MAX_INPUT_BYTES: u64 = 512 * MIB;
/// Largest decompressed size of one zip entry, in bytes.
pub const MAX_ENTRY_BYTES: u64 = 256 * MIB;
/// Largest decompressed size of all the entries read from one zip file, in bytes.
pub const MAX_ARCHIVE_BYTES: u64 = 1024 * MIB;
/// Most entries a zip file may hold.
pub const MAX_ENTRIES: usize = 10_000;
/// Most central directory headers that all the end records of one zip file
/// may walk together. The zip reader tries every end record, so one small
/// directory with many end records pointing at it would be read again for each.
pub const MAX_DIRECTORY_WALK: usize = 4 * MAX_ENTRIES;
/// Most blocks a document may hold.
pub const MAX_BLOCKS: usize = 2_000_000;
/// Most start tags an HTML file may hold. It is twice [`MAX_BLOCKS`], so every
/// document that the other caps allow still reads.
pub const MAX_HTML_ELEMENTS: usize = 4_000_000;
/// Most table cells a document may hold.
pub const MAX_TABLE_CELLS: usize = 2_000_000;
/// Nesting depth that is kept; anything deeper is flattened into its parent.
pub const MAX_DEPTH: usize = 64;
/// Deepest element nesting that the XML parser is given. The parser recurses
/// once per level, so a deeper file is refused before it is parsed.
pub const MAX_XML_DEPTH: usize = 256;
/// RTF group depth past which the file is refused.
pub const MAX_RTF_DEPTH: usize = 256;
/// Most spreadsheet cells that are read.
pub const MAX_SHEET_CELLS: u64 = 20_000_000;
/// Most bytes of text that a spreadsheet read may store, counting every copy
/// that a repeated or shared cell makes.
pub const MAX_SHEET_TEXT_BYTES: u64 = 512 * MIB;
/// Most columns that a spreadsheet sheet may have.
pub const MAX_SHEET_COLUMNS: usize = 16_384;
/// Most table cells that are laid out as a PDF. Measured with the `timing`
/// profile: 50,000 cells take about 3 s and 1.1 GB at the peak, 100,000 take
/// 7 s and 2.5 GB.
pub const MAX_PDF_CELLS: u64 = 50_000;
/// Most blocks that are laid out as a PDF, counting those inside lists,
/// quotes, tables and notes. Measured with the `timing` profile: 100,000
/// paragraphs take 5 s and 1.2 GB at the peak, 150,000 take 7 s and 1.8 GB.
pub const MAX_PDF_BLOCKS: u64 = 100_000;
/// Most bytes of text that are laid out as a PDF. Measured: 4 MB of text in
/// one paragraph takes 4 s and 0.8 GB, 16 MB takes 13 s and 3.1 GB. The
/// blocks and the text can both be at their caps, so each is held to about
/// half of the 2 GB that a PDF may need.
pub const MAX_PDF_TEXT_BYTES: u64 = 6 * MIB;
/// Resolution that a picture is kept at in a PDF, in pixels per inch of the
/// size it is shown at on the page: one with more pixels is scaled down
/// before the layout.
pub const PDF_PICTURE_DPI: f32 = 300.0;
/// Most pixels that the pictures of a PDF hold once scaled to the size they
/// are shown at, counting each picture once. Past it a picture is left out
/// and its alternative text stays. A phone photo shown at the text's width is
/// about 2.9 MP, so this holds 135 of them. Measured: 120 photos took 0.37 GB
/// at the peak, most of it the input.
pub const MAX_PDF_PICTURE_PIXELS: u64 = 400_000_000;
/// Most pixels that are decoded to check and scale the pictures of a PDF,
/// which bounds the time that this takes. Measured, a 12 MP phone photo takes
/// about 0.2 s to decode, scale and lay out, so this holds 120 of them (24 s).
pub const MAX_PDF_DECODED_PIXELS: u64 = 1_500_000_000;
/// Columns on one PDF band.
pub const PDF_BAND_COLUMNS: usize = 20;
/// Most picture bytes that the picture references of a document may add up
/// to, counting every reference to a picture again. A writer embeds the
/// picture at each reference, so one picture used many times would otherwise
/// make an output many times the size of the media.
pub const MAX_IMAGE_REFERENCE_BYTES: u64 = 2 * MAX_MEDIA_BYTES;
/// Most bytes of text that the repeated rows and cells of an ODT table may
/// copy. A repeat count is one attribute, so it is charged by the text it makes.
pub const MAX_REPEAT_TEXT_BYTES: u64 = 512 * MIB;
/// Most picture bytes a document may hold.
pub const MAX_MEDIA_BYTES: u64 = 512 * MIB;
/// Most text records in a MOBI file.
pub const MAX_MOBI_RECORDS: usize = 65_535;
/// Largest decompressed MOBI text, in bytes.
pub const MAX_MOBI_TEXT: u64 = 256 * MIB;
/// Most characters that the layout of a PDF's pages is read from. Each takes
/// about 40 bytes, so this is about 160 MB. A PDF past it, or past
/// [`MAX_PDF_READ_PAGES`], is read as plain text, as one that is not understood.
pub const MAX_PDF_READ_GLYPHS: usize = 4_000_000;
/// Most bytes of text that the characters of a PDF may add up to: one
/// character may be up to 255 bytes of text, so [`MAX_PDF_READ_GLYPHS`] alone
/// does not bound them. The text is held about three times over while it is read.
pub const MAX_PDF_READ_TEXT_BYTES: usize = 64 * 1024 * 1024;
/// Most pages that the layout of a PDF is read from.
pub const MAX_PDF_READ_PAGES: usize = 3_000;
