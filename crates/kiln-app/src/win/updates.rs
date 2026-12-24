//! The update's requests, through WinHTTP so they follow the system's proxy
//! settings and certificate store, and the installer's file.
//!
//! - **Requests** go only to the addresses [`trusted`] allows. WinHTTP
//!   follows no redirect itself: each is checked and asked in turn.
//! - **The file** goes in a new folder with a name nobody can guess, so
//!   nothing is waiting there under its name or beside it. It is marked as
//!   from the internet, as a browser marks one, and scanned.
//! - **Checked twice.** Its size and SHA-256 are checked once it is
//!   downloaded, and again as it is opened, through a handle that lets
//!   nobody change, move or remove it until Windows has started it.
//! - **Opened** as a double-click opens it: SmartScreen and the installer's
//!   own request for permission are Windows'. Kiln never asks to elevate.

use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use windows::core::{w, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::System::ApplicationInstallationAndServicing::{
    MsiEnumRelatedProductsW, MsiQueryProductStateW, INSTALLSTATE_DEFAULT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::{
    AttachmentServices, IAttachmentExecute, ShellExecuteExW, ShellExecuteW, SEE_MASK_NOASYNC,
    SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::channel::{Event, Wake};
use super::{log, system};
use crate::update::{trusted, Address, Download, Installer, Purpose, Reply, LATEST, RELEASES_PAGE};

/// What the version card says when the installer can't be had or opened.
pub(super) const NO_DOWNLOAD: &str = "Couldn't download the update.";
pub(super) const NO_OPEN: &str = "Couldn't open the installer.";
pub(super) const CHANGED: &str = "The downloaded installer has changed.";

/// Largest answer read; a release description is far smaller.
const MAX_BODY: usize = 1 << 20;
/// Milliseconds for each stage of a request.
const TIMEOUT_MS: i32 = 10_000;
/// Most redirects followed; GitHub's downloads take one.
const MAX_HOPS: usize = 4;
/// The MSI's UpgradeCode (packaging/kiln.wxs), which never changes.
const UPGRADE_CODE: PCWSTR = w!("{B09BECC6-3B59-4CBB-AA13-8B59EA7E77F6}");
/// Who asks Windows to save the attachment: Kiln's own number.
const CLIENT: GUID = GUID::from_u128(0x6f0c2b8e_51d7_4a3c_9e64_0d7b1c9a52f3);
const FILE_SHARE_READ: u32 = 1;
const REPARSE_POINT: u32 = 0x400;

/// What the update's threads tell the window.
pub(crate) enum News {
    /// The check's answer, and whether the installer can update this Kiln.
    Checked(Reply, bool),
    /// Download `id` is this many percent done.
    Got(u64, u8),
    /// Download `id` ended: where the checked installer is, or `None`.
    Downloaded(u64, Option<PathBuf>),
    Opened(Opened),
}

/// How opening the installer went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Opened {
    Yes,
    /// The person said no to Windows.
    Declined,
    /// It isn't the file that was checked any more.
    Changed,
    No,
}

/// Work the person agreed to, for a thread of its own.
pub(super) enum Work {
    Download {
        id: u64,
        installer: Installer,
        cancel: Arc<AtomicBool>,
        wake: Wake,
    },
    Open {
        download: Download,
        /// The window, for Windows' questions to belong to.
        owner: usize,
        wake: Wake,
    },
}

impl Work {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Work::Download { .. } => "download update",
            Work::Open { .. } => "open installer",
        }
    }

    /// Start it. False when Windows won't make the thread.
    pub(super) fn start(self) -> bool {
        super::spawn_named("kiln-update", move || self.run()).is_some()
    }

    fn run(self) {
        let _com = Com::new();
        match self {
            Work::Download {
                id,
                installer,
                cancel,
                wake,
            } => {
                let got = crate::settings::updates_dir()
                    .ok_or("LOCALAPPDATA isn't set".to_owned())
                    .and_then(|root| {
                        let mut said = 0;
                        download(&root, &installer, &cancel, |percent| {
                            // Every 5%, so a screen reader isn't flooded.
                            if percent >= said + 5 {
                                said = percent - percent % 5;
                                wake.send(Event::Update(News::Got(id, said)));
                            }
                        })
                    });
                if let Err(e) = &got {
                    log(&format!("the update wasn't downloaded: {e}"));
                }
                wake.send(Event::Update(News::Downloaded(id, got.ok())));
            }
            Work::Open {
                download,
                owner,
                wake,
            } => {
                let opened = open_checked(&download, |path| launch(path, owner));
                if opened != Opened::Yes {
                    log(&format!("the installer wasn't opened: {opened:?}"));
                }
                wake.send(Event::Update(News::Opened(opened)));
            }
        }
    }
}

