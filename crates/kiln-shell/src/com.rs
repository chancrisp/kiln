//! The COM half: the `IExplorerCommand` Explorer asks for the menu, its
//! per-format entries, and the DLL's two exports.
//!
//! How Explorer uses it. It makes the parent object from the class factory
//! and asks it, with the selected items, for its state (hidden when no
//! format fits), title and icon, then for its subcommands. `EnumSubCommands`
//! is not told the selection, and the formats depend on it, so the entries
//! are numbered places: the one at place `i` stands for the `i`-th format
//! the selection can become, and is hidden when there are fewer. Each is
//! given the selection when it is asked for its state, title and when it is
//! invoked, so nothing depends on the order of Explorer's calls. Reading a
//! selection costs a round trip to Explorer per item, so the last one read
//! is kept, keyed by the array object Explorer passes (which the cache
//! holds, so its address can't be reused while it is trusted).
//!
//! The package registers the class with `ThreadingModel="STA"`: every call
//! reaches an object on one thread, so the objects share state by `Rc`.
//! Nothing here panics out of a call (`guard`), reads the disk, waits, or
//! logs.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::core::{
    implement, Error, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR, PWSTR,
};
use windows::Win32::Foundation::{
    CloseHandle, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_NOTIMPL, E_POINTER,
    HMODULE, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::System::Threading::{
    CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    IEnumExplorerCommand, IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl,
    IShellItemArray, SHStrDupW, ECF_HASSUBCOMMANDS, ECS_ENABLED, ECS_HIDDEN, SIGDN_FILESYSPATH,
};

use crate::formats::PARENT;
// One extra command after the common formats opens the workflow chooser.
const MOST_FORMATS: usize = crate::formats::MOST_FORMATS + 1;
use crate::selection::{command_lines, label, Common};

/// The menu's class: the manifest's COM server and its menu entry name this
/// id (a packaging test checks they agree).
pub const CLSID_CONVERT_TO: GUID = GUID::from_u128(0x47a08e5c_4891_4029_8c76_e6739679a05e);

/// Kiln's program, beside the DLL.
const PROGRAM: &str = "kiln-app.exe";

/// Objects alive and `LockServer` locks held: `DllCanUnloadNow` says no
/// while there are any.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);

/// One live object, counted for as long as it exists.
struct Live;

impl Live {
    fn new() -> Live {
        LIVE.fetch_add(1, Ordering::SeqCst);
        Live
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Run `f`; a panic becomes `E_FAIL`, never an unwind into Explorer.
fn guard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err(Error::from(E_FAIL)))
}

/// [`guard`] for an entry point that returns an `HRESULT` itself.
fn guard_hr(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

/// Starts Kiln. A seam, so tests can read the command lines instead.
pub trait Launcher {
    /// Run `exe` with the command line `line` (no NUL ends it).
    fn launch(&self, exe: &Path, line: &[u16]) -> Result<()>;
}

/// Starts the program for real.
struct Process;

impl Launcher for Process {
    fn launch(&self, exe: &Path, line: &[u16]) -> Result<()> {
        let exe_w = nul_ended(exe.as_os_str());
        let mut line_w = line.to_vec();
        line_w.push(0);
        let folder = exe.parent().map(|p| nul_ended(p.as_os_str()));
        let info = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut made = PROCESS_INFORMATION::default();
        // SAFETY: the buffers outlive the call; the path and the folder end
        // in NUL; `line_w` is writable, as CreateProcessW needs; `info` and
        // `made` are valid for the call. Both handles it returns are closed
        // at once: Kiln is not waited for.
        unsafe {
            CreateProcessW(
                PCWSTR(exe_w.as_ptr()),
                Some(PWSTR(line_w.as_mut_ptr())),
                None,
                None,
                false,
                PROCESS_CREATION_FLAGS(0),
                None,
                folder
                    .as_ref()
                    .map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
                &info,
                &mut made,
            )?;
            let _ = CloseHandle(made.hThread);
            let _ = CloseHandle(made.hProcess);
        }
        Ok(())
    }
}

fn nul_ended(s: &std::ffi::OsStr) -> Vec<u16> {
    let mut w: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(s).collect();
    w.push(0);
    w
}

/// The files of a selection and the formats all of them can become.
struct Selection {
    files: Vec<PathBuf>,
    formats: Vec<&'static str>,
}

/// Read the selection from Explorer. Folders and items with no file system
/// path (a Control Panel item, a phone's file) are not files, so they
/// don't count; every file does, and one Kiln can't read leaves no format.
fn read_selection(array: &IShellItemArray) -> Result<Selection> {
    // SAFETY: plain COM calls on a live interface; the string each path
    // call returns is read and then freed with CoTaskMemFree.
    unsafe {
        let count = array.GetCount()?;
        let mut files = Vec::new();
        let mut common = Common::new();
        for i in 0..count {
            let Ok(item) = array.GetItemAt(i) else {
                continue;
            };
            // A folder, but not a ZIP or other file the shell opens as one.
            let attrs = item
                .GetAttributes(SFGAO_FOLDER | SFGAO_STREAM)
                .map_or(0, |a| a.0);
            if attrs & SFGAO_FOLDER.0 != 0 && attrs & SFGAO_STREAM.0 == 0 {
                continue;
            }
            let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) else {
                continue;
            };
            let path = PathBuf::from(OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.0 as *const c_void));
            // A mixed selection can still fit one byte budget, even when
            // it has no shared conversion. Unsupported files hide the menu.
            if crate::selection::extension_of(&path)
                .and_then(|ext| crate::selection::formats_for(&ext))
                .is_none_or(|formats| formats.is_empty())
            {
                return Ok(Selection {
                    files: vec![],
                    formats: vec![],
                });
            }
            common.add(&path);
            files.push(path);
        }
        let mut formats = common.finish();
        if !files.is_empty() {
            formats.push("workflows");
        }
        Ok(Selection { files, formats })
    }
}

