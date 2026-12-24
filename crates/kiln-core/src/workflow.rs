//! Settings a saved workflow can carry from one job to another.
//!
//! Keep this an allowlist. A workflow must never choose an executable,
//! scratch directory or output path, even if someone edits its TOML.

use std::path::{Path, PathBuf};

use crate::{JobKind, Kiln, Limit, Options, Quality, Tool, ToolOptions};
use kiln_media::video::{SoundChoice, VideoSetting};
use kiln_media::Setting;
use serde::{Deserialize, Serialize};

mod library;
mod preview;
pub use library::{library_dir, load_library, save_new_record, Workflow};
pub use preview::{preview, Preview};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum Action {
    Convert(String),
    Tool(Tool),
}

/// A repeatable job without the original input files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowStep {
    action: Action,
    settings: WorkflowSettings,
}

impl WorkflowStep {
    pub fn capture(job: &JobKind, options: &Options) -> Option<Self> {
        let action = match job {
            JobKind::Convert { target, .. } => Action::Convert(target.clone()),
            JobKind::Tool { tool, .. } => Action::Tool(*tool),
            JobKind::Workflow { .. } => return None,
        };
        Some(Self {
            action,
            settings: WorkflowSettings::capture(options),
        })
    }

    /// Check the new selection against the same routes and tools that Kiln
    /// offers for a fresh job. No input is opened and no output is created.
    pub fn prepare(
        &self,
        kiln: &Kiln,
        inputs: &[PathBuf],
        context: &Options,
    ) -> Result<(JobKind, Options), &'static str> {
        let mut options = context.clone();
        self.settings.apply_to(&mut options)?;
        let job = match &self.action {
            Action::Convert(target) => {
                let [input] = inputs else {
                    return Err("Choose one file for this conversion.");
                };
                let registry = kiln.registry();
                let from = registry
                    .format_of(input)
                    .ok_or("Kiln can’t read this file type.")?;
                let to = registry
                    .format(target)
                    .ok_or("Choose a supported output format.")?;
                if registry.route(from, to).is_none() {
                    return Err("This workflow can’t convert this file type.");
                }
                JobKind::Convert {
                    input: input.clone(),
                    target: to.ext.clone(),
                }
            }
            Action::Tool(tool) => {
                let paths: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
                if !kiln.tools_for(&paths).contains(tool) {
                    return Err("This tool can’t run on the selected files.");
                }
                JobKind::Tool {
                    tool: *tool,
                    inputs: inputs.to_vec(),
                }
            }
        };
        Ok((job, options))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowSettings {
    jpeg_quality: u8,
    quality: Quality,
    tool: ToolOptions,
}

impl WorkflowSettings {
    pub fn capture(options: &Options) -> Self {
        Self {
            jpeg_quality: options.jpeg_quality,
            quality: options.quality,
            tool: options.tool.clone(),
        }
    }

