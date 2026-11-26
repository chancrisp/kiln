//! What the harness converts: the repository's fixtures, documents made from a
//! seed, and a folder of real files.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use kiln_doc::model::{
    Align, Block, Cell, Document, Inline, MediaId, NumStyle, Ordered, Style, Table,
};

/// Where a source came from. Only the fixtures are held to the gates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Fixture,
    Generated,
    Real,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Origin::Fixture => "fixture",
            Origin::Generated => "generated",
            Origin::Real => "real",
        }
    }
}

/// One file to convert.
#[derive(Clone, Debug)]
pub struct Source {
    /// A name that is safe in a file name and unique in the run.
    pub id: String,
    pub origin: Origin,
    pub ext: String,
    /// The file, in the harness's work folder.
    pub path: PathBuf,
    /// The file that LibreOffice is given: the same, except that a Markdown
    /// file's YAML front matter is cut off. LibreOffice's Markdown import
    /// shows that block as a paragraph of text.
    pub lo_path: PathBuf,
}

/// The types of text documents, and of workbooks, that are sources.
pub const DOC_EXTS: [&str; 8] = ["md", "html", "docx", "odt", "rtf", "txt", "epub", "mobi"];
pub const SHEET_EXTS: [&str; 4] = ["xlsx", "ods", "csv", "xls"];

pub fn is_sheet(ext: &str) -> bool {
    SHEET_EXTS.contains(&ext)
}

/// The targets of a source of the type `ext`.
pub fn targets(ext: &str) -> Vec<&'static str> {
    let all: &[&str] = if is_sheet(ext) {
        &["xlsx", "ods", "csv", "html", "pdf"]
    } else {
        &["md", "html", "docx", "odt", "rtf", "txt", "epub", "pdf"]
    };
    all.iter().copied().filter(|t| *t != ext).collect()
}

/// The repository's fixtures, copied into `work`.
pub fn fixtures(repo: &Path, work: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    for ext in DOC_EXTS.iter().chain(SHEET_EXTS.iter()) {
        let from = repo.join("tests/fixtures").join(format!("sample.{ext}"));
        if from.is_file() {
            out.push(stage(
                &from,
                work,
                &format!("fix-{ext}"),
                ext,
                Origin::Fixture,
            ));
        }
    }
    out
}

/// The files of a folder of real documents.
pub fn real(folder: &Path, work: &Path) -> Vec<Source> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let mut out = Vec::new();
    for (n, path) in files.iter().enumerate() {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if DOC_EXTS.contains(&ext.as_str()) || SHEET_EXTS.contains(&ext.as_str()) {
            out.push(stage(path, work, &format!("real-{n}"), &ext, Origin::Real));
        }
    }
    out
}

fn stage(from: &Path, work: &Path, id: &str, ext: &str, origin: Origin) -> Source {
    let dir = work.join("src");
    std::fs::create_dir_all(&dir).expect("the work folder is writable");
    let path = dir.join(format!("{id}.{ext}"));
    std::fs::copy(from, &path).expect("a source copies");
    source(id, origin, ext, path, work)
}

fn source(id: &str, origin: Origin, ext: &str, path: PathBuf, work: &Path) -> Source {
    let mut lo_path = path.clone();
    if ext == "md" {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        let body = match text
            .strip_prefix("---\n")
            .and_then(|t| t.split_once("\n---\n"))
        {
            Some((_, rest)) => rest.to_string(),
            None => text,
        };
        let dir = work.join("src-lo");
        std::fs::create_dir_all(&dir).expect("the work folder is writable");
        lo_path = dir.join(format!("{id}.md"));
        std::fs::write(&lo_path, body).expect("a source copies");
    }
    Source {
        id: id.to_string(),
        origin,
        ext: ext.to_string(),
        path,
        lo_path,
    }
}

/// The tag and type of each source that Kiln's writers make from a generated
/// document. The corpus has no workbooks, so no sheet type is among them.
const KILN_WRITES: [(&str, &str); 7] = [
    ("kmd", "md"),
    ("kdocx", "docx"),
    ("kodt", "odt"),
    ("krtf", "rtf"),
    ("khtml", "html"),
    ("ktxt", "txt"),
    ("kepub", "epub"),
];

