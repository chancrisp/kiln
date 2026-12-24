//! Named, portable jobs. The last step alone writes into the selected folder.
use super::{Action, WorkflowStep};
use crate::{job::WorkDir, CancelToken, Error, JobKind, Kiln, Options, Progress, Tool};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Save a new workflow definition or history record without exposing
/// partial TOML to readers or replacing a competing writer's file.
pub fn save_new_record(path: &Path, text: &str) -> std::io::Result<()> {
    publish(path, |file| file.write_all(text.as_bytes()))
}

fn publish(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut staged =
        tempfile::NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
    write(staged.as_file_mut())?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

const MAX_BYTES: u64 = 65536;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    version: u8,
    pub name: String,
    #[serde(default)]
    pub pinned: bool,
    pub steps: Vec<WorkflowStep>,
}

pub fn library_dir() -> Result<PathBuf, String> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("Kiln").join("workflows"))
        .ok_or_else(|| "Windows couldn't find the app data folder.".to_owned())
}

fn valid_name(name: &str) -> Result<(), String> {
    let reserved = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if name.trim() != name
        || name.is_empty()
        || name.chars().count() > 40
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        || matches!(
            reserved.as_str(),
            "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
        )
        || (reserved.starts_with("COM") || reserved.starts_with("LPT"))
            && reserved[3..].chars().count() == 1
            && reserved[3..].chars().all(|c| c.is_numeric())
    {
        return Err(
            "Choose a workflow name of up to 40 characters that Windows can use as a file name."
                .into(),
        );
    }
    Ok(())
}

