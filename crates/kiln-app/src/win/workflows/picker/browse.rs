//! Filesystem work for the picker. No HWNDs or application state cross
//! the worker boundary, even when a slow volume outlives the dialog.
use kiln_core::CancelToken;
use std::{
    ffi::OsString,
    fs,
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
};
use windows::Win32::{
    Storage::FileSystem::{GetLogicalDrives, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM},
    System::Com::CoTaskMemFree,
    UI::Shell::*,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::win) enum Mode {
    Files,
    Folder,
    Program,
}
impl Mode {
    fn allows(self, path: &Path) -> bool {
        match self {
            Self::Files => true,
            Self::Folder => false,
            Self::Program => path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("exe")),
        }
    }
}

pub(super) struct Place {
    pub name: String,
    pub path: PathBuf,
    pub glyph: char,
}

pub(super) const SHORTCUTS: [(&str, windows::core::GUID, char); 7] = [
    ("Desktop", FOLDERID_Desktop, '\u{e7f8}'),
    ("Downloads", FOLDERID_Downloads, '\u{e896}'),
    ("Documents", FOLDERID_Documents, '\u{e8a5}'),
    ("Pictures", FOLDERID_Pictures, '\u{e91b}'),
    ("Music", FOLDERID_Music, '\u{e8d6}'),
    ("Videos", FOLDERID_Videos, '\u{e714}'),
    ("Home", FOLDERID_Profile, '\u{e80f}'),
];

fn places() -> Vec<Place> {
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if cfg!(test)
        || [
            "KILN_TEST_RUN_KEY",
            "KILN_TEST_DRIVES",
            "KILN_TEST_DOCUMENTS",
        ]
        .iter()
        .any(|v| std::env::var_os(v).is_some())
    {
        return std::env::var_os("KILN_TEST_DOCUMENTS")
            .into_iter()
            .map(|p| Place {
                name: "Documents".into(),
                path: p.into(),
                glyph: '\u{e8a5}',
            })
            .collect();
    }
    // Resolve redirected folders without probing every drive or starting
    // a cloud hydration just to populate the shortcuts.
    let mut links = Vec::new();
    for (name, id, glyph) in SHORTCUTS {
        unsafe {
            if let Ok(s) = SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None) {
                let path = PathBuf::from(OsString::from_wide(s.as_wide()));
                CoTaskMemFree(Some(s.0.cast()));
                if path.is_absolute() {
                    links.push(Place {
                        name: name.into(),
                        path,
                        glyph,
                    });
                }
            }
        }
    }
    let drives = unsafe { GetLogicalDrives() };
    for i in 0..26 {
        if drives & (1 << i) != 0 {
            let name = format!("{}:\\", (b'A' + i) as char);
            links.push(Place {
                path: name.clone().into(),
                name,
                glyph: '\u{eda2}',
            });
        }
    }
    links
}

pub(super) struct Entry {
    pub name: OsString,
    pub label: String,
    pub dir: bool,
    pub key: String,
}
pub(super) enum Job {
    Places,
    Visit(PathBuf),
    Address(PathBuf),
    Choose(Vec<PathBuf>),
    Create(PathBuf),
}
pub(super) enum Reply {
    Places(Vec<Place>),
    Listing(PathBuf, Vec<Entry>),
    Picked(Vec<PathBuf>),
}
pub(super) type Answer = Result<Reply, &'static str>;

fn list(path: PathBuf, mode: Mode, cancel: &CancelToken) -> Answer {
    let iter = fs::read_dir(&path)
        .map_err(|_| "Can’t open this folder. Check the path or choose another location.")?;
    let mut rows = Vec::new();
    for file in iter {
        if cancel.is_cancelled() {
            return Err("Cancelled.");
        }
        let file = file.map_err(|_| "Can’t read this folder. Try again or browse in Windows.")?;
        // On Windows DirEntry metadata comes from the directory listing.
        let Ok(info) = file.metadata() else { continue };
        if info.file_attributes() & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 {
            continue;
        }
        let name = file.file_name();
        let dir = info.file_attributes()
            & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY.0
            != 0;
        if !dir && !mode.allows(Path::new(&name)) {
            continue;
        }
        let mut label = name.to_string_lossy().into_owned();
        let key = label.to_lowercase();
        if dir {
            label.push('\\');
        }
        rows.push(Entry {
            name,
            label,
            key,
            dir,
        });
    }
    rows.sort_unstable_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(Reply::Listing(path, rows))
}

pub(super) fn folder_path(parent: &Path, name: &str) -> Result<PathBuf, &'static str> {
    // One new child only. Never sanitize a name silently, traverse out
    // of the displayed folder or reuse an existing directory.
    if name.is_empty() || kiln_core::output::sanitize_stem(name) != name {
        return Err("Use a shorter, valid folder name without path separators.");
    }
    Ok(parent.join(name))
}

