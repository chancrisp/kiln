//! What the menu decides from the selected files' paths, with no Windows
//! in it: which formats to list, and the command lines that convert.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::formats::TABLE;

/// The flag that tells Kiln the format to convert to. It is
/// `kiln_app::autostart::TO`; a packaging test checks they agree.
pub const TO: &str = "--to=";

/// A command line may hold 32,767 UTF-16 units; this leaves room.
const LINE_LIMIT: usize = 30_000;

/// The formats listed for a type: lower-case extension without its dot.
pub fn formats_for(ext: &str) -> Option<&'static [&'static str]> {
    TABLE
        .binary_search_by(|(e, _)| (*e).cmp(ext))
        .ok()
        .map(|i| TABLE[i].1)
}

/// A file's extension in lower case, `None` for none or one that isn't
/// valid Unicode (Kiln reads no such type).
pub fn extension_of(path: &Path) -> Option<String> {
    path.extension()?.to_str().map(str::to_ascii_lowercase)
}

/// The text of a format's entry: its name as the app shows it.
pub fn label(format: &str) -> String {
    if format == "workflows" {
        return "Workflows…".into();
    }
    format.to_ascii_uppercase()
}

/// The formats every file added can become, kept in the first file's order.
/// One file of a type with no formats leaves none for the whole selection.
#[derive(Default)]
pub struct Common {
    formats: Option<Vec<&'static str>>,
}

impl Common {
    pub fn new() -> Common {
        Common::default()
    }

    /// Count a file in.
    pub fn add(&mut self, path: &Path) {
        let own = extension_of(path)
            .and_then(|e| formats_for(&e))
            .unwrap_or(&[]);
        match &mut self.formats {
            None => self.formats = Some(own.to_vec()),
            Some(list) => list.retain(|f| own.contains(f)),
        }
    }

    /// Whether no format is left, so more files can't bring one back.
    pub fn is_empty(&self) -> bool {
        self.formats.as_ref().is_some_and(Vec::is_empty)
    }

    /// The formats left; none when no file was added.
    pub fn finish(self) -> Vec<&'static str> {
        self.formats.unwrap_or_default()
    }
}

/// Append `arg` to a command line, quoted so that `CommandLineToArgvW` and
/// the C runtime read it back as this one argument.
pub fn push_quoted(line: &mut Vec<u16>, arg: &[u16]) {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    line.push(QUOTE);
    let mut slashes = 0;
    for &c in arg {
        match c {
            SLASH => slashes += 1,
            QUOTE => {
                // The backslashes before a quote are doubled, then the
                // quote itself is escaped.
                line.extend(std::iter::repeat_n(SLASH, slashes * 2 + 1));
                line.push(QUOTE);
                slashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n(SLASH, slashes));
                line.push(c);
                slashes = 0;
            }
        }
    }
    // Before the closing quote they are doubled too.
    line.extend(std::iter::repeat_n(SLASH, slashes * 2));
    line.push(QUOTE);
}

fn wide(s: &OsStr) -> Vec<u16> {
    #[cfg(windows)]
    {
        std::os::windows::ffi::OsStrExt::encode_wide(s).collect()
    }
    #[cfg(not(windows))]
    {
        s.to_string_lossy().encode_utf16().collect()
    }
}