/// What the objects of one menu share.
struct Shared {
    exe: PathBuf,
    launcher: Box<dyn Launcher>,
    last: RefCell<Option<(IShellItemArray, Rc<Selection>)>>,
}

impl Shared {
    fn selection(&self, array: &Ref<IShellItemArray>) -> Result<Rc<Selection>> {
        let array = array.ok()?;
        let mut last = self
            .last
            .try_borrow_mut()
            .map_err(|_| Error::from(E_FAIL))?;
        if let Some((held, selection)) = &*last {
            if held.as_raw() == array.as_raw() {
                return Ok(selection.clone());
            }
        }
        let selection = Rc::new(read_selection(array)?);
        *last = Some((array.clone(), selection.clone()));
        Ok(selection)
    }
}

fn state(shown: bool) -> u32 {
    (if shown { ECS_ENABLED } else { ECS_HIDDEN }).0 as u32
}

fn text(s: &str) -> Result<PWSTR> {
    let w: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `w` ends in NUL; SHStrDupW copies it into COM memory, which
    // Explorer frees.
    unsafe { SHStrDupW(PCWSTR(w.as_ptr())) }
}

/// The Convert to entry.
#[implement(IExplorerCommand)]
pub struct ConvertCommand {
    shared: Rc<Shared>,
    _live: Live,
}

impl ConvertCommand {
    /// The entry for Kiln at `exe`, starting it through `launcher`.
    pub fn make(exe: PathBuf, launcher: Box<dyn Launcher>) -> IExplorerCommand {
        ConvertCommand {
            shared: Rc::new(Shared {
                exe,
                launcher,
                last: RefCell::new(None),
            }),
            _live: Live::new(),
        }
        .into()
    }

    fn real() -> IExplorerCommand {
        ConvertCommand::make(own_folder().join(PROGRAM), Box::new(Process))
    }
}

impl IExplorerCommand_Impl for ConvertCommand_Impl {
    fn GetTitle(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        guard(|| text(PARENT))
    }

    fn GetIcon(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        guard(|| text(&format!("{},0", self.shared.exe.display())))
    }

    fn GetToolTip(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Err(E_NOTIMPL.into())
    }

    fn GetState(&self, items: Ref<IShellItemArray>, _slow: BOOL) -> Result<u32> {
        guard(|| {
            // Whatever goes wrong reading the selection, no menu is shown.
            let shown = self
                .shared
                .selection(&items)
                .is_ok_and(|s| !s.formats.is_empty());
            Ok(state(shown))
        })
    }

    fn Invoke(
        &self,
        _items: Ref<IShellItemArray>,
        _bind: Ref<windows::Win32::System::Com::IBindCtx>,
    ) -> Result<()> {
        // The entries below it are what runs.
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_HASSUBCOMMANDS.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        guard(|| Ok(Places::new(self.shared.clone(), 0).into()))
    }
}

/// The entry at place `place`: the `place`-th format the selection can
/// become.
#[implement(IExplorerCommand)]
struct FormatCommand {
    shared: Rc<Shared>,
    place: usize,
    _live: Live,
}

impl FormatCommand {
    /// The format at this place for `items`, if the selection has one.
    fn format(&self, items: &Ref<IShellItemArray>) -> Result<(&'static str, Rc<Selection>)> {
        let selection = self.shared.selection(items)?;
        let format = *selection
            .formats
            .get(self.place)
            .ok_or_else(|| Error::from(E_FAIL))?;
        Ok((format, selection))
    }
}

impl IExplorerCommand_Impl for FormatCommand_Impl {
    fn GetTitle(&self, items: Ref<IShellItemArray>) -> Result<PWSTR> {
        guard(|| text(&label(self.format(&items)?.0)))
    }

