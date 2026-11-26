//! Decoding of text files whose encoding is not stated.

use encoding_rs::Encoding;

/// Decodes `bytes`. A byte order mark decides first (UTF-8, UTF-16 little or
/// big endian), then valid UTF-8, then the system's ANSI code page.
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => decode_with_codepage(bytes, ansi_code_page()),
    }
}

/// Decodes `bytes` as the Windows code page `cp`. A code page that Kiln does
/// not know is read as 1252.
pub fn decode_with_codepage(bytes: &[u8], cp: u32) -> String {
    let (text, _) = encoding_for(cp).decode_without_bom_handling(bytes);
    text.into_owned()
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|p| unit([p[0], p[1]])).collect();
    String::from_utf16_lossy(&units)
}

fn encoding_for(cp: u32) -> &'static Encoding {
    match cp {
        874 => encoding_rs::WINDOWS_874,
        10000 => encoding_rs::MACINTOSH,
        932 => encoding_rs::SHIFT_JIS,
        936 => encoding_rs::GBK,
        949 => encoding_rs::EUC_KR,
        950 => encoding_rs::BIG5,
        1250 => encoding_rs::WINDOWS_1250,
        1251 => encoding_rs::WINDOWS_1251,
        1253 => encoding_rs::WINDOWS_1253,
        1254 => encoding_rs::WINDOWS_1254,
        1255 => encoding_rs::WINDOWS_1255,
        1256 => encoding_rs::WINDOWS_1256,
        1257 => encoding_rs::WINDOWS_1257,
        1258 => encoding_rs::WINDOWS_1258,
        _ => encoding_rs::WINDOWS_1252,
    }
}

#[cfg(windows)]
fn ansi_code_page() -> u32 {
    // SAFETY: GetACP takes no arguments and only reads a system setting.
    unsafe { windows_sys::Win32::Globalization::GetACP() }
}

#[cfg(not(windows))]
fn ansi_code_page() -> u32 {
    1252
}
