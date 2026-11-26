//! Test builds only: an access violation in the lib tests says where it
//! was before the process dies. It prints the faulting thread (libtest
//! names it after the test), the address and the module it is in, or the
//! module that was there before Windows unloaded it, the stack's words
//! that point into a module (return addresses, where a backtrace can't
//! walk), the modules unloaded so far and a symbolised backtrace. With
//! `KILN_CRASH_PROBE_DIR` set, the report is also written there.

use std::ffi::c_void;
use std::io::Write;

const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
const EXCEPTION_ACCESS_VIOLATION: u32 = 0xC000_0005;

#[repr(C)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    next: *mut ExceptionRecord,
    address: *mut c_void,
    count: u32,
    info: [usize; 15],
}

#[repr(C)]
struct ExceptionPointers {
    record: *mut ExceptionRecord,
    context: *mut c_void,
}

#[link(name = "kernel32")]
extern "system" {
    fn AddVectoredExceptionHandler(
        first: u32,
        handler: unsafe extern "system" fn(*mut ExceptionPointers) -> i32,
    ) -> *mut c_void;
    fn GetModuleHandleExW(flags: u32, name: *const c_void, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    fn GetCurrentProcess() -> *mut c_void;
    fn ReadProcessMemory(
        process: *mut c_void,
        base: *const c_void,
        buffer: *mut c_void,
        size: usize,
        read: *mut usize,
    ) -> i32;
}

#[repr(C)]
struct UnloadEvent {
    base: usize,
    size: usize,
    sequence: u32,
    stamp: u32,
    checksum: u32,
    name: [u16; 32],
    version: [u32; 2],
}

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetUnloadEventTraceEx(
        element_size: *mut *mut u32,
        element_count: *mut *mut u32,
        trace: *mut *mut c_void,
    );
}

type Gone = Vec<(usize, usize, u32, String)>;

/// The loaded module holding `addr`, as "name+0xoffset".
fn loaded_at(addr: usize) -> Option<String> {
    const FROM_ADDRESS: u32 = 4;
    const UNCHANGED_REFCOUNT: u32 = 2;
    let mut module = std::ptr::null_mut();
    // SAFETY: queries into locals.
    unsafe {
        if GetModuleHandleExW(
            FROM_ADDRESS | UNCHANGED_REFCOUNT,
            addr as *const c_void,
            &mut module,
        ) == 0
        {
            return None;
        }
        let mut buf = [0u16; 260];
        let n = GetModuleFileNameW(module, buf.as_mut_ptr(), 260) as usize;
        let path = String::from_utf16_lossy(&buf[..n]);
        let file = path.rsplit('\\').next().unwrap_or(&path).to_owned();
        Some(format!("{file}+{:#x}", addr - module as usize))
    }
}

/// The modules ntdll remembers unloading, oldest first.
fn unloaded() -> Gone {
    let mut out = Vec::new();
    // SAFETY: ntdll's own ring of unload events, read as it documents.
    unsafe {
        let (mut size, mut count, mut trace) = (
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        RtlGetUnloadEventTraceEx(&mut size, &mut count, &mut trace);
        if size.is_null() || count.is_null() || trace.is_null() {
            return out;
        }
        let (size, count) = (*size as usize, *count as usize);
        let base = *(trace as *const *const u8);
        if base.is_null() {
            return out;
        }
        for i in 0..count {
            let e = &*(base.add(i * size) as *const UnloadEvent);
            if e.base == 0 {
                continue;
            }
            let end = e.name.iter().position(|&c| c == 0).unwrap_or(32);
            out.push((
                e.base,
                e.size,
                e.sequence,
                String::from_utf16_lossy(&e.name[..end]),
            ));
        }
    }
    out.sort_by_key(|e| e.2);
    out
}

/// Where `addr` is: a loaded module, or one unloaded since.
fn where_is(addr: usize, gone: &Gone) -> Option<String> {
    if let Some(at) = loaded_at(addr) {
        return Some(at);
    }
    gone.iter()
        .rev()
        .find(|(b, s, _, _)| (*b..b + s).contains(&addr))
        .map(|(b, _, seq, name)| format!("UNLOADED {name}+{:#x} (unload #{seq})", addr - b))
}

/// The values on the stack from `rsp` that point into a module, as
/// return addresses do.
fn stack_words(rsp: usize, gone: &Gone) -> String {
    let mut words = [0usize; 160];
    let mut read = 0;
    // SAFETY: a read of this process's own memory that fails, rather than
    // faults, where nothing is mapped.
    unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            rsp as *const c_void,
            words.as_mut_ptr().cast(),
            std::mem::size_of_val(&words),
            &mut read,
        );
    }
    let mut out = String::new();
    for (i, &w) in words.iter().take(read / 8).enumerate() {
        if w < 0x10000 {
            continue;
        }
        if let Some(at) = where_is(w, gone) {
            out += &format!("  [rsp+{:#05x}] {w:#018x} {at}\n", i * 8);
        }
    }
    out
}

unsafe extern "system" fn on_exception(info: *mut ExceptionPointers) -> i32 {
    // SAFETY: the system passes a valid record for the length of the call.
    let record = unsafe { &*(*info).record };
    if record.code != EXCEPTION_ACCESS_VIOLATION {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("<unnamed>").to_owned();
    let (kind, target) = if record.count >= 2 {
        (record.info[0], record.info[1])
    } else {
        (usize::MAX, 0)
    };
    let trace = std::backtrace::Backtrace::force_capture();
    let gone = unloaded();
    // SAFETY: the context the system passes; on x64 Rsp is at 0x98.
    let rsp = unsafe { *((*info).context as *const u8).add(0x98).cast::<u64>() } as usize;
    let unknown = || "nowhere known".to_owned();
    let fault = where_is(record.address as usize, &gone).unwrap_or_else(unknown);
    let aim = where_is(target, &gone).unwrap_or_else(unknown);
    let words = stack_words(rsp, &gone);
    let mut unloads = String::new();
    for (b, s, seq, n) in &gone {
        unloads += &format!("  #{seq} {n} {b:#x}..{:#x}\n", b + s);
    }
    let text = format!(
        "\n==== ACCESS VIOLATION on thread '{name}' at {:?} ({} {target:#x}) ====\n\
         fault in: {fault}\ntarget in: {aim}\nrsp {rsp:#x}, stack words:\n{words}\
         unloaded modules:\n{unloads}{trace}\n==== end ====\n",
        record.address,
        match kind {
            0 => "reading",
            1 => "writing",
            8 => "executing",
            _ => "?",
        },
    );
    let _ = std::io::stderr().write_all(text.as_bytes());
    if let Ok(dir) = std::env::var("KILN_CRASH_PROBE_DIR") {
        let path = format!(
            "{dir}\\av-{}-{}.txt",
            std::process::id(),
            name.replace([':', '/', '\\'], "_")
        );
        let _ = std::fs::write(path, text.as_bytes());
    }
    EXCEPTION_CONTINUE_SEARCH
}

extern "C" fn install() {
    // SAFETY: registers a handler that lives as long as the process.
    unsafe {
        AddVectoredExceptionHandler(1, on_exception);
    }
}

#[used]
#[link_section = ".CRT$XCU"]
static INSTALL: extern "C" fn() = install;

#[test]
#[ignore = "crashes on purpose: run alone to see the probe's report"]
fn probe_reports_a_null_read() {
    // SAFETY: none; this reads address 8 to fault on purpose.
    let _ = unsafe { std::ptr::read_volatile(8 as *const u8) };
}
