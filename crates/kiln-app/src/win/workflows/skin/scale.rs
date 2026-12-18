//! Use the dialog manager's own font and dialog units for the whole layout.
//! Change only the point size in a private copy of Kiln's DIALOGEX resource.
//! Windows retains ownership of font lifetime, DPI changes and keyboard order.
use super::*;
use windows::Win32::{
    Foundation::{HINSTANCE, HMODULE, SIZE},
    System::LibraryLoader::{FindResourceW, LoadResource, LockResource, SizeofResource},
    UI::HiDpi::GetDpiForSystem,
};

const NORMAL: i32 = 10;

// Windows maps four horizontal and eight vertical dialog units to the
// average letter width and the line height of the chosen dialog font.
unsafe fn fits(dc: HDC, points: i32, dpi: i32, units: (i32, i32), area: RECT) -> bool {
    let font = CreateFontW(
        -((points * dpi + 36) / 72),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        DEFAULT_QUALITY,
        0,
        windows::core::w!("Segoe UI"),
    );
    if font.is_invalid() {
        return false;
    }
    let old = SelectObject(dc, font.into());
    let mut size = SIZE::default();
    let letters: Vec<_> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
        .encode_utf16()
        .collect();
    let ok = GetTextExtentPoint32W(dc, &letters, &mut size).as_bool();
    SelectObject(dc, old);
    let _ = DeleteObject(font.into());
    let average = (size.cx / 26 + 1) / 2;
    ok && units.0 * average <= (area.right - area.left) * 4
        && units.1 * size.cy <= (area.bottom - area.top) * 8
}

unsafe fn points(owner: Option<HWND>, units: (i32, i32)) -> i32 {
    let scale = crate::layout::text_scale(system::TextScale::current());
    let wanted = (scale * NORMAL as f32).round() as i32;
    if wanted <= NORMAL {
        return NORMAL;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = MonitorFromWindow(owner.unwrap_or_default(), MONITOR_DEFAULTTONEAREST);
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return NORMAL;
    }
    let dpi = owner
        .map_or_else(|| GetDpiForSystem(), |w| GetDpiForWindow(w))
        .max(96) as i32;
    let dc = GetDC(None);
    if dc.is_invalid() {
        return NORMAL;
    }
    let chosen = (NORMAL + 1..=wanted)
        .rev()
        .find(|&pt| fits(dc, pt, dpi, units, info.rcWork));
    let _ = ReleaseDC(None, dc);
    chosen.unwrap_or(NORMAL)
}

unsafe fn template(
    instance: Option<HINSTANCE>,
    name: PCWSTR,
    owner: Option<HWND>,
) -> Option<Vec<u32>> {
    let module = instance.map(|i| HMODULE(i.0));
    let resource = FindResourceW(module, name, RT_DIALOG);
    if resource.is_invalid() {
        return None;
    }
    let len = SizeofResource(module, resource) as usize;
    let data = LockResource(LoadResource(module, resource).ok()?);
    if data.is_null() || len < 40 {
        return None;
    }
    // DIALOGEX has a 26-byte header followed here by empty menu,
    // class and title words. Fall back to the original for other layouts.
    let bytes = std::slice::from_raw_parts(data.cast::<u8>(), len);
    let word = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as i32;
    if word(0) != 1 || word(2) != 0xffff || bytes[26..32] != [0; 6] || word(32) != NORMAL {
        return None;
    }
    let pt = points(owner, (word(22), word(24)));
    if pt == NORMAL {
        return None;
    }
    // The indirect dialog APIs require DWORD alignment.
    let mut copy = vec![0u32; len.div_ceil(4)];
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), copy.as_mut_ptr().cast::<u8>(), len);
    copy[8] = (copy[8] & 0xffff_0000) | pt as u32;
    Some(copy)
}

pub(in crate::win::workflows) unsafe fn show(
    instance: Option<HINSTANCE>,
    name: PCWSTR,
    owner: Option<HWND>,
    proc: DLGPROC,
    data: LPARAM,
) -> isize {
    if let Some(copy) = template(instance, name, owner) {
        DialogBoxIndirectParamW(instance, copy.as_ptr().cast(), owner, proc, data)
    } else {
        DialogBoxParamW(instance, name, owner, proc, data)
    }
}

#[cfg(test)]
pub(in crate::win::workflows) unsafe fn create(
    instance: Option<HINSTANCE>,
    name: PCWSTR,
    owner: Option<HWND>,
    proc: DLGPROC,
    data: LPARAM,
) -> windows::core::Result<HWND> {
    if let Some(copy) = template(instance, name, owner) {
        CreateDialogIndirectParamW(instance, copy.as_ptr().cast(), owner, proc, data)
    } else {
        CreateDialogParamW(instance, name, owner, proc, data)
    }
}

// The dialog's DWLP_USER follows DWLP_MSGRESULT and DWLP_DLGPROC.
// GWLP_USERDATA is separate and holds the editor's state.
const DWLP_USER: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX((2 * size_of::<isize>()) as i32);
pub(super) unsafe fn remember_font(h: HWND) {
    SetWindowLongPtrW(h, DWLP_USER, font_points(h) as isize);
}

unsafe fn font_points(h: HWND) -> usize {
    let font = SendMessageW(h, WM_GETFONT, None, None);
    let mut log = LOGFONTW::default();
    let dpi = GetDpiForWindow(h).max(96) as i32;
    if font.0 == 0
        || GetObjectW(
            HGDIOBJ(font.0 as *mut _),
            size_of::<LOGFONTW>() as i32,
            Some(std::ptr::from_mut(&mut log).cast()),
        ) == 0
    {
        return NORMAL as usize;
    }
    ((log.lfHeight.abs() * 72 + dpi / 2) / dpi).clamp(NORMAL, 23) as usize
}

pub(super) fn px(h: HWND, n: i32) -> i32 {
    unsafe {
        let root = GetAncestor(h, GA_ROOT);
        let pt = match GetWindowLongPtrW(root, DWLP_USER) {
            n @ 10..=23 => n as i32,
            _ => NORMAL,
        };
        let dpi = GetDpiForWindow(h).max(96) as i32;
        (n * dpi * pt + 48 * NORMAL) / (96 * NORMAL)
    }
}
