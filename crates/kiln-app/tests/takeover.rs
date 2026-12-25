//! A Kiln started from another program file takes over from the one
//! running: the one running quits as the tray's Quit does, the new one
//! starts, and the start-up entry that named the old one names the new.
//!
//! Both Kilns start with `--background`: with a notification area to stay
//! in, no window is ever shown. Where there is none (a desktop without the
//! shell), Kiln shows its window rather than run unseen, and the tests check
//! that instead. Nothing here sends input, moves the pointer or asks for the
//! foreground. The Kilns share a single-instance mutex and a window
//! class of their own (`KILN_TEST_INSTANCE`), so they never meet a Kiln the
//! person runs, and the start-up entry is a scratch key
//! (`KILN_TEST_RUN_KEY`), never the real one.

#![cfg(windows)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant, SystemTime};

use kiln_app::autostart::{run_value, RunKey, RunStore};
use tempfile::TempDir;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{RegDeleteKeyW, HKEY_CURRENT_USER};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
};

/// A debug build can take a while to start.
const START: Duration = Duration::from_secs(60);
/// How long the Kiln that is taken over from gets to quit: the takeover's
/// own wait, with room for a slow machine.
const QUITS: Duration = Duration::from_secs(30);
/// The drag-wheel on, past its one-time turn-off: a Kiln started in the
/// background stays, hidden, in the notification area.
const ON: &str = "drag_wheel = true\ndrag_wheel_reset = true\n";

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// Whether this desktop has a notification area for a Kiln to stay in.
fn have_taskbar() -> bool {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.is_ok_and(|h| !h.is_invalid())
}

fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// The windows of `class` that process `pid` owns, hidden ones too.
fn windows_of(pid: u32, class: &HSTRING) -> Vec<HWND> {
    let mut found = vec![];
    let mut after: Option<HWND> = None;
    while let Ok(h) = unsafe { FindWindowExW(None, after, PCWSTR(class.as_ptr()), PCWSTR::null()) }
    {
        if h.is_invalid() {
            break;
        }
        if pid_of(h) == pid {
            found.push(h);
        }
        after = Some(h);
    }
    found
}

/// A scratch Run key `HKCU\Software\KilnTests\<random>\Run`, removed again
/// when dropped: the value, then each key, only while it is empty.
struct ScratchRun {
    parent: String,
    run: String,
}

impl ScratchRun {
    fn new() -> ScratchRun {
        let parent = format!(
            r"Software\KilnTests\takeover-{}-{:x}",
            std::process::id(),
            nanos()
        );
        let run = format!(r"{parent}\Run");
        ScratchRun { parent, run }
    }

    fn store(&self) -> RunKey {
        RunKey::at(&self.run)
    }
}

impl Drop for ScratchRun {
    fn drop(&mut self) {
        let _ = self.store().delete();
        for k in [
            self.run.as_str(),
            self.parent.as_str(),
            r"Software\KilnTests",
        ] {
            let k = HSTRING::from(k);
            // SAFETY: a NUL-terminated key name that outlives the call.
            // Only an empty key is removed.
            let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr())) };
        }
    }
}

/// A Kiln this test started, from its own copy of the program. It is ended
/// when dropped.
struct Copy {
    exe: PathBuf,
    child: Child,
}

impl Copy {
    fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        if self.running() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

struct Rig {
    run: ScratchRun,
    instance: String,
    class: HSTRING,
    appdata: TempDir,
    local: TempDir,
    docs: TempDir,
    folders: TempDir,
}

impl Rig {
    fn new() -> Rig {
        // Only a build that honours the test switches: one without them
        // looks in the real drives' holding folders and saves into the real
        // Documents.
        common::refuse_without_hooks();
        let appdata = tempfile::tempdir().unwrap();
        let dir = appdata.path().join("Kiln");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.toml"), ON).unwrap();
        let local = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(local.path().join("Temp")).unwrap();
        let instance = format!("Takeover{}x{:x}", std::process::id(), nanos() & 0xFFFF_FFFF);
        let class = HSTRING::from(format!("KilnWindow{instance}"));
        Rig {
            run: ScratchRun::new(),
            instance,
            class,
            appdata,
            local,
            docs: tempfile::tempdir().unwrap(),
            folders: tempfile::tempdir().unwrap(),
        }
    }

    /// A copy of the program in a folder of its own, named `folder`.
    fn copy_in(&self, folder: &str) -> PathBuf {
        let dir = self.folders.path().join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("kiln-app.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_kiln-app"), &exe).unwrap();
        exe
    }

    /// Start the program at `exe` in the background.
    fn start(&self, exe: &Path) -> Copy {
        self.start_as(exe, None)
    }

