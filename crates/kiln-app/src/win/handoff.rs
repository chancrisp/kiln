//! One window: a second launch, such as files dropped on the app icon while
//! Kiln is open, hands its files to the open window and exits.
//!
//! A notification's `kiln:show?n=<id>` link comes the same way:
//! Windows starts a second Kiln with the link, which hands the id alone to
//! the running Kiln ([`send_notice`]). The link is anyone's to make, so it
//! is read strictly ([`notice_id`]) and the running Kiln acts only on the
//! ids of its own notices.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SendMessageTimeoutW, SetForegroundWindow, ShowWindow, SMTO_ABORTIFHUNG,
    SW_RESTORE, SW_SHOW, WM_COMMAND, WM_COPYDATA,
};

/// The window class every Kiln window registers, and the name of the
/// mutex the first one holds: [`class`] and [`mutex_name`] add what a test
/// asks for, so a test Kiln never meets the one the person runs.
const CLASS_NAME: &str = "KilnWindow";

/// What a test adds to the window class and the mutex name
/// (`KILN_TEST_INSTANCE`), so its Kilns see only each other. Read only by a
/// debug or test-hooks build; a shipped one reads it as unset. Letters and
/// digits only, 32 at most.
fn instance() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        #[cfg(any(debug_assertions, feature = "test-hooks"))]
        {
            if let Some(v) = std::env::var_os("KILN_TEST_INSTANCE") {
                let v = v.to_string_lossy();
                if v.len() <= 32 && v.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return v.into_owned();
                }
            }
        }
        String::new()
    })
}

/// The window class every Kiln window registers.
pub fn class() -> PCWSTR {
    static WIDE: OnceLock<Vec<u16>> = OnceLock::new();
    let wide = WIDE.get_or_init(|| {
        format!("{CLASS_NAME}{}", instance())
            .encode_utf16()
            .chain(Some(0))
            .collect()
    });
    PCWSTR(wide.as_ptr())
}

/// The mutex the first Kiln holds.
fn mutex_name() -> HSTRING {
    HSTRING::from(format!("Local\\{CLASS_NAME}{}", instance()))
}
/// Marks a WM_COPYDATA message as a list of files for Kiln: "KILN".
pub const OPEN_FILES: usize = 0x4B49_4C4E;
/// Marks a WM_COPYDATA message as a format and a list of files to convert
/// to it, from Explorer's Convert to menu: "KILT". The data is the format's
/// extension, then the files, as [`OPEN_FILES`] has them. A Kiln from
/// before it answers such a message 0, as it does any it doesn't know.
pub const CONVERT_FILES: usize = 0x4B49_4C54;
/// Marks a WM_COPYDATA message as a notice's id for Kiln: "KILS".
pub const SHOW_NOTICE: usize = 0x4B49_4C53;
/// Marks a WM_COPYDATA message, with no data, as a newer Kiln from another
/// program file asking this one to quit as the tray's Quit does: "KILQ".
pub const QUIT_FOR_NEWER: usize = 0x4B49_4C51;
/// Marks a WM_COPYDATA message, with no data, as a launch from another
/// program file asking which version this Kiln is: "KILV". The answer is
/// [`Version::pack`]; a build from before the question answers 0.
pub const QUERY_VERSION: usize = 0x4B49_4C56;
/// The link's scheme, and what comes after it for a notice.
pub const SCHEME: &str = "kiln:";
const SHOW: &str = "show?n=";
/// The longest link read: the scheme, `show?n=` and a 20-digit id.
const LONGEST_LINK: usize = 32;
/// How long, in milliseconds, a message to another Kiln's window may take.
const SEND_LIMIT_MS: u32 = 5000;
/// How long a second launch waits for the first one's window to appear.
const WAIT_FOR_WINDOW: Duration = Duration::from_secs(3);

/// How long a launch that asked the Kiln of another program file to quit
/// waits for it to let go of the single-instance mutex. Held results are
/// saved first, as the tray's Quit does, and a prompt about running jobs
/// waits for the person.
pub const QUIT_WAIT: Duration = Duration::from_secs(15);
/// How often that wait looks for the mutex.
const QUIT_POLL: Duration = Duration::from_millis(50);

/// Held by the first Kiln for as long as it runs. Without a handle the
/// mutex couldn't be made, and the window opens all the same.
pub struct FirstWindow {
    handle: Option<HANDLE>,
    /// The program file of the Kiln this one took over from, if it did.
    from: Option<PathBuf>,
}

impl FirstWindow {
    fn new(handle: Option<HANDLE>) -> FirstWindow {
        FirstWindow { handle, from: None }
    }

    /// Let go of the mutex's handle, once.
    fn release(&mut self) {
        if let Some(h) = self.handle.take() {
            // SAFETY: the handle `claim` opened, closed once.
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }

    /// The program file of the Kiln of another copy that this one asked to
    /// quit and took over from. `None` for any other start.
    pub fn took_over_from(&self) -> Option<&Path> {
        self.from.as_deref()
    }
}

impl Drop for FirstWindow {
    fn drop(&mut self) {
        self.release();
    }
}

/// What a launch does after [`claim`].
pub enum Claim {
    /// This is the Kiln that opens its window.
    First(FirstWindow),
    /// Another Kiln took the files (or, for a start in the background, is
    /// already there): this one ends.
    HandedOff,
    /// Another Kiln's window is there but didn't take the files, as one
    /// started as administrator can't from this one. This launch says so
    /// ([`REFUSED`]) and ends, rather than run a second Kiln over the same
    /// settings and results.
    Refused,
}

/// What a launch says when the running Kiln didn't take its files.
pub const REFUSED: &str = "Kiln is already open but didn't take these files. If it was \
     started as administrator, close it and open the files again.";

/// What [`claim`] found, for [`decide`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Found {
    /// The mutex was made, and no other Kiln had it.
    first: bool,
    /// A start in the background (`--background`).
    hidden: bool,
    /// Another Kiln's window showed up in time.
    window: bool,
    /// That window took the files.
    sent: bool,
}

/// What a launch does, from what it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Open,
    Exit,
    Refused,
}

