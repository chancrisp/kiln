//! The two measures: how much of the words of two texts agree, and how many
//! of each structural feature Pandoc finds in two files.

use std::collections::BTreeMap;

use serde_json::Value;

/// The words of `s`: lowercase runs of letters and digits, split on
/// everything else.
pub fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// The most words each side of one LCS table may have.
const LCS_CAP: usize = 20_000;
/// The size of the pieces that longer texts are cut into.
const CHUNK: usize = 4_000;

/// Twice the length of the longest common run of words (not necessarily
/// adjacent) over the words in both. Two empty texts agree entirely.
pub fn word_lcs_ratio(a: &str, b: &str) -> f64 {
    ratio_of_words(&words(a), &words(b))
}

/// [`word_lcs_ratio`] of two lists of words.
pub fn ratio_of_words(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let common = if a.len() <= LCS_CAP && b.len() <= LCS_CAP {
        lcs(a, b)
    } else {
        // Beyond the cap each text is cut into the same number of pieces,
        // matched in order, and the pieces are scored one by one.
        let pieces = a.len().max(b.len()).div_ceil(CHUNK);
        (0..pieces)
            .map(|i| {
                let cut = |len: usize, k: usize| len * k / pieces;
                lcs(
                    &a[cut(a.len(), i)..cut(a.len(), i + 1)],
                    &b[cut(b.len(), i)..cut(b.len(), i + 1)],
                )
            })
            .sum()
    };
    2.0 * common as f64 / (a.len() + b.len()) as f64
}

/// Removes every one of `phrases` from `words`. A document's title can stand
/// in its text once, twice or not at all depending on the tool: a title block,
/// a Title paragraph that Pandoc moves into its metadata, a heading, a PDF's
/// title line, a sheet's name, a title page. It can also land anywhere, since
/// Pandoc's RTF reader sets list items ahead of the text. What is left is the
/// document, and that is what is compared.
pub fn strip_phrases(words: &mut Vec<String>, phrases: &[Vec<String>]) {
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let hit = phrases
            .iter()
            .find(|p| !p.is_empty() && words[i..].starts_with(p));
        match hit {
            Some(p) => i += p.len(),
            None => {
                out.push(std::mem::take(&mut words[i]));
                i += 1;
            }
        }
    }
    *words = out;
}

/// Twice the number of words the two lists share, whatever their order, over
/// the words in both.
pub fn ratio_of_bags(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut left: BTreeMap<&str, usize> = BTreeMap::new();
    for w in a {
        *left.entry(w).or_insert(0) += 1;
    }
    let mut shared = 0;
    for w in b {
        if let Some(n) = left.get_mut(w.as_str()).filter(|n| **n > 0) {
            *n -= 1;
            shared += 1;
        }
    }
    2.0 * shared as f64 / (a.len() + b.len()) as f64
}

/// Removes the leading zeros of the words that are numbers. LibreOffice reads
/// 06 in a CSV file as the number 6, and Kiln keeps the text.
pub fn trim_leading_zeros(words: &mut [String]) {
    for w in words.iter_mut() {
        if w.len() > 1 && w.chars().all(|c| c.is_ascii_digit()) {
            let t = w.trim_start_matches('0');
            *w = if t.is_empty() {
                "0".to_string()
            } else {
                t.to_string()
            };
        }
    }
}