    /// Start the program at `exe` in the background, as the version
    /// `version` if one is given (`KILN_TEST_VERSION`): one build stands
    /// in for Kilns of several versions.
    fn start_as(&self, exe: &Path, version: Option<&str>) -> Copy {
        let temp = self.local.path().join("Temp");
        let mut command = Command::new(exe);
        if let Some(version) = version {
            command.env("KILN_TEST_VERSION", version);
        }
        let child = command
            .arg("--background")
            .env("APPDATA", self.appdata.path())
            .env("LOCALAPPDATA", self.local.path())
            .env("KILN_TEST_INSTANCE", &self.instance)
            // Recovery looks only on stand-in drives (none), never in a
            // real drive's .kiln-held.
            .env("KILN_TEST_DRIVES", "")
            .env("KILN_TEST_RUN_KEY", &self.run.run)
            .env("KILN_TEST_DOCUMENTS", self.docs.path())
            .env("TEMP", &temp)
            .env("TMP", &temp)
            .spawn()
            .expect("kiln-app starts");
        Copy {
            exe: exe.to_owned(),
            child,
        }
    }

    /// Whether `k`'s window exists (hidden, as it stays).
    fn has_window(&self, k: &Copy) -> bool {
        !windows_of(k.child.id(), &self.class).is_empty()
    }