impl Job {
    pub fn run(self, mode: Mode, cancel: &CancelToken) -> Answer {
        match self {
            Self::Places => Ok(Reply::Places(places())),
            Self::Visit(path) => list(path, mode, cancel),
            Self::Address(path) => {
                let path =
                    std::path::absolute(path).map_err(|_| "Check the path and try again.")?;
                if path.is_file() {
                    Self::Choose(vec![path]).run(mode, cancel)
                } else {
                    list(path, mode, cancel)
                }
            }
            Self::Create(path) => {
                fs::create_dir(&path).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        "That name is already in use. Choose another name."
                    } else {
                        "Can’t create this folder. Check the name and permissions."
                    }
                })?;
                list(path, mode, cancel)
            }
            Self::Choose(paths) => {
                if paths.is_empty() || (mode != Mode::Files && paths.len() != 1) {
                    return Err("Choose one item.");
                }
                for path in &paths {
                    if cancel.is_cancelled() {
                        return Err("Cancelled.");
                    }
                    let info = fs::metadata(path)
                        .map_err(|_| "An item is unavailable. Refresh the folder and try again.")?;
                    if mode == Mode::Folder {
                        if !info.is_dir() {
                            return Err("Choose a folder.");
                        }
                    } else if !info.is_file() || !mode.allows(path) {
                        return Err(if mode == Mode::Program {
                            "Choose a program ending in .exe."
                        } else {
                            "Choose files from one folder."
                        });
                    }
                }
                Ok(Reply::Picked(paths))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(job: Job, mode: Mode) -> Answer {
        job.run(mode, &CancelToken::new())
    }

    #[test]
    fn list_filters_by_mode_but_keeps_directories_and_the_original_names() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        fs::create_dir(base.join("Tools")).unwrap();
        for file in ["café & photo.jpg", "B.EXE", "a.exe.txt"] {
            fs::write(base.join(file), []).unwrap();
        }
        let list = |mode| {
            let Reply::Listing(_, rows) = run(Job::Visit(base.into()), mode).unwrap() else {
                panic!("expected a directory");
            };
            rows.into_iter().map(|r| r.name).collect::<Vec<_>>()
        };
        assert_eq!(list(Mode::Folder), ["Tools"]);
        assert_eq!(list(Mode::Program), ["Tools", "B.EXE"]);
        assert_eq!(
            list(Mode::Files),
            ["Tools", "a.exe.txt", "B.EXE", "café & photo.jpg"]
        );
        assert!(run(Job::Address(base.join("a.exe.txt")), Mode::Program).is_err());
        assert!(run(Job::Address(base.join("B.EXE")), Mode::Folder).is_err());
        assert!(matches!(
            run(Job::Address(base.join("B.EXE")), Mode::Program),
            Ok(Reply::Picked(_))
        ));
        // An old start location that has become a file never auto-accepts it.
        assert!(run(Job::Visit(base.join("B.EXE")), Mode::Files).is_err());
    }

    #[test]
    fn selection_is_all_or_nothing_and_cancellation_cannot_commit_a_partial_batch() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first.png");
        let second = temp.path().join("second.png");
        fs::write(&first, [1]).unwrap();
        let batch = vec![second.clone(), first.clone()];
        let select = || Job::Choose(batch.clone());
        assert!(run(select(), Mode::Files).is_err());
        fs::write(&second, [2]).unwrap();
        let Reply::Picked(paths) = run(select(), Mode::Files).unwrap() else {
            panic!("expected files")
        };
        assert_eq!(paths, batch);
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(select().run(Mode::Files, &cancel).is_err());
        assert!(run(
            Job::Choose(vec![first.clone(), temp.path().into()]),
            Mode::Files
        )
        .is_err());
        assert_eq!(fs::read(&first).unwrap(), [1]);
    }

    #[test]
    fn new_folder_must_be_one_unused_child_and_does_not_overwrite_anything() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path();
        for name in [
            "",
            ".",
            "..",
            "NUL.txt",
            "a/b",
            "a.",
            "a ",
            r"..\sibling",
            r"C:\other",
        ] {
            assert!(folder_path(parent, name).is_err(), "{name}");
        }
        let child = folder_path(parent, "Web & café").unwrap();
        assert!(matches!(
            run(Job::Create(child.clone()), Mode::Folder),
            Ok(Reply::Listing(_, _))
        ));
        assert!(run(Job::Create(child), Mode::Folder).is_err());
        let file = parent.join("existing");
        fs::write(&file, b"keep").unwrap();
        assert!(run(Job::Create(file.clone()), Mode::Folder).is_err());
        assert_eq!(fs::read(file).unwrap(), b"keep");
    }
}