/// The command lines that convert `files` to `format` with Kiln at `exe`:
/// one, with every file, unless they would not fit in a command line, in
/// which case as few as hold them (Kiln's running window gathers the
/// files of each launch). No NUL ends them.
pub fn command_lines(exe: &Path, format: &str, files: &[PathBuf]) -> Vec<Vec<u16>> {
    let mut head = Vec::new();
    push_quoted(&mut head, &wide(exe.as_os_str()));
    head.push(b' ' as u16);
    head.extend(format!("{TO}{format}").encode_utf16());

    let mut lines = Vec::new();
    let mut line = head.clone();
    let mut files_in_line = 0;
    for file in files {
        let mut arg = vec![b' ' as u16];
        push_quoted(&mut arg, &wide(file.as_os_str()));
        if files_in_line > 0 && line.len() + arg.len() > LINE_LIMIT {
            lines.push(std::mem::replace(&mut line, head.clone()));
            files_in_line = 0;
        }
        line.extend(arg);
        files_in_line += 1;
    }
    if files_in_line > 0 {
        lines.push(line);
    }
    if format == "workflows" && lines.len() > 1 {
        // A combined size budget belongs to one Explorer invocation. Keep
        // the parts distinct even if another selection launches in between.
        // LINE_LIMIT leaves over 2,700 units for this short suffix.
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let ticks = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let pid = std::process::id();
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let total = lines.len();
        for (index, line) in lines.iter_mut().enumerate() {
            let suffix = format!("-{pid:08x}{ticks:016x}{seq:08x}-{index}-{total}");
            line.splice(head.len()..head.len(), suffix.encode_utf16());
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &[u16]) -> String {
        String::from_utf16(line).unwrap()
    }

    fn common(files: &[&str]) -> Vec<&'static str> {
        let mut c = Common::new();
        for f in files {
            c.add(Path::new(f));
        }
        c.finish()
    }

    #[test]
    fn the_table_is_sorted_with_no_type_twice_and_no_empty_list() {
        for pair in TABLE.windows(2) {
            assert!(pair[0].0 < pair[1].0, "{} before {}", pair[0].0, pair[1].0);
        }
        for (ext, list) in TABLE {
            assert!(!list.is_empty(), "{ext}");
            assert!(list.len() <= crate::formats::MOST_FORMATS, "{ext}");
            assert!(!list.contains(ext), "{ext} lists itself");
            assert_eq!(*ext, ext.to_ascii_lowercase());
        }
    }

    #[test]
    fn a_type_is_found_by_its_extension_in_lower_case() {
        assert!(formats_for("png").is_some());
        assert_eq!(formats_for("PNG"), None, "callers lower-case first");
        assert_eq!(formats_for("nosuchtype"), None);
        assert_eq!(
            extension_of(Path::new(r"C:\a\Photo.PNG")).as_deref(),
            Some("png")
        );
        assert_eq!(extension_of(Path::new(r"C:\a\noext")), None);
        assert_eq!(formats_for("ts"), None, "TypeScript shares .ts with video");
    }

    #[test]
    fn one_file_gets_its_own_types_list_in_order() {
        assert_eq!(
            common(&["a.png"]),
            ["jpg", "webp", "pdf", "avif", "gif", "tiff"]
        );
        assert_eq!(common(&["a.PNG"]), common(&["b.png"]));
    }

    #[test]
    fn mixed_types_get_what_every_file_can_become_in_the_first_files_order() {
        let png = formats_for("png").unwrap();
        let jpg = formats_for("jpg").unwrap();
        let want: Vec<&str> = png.iter().copied().filter(|f| jpg.contains(f)).collect();
        assert!(!want.is_empty());
        assert_eq!(common(&["a.png", "b.jpg"]), want);
        let swapped: Vec<&str> = jpg.iter().copied().filter(|f| png.contains(f)).collect();
        assert_eq!(common(&["b.jpg", "a.png"]), swapped);
    }

    #[test]
    fn an_unknown_file_or_no_common_format_leaves_nothing() {
        assert!(common(&[]).is_empty());
        assert!(common(&["a.zip"]).is_empty());
        assert!(common(&["a.png", "b.zip"]).is_empty());
        assert!(common(&["b.zip", "a.png"]).is_empty());
        let mut c = Common::new();
        c.add(Path::new("x.png"));
        assert!(!c.is_empty());
        c.add(Path::new("x.zip"));
        assert!(c.is_empty());
        // A sound file and a picture share only what both can become.
        let list = common(&["a.mp3", "b.png"]);
        assert!(list.iter().all(|f| {
            formats_for("mp3").unwrap().contains(f) && formats_for("png").unwrap().contains(f)
        }));
    }

    #[test]
    fn labels_are_the_names_the_app_shows() {
        assert_eq!(label("webp"), "WEBP");
        assert_eq!(crate::formats::PARENT, "Convert to");
    }

    /// A reader of a command line by the C runtime's rules.
    fn argv(line: &str) -> Vec<String> {
        let chars: Vec<char> = line.chars().collect();
        let (mut out, mut cur, mut in_quotes, mut has, mut i) =
            (Vec::new(), String::new(), false, false, 0);
        while i < chars.len() {
            let mut slashes = 0;
            while i < chars.len() && chars[i] == '\\' {
                slashes += 1;
                i += 1;
            }
            if i < chars.len() && chars[i] == '"' {
                cur.push_str(&"\\".repeat(slashes / 2));
                if slashes % 2 == 1 {
                    cur.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
                has = true;
                i += 1;
                continue;
            }
            cur.push_str(&"\\".repeat(slashes));
            if slashes > 0 {
                has = true;
            }
            if i >= chars.len() {
                break;
            }
            let c = chars[i];
            i += 1;
            if c == ' ' && !in_quotes {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            } else {
                cur.push(c);
                has = true;
            }
        }
        if has {
            out.push(cur);
        }
        out
    }

    fn many(n: usize) -> Vec<PathBuf> {
        (0..n)
            .map(|i| PathBuf::from(format!(r"C:\Users\someone\Pictures\holiday\IMG_{i:05}.png")))
            .collect()
    }

    #[test]
    fn paths_are_quoted_so_they_read_back_as_the_same_arguments() {
        let files: Vec<PathBuf> = [
            r"C:\Users\A B\Pictures\photo one.png",
            r"D:\x\ends with slash\\",
            "E:\\odd\"name\\q.png",
            r"\\server\share\ü ö\f.png",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let lines = command_lines(
            Path::new(r"C:\Program Files\Kiln\kiln-app.exe"),
            "jpg",
            &files,
        );
        assert_eq!(lines.len(), 1);
        let got = argv(&text(&lines[0]));
        assert_eq!(got[0], r"C:\Program Files\Kiln\kiln-app.exe");
        assert_eq!(got[1], "--to=jpg");
        let want: Vec<String> = files
            .iter()
            .map(|f| f.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(&got[2..], &want[..]);
    }

    #[test]
    fn a_simple_line_is_exactly_what_the_menu_would_run() {
        let lines = command_lines(
            Path::new(r"C:\K\kiln-app.exe"),
            "webp",
            &[PathBuf::from(r"C:\a\1.png"), PathBuf::from(r"C:\a\2.png")],
        );
        assert_eq!(
            lines.iter().map(|l| text(l)).collect::<Vec<_>>(),
            [r#""C:\K\kiln-app.exe" --to=webp "C:\a\1.png" "C:\a\2.png""#]
        );
    }

    #[test]
    fn workflow_chunks_are_ordered_and_unique_to_one_invocation() {
        let files = many(2000);
        let split = || command_lines(Path::new("kiln-app.exe"), "workflows", &files);
        let lines = split();
        assert!(lines.len() > 1);
        let first = argv(&text(&lines[0]))[1].clone();
        assert_ne!(first, argv(&text(&split()[0]))[1]);
        let id = first.split('-').nth(3).unwrap();
        assert_eq!(id.len(), 32);
        let mut paths = vec![];
        for (i, line) in lines.iter().enumerate() {
            let args = argv(&text(line));
            assert_eq!(args[1], format!("--to=workflows-{id}-{i}-{}", lines.len()));
            assert!(line.len() < 32767);
            paths.extend(args[2..].iter().map(PathBuf::from));
        }
        assert_eq!(paths, files);
    }

    #[test]
    fn a_long_selection_is_not_capped_but_split_to_fit_command_lines() {
        let files = many(2000);
        let lines = command_lines(Path::new(r"C:\K\kiln-app.exe"), "jpg", &files);
        assert!(lines.len() > 1, "{} files fit one line?", files.len());
        let mut seen = Vec::new();
        for line in &lines {
            assert!(line.len() <= 32_000);
            let args = argv(&text(line));
            assert_eq!(args[1], "--to=jpg");
            seen.extend(args[2..].iter().cloned());
        }
        let want: Vec<String> = files
            .iter()
            .map(|f| f.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(seen, want, "every file once, in order");
        // A few hundred files still go in one launch.
        assert_eq!(
            command_lines(Path::new("k.exe"), "jpg", &files[..300]).len(),
            1
        );
        assert!(command_lines(Path::new("k.exe"), "jpg", &[]).is_empty());
    }
}