    fn GetIcon(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetToolTip(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Err(E_NOTIMPL.into())
    }

    fn GetState(&self, items: Ref<IShellItemArray>, _slow: BOOL) -> Result<u32> {
        guard(|| Ok(state(self.format(&items).is_ok())))
    }

    fn Invoke(
        &self,
        items: Ref<IShellItemArray>,
        _bind: Ref<windows::Win32::System::Com::IBindCtx>,
    ) -> Result<()> {
        guard(|| {
            let (format, selection) = self.format(&items)?;
            let mut result = Ok(());
            for line in command_lines(&self.shared.exe, format, &selection.files) {
                if let Err(e) = self.shared.launcher.launch(&self.shared.exe, &line) {
                    result = Err(e);
                }
            }
            result
        })
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(0)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

/// The places of the submenu, as Explorer walks them.
#[implement(IEnumExplorerCommand)]
struct Places {
    shared: Rc<Shared>,
    next: Cell<usize>,
    _live: Live,
}

impl Places {
    fn new(shared: Rc<Shared>, next: usize) -> Places {
        Places {
            shared,
            next: Cell::new(next),
            _live: Live::new(),
        }
    }
}

impl IEnumExplorerCommand_Impl for Places_Impl {
    fn Next(&self, celt: u32, out: *mut Option<IExplorerCommand>, fetched: *mut u32) -> HRESULT {
        guard_hr(|| {
            if out.is_null() && celt > 0 {
                return E_POINTER;
            }
            let mut got = 0u32;
            while got < celt && self.next.get() < MOST_FORMATS {
                let command: IExplorerCommand = FormatCommand {
                    shared: self.shared.clone(),
                    place: self.next.get(),
                    _live: Live::new(),
                }
                .into();
                // SAFETY: `out` holds room for `celt` entries, which
                // Explorer hasn't initialised, so they are written, not
                // assigned over.
                unsafe { out.add(got as usize).write(Some(command)) };
                self.next.set(self.next.get() + 1);
                got += 1;
            }
            if !fetched.is_null() {
                // SAFETY: not null, and Explorer's to be written.
                unsafe { fetched.write(got) };
            }
            if got == celt {
                S_OK
            } else {
                S_FALSE
            }
        })
    }

    fn Skip(&self, celt: u32) -> Result<()> {
        guard(|| {
            let to = self.next.get().saturating_add(celt as usize);
            self.next.set(to.min(MOST_FORMATS));
            if to > MOST_FORMATS {
                // S_FALSE: fewer were left than asked for.
                return Err(Error::from(S_FALSE));
            }
            Ok(())
        })
    }

    fn Reset(&self) -> Result<()> {
        self.next.set(0);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        guard(|| Ok(Places::new(self.shared.clone(), self.next.get()).into()))
    }
}

/// The class factory: one menu object for each ask.
#[implement(IClassFactory)]
struct Factory {
    _live: Live,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        guard(|| {
            if iid.is_null() || object.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: not null, and the caller's to be written.
            unsafe { object.write(std::ptr::null_mut()) };
            if outer.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let command: IUnknown = ConvertCommand::real().into();
            // SAFETY: `iid` and `object` are not null, and are the caller's.
            unsafe { command.query(iid, object).ok() }
        })
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            LOCKS.fetch_add(1, Ordering::SeqCst);
        } else {
            // Never below nought, whatever the caller does.
            let _ = LOCKS.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        }
        Ok(())
    }
}

/// The folder this DLL is loaded from: Kiln's program is beside it. Empty
/// if Windows won't say; the program's path is then relative and the launch
/// fails, rather than a program found on a search path starting.
fn own_folder() -> PathBuf {
    let mut module = HMODULE::default();
    // SAFETY: the address is this function's own, so the module is this DLL;
    // the flags keep its reference count as it is, and `module` is valid
    // for the write.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(own_folder as *const () as *const u16),
            &mut module,
        )
    };
    if found.is_err() {
        return PathBuf::new();
    }
    let mut buffer = vec![0u16; 1024];
    loop {
        // SAFETY: the buffer is valid for its length.
        let n = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
        if n == 0 {
            return PathBuf::new();
        }
        if n < buffer.len() {
            let path = PathBuf::from(OsString::from_wide(&buffer[..n]));
            return path.parent().map(Path::to_path_buf).unwrap_or_default();
        }
        if buffer.len() >= 32 * 1024 {
            return PathBuf::new();
        }
        let longer = buffer.len() * 2;
        buffer.resize(longer, 0);
    }
}

/// COM's way in: the factory for [`CLSID_CONVERT_TO`].
///
/// # Safety
/// The pointers are COM's: each is null or valid, and `object` is writable.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    iid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    guard_hr(|| {
        if clsid.is_null() || iid.is_null() || object.is_null() {
            return E_POINTER;
        }
        // SAFETY: not null; the caller guarantees they are valid.
        unsafe {
            object.write(std::ptr::null_mut());
            if *clsid != CLSID_CONVERT_TO {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
            let factory: IClassFactory = Factory { _live: Live::new() }.into();
            factory.query(iid, object)
        }
    })
}

/// COM asks whether the DLL may be unloaded: not while an object lives or
/// the server is locked.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    guard_hr(|| {
        if LIVE.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    })
}

/// Make a class factory without COM, for tests.
#[cfg(test)]
fn factory() -> IClassFactory {
    Factory { _live: Live::new() }.into()
}

#[cfg(test)]
mod tests;