/// Only a launch that finds no window opens a second one: a window that
/// is there but won't take the files is said to be so, never doubled.
fn decide(f: Found) -> Outcome {
    match f {
        Found { first: true, .. } => Outcome::Open,
        Found { hidden: true, .. } => Outcome::Exit,
        Found { window: false, .. } => Outcome::Open,
        Found { sent: true, .. } => Outcome::Exit,
        Found { sent: false, .. } => Outcome::Refused,
    }
}

/// Another Kiln's window, if one is there.
fn find_window() -> Option<HWND> {
    // SAFETY: a plain lookup.
    match unsafe { FindWindowW(class(), PCWSTR::null()) } {
        Ok(h) if !h.is_invalid() => Some(h),
        _ => None,
    }
}

/// Another Kiln's window: for a start in the background, the one there now,
/// if any; for any other, once it has had a moment to appear, as the other
/// Kiln may still be starting.
fn window_for(hidden: bool) -> Option<HWND> {
    if hidden {
        return find_window();
    }
    let start = Instant::now();
    loop {
        if let Some(h) = find_window() {
            return Some(h);
        }
        if start.elapsed() > WAIT_FOR_WINDOW {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Make the single-instance mutex: its handle if it could be made, and
/// whether another Kiln already held it.
fn make_mutex() -> (Option<HANDLE>, bool) {
    // SAFETY: a named mutex, held until `FirstWindow` drops.
    let mutex = unsafe { CreateMutexW(None, false, &mutex_name()) }.ok();
    let existed = mutex.is_none() || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    (mutex, existed)
}

/// The mutex, if no other Kiln holds it now. A handle to a mutex that
/// another holds is closed again at once: the mutex lives while any handle
/// to it does, so one kept would never let it go.
fn try_first() -> Option<FirstWindow> {
    let (mutex, existed) = make_mutex();
    let mut mine = FirstWindow::new(mutex);
    if existed {
        mine.release();
        return None;
    }
    mine.handle.map(|_| mine)
}

/// The program file of the process that owns `hwnd`: `None` where it can't
/// be read.
fn window_exe(hwnd: HWND) -> Option<PathBuf> {
    /// A process handle, closed when dropped.
    struct Process(HANDLE);
    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: the handle `OpenProcess` returned, closed once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let mut pid = 0u32;
    // SAFETY: a plain lookup into a local.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    // SAFETY: a limited query handle, closed by `Process`.
    let process =
        Process(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    // A path may be longer than MAX_PATH: ask with room for the longest.
    let mut buf = vec![0u16; 32_768];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units, and the call sets `len` to the
    // units it wrote.
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let path = buf.get(..len as usize)?;
    Some(PathBuf::from(OsString::from_wide(path)))
}

/// Whether the Kiln running is another program file than this one, such as
/// a copy in another folder that Windows started with the person's log-in,
/// and not a newer one: this launch takes over from it.
pub fn other_copy_running() -> bool {
    let Some(hwnd) = find_window() else {
        return false;
    };
    let me = std::env::current_exe().ok();
    which(window_exe(hwnd).as_deref(), me.as_deref()) == Which::Other
        && plan(running_version(hwnd), Version::this()) == Plan::TakeOver
}

/// Ask the Kiln whose window is `hwnd` to quit, as `how` says.
fn ask_quit(hwnd: HWND, how: Ask) -> Sent {
    let mut pid = 0u32;
    // SAFETY: plain calls on another process's window: lookups, a message
    // with no data, and a post.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // It may open its window for a question about what is running.
        if !super::placement::quiet_on() {
            let _ = AllowSetForegroundWindow(pid);
        }
        match how {
            Ask::Marker => {
                let cds = COPYDATASTRUCT {
                    dwData: QUIT_FOR_NEWER,
                    cbData: 0,
                    lpData: std::ptr::null_mut(),
                };
                let mut result = 0usize;
                let sent = SendMessageTimeoutW(
                    hwnd,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(&cds as *const _ as isize),
                    SMTO_ABORTIFHUNG,
                    SEND_LIMIT_MS,
                    Some(&mut result),
                );
                match (sent.0 != 0, result == 1) {
                    (true, true) => Sent::Taken,
                    (true, false) => Sent::NotTaken,
                    (false, _) => Sent::NoAnswer,
                }
            }
            // Posted, so a window busy or hung is never waited on, and one
            // busy answers it once it is free (`wndproc::posted_again`).
            Ask::Command => {
                let posted = PostMessageW(
                    Some(hwnd),
                    WM_COMMAND,
                    WPARAM(usize::from(super::tray::CMD_QUIT)),
                    LPARAM(0),
                );
                match posted {
                    Ok(()) => Sent::Taken,
                    Err(_) => Sent::NoAnswer,
                }
            }
        }
    }
}

/// Whether this launch opens its window ([`Claim::First`]), handed its
/// `files` (with the format `to` they are to become, from Explorer's
/// Convert to menu, as [`CONVERT_FILES`]) to the Kiln already running ([`Claim::HandedOff`]), or found one
/// that wouldn't take them ([`Claim::Refused`]). A start in the background
/// (`hidden`) with another Kiln running just ends: that Kiln is already
/// there for the drag-wheel, and its window stays as it is. A mutex that
/// can't be made (an elevated Kiln's, say) counts as another Kiln running.
///
/// A Kiln running from another program file is not handed to: this launch
/// asks it to quit, as the tray's Quit does, waits for it to let go of the
/// mutex ([`QUIT_WAIT`]) and starts as the first. One that doesn't quit in
/// time is handed to as any other, so it comes forward and the person
/// sees it.
pub fn claim(files: &[PathBuf], to: Option<&str>, hidden: bool) -> Claim {
    let me = std::env::current_exe().ok();
    let (mutex, existed) = make_mutex();
    let mut mine = FirstWindow::new(mutex);
    if !existed {
        return Claim::First(mine);
    }
    // A start in the background doesn't wait for a window to appear, but
    // one already there may be another copy's. Any other waits a moment:
    // the other Kiln may still be starting.
    let mut hwnd = window_for(hidden);
    if let Some(h) = hwnd {
        let running = window_exe(h);
        let other = which(running.as_deref(), me.as_deref()) == Which::Other;
        // Only a Kiln that is not newer than this one is taken over from.
        let theirs = if other { running_version(h) } else { None };
        let mine_v = Version::this();
        if other && plan(theirs, mine_v) == Plan::TakeOver {
            // Let go of the handle to its mutex first: it lives while any
            // handle does.
            mine.release();
            // Several files opened at once start several launches, each of
            // which finds this window: one wins the mutex, and the others
            // stop waiting once its window is up.
            let first = quit_and_wait(
                |how| ask_quit(h, how),
                try_first,
                || find_window().is_some_and(|other| other != h),
                QUIT_WAIT,
                QUIT_POLL,
            );
            if let Some(mut first) = first {
                first.from = running;
                return Claim::First(first);
            }
            // Not taken over: the window it asked may be gone, and another
            // launch's may be up in its place. Hand to whatever is there
            // now, rather than to the window that went.
            hwnd = window_for(hidden);
        } else if let (true, Some(theirs), Some(mine_v)) = (other, theirs, mine_v) {
            // A newer Kiln from another program file is left running: this
            // launch hands its files to it, as to any, and the start-up
            // entry stays as it is.
            log_left_alone(running.as_deref(), theirs, mine_v);
        }
    }
    if hidden {
        return Claim::HandedOff;
    }
    let sent = hwnd.is_some_and(|h| send_retrying(|| send(h, files, to), RETRIES, RETRY_WAIT));
    match decide(Found {
        first: false,
        hidden,
        window: hwnd.is_some(),
        sent,
    }) {
        // No window to hand to: open one here after all. With the handle
        // let go, the mutex is made again if it can be.
        Outcome::Open if mine.handle.is_none() => Claim::First(try_first().unwrap_or(mine)),
        Outcome::Open => Claim::First(mine),
        Outcome::Exit => Claim::HandedOff,
        Outcome::Refused => Claim::Refused,
    }
}

/// How a hand-off went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    /// The window took the files.
    Taken,
    /// It answered without taking them: its state was in use
    /// (`wndproc::nested` gives Windows' default answer), so asking again
    /// soon may do.
    NotTaken,
    /// No answer: hung past the time limit, or refused, as an elevated
    /// window is to this one.
    NoAnswer,
}

/// How many more times a hand-off the window answered without taking is
/// tried, and how long apart: about a second in all.
const RETRIES: usize = 10;
const RETRY_WAIT: Duration = Duration::from_millis(100);

/// Hand off with `attempt`, again up to `retries` times `wait` apart while
/// the window answers without taking the files. True once it takes them.
fn send_retrying(mut attempt: impl FnMut() -> Sent, retries: usize, wait: Duration) -> bool {
    for k in 0..=retries {
        match attempt() {
            Sent::Taken => return true,
            Sent::NoAnswer => return false,
            Sent::NotTaken if k < retries => std::thread::sleep(wait),
            Sent::NotTaken => {}
        }
    }
    false
}

/// Bring `hwnd` forward and give it `files`, to convert to `to` when it is
/// given.
fn send(hwnd: HWND, files: &[PathBuf], to: Option<&str>) -> Sent {
    let (tag, data) = match to {
        Some(to) => (CONVERT_FILES, encode_convert(to, files)),
        None => (OPEN_FILES, encode(files)),
    };
    let cds = COPYDATASTRUCT {
        dwData: tag,
        cbData: (data.len() * 2) as u32,
        lpData: data.as_ptr() as *mut _,
    };
    let mut result = 0usize;
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // The test placement switch never asks for the foreground.
        let quiet = super::placement::quiet_on();
        if !quiet {
            let _ = AllowSetForegroundWindow(pid);
        }
        // A Kiln hidden in the notification area shows its window again.
        // It also does so itself on the files, which may come first.
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, super::placement::show_cmd(SW_SHOW));
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, super::placement::show_cmd(SW_RESTORE));
        }
        if !quiet {
            let _ = SetForegroundWindow(hwnd);
        }
        let sent = SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const _ as isize),
            SMTO_ABORTIFHUNG,
            SEND_LIMIT_MS,
            Some(&mut result),
        );
        match (sent.0 != 0, result == 1) {
            (true, true) => Sent::Taken,
            (true, false) => Sent::NotTaken,
            (false, _) => Sent::NoAnswer,
        }
    }
}