    /// Validate the entire saved selection before changing any job settings.
    pub fn apply_to(&self, job: &mut Options) -> Result<(), &'static str> {
        self.validate()?;
        job.jpeg_quality = self.jpeg_quality;
        job.quality = self.quality;
        job.tool.clone_from(&self.tool);
        Ok(())
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let q = &self.quality;
        let a = &q.audio;
        let v = &q.video;
        let t = &self.tool;
        if !(1..=100).contains(&self.jpeg_quality)
            || !(36..=600).contains(&q.page_dpi)
            || matches!(q.size, Limit::Max(0))
            || matches!(q.fps, Limit::Max(0))
            || q.audio_kbps.is_some_and(|n| !(32..=640).contains(&n))
        {
            return Err("Check the workflow’s quality settings.");
        }
        if [a.fit_bytes, v.fit_bytes, t.max_bytes]
            .into_iter()
            .flatten()
            .any(|n| n == 0 || n > i64::MAX as u64)
            || t.long_side == Some(0)
            || t.picture_lines == Some(0)
        {
            return Err("Check the workflow’s size limits.");
        }
        if v.max_lines == Some(0)
            || v.max_fps == Some(0)
            || v.sound == SoundChoice::Kbps(0)
            || matches!(
                v.setting,
                Some(VideoSetting::Quality(101..) | VideoSetting::Kbps(0))
            )
        {
            return Err("Check the workflow’s video settings.");
        }
        let depth = |bits: u16| matches!(bits, 16 | 24 | 32);
        let valid = match a.setting {
            Some(Setting::Pcm { bits, float }) => depth(bits) && (!float || bits == 32),
            Some(Setting::LameVbr { tenths }) => tenths <= 90,
            Some(Setting::VorbisQ { tenths }) => (-10..=100).contains(&tenths),
            Some(Setting::FlacLevel { level, bits }) => level <= 8 && bits.is_none_or(depth),
            Some(Setting::WavPack { mode, bits }) => mode <= 3 && bits.is_none_or(depth),
            Some(
                Setting::Kbps { kbps }
                | Setting::Opus { kbps, .. }
                | Setting::VorbisAbr { kbps }
                | Setting::LameAbr { kbps }
                | Setting::LameCbr { kbps },
            ) => kbps > 0,
            None => true,
        };
        if !valid || !a.bits.is_none_or(depth) || a.rate == Some(0) || a.kbps == Some(0) {
            return Err("Check the workflow’s audio settings.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Engines, Preset};
    use kiln_media::video::VCodec;

    #[test]
    fn replays_a_conversion_on_a_new_photo_without_replacing_files() {
        let kiln = Kiln::new();
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("second.png");
        let existing = dir.path().join("second.jpg");
        image::RgbImage::new(80, 40).save(&input).unwrap();
        let original = std::fs::read(&input).unwrap();
        std::fs::write(&existing, b"already here").unwrap();
        let job = JobKind::Convert {
            input: "private-first.png".into(),
            target: "jpg".into(),
        };
        let mut opts = Options::default();
        opts.quality.size = Limit::Max(32);
        let text = toml::to_string(&WorkflowStep::capture(&job, &opts).unwrap()).unwrap();
        assert!(!text.contains("private-first"));
        let path = dir.path().join("photo.toml");
        std::fs::write(&path, text).unwrap();
        let step: WorkflowStep = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (job, options) = step
            .prepare(&kiln, std::slice::from_ref(&input), &Options::default())
            .unwrap();
        let JobKind::Convert { input: new, target } = job else {
            panic!("expected a conversion")
        };
        let result = kiln.convert(&new, &target, &options).unwrap();
        assert_eq!(image::image_dimensions(&result).unwrap(), (32, 16));
        assert_eq!(std::fs::read(&existing).unwrap(), b"already here");
        assert_eq!(std::fs::read(&input).unwrap(), original);
        assert!(step.prepare(&kiln, &[input, existing], &opts).is_err());
    }

    #[test]
    fn only_registered_conversions_can_be_prepared() {
        let kiln = Kiln::new();
        let options = Options::default();
        for target in ["../result.jpg", "jpg --other", "mp3"] {
            let job = JobKind::Convert {
                input: "photo.png".into(),
                target: target.into(),
            };
            let saved = WorkflowStep::capture(&job, &options).unwrap();
            assert!(saved
                .prepare(&kiln, &["second.png".into()], &options)
                .is_err());
        }
    }

    #[test]
    fn editing_a_pin_keeps_the_previous_definition_and_rejects_stale_changes() {
        let kiln = Kiln::new();
        let dir = tempfile::tempdir().unwrap();
        let mut flow = Workflow::new(
            "Email".into(),
            vec![WorkflowStep::convert("jpg", &Options::default())],
            true,
        );
        let path = flow.save(&kiln, dir.path()).unwrap();
        let original = std::fs::read(path).unwrap();
        let prior = flow.clone();
        flow.pinned = false;
        flow.revise(&kiln, dir.path(), &prior).unwrap();
        assert!(!Workflow::load(&kiln, dir.path(), "Email").unwrap().pinned);
        let version = std::fs::read_dir(dir.path().join("versions"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            std::fs::read(version.join("previous.toml")).unwrap(),
            original
        );
        assert!(prior.revise(&kiln, dir.path(), &prior).is_err());
        assert_eq!(load_library(&kiln, dir.path()).unwrap().0, vec![flow]);
    }

    #[test]
    fn failed_or_cancelled_flows_never_publish_intermediates() {
        let kiln = Kiln::new();
        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("input.png");
        image::RgbImage::new(100, 80).save(&input).unwrap();
        let mut opts = Options::default();
        let convert = WorkflowStep::convert("jpg", &opts);
        opts.tool.max_bytes = Some(2);
        let flow = Workflow::new(
            "Test".into(),
            vec![convert, WorkflowStep::tool(Tool::Smaller, &opts)],
            false,
        );
        let cancel = crate::CancelToken::new();
        assert!(flow
            .run(&kiln, &input, &opts, &mut |_| {}, &cancel)
            .is_err());
        cancel.cancel();
        assert!(matches!(
            flow.run(&kiln, &input, &opts, &mut |_| {}, &cancel),
            Err(crate::Error::Cancelled)
        ));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_saved_tool_checks_the_new_selection() {
        let kiln = Kiln::new();
        let mut opts = Options::default();
        opts.tool.long_side = Some(200);
        let job = JobKind::Tool {
            tool: Tool::Resize,
            inputs: vec!["first.jpg".into()],
        };
        let text = toml::to_string(&WorkflowStep::capture(&job, &opts).unwrap()).unwrap();
        assert!(!text.contains("first.jpg"));
        let step: WorkflowStep = toml::from_str(&text).unwrap();
        let next = Options::default();
        assert!(step.prepare(&kiln, &["notes.txt".into()], &next).is_err());
        assert!(step.prepare(&kiln, &[], &next).is_err());
        let (job, settings) = step.prepare(&kiln, &["second.jpg".into()], &next).unwrap();
        assert_eq!(
            job,
            JobKind::Tool {
                tool: Tool::Resize,
                inputs: vec!["second.jpg".into()]
            }
        );
        assert_eq!(settings.tool, opts.tool);
    }

    #[test]
    fn carries_the_settings_but_never_the_paths() {
        let source = Options {
            out_dir: Some("private-results".into()),
            engines: Engines {
                ffmpeg: Some("private-engine".into()),
                ..Engines::default()
            },
            temp_root: Some("private-temp".into()),
            jpeg_quality: 82,
            quality: Quality {
                preset: Preset::Small,
                size: Limit::Max(1920),
                fps: Limit::Original,
                ..Quality::default()
            },
            tool: ToolOptions {
                remove_location: true,
                long_side: Some(1200),
                ..ToolOptions::default()
            },
        };
        let text = toml::to_string(&WorkflowSettings::capture(&source)).unwrap();
        assert!(!text.contains("private"));
        let saved: WorkflowSettings = toml::from_str(&text).unwrap();
        let mut job = Options {
            out_dir: Some("other-results".into()),
            temp_root: Some("other-temp".into()),
            engines: Engines {
                ffmpeg: Some("other-engine".into()),
                ..Engines::default()
            },
            ..Options::default()
        };
        let before = job.clone();
        saved.apply_to(&mut job).unwrap();
        assert_eq!(job.engines, before.engines);
        assert_eq!(job.out_dir, before.out_dir);
        assert_eq!(job.temp_root, before.temp_root);
        assert_eq!(job.quality, source.quality);
        assert_eq!(job.jpeg_quality, source.jpeg_quality);
        assert_eq!(job.tool, source.tool);
    }

    #[test]
    fn precise_media_choices_survive_a_round_trip() {
        let mut job = Options::default();
        job.quality.video.codec = VCodec::Hevc;
        job.quality.video.sound = SoundChoice::Kbps(192);
        job.quality.video.setting = Some(VideoSetting::Quality(87));
        job.quality.audio.setting = Some(Setting::Opus {
            kbps: 128,
            speech: true,
        });
        let saved = WorkflowSettings::capture(&job);
        let text = toml::to_string(&saved).unwrap();
        let read: WorkflowSettings = toml::from_str(&text).unwrap();
        let mut next = Options::default();
        read.apply_to(&mut next).unwrap();
        assert_eq!(next, job);
    }

    #[test]
    fn edits_cannot_redirect_jobs_or_partially_apply_invalid_settings() {
        let mut job = Options::default();
        let mut saved = WorkflowSettings::capture(&job);
        let text = toml::to_string(&saved).unwrap();
        for extra in [
            "out_dir = 'other'",
            "engines.ffmpeg = 'other'",
            "temp_root = 'other'",
        ] {
            assert!(toml::from_str::<WorkflowSettings>(&format!("{extra}\n{text}")).is_err());
        }
        saved.jpeg_quality = 72;
        saved.tool.max_bytes = Some(0);
        assert!(saved.apply_to(&mut job).is_err());
        assert_eq!(job, Options::default());
    }
}
