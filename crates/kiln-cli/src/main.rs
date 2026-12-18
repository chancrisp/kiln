//! `kiln convert <input> <format>`: the command-line front end for kiln-core.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use kiln_core::{
    inspect, suggest, CancelToken, Engines, Error, Kiln, Kind, Limit, Options, Preset, Quality,
    Suggested, Suggestion, Tool, ToolOptions,
};

#[derive(Parser)]
#[command(name = "kiln", version, about = "Convert files locally.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Save and reuse a sequence of conversions and tools.
    Workflow {
        #[command(subcommand)]
        command: Workflows,
        /// Use a different library for this command.
        #[arg(long, global = true)]
        library: Option<PathBuf>,
    },
    /// Convert a file to another format. The result is written next to the
    /// input and never replaces an existing file. Converting a paged
    /// document to an image writes one file per page; each path is printed.
    Convert {
        /// The file to convert.
        input: PathBuf,
        /// The output format, such as jpg, mp3 or docx.
        format: String,
        /// Write the result here instead of next to the input.
        #[arg(short, long, value_name = "DIR")]
        out_dir: Option<PathBuf>,
        #[command(flatten)]
        quality: QualityArgs,
        /// Path to the FFmpeg executable. Defaults to the copy that comes with
        /// Kiln, then the one on PATH.
        #[arg(long, value_name = "PATH")]
        ffmpeg: Option<PathBuf>,
        /// Path to the Pandoc executable. Defaults to the one on PATH.
        #[arg(long, value_name = "PATH")]
        pandoc: Option<PathBuf>,
        /// Path to LibreOffice's soffice.exe. Defaults to the one on PATH,
        /// then its default install folder.
        #[arg(long, value_name = "PATH")]
        libreoffice: Option<PathBuf>,
        /// Path to Calibre's ebook-convert.exe. Defaults to the one on PATH,
        /// then its default install folder.
        #[arg(long, value_name = "PATH")]
        calibre: Option<PathBuf>,
    },
    /// Run a file tool. Results are written next to the first input;
    /// originals are never changed.
    Tool {
        /// smaller, resize, remove-location, remove-edges,
        /// remove-quiet-ends, cut-in-half, save-each-page or merge. The old
        /// names compress, crop, trim and split still work.
        tool: String,
        /// The files to work on, all of one kind. Merge takes two or more of
        /// one type.
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Write results here instead of next to the input.
        #[arg(short, long, value_name = "DIR")]
        out_dir: Option<PathBuf>,
        /// Make smaller: the largest the result may be, such as 10MB or
        /// 500KB.
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        max_size: Option<u64>,
        /// Make smaller: one combined size limit across all files.
        #[arg(long, value_name = "SIZE",value_parser=parse_size,conflicts_with_all=["max_size","long_side","remove_location"])]
        total_size: Option<u64>,
        /// Make smaller and Resize: the longest side of a photo, in pixels.
        #[arg(long, value_name = "PX", value_parser = clap::value_parser!(u32).range(16..=65535))]
        long_side: Option<u32>,
        /// Make smaller and Resize: also remove location data.
        #[arg(long)]
        remove_location: bool,
        /// Path to the FFmpeg executable. Defaults to the copy that comes with
        /// Kiln, then the one on PATH.
        #[arg(long, value_name = "PATH")]
        ffmpeg: Option<PathBuf>,
        /// Path to the Pandoc executable. Defaults to the one on PATH.
        #[arg(long, value_name = "PATH")]
        pandoc: Option<PathBuf>,
        /// Path to LibreOffice's soffice.exe. Defaults to the one on PATH,
        /// then its default install folder.
        #[arg(long, value_name = "PATH")]
        libreoffice: Option<PathBuf>,
        /// Path to Calibre's ebook-convert.exe. Defaults to the one on PATH,
        /// then its default install folder.
        #[arg(long, value_name = "PATH")]
        calibre: Option<PathBuf>,
    },
    /// Suggest a conversion for each file, then a tool for the whole set
    /// and, for several files, a conversion they share. Picks made in the
    /// app are ignored, so the output is the same every time.
    Suggest {
        /// The files to look at.
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Path to the FFmpeg executable. Defaults to the copy that comes with
        /// Kiln, then the one on PATH.
        #[arg(long, value_name = "PATH")]
        ffmpeg: Option<PathBuf>,
        /// Path to the Pandoc executable. Defaults to the one on PATH.
        #[arg(long, value_name = "PATH")]
        pandoc: Option<PathBuf>,
        /// Path to LibreOffice's soffice.exe. Defaults to the one on PATH,
        /// then its default install folder.
        #[arg(long, value_name = "PATH")]
        libreoffice: Option<PathBuf>,
        /// Path to Calibre's ebook-convert.exe. Defaults to the one on PATH,
        /// then its default install folder.
        #[arg(long, value_name = "PATH")]
        calibre: Option<PathBuf>,
    },
    /// List the formats a file can be converted to.
    Formats {
        /// The file, or just a name with its extension.
        input: PathBuf,
    },
}