/// Notice `id`'s link: `kiln:show?n=<id>`.
pub fn notice_link(id: u64) -> String {
    format!("{SCHEME}{SHOW}{id}")
}

/// The id in a notice's link, read strictly: `kiln:show?n=` (the scheme
/// in any case) and the id in decimal digits, as [`notice_link`] writes
/// it, with nothing before or after. Anything else is `None`.
pub fn notice_id(link: &str) -> Option<u64> {
    if link.len() > LONGEST_LINK {
        return None;
    }
    let scheme = link.get(..SCHEME.len())?;
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    let digits = link[SCHEME.len()..].strip_prefix(SHOW)?;
    // ASCII digits only, without a leading zero: the one way
    // `notice_link` writes each id.
    let canonical = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    if !canonical {
        return None;
    }
    digits.parse().ok()
}

/// A WM_COPYDATA's notice id: `data` is its 8 bytes, little-endian, under
/// [`SHOW_NOTICE`]. `None` for any other message.
pub fn notice_from(tag: usize, data: Option<&[u8]>) -> Option<u64> {
    if tag != SHOW_NOTICE {
        return None;
    }
    let bytes: [u8; 8] = data?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

/// Hand notice `id` to the running Kiln, from a second launch started by
/// a notification's link, and let it come forward. With no Kiln running
/// nothing happens: the notice was an earlier run's.
pub fn send_notice(id: u64) {
    // SAFETY: plain lookups and a message to another process's window,
    // its data a local that outlives the call.
    unsafe {
        let Some(hwnd) = find_window() else {
            return;
        };
        let data = id.to_le_bytes();
        let cds = COPYDATASTRUCT {
            dwData: SHOW_NOTICE,
            cbData: data.len() as u32,
            lpData: data.as_ptr() as *mut _,
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // It may open Explorer or its window: this launch came from a
        // press on the notification, so it may pass that on.
        if !super::placement::quiet_on() {
            let _ = AllowSetForegroundWindow(pid);
        }
        let mut result = 0usize;
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const _ as isize),
            SMTO_ABORTIFHUNG,
            SEND_LIMIT_MS,
            Some(&mut result),
        );
    }
}