    fn any_visible(&self, k: &Copy) -> bool {
        windows_of(k.child.id(), &self.class)
            .into_iter()
            .any(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    /// `k`, running in the background, is where it should be: hidden, with
    /// a notification area to stay in, and shown where there is none.
    fn assert_in_the_background(&self, k: &mut Copy) {
        if have_taskbar() {
            assert!(!self.any_visible(k), "a background Kiln showed its window");
        } else {
            wait_until(START, || self.any_visible(k) || !k.running());
            assert!(
                k.running() && self.any_visible(k),
                "with no notification area, Kiln runs where it can't be seen"
            );
        }
    }
}

#[test]
fn a_kiln_from_another_program_file_takes_over_and_the_start_up_entry_follows() {
    let rig = Rig::new();
    let (a_exe, b_exe) = (rig.copy_in("a"), rig.copy_in("b"));
    // The person's start-up entry names the first: it was started by it.
    let store = rig.run.store();
    store.write(&run_value(&a_exe)).unwrap();

    let mut a = rig.start(&a_exe);
    assert!(
        wait_until(START, || rig.has_window(&a) || !a.running()),
        "the first Kiln never got its window"
    );
    assert!(a.running(), "the first Kiln ended by itself");
    // The window answers once Kiln has set it up.
    std::thread::sleep(Duration::from_secs(2));
    rig.assert_in_the_background(&mut a);

    let mut b = rig.start(&b_exe);
    let a_ended = wait_until(QUITS, || !a.running());
    assert!(a_ended, "the first Kiln was not asked to quit, or didn't");
    assert!(
        wait_until(START, || rig.has_window(&b) || !b.running()),
        "the second Kiln never got its window"
    );
    // It stays: the first's end did not take it along, and it did not hand
    // its launch on and end.
    std::thread::sleep(Duration::from_secs(1));
    assert!(b.running(), "the second Kiln ended");
    assert!(rig.has_window(&b));

    // The entry names the second.
    assert_eq!(store.read().unwrap(), Some(run_value(&b.exe)));

    // Hidden in the notification area, it took no foreground either.
    rig.assert_in_the_background(&mut b);
    let front = unsafe { GetForegroundWindow() };
    if have_taskbar() && !front.is_invalid() {
        let owner = pid_of(front);
        assert!(owner != a.child.id() && owner != b.child.id());
    }
}

#[test]
fn a_second_launch_of_the_same_program_file_hands_off_and_leaves_the_first() {
    let rig = Rig::new();
    let exe = rig.copy_in("one");
    let store = rig.run.store();
    store.write(&run_value(&exe)).unwrap();

    let mut first = rig.start(&exe);
    assert!(wait_until(START, || rig.has_window(&first) || !first.running()));
    assert!(first.running());
    std::thread::sleep(Duration::from_secs(2));

    let mut second = rig.start(&exe);
    assert!(
        wait_until(QUITS, || !second.running()),
        "the second launch of the same file ended by itself"
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(first.running(), "the first Kiln was asked to quit");
    assert_eq!(store.read().unwrap(), Some(run_value(&exe)));
    rig.assert_in_the_background(&mut first);
}

#[test]
fn launches_started_together_leave_one_kiln_and_the_others_stop_waiting() {
    let rig = Rig::new();
    let (a_exe, b_exe) = (rig.copy_in("a"), rig.copy_in("b"));
    let store = rig.run.store();
    store.write(&run_value(&a_exe)).unwrap();

    let mut a = rig.start(&a_exe);
    assert!(wait_until(START, || rig.has_window(&a) || !a.running()));
    assert!(a.running());
    std::thread::sleep(Duration::from_secs(2));

    // Several files opened at once start several launches of the one
    // program: each finds the first Kiln and asks it to quit.
    let mut b1 = rig.start(&b_exe);
    let mut b2 = rig.start(&b_exe);
    assert!(wait_until(QUITS, || !a.running()), "the first Kiln stayed");
    // One of them starts; the other sees its window and ends, well before
    // the wait for the first Kiln would have run out.
    let one_left = wait_until(Duration::from_secs(10), || {
        b1.running() != b2.running() && (rig.has_window(&b1) || rig.has_window(&b2))
    });
    assert!(
        one_left,
        "not exactly one Kiln: {} and {}",
        b1.running(),
        b2.running()
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(b1.running() != b2.running());
    assert_eq!(store.read().unwrap(), Some(run_value(&b_exe)));
    rig.assert_in_the_background(if b1.running() { &mut b1 } else { &mut b2 });
}

/// Two copies of the one build, the first running as `first`'s version, then
/// the second launched as `second`'s: whether the first quit, and where the
/// start-up entry, which named the first, points after.
fn launch_over(first: &str, second: &str) -> (bool, bool, Option<String>, Option<String>) {
    let rig = Rig::new();
    let (a_exe, b_exe) = (rig.copy_in("a"), rig.copy_in("b"));
    let store = rig.run.store();
    store.write(&run_value(&a_exe)).unwrap();

    let mut a = rig.start_as(&a_exe, Some(first));
    assert!(
        wait_until(START, || rig.has_window(&a) || !a.running()),
        "the first Kiln never got its window"
    );
    assert!(a.running(), "the first Kiln ended by itself");
    std::thread::sleep(Duration::from_secs(2));

    let mut b = rig.start_as(&b_exe, Some(second));
    // Either the first is asked to quit and the second stays, or the
    // second ends having handed on. Whichever comes first settles it.
    assert!(
        wait_until(QUITS, || !a.running() || !b.running()),
        "neither Kiln ended"
    );
    std::thread::sleep(Duration::from_secs(2));
    let (a_runs, b_runs) = (a.running(), b.running());
    let kept = rig.has_window(&a) || rig.has_window(&b);
    assert!(kept, "no Kiln is left");
    for (k, runs) in [(&mut a, a_runs), (&mut b, b_runs)] {
        if runs {
            rig.assert_in_the_background(k);
        }
    }
    let entry = store.read().unwrap();
    let log =
        std::fs::read_to_string(rig.local.path().join("Kiln").join("logs").join("kiln.log")).ok();
    (
        a_runs,
        b_runs,
        entry.map(|e| {
            if e == run_value(&a_exe) {
                "first".to_owned()
            } else if e == run_value(&b_exe) {
                "second".to_owned()
            } else {
                e
            }
        }),
        log,
    )
}

#[test]
fn an_older_launch_leaves_a_newer_kiln_running_and_the_start_up_entry_alone() {
    let (first_runs, second_runs, entry, log) = launch_over("0.2.0", "0.1.0");
    assert!(first_runs, "the newer Kiln was asked to quit");
    assert!(!second_runs, "the older launch stayed");
    assert_eq!(entry.as_deref(), Some("first"));
    let log = log.expect("the log has a line");
    assert!(
        log.contains("left the Kiln") && log.contains("it is version 0.2.0"),
        "{log}"
    );
    assert_eq!(log.matches("left the Kiln").count(), 1);
}

#[test]
fn a_launch_of_the_same_version_from_another_file_takes_over() {
    let (first_runs, second_runs, entry, log) = launch_over("0.1.0", "0.1.0");
    assert!(!first_runs && second_runs);
    assert_eq!(entry.as_deref(), Some("second"));
    assert!(!log.unwrap_or_default().contains("left the Kiln"));
}

#[test]
fn a_newer_launch_takes_over_from_an_older_kiln() {
    let (first_runs, second_runs, entry, _) = launch_over("0.1.0", "0.2.0");
    assert!(!first_runs && second_runs);
    assert_eq!(entry.as_deref(), Some("second"));
}

#[test]
fn a_pre_release_launch_leaves_the_release_of_its_number_running() {
    let (first_runs, second_runs, entry, _) = launch_over("1.0.0", "1.0.0-rc.1");
    assert!(first_runs && !second_runs);
    assert_eq!(entry.as_deref(), Some("first"));
}