#[derive(Subcommand)]
enum Workflows {
    /// Save named steps in order, e.g. JPG resize=1600 remove-location.
    Save {
        name: String,
        #[arg(required = true)]
        steps: Vec<String>,
        /// Show this workflow on the wheel.
        #[arg(long)]
        pin: bool,
        #[command(flatten)]
        quality: QualityArgs,
    },
    /// Show saved names and steps.
    List,
    /// Apply a saved workflow separately to each file.
    Run {
        name: String,
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        #[arg(short, long)]
        out_dir: Option<PathBuf>,
    },
}

fn workflows(kiln: &Kiln, command: Workflows, library: Option<PathBuf>) -> Result<(), String> {
    use kiln_core::workflow::{library_dir, load_library, Workflow, WorkflowStep};
    let dir = library.map_or_else(library_dir, Ok)?;
    match command {
        Workflows::Save {
            name,
            steps,
            pin,
            quality,
        } => {
            let mut saved = vec![];
            for spec in steps {
                let mut opts = Options {
                    jpeg_quality: quality.jpeg_quality(),
                    quality: quality.quality(),
                    ..Options::default()
                };
                let (id, arg) = spec
                    .split_once('=')
                    .map_or((spec.as_str(), None), |(a, b)| (a, Some(b)));
                let step = match (Tool::parse(id), arg) {
                    (Some(Tool::Resize), Some(n)) => {
                        opts.tool.long_side =
                            Some(n.parse().map_err(|_| "Use resize=1600 for 1600 pixels.")?);
                        WorkflowStep::tool(Tool::Resize, &opts)
                    }
                    (Some(Tool::Smaller), Some(n)) => {
                        opts.tool.max_bytes = Some(parse_size(n)?);
                        WorkflowStep::tool(Tool::Smaller, &opts)
                    }
                    (Some(tool), None) => WorkflowStep::tool(tool, &opts),
                    (None, None) => WorkflowStep::convert(id, &opts),
                    _ => return Err(format!("Unknown step {spec}.")),
                };
                saved.push(step);
            }
            let path = Workflow::new(name, saved, pin).save(kiln, &dir)?;
            println!("{}", path.display());
        }
        Workflows::List => {
            let (flows, errors) = load_library(kiln, &dir)?;
            for f in flows {
                println!("{}\t{}", f.name, f.summary());
            }
            if !errors.is_empty() {
                return Err(errors.join("\n"));
            }
        }
        Workflows::Run {
            name,
            inputs,
            out_dir,
        } => {
            let flow = Workflow::load(kiln, &dir, &name)?;
            let opts = Options {
                out_dir,
                ..Options::default()
            };
            let mut errors = vec![];
            for p in inputs {
                match flow.run(kiln, &p, &opts, &mut |_| {}, &CancelToken::new()) {
                    Ok(paths) => {
                        for out in paths {
                            println!("{}", out.display());
                        }
                    }
                    Err(e) => errors.push(format!("{}: {e}", p.display())),
                }
            }
            if !errors.is_empty() {
                return Err(errors.join("\n"));
            }
        }
    }
    Ok(())
}

/// Quality settings. Each applies only where it makes sense: a bitrate
/// means nothing to a PNG, so it is ignored there.
#[derive(Args)]
struct QualityArgs {
    /// small, high or best. Sets compression for video, lossy audio and
    /// lossy images.
    #[arg(short, long, default_value = "high", value_parser = parse_preset)]
    preset: Preset,
    /// JPG and WebP quality, 1 to 100. Defaults to the preset's (75, 90 or 97).
    #[arg(short, long, value_parser = clap::value_parser!(u8).range(1..=100))]
    quality: Option<u8>,
    /// Largest size: lines for video ("720" for 720p), pixels on the long
    /// side for images and animations. "original" keeps the source's.
    #[arg(long, value_name = "N|original", value_parser = parse_limit)]
    size: Option<Limit>,
    /// Highest frame rate for video and animations, or "original".
    #[arg(long, value_name = "N|original", value_parser = parse_limit)]
    fps: Option<Limit>,
    /// Audio bitrate in kbit/s for lossy audio.
    #[arg(long, value_name = "KBPS", value_parser = clap::value_parser!(u32).range(32..=640))]
    audio_kbps: Option<u32>,
    /// Pixels per inch for pages and slides written as images.
    #[arg(long, value_name = "DPI", default_value_t = 150, value_parser = clap::value_parser!(u32).range(36..=600))]
    dpi: u32,
}