/// Read a WM_COPYDATA message carrying a notice's id from another Kiln.
/// `None` if it isn't one.
///
/// # Safety
/// `lparam` must be the LPARAM of a WM_COPYDATA message being handled.
pub unsafe fn received_notice(lparam: LPARAM) -> Option<u64> {
    // SAFETY: the caller's promise: `lparam` is a WM_COPYDATA's, so it is
    // null or a COPYDATASTRUCT that lasts for the message.
    let cds = unsafe { super::system::lparam_ref::<COPYDATASTRUCT>(lparam) }?;
    if cds.dwData != SHOW_NOTICE || cds.lpData.is_null() || cds.cbData != 8 {
        return None;
    }
    // SAFETY: not null, and the sender promises `cbData` (8) bytes at
    // `lpData` for the length of the message; read as bytes, which any
    // address allows.
    let data = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, 8) };
    notice_from(cds.dwData, Some(data))
}

/// Whether a WM_COPYDATA is a newer Kiln's [`QUIT_FOR_NEWER`].
///
/// # Safety
/// `lparam` must be the LPARAM of a WM_COPYDATA message being handled.
pub unsafe fn received_quit(lparam: LPARAM) -> bool {
    // SAFETY: the caller's promise: `lparam` is a WM_COPYDATA's, so it is
    // null or a COPYDATASTRUCT that lasts for the message. Nothing it
    // points to is read.
    let cds = unsafe { super::system::lparam_ref::<COPYDATASTRUCT>(lparam) };
    cds.is_some_and(|c| is_quit_request(c.dwData, c.cbData))
}

/// Paths as UTF-16, each ended by a NUL. An empty list is an empty buffer.
pub fn encode(files: &[PathBuf]) -> Vec<u16> {
    files
        .iter()
        .flat_map(|p| p.as_os_str().encode_wide().chain(Some(0)))
        .collect()
}

/// The paths in a buffer from `encode`. Empty entries are skipped.
pub fn decode(data: &[u16]) -> Vec<PathBuf> {
    data.split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(OsString::from_wide(s)))
        .collect()
}

/// The data of a [`CONVERT_FILES`] message: the format `to`, then `files`,
/// each ended by a NUL.
pub fn encode_convert(to: &str, files: &[PathBuf]) -> Vec<u16> {
    let mut data: Vec<u16> = to.encode_utf16().chain(Some(0)).collect();
    data.extend(encode(files));
    data
}

/// The format and the files in the data of a [`CONVERT_FILES`] message.
/// `None` where it names no format ([`crate::autostart::target_ext`]).
pub fn decode_convert(data: &[u16]) -> Option<(String, Vec<PathBuf>)> {
    let end = data.iter().position(|&c| c == 0)?;
    let to = crate::autostart::target_ext(&String::from_utf16(&data[..end]).ok()?)?;
    Some((to, decode(&data[end + 1..])))
}

/// Read a WM_COPYDATA message carrying files to convert from another Kiln.
/// `None` if it isn't one, or names no format.
///
/// # Safety
/// `lparam` must be the LPARAM of a WM_COPYDATA message being handled.
pub unsafe fn received_convert(lparam: LPARAM) -> Option<(String, Vec<PathBuf>)> {
    // SAFETY: the caller's promise: `lparam` is a WM_COPYDATA's, so it is
    // null or a COPYDATASTRUCT that lasts for the message.
    let cds = super::system::lparam_ref::<COPYDATASTRUCT>(lparam)?;
    if cds.dwData != CONVERT_FILES || cds.lpData.is_null() || cds.cbData % 2 != 0 {
        return None;
    }
    // SAFETY: not null, and the sender promises `cbData` bytes at `lpData`
    // for the length of the message.
    let data = units_at(cds.lpData as *const u8, cds.cbData as usize);
    decode_convert(&data)
}

/// Read a WM_COPYDATA message from another Kiln. `None` if it isn't one.
///
/// # Safety
/// `lparam` must be the LPARAM of a WM_COPYDATA message being handled.
pub unsafe fn received(lparam: LPARAM) -> Option<Vec<PathBuf>> {
    // SAFETY: the caller's promise: `lparam` is a WM_COPYDATA's, so it is
    // null or a COPYDATASTRUCT that lasts for the message.
    let cds = super::system::lparam_ref::<COPYDATASTRUCT>(lparam)?;
    if cds.dwData != OPEN_FILES || cds.lpData.is_null() || cds.cbData % 2 != 0 {
        return None;
    }
    // SAFETY: not null, and the sender promises `cbData` bytes at `lpData`
    // for the length of the message.
    let data = units_at(cds.lpData as *const u8, cds.cbData as usize);
    Some(decode(&data))
}

/// The UTF-16 units in `len` bytes at `ptr`, copied. WM_COPYDATA doesn't
/// promise `ptr` is 2-byte aligned, so it is read as bytes, which any
/// address allows.
///
/// # Safety
/// `ptr` must point at `len` readable bytes, and `len` must be even.
unsafe fn units_at(ptr: *const u8, len: usize) -> Vec<u16> {
    // SAFETY: the caller's promise; a `u8` slice has no alignment need.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect()
}

/// Whether the running Kiln is this program file or another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Same,
    Other,
}

/// Another program file only when both are known and differ, compared as
/// paths are everywhere in Kiln. A running Kiln whose program can't be
/// read counts as the same, so it is handed to as ever and never asked to
/// quit. (An elevated Kiln's program can usually be read, so it counts as
/// another copy; it refuses both asks, as it refuses the files, and this
/// launch ends as any that an elevated Kiln refuses does.)
fn which(running: Option<&Path>, mine: Option<&Path>) -> Which {
    match (running, mine) {
        (Some(running), Some(mine))
            if !crate::autostart::same_path(
                &running.to_string_lossy(),
                &mine.to_string_lossy(),
            ) =>
        {
            Which::Other
        }
        _ => Which::Same,
    }
}

/// A Kiln's version, as `CARGO_PKG_VERSION` gives it, in the few bits that
/// cross to another Kiln in one number: `major.minor.patch`, and whether it
/// is a release. A pre-release sorts below the release of the same number;
/// two pre-releases of one number are not told apart, and the build is
/// ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    /// False for a pre-release, which sorts lower.
    release: bool,
}