/// COM on this thread, as the shell's calls expect it.
struct Com(bool);

impl Com {
    fn new() -> Com {
        // SAFETY: balanced by the drop, on the same thread.
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

// ---- requests

/// Closes a WinHTTP handle when dropped.
struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `open` lets no null handle through, and each is closed once.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn open(h: *mut core::ffi::c_void) -> Option<Handle> {
    (!h.is_null()).then_some(Handle(h))
}

/// An answer whose body is still to be read. The request is closed first.
struct Response {
    status: u32,
    request: Handle,
    _connect: Handle,
    _session: Handle,
}

impl Response {
    /// Header `which`, as text.
    fn header(&self, which: u32) -> Option<String> {
        // A signed address of GitHub's is about 1,000 characters.
        let mut buf = vec![0u16; 8192];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: `buf` holds `bytes` bytes, as said.
        unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                which,
                PCWSTR::null(),
                Some(buf.as_mut_ptr() as *mut _),
                &mut bytes,
                std::ptr::null_mut(),
            )
        }
        .ok()?;
        String::from_utf16(&buf[..bytes as usize / 2]).ok()
    }

    /// The next of the body; 0 at its end.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let mut read = 0u32;
        // SAFETY: `buf` is ours to write for the length given.
        unsafe {
            WinHttpReadData(
                self.request.0,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                &mut read,
            )
        }
        .map_err(|e| e.to_string())?;
        Ok(read as usize)
    }
}

/// The request, its connection and its session, closed in that order.
type Request = (Handle, Handle, Handle);