fn parse_preset(s: &str) -> Result<Preset, String> {
    Preset::parse(s).ok_or_else(|| format!("{s} isn't a preset. Use small, high or best."))
}

/// A size such as "10MB", "500 KB" or "1.5MB", in bytes. KB, MB and GB
/// are 1,000, 1,000,000 and 1,000,000,000 bytes, as Kiln shows sizes. A
/// plain number is bytes.
fn parse_size(s: &str) -> Result<u64, String> {
    let bad = || format!("{s} isn't a size. Use a number with KB, MB or GB, such as 10MB.");
    let t = s.trim().to_ascii_uppercase();
    let (number, unit) = match t.find(|c: char| c.is_ascii_alphabetic()) {
        Some(i) => (t[..i].trim(), t[i..].trim()),
        None => (t.as_str(), ""),
    };
    let scale: f64 = match unit {
        "" | "B" => 1.0,
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        _ => return Err(bad()),
    };
    let n: f64 = number.parse().map_err(|_| bad())?;
    let bytes = (n * scale).round();
    if !n.is_finite() || bytes < 1.0 || bytes > u64::MAX as f64 {
        return Err(bad());
    }
    Ok(bytes as u64)
}

/// The tool options the command line's flags set.
fn tool_options(
    max_bytes: Option<u64>,
    long_side: Option<u32>,
    remove_location: bool,
) -> ToolOptions {
    ToolOptions {
        max_bytes,
        long_side,
        remove_location,
        ..ToolOptions::default()
    }
}

/// The tool `id` names for `inputs`. The old `split` meant Save each page
/// for a PDF, so it still does when every input is a PDF.
fn resolve_tool(kiln: &Kiln, id: &str, inputs: &[PathBuf]) -> Option<Tool> {
    let tool = Tool::parse(id)?;
    let all_pdf = !inputs.is_empty()
        && inputs
            .iter()
            .all(|p| kiln.registry().format_of(p).is_some_and(|f| f.ext == "pdf"));
    if id.trim().eq_ignore_ascii_case("split") && all_pdf {
        return Some(Tool::SaveEachPage);
    }
    Some(tool)
}

fn parse_limit(s: &str) -> Result<Limit, String> {
    let s = s.trim().trim_end_matches(['p', 'P']);
    if s.eq_ignore_ascii_case("original") {
        return Ok(Limit::Original);
    }
    match s.parse::<u32>() {
        Ok(n) if n > 0 => Ok(Limit::Max(n)),
        _ => Err(format!("{s} isn't a number or \"original\".")),
    }
}

impl QualityArgs {
    fn jpeg_quality(&self) -> u8 {
        self.quality.unwrap_or(self.preset.jpeg_quality())
    }