/// Writes the generated documents as sources: each in every document type
/// that Kiln writes, and as DOCX by Pandoc from the Markdown, for sources that
/// Kiln did not write. `pandoc_docx` makes that file, or says why not.
pub fn generated(
    seed: u64,
    n: usize,
    work: &Path,
    pandoc_docx: &dyn Fn(&Path, &Path) -> Result<(), String>,
    notes: &mut Vec<String>,
) -> Vec<Source> {
    let dir = work.join("src");
    std::fs::create_dir_all(&dir).expect("the work folder is writable");
    let mut out = Vec::new();
    for (name, doc) in generate(seed, n) {
        let mut push = |tag: &str, ext: &str, path: PathBuf| {
            let id = format!("gen-{name}-{tag}");
            out.push(source(&id, Origin::Generated, ext, path, work));
        };
        let mut md = None;
        for (tag, ext) in KILN_WRITES {
            let path = dir.join(format!("gen-{name}-{tag}.{ext}"));
            match kiln_doc::write_document(&doc, ext, &path) {
                Ok(()) => {
                    push(tag, ext, path.clone());
                    if ext == "md" {
                        md = Some(path);
                    }
                }
                Err(e) => notes.push(format!("{name}: Kiln could not write {ext}: {e}")),
            }
        }
        if let Some(md) = md {
            let pdocx = dir.join(format!("gen-{name}-pdocx.docx"));
            match pandoc_docx(&md, &pdocx) {
                Ok(()) => push("pdocx", "docx", pdocx),
                Err(e) => notes.push(format!("{name}: Pandoc could not write DOCX: {e}")),
            }
        }
    }
    out
}

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const WORDS: [&str; 40] = [
    "kiln",
    "glaze",
    "clay",
    "cone",
    "firing",
    "slip",
    "wheel",
    "kneading",
    "bisque",
    "stoneware",
    "porcelain",
    "earthenware",
    "temperature",
    "ramp",
    "soak",
    "cooling",
    "shelf",
    "stilt",
    "vent",
    "damper",
    "thermocouple",
    "element",
    "brick",
    "wadding",
    "crawling",
    "pinholing",
    "crazing",
    "shivering",
    "wedging",
    "slab",
    "coil",
    "pinch",
    "trimming",
    "burnish",
    "sgraffito",
    "underglaze",
    "oxide",
    "frit",
    "feldspar",
    "silica",
];

fn sentence(rng: &mut Rng, words: usize) -> String {
    let mut s = String::new();
    for i in 0..words {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(WORDS[rng.below(WORDS.len())]);
    }
    s.push('.');
    s
}

fn text(s: &str) -> Inline {
    Inline::Text {
        text: s.to_string(),
        style: Style::empty(),
    }
}

fn styled(s: &str, style: Style) -> Inline {
    Inline::Text {
        text: s.to_string(),
        style,
    }
}

fn para(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        content: inlines,
        align: Align::Left,
    }
}

fn plain(s: &str) -> Block {
    para(vec![text(s)])
}

fn png(shade: u8) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 90, 200, 255]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("a PNG writes to memory");
    out.into_inner()
}

fn cell(blocks: Vec<Block>, col_span: u32, row_span: u32) -> Cell {
    Cell {
        blocks,
        col_span,
        row_span,
        align: Align::Left,
    }
}

/// The recipes, one feature each; `mixed` joins several.
const RECIPES: [&str; 12] = [
    "headings",
    "lists",
    "merged",
    "notes",
    "links",
    "pictures",
    "cjk",
    "rtl",
    "long-table",
    "styles",
    "quotes",
    "prose",
];

/// `n` documents from `seed`. The first twelve are one recipe each, and those
/// after are mixes of several. The same seed gives the same documents.
pub fn generate(seed: u64, n: usize) -> Vec<(String, Document)> {
    let mut rng = Rng(seed | 1);
    (0..n)
        .map(|i| {
            let mut doc = Document::default();
            let name = if i < RECIPES.len() {
                recipe(RECIPES[i], &mut doc, &mut rng);
                RECIPES[i].to_string()
            } else {
                for _ in 0..3 {
                    let pick = RECIPES[rng.below(RECIPES.len())];
                    doc.blocks.push(Block::Heading {
                        level: 2,
                        content: vec![text(&format!("Part {pick}"))],
                        id: None,
                    });
                    recipe(pick, &mut doc, &mut rng);
                }
                format!("mixed-{}", i + 1 - RECIPES.len())
            };
            doc.meta.title = Some(format!("Generated {name}"));
            kiln_doc::normalise::normalise(&mut doc);
            (name, doc)
        })
        .collect()
}