/// A GET of `to`, not sent yet, that follows no redirect and keeps no
/// cookie.
fn prepare(to: &Address) -> Option<Request> {
    let agent = HSTRING::from(format!("Kiln/{}", crate::update::CURRENT));
    // SAFETY: each handle is checked before its use and outlives it, and
    // the buffers are ours for the lengths given.
    unsafe {
        let session = open(WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS).ok()?;
        let connect = open(WinHttpConnect(
            session.0,
            &HSTRING::from(&to.host),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        let request = open(WinHttpOpenRequest(
            connect.0,
            w!("GET"),
            &HSTRING::from(&to.path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let off = WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&off.to_ne_bytes()),
        )
        .ok()?;
        Some((request, connect, session))
    }
}

/// Send a GET of `to` and wait for its answer's headers.
fn get(to: &Address, accept: &str) -> Option<Response> {
    let (request, connect, session) = prepare(to)?;
    // SAFETY: the handles are open, and the buffers are ours for the
    // lengths given.
    unsafe {
        let headers: Vec<u16> = format!("Accept: {accept}\r\n").encode_utf16().collect();
        WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;

        let mut status = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut len,
            std::ptr::null_mut(),
        )
        .ok()?;
        Some(Response {
            status,
            request,
            _connect: connect,
            _session: session,
        })
    }
}

/// An answer, as [`follow`] sees it.
trait Answer {
    fn status(&self) -> u32;
    fn location(&self) -> Option<String>;
}

impl Answer for Response {
    fn status(&self) -> u32 {
        self.status
    }

    fn location(&self) -> Option<String> {
        self.header(WINHTTP_QUERY_LOCATION)
    }
}

/// Ask for `url` with `get`, and for each address it redirects to, as long
/// as every one is trusted for `purpose`.
fn follow<A: Answer>(
    url: &str,
    purpose: Purpose,
    mut get: impl FnMut(&Address) -> Option<A>,
) -> Option<A> {
    let mut to = trusted(url, purpose)?;
    for _ in 0..=MAX_HOPS {
        let answer = get(&to)?;
        if !matches!(answer.status(), 301 | 302 | 303 | 307 | 308) {
            return Some(answer);
        }
        to = trusted(&answer.location()?, purpose)?;
    }
    None
}

/// Ask for the latest release, and see whether this is the MSI's Kiln.
/// Blocks; run it off the UI thread.
pub(super) fn check() -> News {
    let installs = installed();
    if installs {
        // What an earlier update left, most often the one now installed.
        if let Some(root) = crate::settings::updates_dir() {
            tidy(&root);
        }
    }
    News::Checked(fetch().unwrap_or(Reply::Unreachable), installs)
}

fn fetch() -> Option<Reply> {
    let mut answer = follow(LATEST, Purpose::Check, |to| {
        get(to, "application/vnd.github+json")
    })?;
    if answer.status != 200 {
        return Some(Reply::Status(answer.status));
    }
    let mut body = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = answer.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
        if body.len() > MAX_BODY {
            return None;
        }
    }
    Some(Reply::Body(String::from_utf8_lossy(&body).into_owned()))
}

// ---- whose Kiln this is

/// Whether this is the Kiln the MSI installed, the only one its installer
/// updates: Windows Installer knows the product, and the program the MSI
/// registered for every account is this one. A portable copy on a PC that
/// also has the MSI's is not.
fn installed() -> bool {
    if crate::packaged::is_packaged() || !msi_product() {
        return false;
    }
    let Some(registered) = registered_program() else {
        return false;
    };
    let same = |a: &Path, b: &Path| Some(a.canonicalize().ok()? == b.canonicalize().ok()?);
    std::env::current_exe().is_ok_and(|me| same(&me, &registered) == Some(true))
}

fn msi_product() -> bool {
    for i in 0.. {
        // A product code is 38 characters, and the null.
        let mut code = [0u16; 39];
        // SAFETY: the buffer is the size the call asks for.
        let r = unsafe { MsiEnumRelatedProductsW(UPGRADE_CODE, None, i, PWSTR(code.as_mut_ptr())) };
        if r != 0 {
            return false;
        }
        // SAFETY: the call above ended `code` with a null.
        if unsafe { MsiQueryProductStateW(PCWSTR(code.as_ptr())) } == INSTALLSTATE_DEFAULT {
            return true;
        }
    }
    false
}

/// The program in the MSI's Open with command (the OpenWith component of
/// packaging/kiln.wxs), which only an administrator can write.
fn registered_program() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: `buf` holds `bytes` bytes, as said.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("Software\\Classes\\Applications\\kiln-app.exe\\shell\\open\\command"),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
    };
    r.ok().ok()?;
    let text = String::from_utf16_lossy(&buf[..bytes as usize / 2]);
    quoted_program(&text).map(PathBuf::from)
}

/// `C:\a b\x.exe` of `"C:\a b\x.exe" "%1"`.
fn quoted_program(command: &str) -> Option<&str> {
    let (program, _) = command.strip_prefix('"')?.split_once('"')?;
    (!program.is_empty()).then_some(program)
}

// ---- the file

/// Download `installer` into a new folder in `root` and check it. On any
/// failure, and when cancelled, what was written is removed.
fn download(
    root: &Path,
    installer: &Installer,
    cancel: &AtomicBool,
    progress: impl FnMut(u8),
) -> Result<PathBuf, String> {
    // Only the initial check may tidy previous downloads. A cancelled
    // worker can outlive a retry and must never touch its new file.
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    let mut answer = follow(&installer.url, Purpose::Download, |to| {
        // Between the hops too.
        (!cancel.load(Ordering::Relaxed)).then(|| get(to, "application/octet-stream"))?
    })
    .ok_or("GitHub couldn't be reached, or sent Kiln somewhere else")?;
    if answer.status != 200 {
        return Err(format!("GitHub answered {}", answer.status));
    }
    let length = answer.header(WINHTTP_QUERY_CONTENT_LENGTH);
    if length.is_some_and(|l| l.trim().parse() != Ok(installer.size)) {
        return Err("its size isn't the release's".into());
    }
    receive(
        root,
        installer,
        cancel,
        progress,
        |buf| answer.read(buf),
        mark,
    )
}