    fn quality(&self) -> Quality {
        let mut q = Quality {
            preset: self.preset,
            size: self.size.unwrap_or_default(),
            fps: self.fps.unwrap_or_default(),
            audio_kbps: self.audio_kbps,
            page_dpi: self.dpi,
            ..Quality::default()
        };
        // Video Kiln writes itself re-encodes its sound only when asked
        // for this job (R55): the bitrate given here asks.
        if let Some(k) = self.audio_kbps {
            q.video.sound = kiln_core::quality::SoundChoice::Kbps(k);
        }
        q
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // The work opens the user's files, so it runs on a thread with a big
    // stack. A panic has already been reported by the panic hook.
    let worker = kiln_core::spawn_parser("kiln", move || run(cli)).expect("start a worker");
    worker.join().unwrap_or(ExitCode::from(101))
}

fn run(cli: Cli) -> ExitCode {
    let kiln = Kiln::new();
    match cli.command {
        Command::Workflow { command, library } => match workflows(&kiln, command, library) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("kiln: {e}");
                ExitCode::FAILURE
            }
        },
        Command::Convert {
            input,
            format,
            out_dir,
            quality,
            ffmpeg,
            pandoc,
            libreoffice,
            calibre,
        } => {
            let opts = Options {
                out_dir,
                jpeg_quality: quality.jpeg_quality(),
                quality: quality.quality(),
                engines: Engines {
                    ffmpeg,
                    pandoc,
                    libreoffice,
                    calibre,
                },
                ..Options::default()
            };
            let cancel = CancelToken::new();
            match kiln.convert_outputs(&input, &format, &opts, &mut |_| {}, &cancel) {
                Ok(outputs) => {
                    for out in outputs {
                        println!("{}", out.display());
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("kiln: {e}");
                    ExitCode::from(exit_code(&e))
                }
            }
        }
        Command::Tool {
            tool,
            inputs,
            out_dir,
            max_size,
            total_size,
            long_side,
            remove_location,
            ffmpeg,
            pandoc,
            libreoffice,
            calibre,
        } => {
            let Some(tool) = resolve_tool(&kiln, &tool, &inputs) else {
                let names: Vec<&str> = Tool::ALL.iter().map(|t| t.id()).collect();
                eprintln!("kiln: {tool} isn't a tool. Tools: {}.", names.join(", "));
                return ExitCode::from(2);
            };
            let opts = Options {
                out_dir,
                engines: Engines {
                    ffmpeg,
                    pandoc,
                    libreoffice,
                    calibre,
                },
                tool: tool_options(max_size, long_side, remove_location),
                ..Options::default()
            };
            let result = match total_size {
                Some(_) if tool != Tool::Smaller => {
                    eprintln!("kiln: --total-size needs the smaller tool.");
                    return ExitCode::from(2);
                }
                Some(max) => {
                    let mut saved = Vec::new();
                    let result = kiln_core::batch::fit_reporting(
                        &kiln,
                        &inputs,
                        max,
                        &opts,
                        &mut |event| {
                            if let Some(path) = event.output {
                                saved.push(path.to_owned());
                            }
                        },
                        &CancelToken::new(),
                    );
                    if result.is_err() {
                        for path in saved {
                            eprintln!("kiln: Already saved {}", path.display());
                        }
                    }
                    result
                }
                None => kiln.run_tool(tool, &inputs, &opts),
            };
            match result {
                Ok(outputs) => {
                    for out in outputs {
                        println!("{}", out.display());
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("kiln: {e}");
                    ExitCode::from(exit_code(&e))
                }
            }
        }
        Command::Suggest {
            inputs,
            ffmpeg,
            pandoc,
            libreoffice,
            calibre,
        } => {
            if let Some(missing) = inputs.iter().find(|p| !p.exists()) {
                eprintln!("kiln: {} doesn't exist.", missing.display());
                return ExitCode::from(2);
            }
            let opts = Options {
                engines: Engines {
                    ffmpeg,
                    pandoc,
                    libreoffice,
                    calibre,
                },
                ..Options::default()
            };
            for (name, label, reason) in suggest_rows(&kiln, &inputs, &opts) {
                println!("{name}{label}{reason}");
            }
            ExitCode::SUCCESS
        }
        Command::Formats { input } => {
            let targets = kiln.targets_for(&input);
            if targets.is_empty() {
                let ext = input
                    .extension()
                    .map(|e| e.to_string_lossy().into_owned())
                    .unwrap_or_default();
                eprintln!("kiln: {}", Error::UnsupportedInput(ext));
                return ExitCode::from(2);
            }
            for f in targets {
                println!("{}", f.code());
            }
            ExitCode::SUCCESS
        }
    }
}

/// The rows `kiln suggest` prints, already padded: one per file, then
/// `(all)` with the set's tool suggestion, then, for several files,
/// `(all)` with the conversion they share. Set rows appear only when there
/// is a suggestion.
fn suggest_rows(kiln: &Kiln, inputs: &[PathBuf], opts: &Options) -> Vec<(String, String, String)> {
    let cancel = CancelToken::new();
    // A tool is suggested only for files of one kind, which names it.
    let kind = inputs
        .first()
        .and_then(|p| kiln.registry().format_of(p))
        .map_or(Kind::Document, |f| f.kind);
    let label = |s: &Suggestion| match &s.action {
        Suggested::Convert(ext) => kiln
            .registry()
            .format(ext)
            .map(|f| f.code())
            .unwrap_or_else(|| ext.to_uppercase()),
        Suggested::Tool(tool) => tool.label(kind).to_string(),
    };

    // (name, Some((label, reason))) or (name, None) for "No suggestion."
    let mut rows: Vec<(String, Option<(String, String)>)> = Vec::new();
    let mut all_facts = Vec::new();
    for path in inputs {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let facts = inspect(kiln, path, opts, &cancel);
        let row = facts.as_ref().and_then(|f| {
            let offered = kiln.offered(&[path.as_path()], opts);
            suggest(std::slice::from_ref(f), &offered).convert
        });
        rows.push((name, row.map(|s| (label(&s), s.reason))));
        all_facts.push(facts);
    }

    // The set's suggestions need facts for every file.
    let set: Option<Vec<_>> = all_facts.into_iter().collect();
    if let Some(set) = set {
        let paths: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
        let offered = kiln.offered(&paths, opts);
        let both = suggest(&set, &offered);
        if let Some(tool) = both.tool {
            rows.push(("(all)".into(), Some((label(&tool), tool.reason))));
        }
        if inputs.len() > 1 {
            if let Some(convert) = both.convert {
                rows.push(("(all)".into(), Some((label(&convert), convert.reason))));
            }
        }
    }

    let name_width = rows
        .iter()
        .map(|(n, _)| n.chars().count())
        .max()
        .unwrap_or(0)
        + 3;
    let label_width = rows
        .iter()
        .filter_map(|(_, r)| r.as_ref().map(|(l, _)| l.chars().count()))
        .max()
        .unwrap_or(0)
        + 2;
    rows.into_iter()
        .map(|(name, row)| {
            let name = format!("{name:<name_width$}");
            match row {
                Some((label, reason)) => (name, format!("{label:<label_width$}"), reason),
                None => (name, String::new(), "No suggestion.".to_string()),
            }
        })
        .collect()
}

/// 2 for requests Kiln can't take on, 1 for conversions that failed.
fn exit_code(e: &Error) -> u8 {
    match e {
        Error::UnsupportedInput(_)
        | Error::UnknownFormat(_)
        | Error::UnsupportedPair { .. }
        | Error::ToolUnavailable(_) => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_kb_mb_and_gb() {
        assert_eq!(parse_size("10MB"), Ok(10_000_000));
        assert_eq!(parse_size("10 mb"), Ok(10_000_000));
        assert_eq!(parse_size("500KB"), Ok(500_000));
        assert_eq!(parse_size("1.5MB"), Ok(1_500_000));
        assert_eq!(parse_size("2GB"), Ok(2_000_000_000));
        assert_eq!(parse_size("123456"), Ok(123_456));
        for bad in ["", "MB", "0MB", "-1MB", "ten MB", "10TB"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_size("ten MB"),
            Err("ten MB isn't a size. Use a number with KB, MB or GB, such as 10MB.".to_owned())
        );
    }

    #[test]
    fn tool_flags_fill_the_tool_options() {
        let o = tool_options(Some(10_000_000), Some(1920), true);
        assert_eq!(o.max_bytes, Some(10_000_000));
        assert_eq!(o.long_side, Some(1920));
        assert!(o.remove_location);
        assert_eq!(tool_options(None, None, false), ToolOptions::default());
    }

    #[test]
    fn split_on_a_pdf_saves_each_page() {
        let kiln = Kiln::new();
        let t = |id: &str, files: &[&str]| {
            let paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
            resolve_tool(&kiln, id, &paths)
        };
        assert_eq!(t("split", &["a.pdf"]), Some(Tool::SaveEachPage));
        assert_eq!(t("SPLIT", &["a.pdf", "b.pdf"]), Some(Tool::SaveEachPage));
        assert_eq!(t("split", &["a.mp3"]), Some(Tool::CutInHalf));
        assert_eq!(t("cut-in-half", &["a.pdf"]), Some(Tool::CutInHalf));
        assert_eq!(t("crop", &["a.png"]), Some(Tool::RemoveEdges));
        assert_eq!(t("explode", &["a.png"]), None);
    }

    #[test]
    fn the_audio_bitrate_reaches_video_sound_too() {
        let args = |audio_kbps| QualityArgs {
            preset: Preset::High,
            quality: None,
            size: None,
            fps: None,
            audio_kbps,
            dpi: 150,
        };
        let q = args(Some(96)).quality();
        assert_eq!(q.audio_kbps, Some(96));
        assert_eq!(q.video.sound, kiln_core::quality::SoundChoice::Kbps(96));
        let q = args(None).quality();
        assert_eq!(q.video.sound, kiln_core::quality::SoundChoice::Keep);
    }
}