fn version_folder(dir: &Path) -> Result<PathBuf, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let versions = dir.join("versions");
    fs::create_dir_all(&versions).map_err(|e| e.to_string())?;
    if !versions
        .symlink_metadata()
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("Choose a regular workflow versions folder.".into());
    }
    // Preserve the existing timestamp-pid grammar even on coarse clocks.
    for stamp in now.. {
        let version = versions.join(format!("{stamp}-{}", std::process::id()));
        match fs::create_dir(&version) {
            Ok(()) => return Ok(version),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    unreachable!()
}

fn same_definition(source: &Path, target: &Path) -> bool {
    target.symlink_metadata().is_ok_and(|m| m.is_file())
        && fs::canonicalize(source).is_ok_and(|s| fs::canonicalize(target).is_ok_and(|t| t == s))
}

impl WorkflowStep {
    pub fn convert(target: &str, options: &Options) -> Self {
        Self {
            action: Action::Convert(target.to_ascii_lowercase()),
            settings: super::WorkflowSettings::capture(options),
        }
    }
    pub fn tool(tool: Tool, options: &Options) -> Self {
        Self {
            action: Action::Tool(tool),
            settings: super::WorkflowSettings::capture(options),
        }
    }
    pub fn target(&self) -> Option<&str> {
        match &self.action {
            Action::Convert(t) => Some(t),
            _ => None,
        }
    }
    /// Predict the next format without opening a file (including tools that
    /// read HEIC or AVIF and write their result as JPG).
    pub fn next_path(&self, kiln: &Kiln, path: &Path) -> PathBuf {
        match &self.action {
            Action::Convert(t) => kiln
                .registry()
                .format(t)
                .map(|f| path.with_extension(&f.ext)),
            Action::Tool(Tool::RemoveLocation | Tool::Resize | Tool::RemoveEdges) => kiln
                .registry()
                .format_of(path)
                .map(|f| path.with_extension(crate::photo::saved_as(&f.ext))),
            _ => None,
        }
        .unwrap_or_else(|| path.to_owned())
    }

    pub fn label(&self) -> String {
        match &self.action {
            Action::Convert(ext) => ext.to_ascii_uppercase(),
            Action::Tool(Tool::Resize) => format!(
                "Resize to {} px",
                self.settings.tool.long_side.unwrap_or_default()
            ),
            Action::Tool(Tool::Smaller) if self.settings.tool.max_bytes.is_some() => format!(
                "Fit under {}",
                crate::about(self.settings.tool.max_bytes.unwrap())
            ),
            Action::Tool(t) => t.id().replace('-', " "),
        }
    }
}

impl Workflow {
    pub fn new(name: String, steps: Vec<WorkflowStep>, pinned: bool) -> Self {
        Self {
            version: 1,
            name,
            steps,
            pinned,
        }
    }
    pub fn validate(&self, kiln: &Kiln) -> Result<(), String> {
        valid_name(&self.name)?;
        if self.version != 1 || !(1..=8).contains(&self.steps.len()) {
            return Err("Use between one and eight steps in a version 1 workflow.".into());
        }
        for (i, s) in self.steps.iter().enumerate() {
            s.settings.validate()?;
            match &s.action {
                Action::Convert(t) if kiln.registry().format(t).is_none() => {
                    return Err(format!("Unknown format in step {}.", i + 1))
                }
                Action::Tool(Tool::Merge) => {
                    return Err("Use Merge directly on a selection of files.".into())
                }
                Action::Tool(Tool::SaveEachPage | Tool::CutInHalf) if i + 1 != self.steps.len() => {
                    return Err("Put a step that splits a file last.".into())
                }
                Action::Tool(Tool::Resize)
                    if !matches!(s.settings.tool.long_side, Some(16..=65535)) =>
                {
                    return Err("Choose the longest side from 16 to 65535 pixels.".into())
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub fn summary(&self) -> String {
        self.steps
            .iter()
            .map(WorkflowStep::label)
            .collect::<Vec<_>>()
            .join(" → ")
    }
    fn definition(&self, kiln: &Kiln) -> Result<String, String> {
        self.validate(kiln)?;
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_BYTES {
            return Err("This workflow is too large.".into());
        }
        Ok(text)
    }
    pub fn save(&self, kiln: &Kiln, dir: &Path) -> Result<PathBuf, String> {
        let text = self.definition(kiln)?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.toml", self.name));
        save_new_record(&path, &text).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                "A workflow already has that name. Choose another name.".to_owned()
            } else {
                e.to_string()
            }
        })?;
        Ok(path)
    }
    /// Update only an explicitly selected, unchanged definition. Leave a
    /// byte-for-byte copy of its original TOML (including hand-written comments).
    pub fn revise(&self, kiln: &Kiln, dir: &Path, expected: &Self) -> Result<(), String> {
        self.validate(kiln)?;
        if self.name != expected.name || Self::load(kiln, dir, &self.name)? != *expected {
            return Err("This workflow changed. Reopen it before saving.".into());
        }
        if self == expected {
            return Ok(());
        }
        self.replace_definition(kiln, dir, expected)
    }

    // Called for an edit, or a spelling change on a case-insensitive volume.
    fn replace_definition(&self, kiln: &Kiln, dir: &Path, expected: &Self) -> Result<(), String> {
        let text = self.definition(kiln)?;
        let version = version_folder(dir)?;
        let source = dir.join(format!("{}.toml", expected.name));
        let target = dir.join(format!("{}.toml", self.name));
        let old = fs::File::open(&source).map_err(|e| e.to_string())?;
        publish(&version.join("previous.toml"), |backup| {
            std::io::copy(&mut old.take(MAX_BYTES + 1), backup).map(|_| ())
        })
        .map_err(|e| e.to_string())?;
        let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        staged
            .write_all(text.as_bytes())
            .and_then(|_| staged.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        if Self::load(kiln, dir, &expected.name)? != *expected
            || (source != target && !same_definition(&source, &target))
        {
            return Err("This workflow changed. Reopen it before saving.".into());
        }
        staged
            .persist(target)
            .map(|_| ())
            .map_err(|e| e.error.to_string())
    }
    pub fn load(kiln: &Kiln, dir: &Path, name: &str) -> Result<Self, String> {
        valid_name(name)?;
        let path = dir.join(format!("{name}.toml"));
        let flow = Self::read_definition(kiln, &path, name)?;
        if !flow.name.eq_ignore_ascii_case(name) {
            return Err("The workflow name must match its file name.".into());
        }
        Ok(flow)
    }
    fn read_definition(kiln: &Kiln, path: &Path, name: &str) -> Result<Self, String> {
        if !path
            .symlink_metadata()
            .map_err(|e| e.to_string())?
            .is_file()
        {
            return Err("Choose a regular workflow file.".into());
        }
        let mut text = String::new();
        fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES + 1).read_to_string(&mut text))
            .map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_BYTES {
            return Err("This workflow is too large.".into());
        }
        let flow: Self = toml::from_str(&text)
            .map_err(|e| format!("Can't read {name}.toml. {}", e.message()))?;
        flow.validate(kiln)?;
        Ok(flow)
    }

    /// Only list previous definitions produced by Kiln. Ignore incomplete saves
    /// and corrupt entries without hiding the rest of the library.
    pub fn versions(kiln: &Kiln, dir: &Path) -> Result<Vec<(u128, Self)>, String> {
        let base = dir.join("versions");
        if !base.try_exists().map_err(|e| e.to_string())? {
            return Ok(vec![]);
        }
        if !base.symlink_metadata().map_err(|e| e.to_string())?.is_dir() {
            return Err("Can't open the workflow versions folder.".into());
        }
        let mut entries = Vec::new();
        for item in fs::read_dir(base).map_err(|e| e.to_string())?.flatten() {
            if !item.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = item.file_name();
            let Some((time, pid)) = name.to_str().and_then(|s| s.split_once('-')) else {
                continue;
            };
            let (Ok(stamp), Ok(_)) = (time.parse::<u128>(), pid.parse::<u32>()) else {
                continue;
            };
            entries.push((stamp, item.path().join("previous.toml")));
        }
        entries.sort_unstable_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
        Ok(entries
            .into_iter()
            .filter_map(|(stamp, path)| {
                Self::read_definition(kiln, &path, "previous")
                    .ok()
                    .map(|flow| (stamp, flow))
            })
            .collect())
    }

    /// Keep an exact copy of the prior definition when retiring its name.
    pub fn archive(&self, kiln: &Kiln, dir: &Path) -> Result<(), String> {
        let folder = version_folder(dir)?;
        if Self::load(kiln, dir, &self.name)? != *self {
            return Err("This workflow changed. Reopen it before continuing.".into());
        }
        fs::rename(
            dir.join(format!("{}.toml", self.name)),
            folder.join("previous.toml"),
        )
        .map_err(|e| e.to_string())
    }

    pub fn rename(&self, kiln: &Kiln, dir: &Path, name: String) -> Result<(), String> {
        if Self::load(kiln, dir, &self.name)? != *self {
            return Err("This workflow changed. Reopen it before renaming.".into());
        }
        let new = Self {
            name,
            ..self.clone()
        };
        valid_name(&new.name)?;
        if self.name != new.name
            && self.name.to_lowercase() == new.name.to_lowercase()
            && same_definition(
                &dir.join(format!("{}.toml", self.name)),
                &dir.join(format!("{}.toml", new.name)),
            )
        {
            return new.replace_definition(kiln, dir, self);
        }
        new.save(kiln, dir)?;
        self.archive(kiln, dir)
            .map_err(|e| format!("Saved a copy as {} but kept the original. {e}", new.name))
    }

    pub fn move_step(&mut self, kiln: &Kiln, from: usize, to: usize) -> Result<(), String> {
        if from >= self.steps.len() || to >= self.steps.len() {
            return Err("Choose a step to move.".into());
        }
        let mut next = self.clone();
        let step = next.steps.remove(from);
        next.steps.insert(to, step);
        next.validate(kiln)?;
        self.steps = next.steps;
        Ok(())
    }
    /// Check compatibility without opening any inputs on the UI thread.
    pub fn accepts(&self, kiln: &Kiln, input: &Path) -> bool {
        let mut p = input.to_owned();
        self.steps.iter().all(|s| match &s.action {
            Action::Convert(ext) => {
                let r = kiln.registry();
                let Some((from, to)) = r.format_of(&p).zip(r.format(ext)) else {
                    return false;
                };
                if r.route(from, to).is_none() {
                    return false;
                }
                p.set_extension(&to.ext);
                true
            }
            Action::Tool(t) => {
                if !kiln.tools_for(&[&p]).contains(t) {
                    return false;
                }
                p = s.next_path(kiln, &p);
                true
            }
        })
    }
    pub fn run(
        &self,
        kiln: &Kiln,
        input: &Path,
        context: &Options,
        progress: &mut dyn FnMut(Progress),
        cancel: &CancelToken,
    ) -> crate::Result<Vec<PathBuf>> {
        self.validate(kiln).map_err(Error::ToolUnavailable)?;
        if !self.accepts(kiln, input) {
            return Err(Error::ToolUnavailable(
                "This workflow can't process this file type.".into(),
            ));
        }
        let current = crate::job::checked_input(input)?;
        let mut inputs = vec![current.clone()];
        let dest = crate::job::out_dir_for(&current, context)?;
        let work = WorkDir::for_options(context)?;
        let count = self.steps.len();
        for (i, s) in self.steps.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let (job, mut opts) = s
                .prepare(kiln, &inputs, context)
                .map_err(|m| Error::ToolUnavailable(m.into()))?;
            let last = i + 1 == count;
            opts.out_dir = Some(if last {
                dest.clone()
            } else {
                work.path().to_owned()
            });
            let mut report = |p| {
                progress(match p {
                    Progress::Fraction(f) => Progress::Fraction((i as f32 + f) / count as f32),
                    other => other,
                })
            };
            let result = match job {
                JobKind::Convert { input, target } => {
                    kiln.convert_outputs(&input, &target, &opts, &mut report, cancel)
                }
                JobKind::Tool { tool, inputs } => {
                    kiln.run_tool_with(tool, &inputs, &opts, &mut report, cancel)
                }
                JobKind::Workflow { .. } => unreachable!(),
            };
            match result {
                Ok(paths) => inputs = paths,
                Err(e @ Error::NothingToDo(_)) => {
                    // Only skip an already satisfied step. A missing subtitle
                    // stream or failed split must never publish the preceding
                    // video or PDF as though the requested output existed.
                    let p = &inputs[0];
                    let satisfied = match s.action {
                        Action::Tool(Tool::Resize | Tool::RemoveLocation | Tool::RemoveEdges) => {
                            true
                        }
                        Action::Tool(Tool::Smaller) => s
                            .settings
                            .tool
                            .max_bytes
                            .is_some_and(|max| fs::metadata(p).is_ok_and(|m| m.len() <= max)),
                        _ => false,
                    };
                    if !satisfied {
                        return Err(e);
                    }
                    if !last {
                        continue;
                    }
                    if p == &current {
                        return Err(e);
                    }
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let ext = kiln
                        .registry()
                        .format_of(p)
                        .ok_or_else(|| Error::UnsupportedInput(String::new()))?;
                    return crate::job::place(p, &dest, &crate::job::stem_of(input), &ext.ext)
                        .map(|p| vec![p]);
                }
                Err(e) => return Err(e),
            }
            if !last && inputs.len() != 1 {
                return Err(Error::ToolUnavailable(
                    "Put a step that makes several files last.".into(),
                ));
            }
        }
        Ok(inputs)
    }
}