/// `download` once GitHub has answered: `read` gives the body, `mark` marks
/// the finished file.
fn receive(
    root: &Path,
    installer: &Installer,
    cancel: &AtomicBool,
    progress: impl FnMut(u8),
    read: impl FnMut(&mut [u8]) -> Result<usize, String>,
    mark: impl FnOnce(&Path, &str) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let dir = new_folder(root).map_err(|e| format!("no folder for it: {e}"))?;
    let path = dir.join(&installer.name);
    let done = write(&path, installer, cancel, progress, read)
        .and_then(|()| mark(&path, &installer.url))
        // From the disk, as it is now: a scanner may have changed it.
        .and_then(|()| locked(&path, installer).map(drop))
        .and_then(|()| match cancel.load(Ordering::Relaxed) {
            true => Err("cancelled".into()),
            false => Ok(()),
        });
    if let Err(e) = done {
        discard(&dir, &installer.name);
        return Err(e);
    }
    Ok(path)
}

/// Write what `read` gives to the new file `path`, which nobody else can
/// open meanwhile, and check its size and SHA-256.
fn write(
    path: &Path,
    installer: &Installer,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u8),
    mut read: impl FnMut(&mut [u8]) -> Result<usize, String>,
) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut got = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let n = read(&mut buf)?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > installer.size {
            return Err("it is larger than the release says".into());
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        progress((got * 100 / installer.size) as u8);
    }
    if got != installer.size {
        return Err("it ended early".into());
    }
    if hash.finalize()[..] != installer.sha256 {
        return Err("its SHA-256 isn't the release's".into());
    }
    file.sync_all().map_err(|e| e.to_string())
}

/// Open `path` so that nobody can change, move or remove it while the
/// handle is held, and check it is a plain file with `installer`'s size and
/// SHA-256, marked as from the internet.
fn locked(path: &Path, installer: &Installer) -> Result<File, String> {
    let open = || {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
    };
    // A scanner may have the new file open for a moment.
    let mut file = open();
    for _ in 0..10 {
        if file.is_ok() || !path.is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
        file = open();
    }
    let mut file = file.map_err(|e| e.to_string())?;
    // Reject redirected paths, including an updates directory changed
    // between download and launch. Fail closed on a metadata error.
    if path.ancestors().any(linked) {
        return Err("it is behind a link".into());
    }
    if file.metadata().map_err(|e| e.to_string())?.len() != installer.size {
        return Err("its size changed".into());
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if hash.finalize()[..] != installer.sha256 {
        return Err("its contents changed".into());
    }
    if !marked(path) {
        return Err("it isn't marked as from the internet".into());
    }
    Ok(file)
}

/// Check `d` again and hand it to `launch`, held against any change until
/// `launch` returns.
fn open_checked(d: &Download, launch: impl FnOnce(&Path) -> Opened) -> Opened {
    match locked(&d.path, &d.installer) {
        Ok(_held) => launch(&d.path),
        Err(e) => {
            log(&format!("the downloaded installer: {e}"));
            Opened::Changed
        }
    }
}

/// Open the installer as a double-click does, waiting for Windows' own
/// questions about it.
fn launch(path: &Path, owner: usize) -> Opened {
    let Some(dir) = system::system_dir() else {
        return Opened::No;
    };
    let (file, dir) = (
        HSTRING::from(path.as_os_str()),
        HSTRING::from(dir.as_os_str()),
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // It returns once the installer has started, or won't.
        fMask: SEE_MASK_NOASYNC,
        hwnd: HWND(owner as *mut _),
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Opened::Yes,
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Opened::Declined,
        Err(_) => Opened::No,
    }
}

fn zone_stream(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(":Zone.Identifier");
    PathBuf::from(p)
}

/// Mark `path` as downloaded from `url`, as a browser does: Windows'
/// attachment service has it scanned and applies the PC's policies, which
/// may remove it. The internet mark is then written whatever zone Windows
/// chose, so SmartScreen looks at it.
fn mark(path: &Path, url: &str) -> Result<(), String> {
    // SAFETY: COM is set up on this thread (`Work::run`), and the strings
    // outlive the calls.
    unsafe {
        let service: IAttachmentExecute =
            CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("no attachment service: {e}"))?;
        service
            .SetClientGuid(&CLIENT)
            .and_then(|()| service.SetLocalPath(&HSTRING::from(path.as_os_str())))
            .and_then(|()| service.SetSource(&HSTRING::from(url)))
            .and_then(|()| service.Save())
            .map_err(|e| format!("Windows blocked it: {e}"))?;
    }
    // A scanner that took the file away without a word: writing the mark
    // would make an empty file in its place.
    if !path.is_file() {
        return Err("Windows removed it".into());
    }
    write_mark(path, url)
}

