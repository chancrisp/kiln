//! Kiln run from its MSIX package (the Microsoft Store's).
//!
//! A packaged app can't use what the MSI's Kiln does. Windows gives it a
//! private copy of the registry's HKCU, so a Run value written there starts
//! nothing, and the Store, not Kiln, brings updates. So packaged:
//!
//! * the start-up entry is the manifest's start-up task, `KilnStartup`,
//!   which Windows lists in Task Manager's Startup apps like a Run value
//!   ([`StartupTaskStore`] keeps it in step with the drag-wheel through the
//!   same [`RunStore`] the Run value uses);
//! * Windows starts that task with no arguments, so a start by it counts as
//!   `--background` ([`started_by_startup_task`]);
//! * Settings has no Check for updates ([`is_packaged`] decides);
//! * what Kiln writes under `%LOCALAPPDATA%` and `%APPDATA%` lands in the
//!   package's own folders, where Explorer doesn't look: a folder Kiln
//!   opens for the person is named by [`on_disk`].

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::core::{Interface, HSTRING, PWSTR};
use windows::ApplicationModel::Activation::{ActivationKind, StartupTaskActivatedEventArgs};
use windows::ApplicationModel::{AppInstance, StartupTask, StartupTaskState};
use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
use windows::Win32::Storage::Packaging::Appx::{
    GetCurrentPackageFamilyName, GetCurrentPackageFullName,
};

use crate::autostart::{run_value, RunStore};

/// The `TaskId` of the start-up task in packaging\msix\AppxManifest.xml.
pub const STARTUP_TASK: &str = "KilnStartup";

/// Whether this Kiln runs from an MSIX package: Windows says it has a
/// package identity. Asked once.
pub fn is_packaged() -> bool {
    static PACKAGED: OnceLock<bool> = OnceLock::new();
    *PACKAGED.get_or_init(|| {
        let mut len = 0u32;
        // SAFETY: a null buffer with length 0 only asks for the length.
        let code = unsafe { GetCurrentPackageFullName(&mut len, Some(PWSTR::null())) };
        code != APPMODEL_ERROR_NO_PACKAGE
    })
}

/// Whether Windows started this Kiln for its start-up task. It passes no
/// arguments, so the start has no `--background` to say so.
pub fn started_by_startup_task() -> bool {
    is_packaged()
        && AppInstance::GetActivatedEventArgs().is_ok_and(|args| {
            args.Kind().is_ok_and(|k| k == ActivationKind::StartupTask)
                && args.cast::<StartupTaskActivatedEventArgs>().is_ok()
        })
}

/// The package family name, such as `Name_8wekyb3d8bbwe`.
fn family_name() -> Option<String> {
    let mut len = 0u32;
    // SAFETY: a null buffer with length 0 only asks for the length.
    let _ = unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR::null())) };
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` holds `len` UTF-16 units, as asked.
    let code = unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR(buf.as_mut_ptr()))) };
    if code.0 != 0 {
        return None;
    }
    buf.truncate(len.saturating_sub(1) as usize);
    Some(String::from_utf16_lossy(&buf))
}

/// Where `path` is on the disk, for Explorer: a package's writes under
/// `local` (`%LOCALAPPDATA%`) go to `local\Packages\<family>\LocalCache\Local`.
/// `None` for a path outside `local`.
fn redirected(local: &Path, family: &str, path: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(local).ok()?;
    Some(
        local
            .join("Packages")
            .join(family)
            .join("LocalCache")
            .join("Local")
            .join(rest),
    )
}

/// Where Kiln's own folder `path` really is. Packaged, Kiln sees what it
/// wrote under `%LOCALAPPDATA%` at that path, but Explorer finds it only
/// in the package's folder; everything else, and any Kiln that isn't
/// packaged, is as it is.
pub fn on_disk(path: PathBuf) -> PathBuf {
    if !is_packaged() {
        return path;
    }
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    match (local, family_name()) {
        (Some(local), Some(family)) => redirected(&local, &family, &path).unwrap_or(path),
        _ => path,
    }
}

/// Whether a start-up task in `state` starts Kiln at sign-in.
fn is_on(state: StartupTaskState) -> bool {
    state == StartupTaskState::Enabled || state == StartupTaskState::EnabledByPolicy
}

/// The manifest's start-up task as a [`RunStore`]: it reads as the Run
/// value of `exe` while the task is enabled, and none when it is not; a
/// write enables it and a delete disables it. The person's own choice in
/// Task Manager or Settings stands: a task they turned off stays off.
#[derive(Debug, Clone)]
pub struct StartupTaskStore {
    exe: PathBuf,
}

impl StartupTaskStore {
    pub fn new(exe: PathBuf) -> StartupTaskStore {
        StartupTaskStore { exe }
    }

    fn task() -> io::Result<StartupTask> {
        StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK))
            .and_then(|op| op.join())
            .map_err(io::Error::other)
    }
}

impl RunStore for StartupTaskStore {
    fn read(&self) -> io::Result<Option<String>> {
        let state = Self::task()?.State().map_err(io::Error::other)?;
        Ok(is_on(state).then(|| run_value(&self.exe)))
    }

    fn write(&self, _data: &str) -> io::Result<()> {
        let state = Self::task()?
            .RequestEnableAsync()
            .and_then(|op| op.join())
            .map_err(io::Error::other)?;
        if is_on(state) {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "the start-up task is {}",
                state.0
            )))
        }
    }

    fn delete(&self) -> io::Result<()> {
        Self::task()?.Disable().map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_enabled_task_starts_kiln() {
        assert!(is_on(StartupTaskState::Enabled));
        assert!(is_on(StartupTaskState::EnabledByPolicy));
        assert!(!is_on(StartupTaskState::Disabled));
        assert!(!is_on(StartupTaskState::DisabledByUser));
        assert!(!is_on(StartupTaskState::DisabledByPolicy));
    }

    #[test]
    fn the_logs_are_found_in_the_packages_own_folder() {
        let local = Path::new(r"C:\Users\a\AppData\Local");
        assert_eq!(
            redirected(local, "Kiln_abc", &local.join(r"Kiln\logs")),
            Some(PathBuf::from(
                r"C:\Users\a\AppData\Local\Packages\Kiln_abc\LocalCache\Local\Kiln\logs"
            ))
        );
        assert_eq!(redirected(local, "Kiln_abc", Path::new(r"D:\x")), None);
    }

    #[test]
    fn a_test_run_is_not_packaged() {
        assert!(!is_packaged());
        assert!(!started_by_startup_task());
    }
}