impl Version {
    /// The version in `text`, read as the update check reads one
    /// ([`crate::update::version`]); `None` where it isn't one, or a
    /// number is past 65535.
    fn parse(text: &str) -> Option<Version> {
        let v = crate::update::version(text)?;
        let (major, minor, patch) = v.core();
        Some(Version {
            major: u16::try_from(major).ok()?,
            minor: u16::try_from(minor).ok()?,
            patch: u16::try_from(patch).ok()?,
            release: v.is_release(),
        })
    }

    /// This Kiln's version. A debug or test-hooks build reads
    /// `KILN_TEST_VERSION` instead where it holds one, so a test can run
    /// Kilns of different versions from one build.
    pub fn this() -> Option<Version> {
        #[cfg(any(debug_assertions, feature = "test-hooks"))]
        {
            if let Some(v) = std::env::var_os("KILN_TEST_VERSION") {
                if let Some(v) = Version::parse(&v.to_string_lossy()) {
                    return Some(v);
                }
            }
        }
        Version::parse(env!("CARGO_PKG_VERSION"))
    }

    /// The answer to [`QUERY_VERSION`]: never 0, so that a Kiln from before
    /// the question, which answers 0, is told apart.
    fn pack(self) -> isize {
        let packed = (1usize << 49)
            | (usize::from(self.release) << 48)
            | (usize::from(self.major) << 32)
            | (usize::from(self.minor) << 16)
            | usize::from(self.patch);
        packed as isize
    }

    /// The version an answer to [`QUERY_VERSION`] holds; `None` for 0 or
    /// any other answer that isn't one.
    fn unpack(answer: isize) -> Option<Version> {
        if answer >> 49 != 1 {
            return None;
        }
        let part = |shift: u32| ((answer >> shift) & 0xFFFF) as u16;
        Some(Version {
            major: part(32),
            minor: part(16),
            patch: part(0),
            release: (answer >> 48) & 1 == 1,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.release {
            f.write_str("-pre")?;
        }
        Ok(())
    }
}

/// What a launch from another program file does about the Kiln running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Ask it to quit and start in its place.
    TakeOver,
    /// Leave it running and hand it the files.
    HandOff,
}

/// Only a Kiln known to be newer is left running. One that can't say which
/// version it is (a build from before the question) counts as older, and so
/// does one at the same version, which is how test builds replace each
/// other; this Kiln's own version unknown, nothing is known to be newer.
fn plan(running: Option<Version>, mine: Option<Version>) -> Plan {
    match (running, mine) {
        (Some(running), Some(mine)) if running > mine => Plan::HandOff,
        _ => Plan::TakeOver,
    }
}

/// The version of the Kiln whose window is `hwnd`, `None` where it doesn't
/// say: a build from before the question, or a window that is hung.
fn running_version(hwnd: HWND) -> Option<Version> {
    let cds = COPYDATASTRUCT {
        dwData: QUERY_VERSION,
        cbData: 0,
        lpData: std::ptr::null_mut(),
    };
    let mut result = 0usize;
    // SAFETY: a message with no data to another process's window; `cds`
    // and `result` are locals that outlive the call.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const _ as isize),
            SMTO_ABORTIFHUNG,
            SEND_LIMIT_MS,
            Some(&mut result),
        )
    };
    if sent.0 == 0 {
        return None;
    }
    Version::unpack(result as isize)
}

/// Whether a WM_COPYDATA is [`QUERY_VERSION`]: that tag, no data.
pub fn is_version_query(tag: usize, len: u32) -> bool {
    tag == QUERY_VERSION && len == 0
}

/// The answer to a WM_COPYDATA that asks this Kiln's version, `None` for
/// any other message. It needs none of the window's state, so it is
/// answered even while that is in use.
///
/// # Safety
/// `lparam` must be the LPARAM of a WM_COPYDATA message being handled.
pub unsafe fn version_answer(lparam: LPARAM) -> Option<isize> {
    // SAFETY: the caller's promise: `lparam` is a WM_COPYDATA's, so it is
    // null or a COPYDATASTRUCT that lasts for the message. Nothing it
    // points to is read.
    let cds = unsafe { super::system::lparam_ref::<COPYDATASTRUCT>(lparam) }?;
    if !is_version_query(cds.dwData, cds.cbData) {
        return None;
    }
    Version::this().map(Version::pack)
}

/// One line in the log: this launch leaves the newer Kiln at `running`
/// alone. A launch that hands off ends before the log is set up, so it
/// is set up here for the line.
fn log_left_alone(running: Option<&Path>, theirs: Version, mine: Version) {
    if let Some(dir) = crate::settings::logs_dir() {
        crate::diag::init(dir);
    }
    let at = running.map_or_else(String::new, |p| format!(" at {}", p.display()));
    crate::diag::log(&format!(
        "left the Kiln{at} running: it is version {theirs}, newer than this one, {mine}"
    ));
}

/// How a newer Kiln asks the running one to quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// The [`QUIT_FOR_NEWER`] message: answered once the quit is started.
    Marker,
    /// The tray menu's Quit as a `WM_COMMAND`, which every Kiln since the
    /// tray obeys.
    Command,
}

/// Ask the running Kiln to quit (`ask`: the marker first, and the tray's
/// Quit command where the window didn't take it, as a build from before the
/// marker doesn't), then wait up to `limit` for `released` to get the
/// mutex it holds. `None` when the window couldn't be asked, `stop` says to
/// stop waiting (another launch won the takeover, say), or the Kiln still
/// runs after `limit`.
fn quit_and_wait<T>(
    mut ask: impl FnMut(Ask) -> Sent,
    mut released: impl FnMut() -> Option<T>,
    mut stop: impl FnMut() -> bool,
    limit: Duration,
    poll: Duration,
) -> Option<T> {
    if ask(Ask::Marker) != Sent::Taken && ask(Ask::Command) != Sent::Taken {
        return None;
    }
    let start = Instant::now();
    loop {
        if let Some(got) = released() {
            return Some(got);
        }
        if stop() || start.elapsed() >= limit {
            return None;
        }
        std::thread::sleep(poll);
    }
}