fn write_mark(path: &Path, url: &str) -> Result<(), String> {
    let text = format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={url}\r\n");
    std::fs::write(zone_stream(path), text).map_err(|e| format!("it couldn't be marked: {e}"))
}

fn marked(path: &Path) -> bool {
    std::fs::read(zone_stream(path)).is_ok_and(|b| {
        String::from_utf8_lossy(&b)
            .lines()
            .any(|l| l.trim() == "ZoneId=3")
    })
}

// ---- its folder

fn linked(path: &Path) -> bool {
    !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & REPARSE_POINT == 0)
}

/// A folder in `root` that wasn't there before.
fn new_folder(root: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    if root.ancestors().any(linked) {
        return Err(std::io::Error::other("the updates folder is a link"));
    }
    let part = || RandomState::new().build_hasher().finish();
    let dir = root.join(format!("{:016x}{:016x}", part(), part()));
    // Fails if it is there.
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

/// Whether `name` is one [`new_folder`] makes.
fn ours(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Remove the installer `name` and its folder, if nothing else is in it.
fn discard(dir: &Path, name: &str) {
    let _ = std::fs::remove_file(dir.join(name));
    let _ = std::fs::remove_dir(dir);
}

/// Remove the installers earlier downloads left in `root`: only Kiln's own
/// files in Kiln's own folders, never through a link. One that is open,
/// such as an installer still running, stays.
fn tidy(root: &Path) {
    if root.ancestors().any(linked) {
        return;
    }
    for dir in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let dir_path = dir.path();
        if !dir.file_name().to_str().is_some_and(ours) || linked(&dir_path) {
            continue;
        }
        for file in std::fs::read_dir(&dir_path).into_iter().flatten().flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else { continue };
            if crate::update::is_installer_name(name) && !linked(&file.path()) {
                let _ = std::fs::remove_file(file.path());
            }
        }
        // Only when it is empty.
        let _ = std::fs::remove_dir(&dir_path);
    }
}