/// One malformed or newer workflow must not hide its neighbours.
pub fn load_library(kiln: &Kiln, dir: &Path) -> Result<(Vec<Workflow>, Vec<String>), String> {
    let mut flows = vec![];
    let mut warnings = vec![];
    if !dir.try_exists().map_err(|e| e.to_string())? {
        return Ok((flows, warnings));
    }
    for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = item.map_err(|e| e.to_string())?.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
        {
            continue;
        }
        if let Some(name) = path.file_stem().and_then(|n| n.to_str()) {
            match Workflow::load(kiln, dir, name) {
                Ok(f) => flows.push(f),
                Err(e) => warnings.push(format!("{name}: {e}")),
            }
        }
    }
    flows.sort_by_cached_key(|f| (!f.pinned, f.name.to_lowercase()));
    Ok((flows, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_save_leaves_the_name_available() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Retry.toml");
        let result = publish(&path, |file| {
            file.write_all(b"version =")?;
            Err(std::io::Error::other("interrupted"))
        });
        assert!(result.unwrap_err().to_string().contains("interrupted"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let kiln = Kiln::new();
        let flow = Workflow::new(
            "Retry".into(),
            vec![WorkflowStep::convert("jpg", &Options::default())],
            false,
        );
        flow.save(&kiln, dir.path()).unwrap();
        assert_eq!(Workflow::load(&kiln, dir.path(), "Retry").unwrap(), flow);
    }

    #[test]
    fn a_concurrent_save_cannot_replace_an_existing_definition() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Race.toml");
        let err = publish(&path, |file| {
            file.write_all(b"new")?;
            let mut first = fs::File::create_new(&path)?;
            first.write_all(b"original")
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn rename_restore_and_conflicts_keep_both_definitions() {
        let kiln = Kiln::new();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let original = Workflow::new(
            "Small".into(),
            vec![WorkflowStep::convert("jpg", &Options::default())],
            true,
        );
        let file = original.save(&kiln, dir).unwrap();
        let mut other = original.clone();
        other.name = "Website".into();
        other.pinned = false;
        other.save(&kiln, dir).unwrap();
        assert!(original.rename(&kiln, dir, other.name.clone()).is_err());
        assert_eq!(Workflow::load(&kiln, dir, "Website").unwrap(), other);
        assert_eq!(Workflow::load(&kiln, dir, "Small").unwrap(), original);
        original.rename(&kiln, dir, "Thumbnail".into()).unwrap();
        assert!(!file.exists());
        let changed = Workflow::load(&kiln, dir, "Thumbnail").unwrap();
        assert!(changed.pinned);
        let previous = Workflow::versions(&kiln, dir).unwrap().pop().unwrap().1;
        assert_eq!(previous, original);
        previous.save(&kiln, dir).unwrap();
        let mut newer = previous.clone();
        newer.pinned = false;
        newer.revise(&kiln, dir, &previous).unwrap();
        assert!(previous.archive(&kiln, dir).is_err());
        assert!(previous.rename(&kiln, dir, "Expired".into()).is_err());
        assert!(!dir.join("Expired.toml").exists());
        previous.revise(&kiln, dir, &newer).unwrap();
        assert_eq!(Workflow::load(&kiln, dir, "Small").unwrap(), original);
        assert!(Workflow::versions(&kiln, dir)
            .unwrap()
            .iter()
            .any(|(_, f)| f == &newer));
    }

    #[test]
    fn case_only_rename_keeps_a_recoverable_original() {
        let kiln = Kiln::new();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let original = Workflow::new(
            "email".into(),
            vec![WorkflowStep::convert("jpg", &Options::default())],
            true,
        );
        let path = original.save(&kiln, dir).unwrap();
        let bytes = fs::read(&path).unwrap();
        original.rename(&kiln, dir, "Email".into()).unwrap();
        let renamed = Workflow::load(&kiln, dir, "Email").unwrap();
        assert_eq!(renamed.name, "Email");
        assert_eq!(renamed.steps, original.steps);
        assert_eq!(load_library(&kiln, dir).unwrap().0, [renamed]);
        let versions = Workflow::versions(&kiln, dir).unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].1, original);
        let folder = fs::read_dir(dir.join("versions"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(folder.join("previous.toml")).unwrap(), bytes);
        assert!(!folder.join("next").exists());
    }

    #[test]
    fn invalid_moves_leave_the_draft_untouched() {
        let kiln = Kiln::new();
        let opts = Options::default();
        let mut flow = Workflow::new(
            "Draft".into(),
            vec![
                WorkflowStep::convert("jpg", &opts),
                WorkflowStep::convert("png", &opts),
                WorkflowStep::tool(Tool::CutInHalf, &opts),
            ],
            false,
        );
        let before = flow.clone();
        assert!(flow.move_step(&kiln, 2, 1).is_err());
        assert!(flow.move_step(&kiln, 3, 0).is_err());
        assert_eq!(flow, before);
        flow.move_step(&kiln, 0, 1).unwrap();
        assert_eq!(flow.steps[1], before.steps[0]);
    }
}