/// Whether a WM_COPYDATA is [`QUIT_FOR_NEWER`]: that tag, no data.
pub fn is_quit_request(tag: usize, len: u32) -> bool {
    tag == QUIT_FOR_NEWER && len == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_different_program_file_is_another_copy() {
        let a = Path::new(r"C:\A\kiln-app.exe");
        // The same file, however it is spelled, or one that can't be told:
        // handed to as ever.
        for running in [
            Some(r"C:\A\kiln-app.exe"),
            Some(r"c:\a\KILN-APP.EXE"),
            Some("C:/A/kiln-app.exe"),
            None,
        ] {
            assert_eq!(which(running.map(Path::new), Some(a)), Which::Same);
        }
        assert_eq!(which(Some(a), None), Which::Same);
        assert_eq!(which(None, None), Which::Same);
        // Another folder, or another name, is another copy.
        for running in [r"D:\A\kiln-app.exe", r"C:\B\kiln-app.exe", r"C:\A\kiln.exe"] {
            assert_eq!(
                which(Some(Path::new(running)), Some(a)),
                Which::Other,
                "{running}"
            );
        }
    }

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn a_version_is_read_as_semver_and_ordered_by_number() {
        assert!(Version::this().is_some());
        assert_eq!(
            v("1.2.3"),
            Version {
                major: 1,
                minor: 2,
                patch: 3,
                release: true
            }
        );
        // Build metadata is ignored; a pre-release is not a release.
        assert_eq!(v("1.2.3+abc"), v("1.2.3+def"));
        assert_eq!(v("1.2.3+abc"), v("1.2.3"));
        assert!(!v("1.2.3-rc.1").release && !v("1.2.3-rc.1+b").release);
        // By number, not by text.
        let ascending = [
            "0.1.0-beta.1",
            "0.1.0",
            "0.1.1",
            "0.2.0",
            "0.9.0",
            "0.10.0",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1",
            "2.0.0",
        ];
        for pair in ascending.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        // Two pre-releases of one number are the same.
        assert_eq!(v("1.0.0-rc.1"), v("1.0.0-rc.2"));
    }

    #[test]
    fn a_number_that_will_not_cross_is_not_a_version() {
        for text in ["", "release", "1.2.3.4", "1.2.3-", "65536.0.0", "0.65536.0"] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
        assert_eq!(
            Version::parse("65535.65535.65535").map(|v| v.major),
            Some(65535)
        );
    }

    #[test]
    fn a_version_crosses_as_a_number_that_is_never_zero() {
        for text in [
            "0.0.0-a",
            "0.0.0",
            "0.1.0",
            "1.2.3-rc.1",
            "10.20.30",
            "65535.65535.65535",
        ] {
            let version = v(text);
            let answer = version.pack();
            assert!(answer > 0, "{text}");
            assert_eq!(Version::unpack(answer), Some(version), "{text}");
        }
        // What a build from before the question, or another reply, answers.
        for answer in [0, 1, -1, 2, 1 << 48, 0xFFFF] {
            assert_eq!(Version::unpack(answer), None, "{answer}");
        }
        assert_eq!(v("0.1.0").to_string(), "0.1.0");
        assert_eq!(v("0.1.0-beta").to_string(), "0.1.0-pre");
    }

    #[test]
    fn only_a_kiln_known_to_be_newer_is_left_running() {
        let plan = |running: Option<&str>, mine: Option<&str>| plan(running.map(v), mine.map(v));
        // Newer launch, older running: taken over.
        assert_eq!(plan(Some("0.1.0"), Some("0.2.0")), Plan::TakeOver);
        assert_eq!(plan(Some("0.9.9"), Some("1.0.0")), Plan::TakeOver);
        assert_eq!(plan(Some("1.0.0-rc.1"), Some("1.0.0")), Plan::TakeOver);
        // Same version, another copy: taken over, as test builds replace
        // each other.
        assert_eq!(plan(Some("0.1.0"), Some("0.1.0")), Plan::TakeOver);
        assert_eq!(plan(Some("1.0.0-rc.1"), Some("1.0.0-rc.1")), Plan::TakeOver);
        // Older launch, newer running: left running.
        assert_eq!(plan(Some("0.2.0"), Some("0.1.0")), Plan::HandOff);
        assert_eq!(plan(Some("0.10.0"), Some("0.9.0")), Plan::HandOff);
        assert_eq!(plan(Some("1.0.0"), Some("1.0.0-rc.1")), Plan::HandOff);
        assert_eq!(plan(Some("1.0.1"), Some("1.0.0")), Plan::HandOff);
        // A running Kiln that can't answer is older: taken over.
        assert_eq!(plan(None, Some("0.1.0")), Plan::TakeOver);
        assert_eq!(plan(None, None), Plan::TakeOver);
        // This one's own version unknown: nothing is known to be newer.
        assert_eq!(plan(Some("9.9.9"), None), Plan::TakeOver);
    }

    #[test]
    fn the_version_question_is_its_own_tag_with_no_data() {
        assert!(is_version_query(QUERY_VERSION, 0));
        assert!(!is_version_query(QUERY_VERSION, 8));
        assert!(!is_version_query(QUIT_FOR_NEWER, 0));
        assert!(!is_version_query(SHOW_NOTICE, 0));
        assert!(!is_version_query(OPEN_FILES, 0));
        assert!(!is_version_query(0, 0));
        assert!(!is_quit_request(QUERY_VERSION, 0));
        for other in [QUIT_FOR_NEWER, SHOW_NOTICE, OPEN_FILES] {
            assert_ne!(QUERY_VERSION, other);
        }
    }

    /// The asks a run of `quit_and_wait` made, and the polls.
    #[derive(Default)]
    struct Rig {
        asked: Vec<Ask>,
        polls: usize,
    }

    fn tiny() -> (Duration, Duration) {
        (Duration::from_millis(60), Duration::from_millis(1))
    }

    #[test]
    fn a_kiln_that_knows_the_marker_is_asked_once_and_waited_for() {
        let mut rig = Rig::default();
        let (limit, poll) = tiny();
        let got = quit_and_wait(
            |a| {
                rig.asked.push(a);
                Sent::Taken
            },
            || {
                rig.polls += 1;
                (rig.polls == 3).then_some("mutex")
            },
            || false,
            limit,
            poll,
        );
        assert_eq!(got, Some("mutex"));
        assert_eq!(rig.asked, [Ask::Marker]);
        assert_eq!(rig.polls, 3);
    }

    #[test]
    fn a_kiln_from_before_the_marker_gets_the_trays_quit() {
        // It answers 0 to a tag it doesn't know: not taken.
        for first in [Sent::NotTaken, Sent::NoAnswer] {
            let mut rig = Rig::default();
            let (limit, poll) = tiny();
            let got = quit_and_wait(
                |a| {
                    rig.asked.push(a);
                    if a == Ask::Marker {
                        first
                    } else {
                        Sent::Taken
                    }
                },
                || Some(7),
                || false,
                limit,
                poll,
            );
            assert_eq!(got, Some(7));
            assert_eq!(rig.asked, [Ask::Marker, Ask::Command], "{first:?}");
        }
    }

    #[test]
    fn a_window_that_cant_be_asked_is_not_waited_for() {
        let mut rig = Rig::default();
        let start = Instant::now();
        let got: Option<u8> = quit_and_wait(
            |a| {
                rig.asked.push(a);
                Sent::NoAnswer
            },
            || {
                rig.polls += 1;
                None
            },
            || false,
            Duration::from_secs(30),
            Duration::from_millis(1),
        );
        assert_eq!(got, None);
        assert_eq!(rig.polls, 0, "nothing was asked, so nothing is waited for");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_kiln_that_never_lets_go_is_given_up_on_at_the_limit() {
        let mut polls = 0;
        let start = Instant::now();
        let got: Option<u8> = quit_and_wait(
            |_| Sent::Taken,
            || {
                polls += 1;
                None
            },
            || false,
            Duration::from_millis(40),
            Duration::from_millis(1),
        );
        assert_eq!(got, None);
        assert!(polls > 1, "looked more than once: {polls}");
        assert!(start.elapsed() >= Duration::from_millis(40));
        assert!(start.elapsed() < Duration::from_secs(5));
        // The real limits are named, and the wait outlasts the window's.
        assert!(QUIT_WAIT >= Duration::from_secs(5));
        assert!(QUIT_POLL <= Duration::from_millis(100));
    }

    #[test]
    fn a_launch_stops_waiting_once_another_has_won_the_takeover() {
        let mut polls = 0;
        let mut looks = 0;
        let start = Instant::now();
        let got: Option<u8> = quit_and_wait(
            |_| Sent::Taken,
            || {
                polls += 1;
                None
            },
            || {
                looks += 1;
                looks == 3
            },
            Duration::from_secs(30),
            Duration::from_millis(1),
        );
        assert_eq!(got, None);
        assert_eq!((polls, looks), (3, 3));
        assert!(start.elapsed() < Duration::from_secs(5));
        // The mutex wins over a stop that comes with it.
        let got = quit_and_wait(|_| Sent::Taken, || Some(1), || true, QUIT_WAIT, QUIT_POLL);
        assert_eq!(got, Some(1));
    }

    #[test]
    fn the_quit_marker_is_its_own_tag_with_no_data() {
        assert!(is_quit_request(QUIT_FOR_NEWER, 0));
        assert!(!is_quit_request(QUIT_FOR_NEWER, 8));
        assert!(!is_quit_request(SHOW_NOTICE, 0));
        assert!(!is_quit_request(OPEN_FILES, 0));
        assert!(!is_quit_request(0, 0));
        assert_ne!(QUIT_FOR_NEWER, SHOW_NOTICE);
        assert_ne!(QUIT_FOR_NEWER, OPEN_FILES);
    }

    #[test]
    fn only_a_launch_that_finds_no_window_opens_a_second_one() {
        let f = |first, hidden, window, sent| {
            decide(Found {
                first,
                hidden,
                window,
                sent,
            })
        };
        // The first Kiln opens its window, hidden or not.
        assert_eq!(f(true, false, false, false), Outcome::Open);
        assert_eq!(f(true, true, false, false), Outcome::Open);
        // A start in the background with a Kiln running ends quietly.
        assert_eq!(f(false, true, true, false), Outcome::Exit);
        // The files taken: this launch ends.
        assert_eq!(f(false, false, true, true), Outcome::Exit);
        // No window came (the other Kiln ended, or the mutex couldn't be
        // made and no Kiln is open): this one opens.
        assert_eq!(f(false, false, false, false), Outcome::Open);
        // A window there that won't take them: said so, never a second
        // Kiln over the same settings and results.
        assert_eq!(f(false, false, true, false), Outcome::Refused);
        assert!(!REFUSED.contains('!'));
    }

    #[test]
    fn a_busy_window_is_asked_again_and_a_hung_one_is_not() {
        let wait = Duration::ZERO;
        // Busy twice, then taken.
        let mut answers = vec![Sent::Taken, Sent::NotTaken, Sent::NotTaken];
        let mut asked = 0;
        let took = send_retrying(
            || {
                asked += 1;
                answers.pop().unwrap()
            },
            RETRIES,
            wait,
        );
        assert!(took);
        assert_eq!(asked, 3);
        // Busy every time: asked once and `RETRIES` times again, then no.
        let mut asked = 0;
        let busy = || {
            asked += 1;
            Sent::NotTaken
        };
        assert!(!send_retrying(busy, RETRIES, wait));
        assert_eq!(asked, RETRIES + 1);
        // No answer: not asked again, as it already waited out its time.
        let mut asked = 0;
        let hung = || {
            asked += 1;
            Sent::NoAnswer
        };
        assert!(!send_retrying(hung, RETRIES, wait));
        assert_eq!(asked, 1);
        // About a second in all.
        assert_eq!(RETRY_WAIT * RETRIES as u32, Duration::from_secs(1));
    }

    #[test]
    fn a_notice_link_carries_its_id_and_reads_back() {
        for id in [0, 1, 42, 9_007_199_254_740_993, u64::MAX] {
            let link = notice_link(id);
            assert_eq!(notice_id(&link), Some(id), "{link}");
        }
        assert_eq!(notice_link(42), "kiln:show?n=42");
        // The scheme in any case, as Windows may hand it over.
        assert_eq!(notice_id("KILN:show?n=42"), Some(42));
        assert_eq!(notice_id("Kiln:show?n=42"), Some(42));
    }

    #[test]
    fn anything_but_a_plain_notice_link_is_nothing() {
        for link in [
            "",
            "kiln:",
            "kiln:show",
            "kiln:show?n=",
            "kiln:show?n=-1",
            "kiln:show?n=+1",
            "kiln:show?n=1.0",
            "kiln:show?n=0x10",
            "kiln:show?n=01",
            "kiln:show?n=1 ",
            " kiln:show?n=1",
            "kiln:show?n=1&n=2",
            "kiln:show?n=1#x",
            "kiln:show?n=1/",
            "kiln:show?N=1",
            "kiln:SHOW?n=1",
            "kiln:open?n=1",
            "kiln:delete?n=1",
            r"kiln:show?path=C:\Windows",
            "kiln://show?n=1",
            "kiln:/show?n=1",
            "kiln:show?n=%31",
            "kiln:show%3Fn=1",
            "kiln:show?n=\u{FF11}",
            "kiln:show?n=\u{0661}",
            "kiln:show?n=1\u{0}",
            "kiln:show?n=18446744073709551616",
            "kiln:show?n=99999999999999999999",
            "kilnx:show?n=1",
            "https://example.com/?n=1",
            r"C:\photos\a.jpg",
        ] {
            assert_eq!(notice_id(link), None, "{link:?}");
        }
        // Very long input is refused before it is read.
        let long = format!("kiln:show?n=1{}", "0".repeat(100_000));
        assert_eq!(notice_id(&long), None);
    }

    #[test]
    fn a_notice_id_crosses_as_eight_bytes_under_its_own_tag() {
        let bytes = 42u64.to_le_bytes();
        assert_eq!(notice_from(SHOW_NOTICE, Some(&bytes)), Some(42));
        assert_eq!(
            notice_from(SHOW_NOTICE, Some(&u64::MAX.to_le_bytes())),
            Some(u64::MAX)
        );
        // Another tag, no data, or another length is nothing.
        assert_eq!(notice_from(OPEN_FILES, Some(&bytes)), None);
        assert_eq!(notice_from(0, Some(&bytes)), None);
        assert_eq!(notice_from(SHOW_NOTICE, None), None);
        assert_eq!(notice_from(SHOW_NOTICE, Some(&bytes[..7])), None);
        assert_eq!(notice_from(SHOW_NOTICE, Some(&[0; 9])), None);
        assert_eq!(notice_from(SHOW_NOTICE, Some(&[])), None);
    }

    #[test]
    fn paths_survive_the_trip() {
        let files = [
            PathBuf::from(r"C:\photos\cone 6.png"),
            PathBuf::from(r"\\server\share\clip ünïcode.mp4"),
        ];
        assert_eq!(decode(&encode(&files)), files);
        assert!(encode(&[]).is_empty());
    }

    #[test]
    fn unpaired_surrogates_are_kept() {
        let odd = PathBuf::from(OsString::from_wide(&[0x61, 0xD800, 0x62]));
        assert_eq!(decode(&encode(std::slice::from_ref(&odd))), [odd]);
    }

    #[test]
    fn a_misaligned_buffer_is_read() {
        let units = encode(&[PathBuf::from(r"C: b.png"), PathBuf::from("d")]);
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        // One byte in, so the start is odd whatever the allocation was.
        let mut shifted = vec![0u8];
        shifted.extend_from_slice(&bytes);
        // SAFETY: the slice holds `bytes.len()` bytes after the first.
        let got = unsafe { units_at(shifted[1..].as_ptr(), bytes.len()) };
        assert_eq!(got, units);
        assert_eq!(
            decode(&got),
            [PathBuf::from(r"C: b.png"), PathBuf::from("d")]
        );
    }

    #[test]
    fn stray_separators_are_ignored() {
        let data: Vec<u16> = "\0a\0\0b".encode_utf16().collect();
        assert_eq!(decode(&data), [PathBuf::from("a"), PathBuf::from("b")]);
    }
    #[test]
    fn files_to_convert_survive_the_trip_with_their_format() {
        let files = [
            PathBuf::from(r"C:\photos\cone 6.png"),
            PathBuf::from(r"\server\share\clip ünïcode.mp4"),
        ];
        let data = encode_convert("jpg", &files);
        assert_eq!(
            decode_convert(&data),
            Some(("jpg".to_owned(), files.to_vec()))
        );
        // As a misaligned message is read, too.
        let bytes: Vec<u8> = data.iter().flat_map(|u| u.to_le_bytes()).collect();
        let mut shifted = vec![0u8];
        shifted.extend_from_slice(&bytes);
        // SAFETY: the slice holds `bytes.len()` bytes after the first.
        let got = unsafe { units_at(shifted[1..].as_ptr(), bytes.len()) };
        assert_eq!(
            decode_convert(&got),
            Some(("jpg".to_owned(), files.to_vec()))
        );
        // No files is still a format.
        assert_eq!(
            decode_convert(&encode_convert("png", &[])),
            Some(("png".to_owned(), vec![]))
        );
    }

    #[test]
    fn a_convert_message_that_names_no_format_is_not_read() {
        let files = [PathBuf::from("a.png")];
        for to in ["", "j/pg", "a b", "."] {
            assert_eq!(decode_convert(&encode_convert(to, &files)), None, "{to:?}");
        }
        // No NUL at all, and nothing at all.
        let bare: Vec<u16> = "jpg".encode_utf16().collect();
        assert_eq!(decode_convert(&bare), None);
        assert_eq!(decode_convert(&[]), None);
    }

    #[test]
    fn the_tags_differ_so_an_old_message_still_means_open() {
        let tags = [
            OPEN_FILES,
            CONVERT_FILES,
            SHOW_NOTICE,
            QUIT_FOR_NEWER,
            QUERY_VERSION,
        ];
        for (i, a) in tags.iter().enumerate() {
            for b in &tags[i + 1..] {
                assert_ne!(a, b);
            }
        }
        // A plain list of files has no format in it, and is read as ever.
        let files = [PathBuf::from("a"), PathBuf::from("b")];
        assert_eq!(decode(&encode(&files)), files);
    }
}