/// Removes the ".0" after a whole number. Pandoc's XLSX reader shows every
/// number as the floating point value it is stored as, 6.0 for 6.
pub fn trim_float_zeros(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let after_digit = i > 0 && chars[i - 1].is_ascii_digit();
        let is_zero_fraction = chars[i] == '.'
            && chars.get(i + 1) == Some(&'0')
            && !chars.get(i + 2).is_some_and(|c| c.is_ascii_digit());
        if after_digit && is_zero_fraction {
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Removes the lines that are only "Page N". LibreOffice's PDF of a
/// spreadsheet prints a footer of that kind on every page.
pub fn drop_page_footers(text: &str) -> String {
    text.lines()
        .filter(|l| {
            let mut w = l.split_whitespace();
            !(w.next() == Some("Page")
                && w.next()
                    .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
                && w.next().is_none())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Removes the numbers that start a line of Pandoc's plain text, "1.  clay".
/// LibreOffice's EPUB export writes every bullet list as a numbered one.
pub fn drop_list_numbers(text: &str) -> String {
    text.lines()
        .map(|l| {
            let t = l.trim_start();
            match t.split_once(". ") {
                Some((n, rest)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => rest,
                _ => l,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The length of the longest common subsequence, in two rolling rows.
fn lcs(a: &[String], b: &[String]) -> usize {
    let mut prev = vec![0u32; b.len() + 1];
    let mut row = vec![0u32; b.len() + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            row[j + 1] = if x == y {
                prev[j] + 1
            } else {
                row[j].max(prev[j + 1])
            };
        }
        std::mem::swap(&mut prev, &mut row);
    }
    prev[b.len()] as usize
}

/// A thing that Pandoc's reader can count in a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    Heading(u8),
    ListItems,
    TableRows,
    TableCells,
    Links,
    Images,
    Notes,
    Strong,
    Emph,
}

impl Feature {
    pub fn name(self) -> String {
        match self {
            Feature::Heading(n) => format!("h{n}"),
            Feature::ListItems => "list items".to_string(),
            Feature::TableRows => "table rows".to_string(),
            Feature::TableCells => "table cells".to_string(),
            Feature::Links => "links".to_string(),
            Feature::Images => "images".to_string(),
            Feature::Notes => "notes".to_string(),
            Feature::Strong => "strong".to_string(),
            Feature::Emph => "emph".to_string(),
        }
    }
}

pub type Counts = BTreeMap<Feature, usize>;

/// The counts in a Pandoc JSON document.
pub fn count(doc: &Value) -> Counts {
    let mut counts = Counts::new();
    visit(&doc["blocks"], &mut counts);
    counts
}

fn bump(counts: &mut Counts, f: Feature, by: usize) {
    *counts.entry(f).or_insert(0) += by;
}

fn visit(v: &Value, counts: &mut Counts) {
    match v {
        Value::Array(items) => items.iter().for_each(|i| visit(i, counts)),
        Value::Object(map) => {
            let content = map.get("c").unwrap_or(&Value::Null);
            match map.get("t").and_then(Value::as_str) {
                Some("Header") => {
                    let level = content[0].as_u64().unwrap_or(1).clamp(1, 6) as u8;
                    bump(counts, Feature::Heading(level), 1);
                }
                Some("BulletList") => {
                    bump(
                        counts,
                        Feature::ListItems,
                        content.as_array().map_or(0, Vec::len),
                    );
                }
                Some("OrderedList") => {
                    bump(
                        counts,
                        Feature::ListItems,
                        content[1].as_array().map_or(0, Vec::len),
                    );
                }
                Some("DefinitionList") => {
                    bump(
                        counts,
                        Feature::ListItems,
                        content.as_array().map_or(0, Vec::len),
                    );
                }
                Some("Table") => table(content, counts),
                Some("Link") => bump(counts, Feature::Links, 1),
                Some("Image") => bump(counts, Feature::Images, 1),
                Some("Note") => bump(counts, Feature::Notes, 1),
                Some("Strong") => bump(counts, Feature::Strong, 1),
                Some("Emph") => bump(counts, Feature::Emph, 1),
                _ => {}
            }
            visit(content, counts);
        }
        _ => {}
    }
}

/// Rows and cells of a Pandoc table: its head, its bodies' head and body
/// rows, and its foot. A row is `[attr, [cell]]`.
fn table(c: &Value, counts: &mut Counts) {
    let mut rows: Vec<&Value> = Vec::new();
    if let Some(head) = c[3][1].as_array() {
        rows.extend(head);
    }
    for body in c[4].as_array().into_iter().flatten() {
        rows.extend(body[2].as_array().into_iter().flatten());
        rows.extend(body[3].as_array().into_iter().flatten());
    }
    if let Some(foot) = c[5][1].as_array() {
        rows.extend(foot);
    }
    bump(counts, Feature::TableRows, rows.len());
    let cells: usize = rows
        .iter()
        .map(|r| r[1].as_array().map_or(0, Vec::len))
        .sum();
    bump(counts, Feature::TableCells, cells);
}

/// Whether Pandoc's reading of a source of the type `ext` is a reference for
/// structure. TXT holds only text, so Pandoc reading it as Markdown would
/// invent structure the file does not have, and Pandoc cannot read MOBI.
pub fn source_holds_structure(ext: &str) -> bool {
    !matches!(ext, "txt" | "mobi")
}

/// Whether a file of the type `target`, read back by Pandoc, can show the
/// feature, so that a count that differs there is Kiln's doing. Every
/// exclusion is a limit of the format or of Pandoc's reader or writer for it:
///
/// - TXT and PDF hold no structure and are not read back as structure.
/// - Pandoc's ODT writer sets bold and italic through the paragraph styles of
///   headings and table heads, and its reader gives those back as Strong and
///   Emph, so Pandoc's counts there are not the source's.
/// - RTF has no heading level, link or picture that Pandoc's reader returns,
///   and its reader keeps neither list items nor notes as such.
pub fn holds(target: &str, f: Feature) -> bool {
    match target {
        "txt" | "pdf" => false,
        "odt" => !matches!(f, Feature::Strong | Feature::Emph),
        "rtf" => matches!(
            f,
            Feature::Strong | Feature::Emph | Feature::TableRows | Feature::TableCells
        ),
        _ => true,
    }
}

/// Whether Pandoc's reader for the type `src` can see the feature in the
/// source, so that Pandoc's conversion carries it: its RTF reader does not map
/// paragraph styles to headings.
fn source_shows(src: &str, f: Feature) -> bool {
    !(src == "rtf" && matches!(f, Feature::Heading(_)))
}

/// Where `kiln` and `reference` differ on a feature the target holds, as
/// `(feature, kiln's count, the reference's count)`. A Title paragraph in a
/// DOCX or ODT source, and the title page of an EPUB, are a heading to Kiln
/// (spec 6.2) and the title in the metadata to Pandoc, so Kiln may count one
/// more first-level heading there. This is a title the source gives. The
/// file's name is never one: Kiln keeps it out of the text.
pub fn differences(
    src: &str,
    target: &str,
    kiln: &Counts,
    reference: &Counts,
) -> Vec<(Feature, usize, usize)> {
    let mut all: Vec<Feature> = kiln.keys().chain(reference.keys()).copied().collect();
    all.sort();
    all.dedup();
    all.into_iter()
        .filter(|f| holds(target, *f) && source_shows(src, *f))
        .filter_map(|f| {
            let (k, r) = (
                kiln.get(&f).copied().unwrap_or(0),
                reference.get(&f).copied().unwrap_or(0),
            );
            let title =
                f == Feature::Heading(1) && matches!(src, "docx" | "odt" | "epub") && k == r + 1;
            (k != r && !title).then_some((f, k, r))
        })
        .collect()
}

/// Checks the measures on small texts. A harness with no libtest cannot run
/// `#[test]` functions, so `main` calls this first.
pub fn self_test() {
    let near = |x: f64, y: f64| (x - y).abs() < 1e-9;
    assert!(near(word_lcs_ratio("a b c", "a b c"), 1.0));
    assert!(near(word_lcs_ratio("a b c", "a c"), 0.8));
    assert!(near(word_lcs_ratio("", ""), 1.0));
    assert!(near(word_lcs_ratio("a", ""), 0.0));
    assert!(near(word_lcs_ratio("Hello, WORLD!", "hello world"), 1.0));
    assert!(near(word_lcs_ratio("a-b_c", "a b c"), 1.0));
    // Past the cap the texts are scored in pieces.
    let long: String = (0..25_000).map(|i| format!("w{i} ")).collect();
    assert!(near(word_lcs_ratio(&long, &long), 1.0));
    let json: Value = serde_json::from_str(
        r#"{"blocks":[{"t":"Header","c":[2,["",[],[]],[]]},
        {"t":"BulletList","c":[[[{"t":"Para","c":[{"t":"Strong","c":[]}]}]],[[]]]},
        {"t":"Table","c":[["",[],[]],[null,[]],[],
          ["",[["",[["",[],[],[]],["",[],[]]]]]],
          [["",0,[],[["",[["",[],[],[]]]]]]],
          ["",[]]]}]}"#,
    )
    .expect("test JSON");
    let c = count(&json);
    assert_eq!(c.get(&Feature::Heading(2)), Some(&1));
    assert_eq!(c.get(&Feature::ListItems), Some(&2));
    assert_eq!(c.get(&Feature::Strong), Some(&1));
    assert_eq!(c.get(&Feature::TableRows), Some(&2));
}
