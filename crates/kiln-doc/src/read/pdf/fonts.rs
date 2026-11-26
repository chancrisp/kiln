//! A PDF font's family name as Word knows it, and its kind.

use pdf_extract::FontFace;

use crate::model::FontKind;

/// Free fonts made to the measures of a Windows font, and the names PDFs give
/// the standard fonts, with the Windows font that sets text the same width.
const SAME_WIDTH: [(&str, &str); 24] = [
    ("liberation serif", "Times New Roman"),
    ("liberation sans", "Arial"),
    ("liberation sans narrow", "Arial Narrow"),
    ("liberation mono", "Courier New"),
    ("tinos", "Times New Roman"),
    ("arimo", "Arial"),
    ("cousine", "Courier New"),
    ("carlito", "Calibri"),
    ("caladea", "Cambria"),
    ("times", "Times New Roman"),
    ("times roman", "Times New Roman"),
    ("times new roman", "Times New Roman"),
    ("helvetica", "Arial"),
    ("arial", "Arial"),
    ("courier", "Courier New"),
    ("courier new", "Courier New"),
    ("nimbus rom no9 l", "Times New Roman"),
    ("nimbus roman", "Times New Roman"),
    ("nimbus roman no9 l", "Times New Roman"),
    ("nimbus sans", "Arial"),
    ("nimbus sans l", "Arial"),
    ("nimbus mono", "Courier New"),
    ("tex gyre termes", "Times New Roman"),
    ("tex gyre heros", "Arial"),
];

/// The weights that Windows installs as fonts of their own, by family.
const WEIGHT_FAMILIES: [(&str, &str, &str); 6] = [
    ("Calibri", "light", "Calibri Light"),
    ("Segoe UI", "light", "Segoe UI Light"),
    ("Segoe UI", "semibold", "Segoe UI Semibold"),
    ("Segoe UI", "semilight", "Segoe UI Semilight"),
    ("Arial", "black", "Arial Black"),
    ("Aptos", "light", "Aptos Light"),
];

/// Words that end a font name with no hyphen and say its style, not its
/// family. Weights (`Black`, `Light`) stay: they are often families of their own.
const STYLE_WORDS: [&str; 9] = [
    "BoldItalic",
    "BoldOblique",
    "Bold",
    "Italic",
    "Oblique",
    "Regular",
    "Roman",
    "Normal",
    "Bd",
];

/// The longest family name kept.
const MAX_NAME: usize = 64;

/// `name` with a space before each capital that follows a small letter or a
/// digit, and before the last capital of a run of capitals that a small
/// letter follows: `TimesNewRoman` to `Times New Roman`, `SegoeUI` to `Segoe UI`.
fn spaced(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && c.is_ascii_uppercase() {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_lower)
            {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out
}

/// The family of the font `face` names, as an installed font's name, and the
/// weight word after it (`light`, `semibold`), when there is one.
pub(super) fn family(face: &FontFace) -> Option<String> {
    let base = face.base_font.trim();
    // A subset's name starts with six capitals and a plus.
    let base = match base.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) => rest,
        _ => base,
    };
    let (fam, style) = match base.find(['-', ',']) {
        Some(i) => (&base[..i], &base[i + 1..]),
        None => (base, ""),
    };
    let mut fam = fam.trim().to_owned();
    // `TimesNewRomanPSMT`, `ArialMT`: the maker's marks are not the name.
    for mark in ["PSMT", "PS", "MT"] {
        if let Some(stem) = fam.strip_suffix(mark) {
            let spaced_stem = spaced(stem).to_ascii_lowercase();
            if mark != "MT"
                || SAME_WIDTH.iter().any(|(k, _)| *k == spaced_stem)
                || [
                    "century gothic",
                    "garamond",
                    "book antiqua",
                    "bookman old style",
                ]
                .contains(&spaced_stem.as_str())
            {
                fam = stem.to_owned();
            }
            break;
        }
    }
    // A name with no hyphen may end with its style: `ArialBold`; not a known
    // family whose name ends with such a word, as `TimesNewRoman` does.
    let mut style = style.to_owned();
    let known = SAME_WIDTH
        .iter()
        .any(|(k, _)| *k == spaced(&fam).to_ascii_lowercase());
    if style.is_empty() && !known {
        for word in STYLE_WORDS {
            if fam.len() > word.len() + 2 {
                if let Some(stem) = fam.strip_suffix(word) {
                    style = word.to_owned();
                    fam = stem.to_owned();
                    break;
                }
            }
        }
    }
    let fam = spaced(fam.trim_end_matches(['-', ',', ' ']));
    let fam: String = fam
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '<' && *c != '>' && *c != '&')
        .take(MAX_NAME)
        .collect();
    let fam = fam.trim().to_owned();
    if fam.is_empty() || !fam.chars().next().is_some_and(char::is_alphabetic) {
        return None;
    }
    let lower = fam.to_ascii_lowercase();
    let fam = SAME_WIDTH
        .iter()
        .find(|(k, _)| *k == lower)
        .map_or(fam, |(_, v)| (*v).to_owned());
    let style = style.to_ascii_lowercase();
    for (f, weight, name) in WEIGHT_FAMILIES {
        if fam == f && style.starts_with(weight) {
            return Some(name.to_owned());
        }
    }
    Some(fam)
}