/// Open the releases page in the default browser.
pub fn open_releases_page() -> bool {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(RELEASES_PAGE),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
        .0 as usize
            > 32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &[u8] = b"MZ, not really an installer";

    fn installer() -> Installer {
        let name = "Kiln-9.9.9-x64-Setup.exe";
        Installer {
            version: "9.9.9".into(),
            name: name.into(),
            url: format!("https://github.com/chancrisp/kiln/releases/download/v9.9.9/{name}"),
            size: BODY.len() as u64,
            sha256: Sha256::digest(BODY).into(),
        }
    }

    /// A body given a few bytes at a time.
    fn body(bytes: &[u8]) -> impl FnMut(&mut [u8]) -> Result<usize, String> + '_ {
        let mut left = bytes;
        move |buf| {
            let n = left.len().min(10);
            buf[..n].copy_from_slice(&left[..n]);
            left = &left[n..];
            Ok(n)
        }
    }

    fn receive_from(root: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
        let cancel = AtomicBool::new(false);
        receive(root, &installer(), &cancel, |_| {}, body(bytes), write_mark)
    }

    fn entries(root: &Path) -> usize {
        std::fs::read_dir(root).map_or(0, |d| d.count())
    }

    struct Hop(u32, Option<&'static str>);

    impl Answer for Hop {
        fn status(&self) -> u32 {
            self.0
        }

        fn location(&self) -> Option<String> {
            self.1.map(str::to_owned)
        }
    }

    /// The status `follow` ends with when each ask is answered from `hops`,
    /// and the hosts asked.
    fn followed(hops: Vec<Hop>) -> (Option<u32>, Vec<String>) {
        let mut asked = vec![];
        let mut hops = hops.into_iter();
        let end = follow(&installer().url, Purpose::Download, |to| {
            asked.push(to.host.clone());
            hops.next()
        });
        (end.map(|a| a.0), asked)
    }

    #[test]
    fn redirects_stay_on_githubs_https_hosts() {
        const CDN: &str = "https://release-assets.githubusercontent.com/x?sig=1";
        let (end, asked) = followed(vec![Hop(302, Some(CDN)), Hop(200, None)]);
        assert_eq!(end, Some(200));
        assert_eq!(
            asked,
            ["github.com", "release-assets.githubusercontent.com"]
        );
        for bad in [
            "https://example.com/x",
            "http://release-assets.githubusercontent.com/x",
            "/x",
        ] {
            let (end, asked) = followed(vec![Hop(302, Some(bad)), Hop(200, None)]);
            assert_eq!(end, None, "{bad}");
            assert_eq!(asked.len(), 1, "{bad} is never asked");
        }
        assert_eq!(followed(vec![Hop(302, None)]).0, None);
        let round = (0..20).map(|_| Hop(302, Some(CDN))).collect();
        let (end, asked) = followed(round);
        assert_eq!((end, asked.len()), (None, MAX_HOPS + 1));
    }

    /// Windows takes the switch that turns its own redirects off; without
    /// it no request is made. Nothing is sent.
    #[test]
    fn a_request_can_refuse_redirects() {
        for (url, purpose) in [
            (LATEST, Purpose::Check),
            (installer().url.as_str(), Purpose::Download),
        ] {
            assert!(prepare(&trusted(url, purpose).unwrap()).is_some());
        }
    }

    #[test]
    fn a_whole_download_is_kept_and_marked() {
        let root = tempfile::tempdir().unwrap();
        let a = receive_from(root.path(), BODY).unwrap();
        assert_eq!(a.file_name().unwrap(), "Kiln-9.9.9-x64-Setup.exe");
        assert_eq!(std::fs::read(&a).unwrap(), BODY);
        assert!(marked(&a));
        let b = receive_from(root.path(), BODY).unwrap();
        assert_ne!(a.parent(), b.parent(), "a folder of its own each time");
    }

    /// Windows' own service, on a real file; nothing is run.
    #[test]
    fn windows_attachment_service_marks_the_file() {
        let _com = Com::new();
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("note.txt");
        std::fs::write(&file, "x").unwrap();
        mark(&file, &installer().url).unwrap();
        assert!(marked(&file));
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
    }

    #[test]
    fn a_cancelled_update_cannot_tidy_a_retry() {
        let root = tempfile::tempdir().unwrap();
        let retry = receive_from(root.path(), BODY).unwrap();
        let cancelled = AtomicBool::new(true);
        assert!(download(root.path(), &installer(), &cancelled, |_| {}).is_err());
        assert!(retry.is_file());
        assert!(linked(&root.path().join("missing")));
    }

    #[test]
    fn a_wrong_download_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let mut other = BODY.to_vec();
        other[0] ^= 1;
        let longer = [BODY, b"x"].concat();
        for bytes in [&other[..], &longer, &BODY[1..], b""] {
            assert!(receive_from(root.path(), bytes).is_err());
            assert_eq!(entries(root.path()), 0);
        }
        // Cancelled, refused by Windows, or never marked.
        let cancel = AtomicBool::new(true);
        let i = installer();
        assert!(receive(root.path(), &i, &cancel, |_| {}, body(BODY), write_mark).is_err());
        let cancel = AtomicBool::new(false);
        let no = |_: &Path, _: &str| Err("no".to_owned());
        assert!(receive(root.path(), &i, &cancel, |_| {}, body(BODY), no).is_err());
        let skip = |_: &Path, _: &str| Ok(());
        assert!(receive(root.path(), &i, &cancel, |_| {}, body(BODY), skip).is_err());
        assert_eq!(entries(root.path()), 0);
    }

    #[test]
    fn a_file_swapped_after_the_check_is_never_opened() {
        let root = tempfile::tempdir().unwrap();
        let path = receive_from(root.path(), BODY).unwrap();
        let d = Download {
            installer: installer(),
            path: path.clone(),
        };
        let mut other = BODY.to_vec();
        other[0] ^= 1;
        std::fs::write(&path, &other).unwrap();
        let never = |_: &Path| panic!("a changed file was opened");
        assert_eq!(open_checked(&d, never), Opened::Changed);
        // Whole again, but its mark taken off.
        std::fs::write(&path, BODY).unwrap();
        std::fs::remove_file(zone_stream(&path)).unwrap();
        assert_eq!(open_checked(&d, never), Opened::Changed);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(open_checked(&d, never), Opened::Changed);
    }

    #[test]
    fn nobody_can_change_the_file_while_it_is_opened() {
        let root = tempfile::tempdir().unwrap();
        let path = receive_from(root.path(), BODY).unwrap();
        let d = Download {
            installer: installer(),
            path: path.clone(),
        };
        let opened = open_checked(&d, |p| {
            assert!(OpenOptions::new().write(true).open(p).is_err());
            assert!(std::fs::remove_file(p).is_err());
            assert!(std::fs::rename(p, p.with_extension("old")).is_err());
            let dir = p.parent().unwrap();
            assert!(std::fs::rename(dir, dir.with_extension("old")).is_err());
            // As Windows opens it to run it.
            assert!(File::open(p).is_ok());
            Opened::Declined
        });
        assert_eq!(opened, Opened::Declined);
        assert!(path.is_file(), "a no keeps it for the next press");
    }

    #[test]
    fn tidying_removes_only_kilns_own_installers() {
        let root = tempfile::tempdir().unwrap();
        let path = receive_from(root.path(), BODY).unwrap();
        let theirs = root.path().join("my folder");
        std::fs::create_dir(&theirs).unwrap();
        std::fs::write(theirs.join("Kiln-1.0.0-x64-Setup.exe"), "x").unwrap();
        let mixed = root.path().join("0".repeat(32));
        std::fs::create_dir(&mixed).unwrap();
        std::fs::write(mixed.join("notes.txt"), "x").unwrap();
        let unrelated = [
            "Kiln-backup-x64-Setup.exe",
            "Kiln-1.2-x64-Setup.exe",
            "Kiln-01.2.3-x64-Setup.exe",
            "Kiln-1.2.3-rc.1-x64-Setup.exe",
        ];
        for name in unrelated {
            std::fs::write(mixed.join(name), "keep").unwrap();
        }
        // One in use stays.
        let held = locked(&path, &installer()).unwrap();
        tidy(root.path());
        assert!(path.is_file());
        drop(held);
        tidy(root.path());
        assert!(!path.parent().unwrap().exists());
        assert!(theirs.join("Kiln-1.0.0-x64-Setup.exe").is_file());
        assert!(mixed.join("notes.txt").is_file());
        for name in unrelated {
            assert!(mixed.join(name).is_file(), "{name}");
        }
    }

    #[test]
    fn a_build_that_isnt_the_msis_is_not_installed() {
        assert!(!installed(), "the test program");
        assert_eq!(
            quoted_program("\"C:\\Program Files\\Kiln\\kiln-app.exe\" \"%1\""),
            Some("C:\\Program Files\\Kiln\\kiln-app.exe")
        );
        assert_eq!(quoted_program("C:\\Kiln\\kiln-app.exe %1"), None);
        assert_eq!(quoted_program("\"\" x"), None);
        // SAFETY: a constant string.
        let code = unsafe { UPGRADE_CODE.to_string() }.unwrap();
        let wxs = include_str!("../../../../packaging/kiln.wxs").to_uppercase();
        assert!(wxs.contains(&format!(
            "UPGRADECODE=\"{}\"",
            code.trim_matches(['{', '}'])
        )));
    }

    /// Makes a real request, so it only runs when asked for:
    /// `cargo test -p kiln-app -- --ignored live_update_check`.
    #[test]
    #[ignore = "uses the network"]
    fn live_update_check() {
        let reply = fetch();
        println!("{reply:?}");
        assert!(reply.is_some());
    }
}
