//! Preview the real encoder output. Files live only as long as the preview.
use super::{Action, Workflow};
use crate::{
    ffmpeg,
    job::{checked_input, WorkDir},
    CancelToken, Context, Error, Kiln, Kind, Options, Result, Tool,
};
use std::{
    fs,
    path::{Path, PathBuf},
};
pub struct Preview {
    _work: WorkDir,
    pub before: PathBuf,
    pub after: PathBuf,
    pub original_bytes: u64,
    pub output_bytes: u64,
    pub estimated: bool,
    pub warnings: Vec<String>,
    pub video: bool,
}

fn size(path: &Path) -> Result<u64> {
    fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| Error::io(path, e))
}

pub fn preview(
    kiln: &Kiln,
    flow: &Workflow,
    input: &Path,
    opts: &Options,
    cancel: &CancelToken,
) -> Result<Preview> {
    flow.validate(kiln).map_err(Error::ToolUnavailable)?;
    let input = checked_input(input)?;
    let r = kiln.registry();
    let f = r
        .format_of(&input)
        .ok_or_else(|| Error::UnsupportedInput(String::new()))?;
    let video = f.kind == Kind::Video;
    let mut sample_media = video;
    let mut warnings = vec![];
    let mut source = input.clone();
    let facts = crate::inspect(kiln, &input, opts, cancel);
    let mut alpha = facts
        .as_ref()
        .and_then(|x| x.picture.as_ref())
        .is_some_and(|p| p.alpha);
    let mut animated = facts
        .as_ref()
        .and_then(|x| x.picture.as_ref())
        .is_some_and(|p| p.animated);
    if facts
        .as_ref()
        .and_then(|x| x.media.as_ref()?.hdr)
        .is_some_and(|h| h != kiln_media::video::Hdr::None)
    {
        warnings.push("Check HDR brightness and colour in the preview.".into());
    }
    for step in &flow.steps {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if step.settings.tool.remove_location
            || matches!(step.action, Action::Tool(Tool::RemoveLocation))
        {
            warnings.push("Location and camera details will be removed.".into());
        }
        if let Some(target) = step.target() {
            let t = r
                .format(target)
                .ok_or_else(|| Error::UnsupportedInput(target.into()))?;
            // A short audio/video clip omits subtitle streams and can't
            // predict the byte count of a still or a text file.
            sample_media &= matches!(t.kind, Kind::Video | Kind::Audio);
            if source == input {
                warnings.extend(kiln.drops_reading_with(&source, target, opts, cancel));
            } else {
                warnings.extend(kiln.drops(&source, target, None));
            }
            if alpha && matches!(t.ext.as_str(), "jpg" | "bmp") {
                warnings.push("The result may lose transparency.".into());
                alpha = false;
            }
            if animated && !matches!(t.ext.as_str(), "gif" | "webp" | "apng") {
                warnings.push("The result may keep only one frame.".into());
                animated = false;
            }
            match r.format_of(&source).map(|x| x.kind) {
                Some(Kind::Spreadsheet) if t.ext == "csv" => warnings
                    .push("CSV can lose formulas, formatting and displayed precision.".into()),
                Some(Kind::Presentation | Kind::Document) => {
                    warnings.push("Check fonts, layout and page breaks.".into())
                }
                Some(Kind::Image) => {
                    warnings.push("Some camera or colour metadata may change.".into())
                }
                _ => {}
            }
            source.set_extension(&t.ext);
        }
    }
    warnings.sort();
    warnings.dedup();
    let work = WorkDir::for_options(opts)?;
    let mut before = input.clone();
    let mut ratio = 1.0;
    let mut sample = flow.clone();
    if sample_media {
        let mut ctx = Context {
            progress: &mut |_| {},
            cancel,
        };
        let seconds = ffmpeg::probe_duration(opts, &input, &mut ctx)?.ok_or_else(|| {
            Error::ToolUnavailable("Video previews need FFprobe to read the duration.".into())
        })?;
        if seconds > 7.0 {
            before = work.path().join(format!("sample.{}", f.ext));
            let args = ["-t", "6", "-map", "0:v:0", "-map", "0:a?", "-c", "copy"].map(Into::into);
            ffmpeg::Encode {
                inputs: &[&input],
                pre_input: &[],
                args: &args,
                output: &before,
                duration: Some(6.),
                span: (0., 1.),
            }
            .run(opts, &mut ctx)?;
            let actual = ffmpeg::probe_duration(opts, &before, &mut ctx)?.unwrap_or(6.);
            ratio = (seconds / actual).max(1.);
            for s in &mut sample.steps {
                for cap in [
                    &mut s.settings.tool.max_bytes,
                    &mut s.settings.quality.video.fit_bytes,
                    &mut s.settings.quality.audio.fit_bytes,
                ]
                .into_iter()
                .flatten()
                {
                    *cap = ((*cap as f64 / ratio) as u64).max(1);
                }
            }
        }
    }
    let options = Options {
        out_dir: Some(work.path().to_owned()),
        ..opts.clone()
    };
    let outputs = sample.run(kiln, &before, &options, &mut |_| {}, cancel)?;
    let after = outputs
        .first()
        .ok_or_else(|| Error::ToolUnavailable("There is no output to preview.".into()))?
        .clone();
    let mut bytes = 0u64;
    for path in &outputs {
        bytes = bytes.saturating_add(size(path)?);
    }
    if outputs.len() > 1 {
        warnings.push(format!("Showing the first of {} files.", outputs.len()));
    }
    Ok(Preview {
        _work: work,
        before,
        after,
        original_bytes: size(&input)?,
        output_bytes: (bytes as f64 * ratio).round() as u64,
        estimated: ratio > 1.,
        warnings,
        video,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::WorkflowStep;
    #[test]
    fn missing_subtitles_never_save_a_video_instead() {
        let kiln = Kiln::new();
        let d = tempfile::tempdir().unwrap();
        let opts = Options {
            out_dir: Some(d.path().to_owned()),
            ..Options::default()
        };
        if !ffmpeg::installed(&opts) {
            return;
        }
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sample.mp4");
        let flow = Workflow::new(
            "Captions".into(),
            vec![
                WorkflowStep::convert("mkv", &opts),
                WorkflowStep::convert("srt", &opts),
            ],
            false,
        );
        let result = flow.run(&kiln, &source, &opts, &mut |_| {}, &CancelToken::new());
        assert!(matches!(&result, Err(Error::NothingToDo(_))), "{result:?}");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    }

    #[test]
    fn subtitle_preview_keeps_captions_after_the_sample_window() {
        let opts = Options::default();
        if !ffmpeg::installed(&opts) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sample.mp4");
        let captions = dir.path().join("late.srt");
        fs::write(
            &captions,
            b"1\n00:00:09,000 --> 00:00:10,000\nLate line\n\n",
        )
        .unwrap();
        let input = dir.path().join("captioned.mkv");
        let cancel = CancelToken::new();
        let mut ctx = Context {
            progress: &mut |_| {},
            cancel: &cancel,
        };
        ffmpeg::Encode {
            inputs: &[&source, &captions],
            pre_input: &[],
            args: &["-map", "0:v", "-map", "1:s", "-c", "copy"].map(Into::into),
            output: &input,
            duration: Some(10.),
            span: (0., 1.),
        }
        .run(&opts, &mut ctx)
        .unwrap();
        assert!(
            ffmpeg::probe_duration(&opts, &input, &mut ctx)
                .unwrap()
                .unwrap()
                > 7.
        );
        let flow = Workflow::new(
            "Captions".into(),
            vec![WorkflowStep::convert("srt", &opts)],
            false,
        );
        let view = preview(&Kiln::new(), &flow, &input, &opts, &cancel).unwrap();
        assert!(!view.estimated);
        assert!(fs::read_to_string(view.after)
            .unwrap()
            .contains("Late line"));
    }

    #[test]
    fn video_uses_a_short_converted_clip_and_estimates_full_size() {
        let opts = Options::default();
        if !ffmpeg::installed(&opts) {
            eprintln!("Skipped. FFmpeg is unavailable.");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sample.mp4");
        let input = d.path().join("long.mp4");
        let cancel = CancelToken::new();
        let mut ctx = Context {
            progress: &mut |_| {},
            cancel: &cancel,
        };
        ffmpeg::Encode {
            inputs: &[&source],
            pre_input: &["-stream_loop".into(), "11".into()],
            args: &["-map", "0:v", "-map", "0:a", "-c", "copy"].map(Into::into),
            output: &input,
            duration: Some(12.),
            span: (0., 1.),
        }
        .run(&opts, &mut ctx)
        .unwrap();
        let flow = Workflow::new(
            "Sample".into(),
            vec![WorkflowStep::convert("webm", &opts)],
            false,
        );
        let view = preview(&Kiln::new(), &flow, &input, &opts, &cancel).unwrap();
        assert!(view.video && view.estimated);
        let seconds = ffmpeg::probe_duration(&opts, &view.after, &mut ctx)
            .unwrap()
            .unwrap();
        assert!((5.0..7.0).contains(&seconds), "{seconds}");
        assert!(view.output_bytes > size(&view.after).unwrap());
    }

    #[test]
    fn preview_measures_real_bytes_warns_and_leaves_no_output() {
        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("clear.png");
        image::RgbaImage::new(96, 48).save(&input).unwrap();
        let opts = Options::default();
        let flow = Workflow::new(
            "Photo".into(),
            vec![WorkflowStep::convert("jpg", &opts)],
            false,
        );
        let p = preview(&Kiln::new(), &flow, &input, &opts, &CancelToken::new()).unwrap();
        assert!(!p.estimated);
        assert_eq!(p.output_bytes, size(&p.after).unwrap());
        assert!(p.warnings.iter().any(|m| m.contains("transparency")));
        let temp = p.after.clone();
        drop(p);
        assert!(!temp.exists());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