/// Whether a font sets serif, sans-serif or fixed-width text: the descriptor's
/// flags when it has them, else the name.
pub(super) fn kind(face: &FontFace, family: Option<&str>) -> FontKind {
    let name = family.unwrap_or("").to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if face.flags & 1 != 0 || has(&["mono", "courier", "consolas", "code"]) {
        FontKind::Mono
    } else if has(&[
        "sans",
        "arial",
        "helvetica",
        "calibri",
        "segoe",
        "verdana",
        "aptos",
        "gothic",
    ]) {
        FontKind::Sans
    } else if face.flags & 2 != 0
        || has(&[
            "serif", "times", "roman", "georgia", "cambria", "garamond", "bodoni",
        ])
    {
        FontKind::Serif
    } else if face.flags != 0 {
        FontKind::Sans
    } else {
        FontKind::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fam(name: &str) -> Option<String> {
        family(&FontFace {
            base_font: name.to_owned(),
            ..FontFace::default()
        })
    }

    #[test]
    fn subset_tags_styles_and_maker_marks_are_not_the_family() {
        assert_eq!(
            fam("ABCDEF+TimesNewRomanPSMT").as_deref(),
            Some("Times New Roman")
        );
        assert_eq!(fam("BCDEEE+Calibri-Bold").as_deref(), Some("Calibri"));
        assert_eq!(fam("Arial,BoldItalic").as_deref(), Some("Arial"));
        assert_eq!(fam("ArialMT").as_deref(), Some("Arial"));
        assert_eq!(fam("BodoniMT-Black").as_deref(), Some("Bodoni MT"));
        assert_eq!(fam("SegoeUI").as_deref(), Some("Segoe UI"));
        assert_eq!(
            fam("QWERTY+LiberationSerif").as_deref(),
            Some("Times New Roman")
        );
        assert_eq!(fam("Helvetica-Oblique").as_deref(), Some("Arial"));
        assert_eq!(
            fam("ABCDEF+Calibri-Light").as_deref(),
            Some("Calibri Light")
        );
        assert_eq!(fam("OpenSans-SemiBold").as_deref(), Some("Open Sans"));
        assert_eq!(fam("ArialBold").as_deref(), Some("Arial"));
        assert_eq!(
            fam("FAAAAA+BodoniMTBlack").as_deref(),
            Some("Bodoni MT Black")
        );
        assert_eq!(fam("DMSans-Medium").as_deref(), Some("DM Sans"));
        assert_eq!(fam("IBMPlexMono-Regular").as_deref(), Some("IBM Plex Mono"));
        assert_eq!(fam("").as_deref(), None);
        assert_eq!(fam("ABCDEF+").as_deref(), None);
    }
}