fn recipe(name: &str, doc: &mut Document, rng: &mut Rng) {
    let blocks = &mut doc.blocks;
    match name {
        "headings" => {
            for level in 1..=6u8 {
                blocks.push(Block::Heading {
                    level,
                    content: vec![text(&format!("Heading level {level}"))],
                    id: None,
                });
                blocks.push(plain(&sentence(rng, 12)));
            }
        }
        "lists" => {
            let leaf = |rng: &mut Rng| vec![plain(&sentence(rng, 4))];
            let inner = |rng: &mut Rng, ordered: bool| Block::List {
                ordered: ordered.then(Ordered::default),
                items: vec![leaf(rng), leaf(rng)],
            };
            blocks.push(Block::List {
                ordered: None,
                items: vec![
                    vec![plain(&sentence(rng, 5)), {
                        let mut deep = inner(rng, true);
                        if let Block::List { items, .. } = &mut deep {
                            items[0].push(inner(rng, false));
                        }
                        deep
                    }],
                    leaf(rng),
                    leaf(rng),
                ],
            });
            blocks.push(Block::List {
                ordered: Some(Ordered {
                    start: 4,
                    style: NumStyle::Decimal,
                }),
                items: vec![leaf(rng), leaf(rng), vec![plain("last"), inner(rng, false)]],
            });
        }
        "merged" => {
            let row = |rng: &mut Rng, n: usize| -> Vec<Cell> {
                (0..n)
                    .map(|_| cell(vec![plain(&sentence(rng, 2))], 1, 1))
                    .collect()
            };
            blocks.push(Block::Table(Table {
                look: None,
                caption: vec![text("A table with merged cells")],
                head_rows: 1,
                rows: vec![
                    vec![
                        cell(vec![plain("Kiln")], 1, 1),
                        cell(vec![plain("Firing")], 2, 1),
                    ],
                    vec![
                        cell(vec![plain("Electric")], 1, 2),
                        cell(vec![plain("Bisque")], 1, 1),
                        cell(vec![plain("Glaze")], 1, 1),
                    ],
                    vec![
                        cell(vec![plain("Slow")], 1, 1),
                        cell(vec![plain("Fast")], 1, 1),
                    ],
                    row(rng, 3),
                ],
                widths: Vec::new(),
            }));
        }
        "notes" => {
            for _ in 0..4 {
                let note = vec![plain(&sentence(rng, 6))];
                blocks.push(para(vec![
                    text(&sentence(rng, 9)),
                    Inline::Note(note),
                    text(" and more text"),
                ]));
            }
        }
        "links" => {
            for target in [
                "https://a.example/kiln",
                "mailto:potter@example.com",
                "#top",
            ] {
                blocks.push(para(vec![
                    text("See "),
                    Inline::Link {
                        href: target.to_string(),
                        content: vec![text(&sentence(rng, 2))],
                    },
                    text(" for more."),
                ]));
            }
            blocks.push(para(vec![
                Inline::Anchor("top".to_string()),
                text("The top."),
            ]));
        }
        "pictures" => {
            let ids: Vec<MediaId> = (0..3u8)
                .map(|k| {
                    doc.media
                        .add("image/png", png(40 + k * 60), &format!("p{k}.png"))
                })
                .collect();
            for id in ids {
                doc.blocks.push(para(vec![
                    text("A picture: "),
                    Inline::Image {
                        media: id,
                        alt: "a coloured square".to_string(),
                        width_pt: Some(120.0),
                        height_pt: Some(120.0),
                    },
                    text(" and its caption."),
                ]));
            }
        }
        "cjk" => {
            blocks.push(plain(
                "窯は粘土を焼くための炉です。温度は千二百度まで上がります。",
            ));
            blocks.push(plain("陶瓷是用粘土烧制而成的。窑温可以达到一千二百度。"));
            blocks.push(plain("가마는 도자기를 굽는 데 쓰는 시설입니다."));
        }
        "rtl" => {
            blocks.push(plain(
                "الفرن هو المكان الذي تُحرق فيه الفخاريات في درجات حرارة عالية.",
            ));
            blocks.push(plain("התנור משמש לשריפת כלי חרס בטמפרטורות גבוהות מאוד."));
        }
        "long-table" => {
            let mut rows = vec![(0..4)
                .map(|c| cell(vec![plain(&format!("Column {c}"))], 1, 1))
                .collect::<Vec<_>>()];
            for r in 0..300 {
                rows.push(
                    (0..4)
                        .map(|c| {
                            cell(
                                vec![plain(&format!("r{r}c{c} {}", WORDS[rng.below(40)]))],
                                1,
                                1,
                            )
                        })
                        .collect(),
                );
            }
            blocks.push(Block::Table(Table {
                look: None,
                caption: Vec::new(),
                head_rows: 1,
                rows,
                widths: Vec::new(),
            }));
        }
        "styles" => {
            for _ in 0..3 {
                blocks.push(para(vec![
                    text("Plain, "),
                    styled("bold", Style::BOLD),
                    text(", "),
                    styled("italic", Style::ITALIC),
                    text(", "),
                    styled("bold italic", Style::BOLD | Style::ITALIC),
                    text(", "),
                    styled("code", Style::CODE),
                    text(" and "),
                    styled(&sentence(rng, 3), Style::BOLD),
                ]));
            }
        }
        "quotes" => {
            blocks.push(Block::Quote(vec![
                plain(&sentence(rng, 14)),
                plain(&sentence(rng, 8)),
            ]));
            blocks.push(Block::Code {
                text: "cone 6\nramp 100 to 1222\nhold 10".to_string(),
                lang: None,
            });
            blocks.push(Block::Rule);
            blocks.push(plain(&sentence(rng, 10)));
        }
        _ => {
            for _ in 0..30 {
                let words = 20 + rng.below(40);
                blocks.push(plain(&sentence(rng, words)));
            }
        }
    }
}
