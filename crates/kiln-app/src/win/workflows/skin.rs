//! Windows owns the dialog, keyboard, text editing, selection and UIA.
//! These paint handlers use the same colour roles as the DirectWrite UI.
use super::*;
use crate::theme::{
    fluent::{type_ramp, FluentPalette},
    Rgb,
};
use std::{cell::Cell, mem::size_of};
use windows::Win32::{
    Foundation::{COLORREF, LRESULT, POINT, RECT},
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        Controls::{
            GetComboBoxInfo, SetWindowTheme, COMBOBOXINFO, DRAWITEMSTRUCT, ODS_COMBOBOXEDIT,
            ODS_DISABLED, ODS_SELECTED, TBM_GETTHUMBRECT, WM_MOUSELEAVE,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetFocus, IsWindowEnabled, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
        },
        Shell::{DefSubclassProc, SetWindowSubclass},
    },
};

// Interactive controls in kiln.rc. The edit and list sets also determine
// which controls receive custom text selection, context menus and frames.
const FACES: &[i32] = &[
    1, 2, 101, 103, 105, 106, 107, 111, 112, 113, 114, 115, 116, 118, 119, 120, 121, 122, 123, 203,
    205, 206, 207, 208, 209, 303, 304, 305, 306, 401, 402, 502, 503, 504, 510, 512, 604, 605, 606,
    608, 613, 614, 615, 617,
];
const CHECKS: &[i32] = &[103, 115, 116, 613];
const COMBOS: &[i32] = &[101, 106];
const LISTS: &[i32] = &[104, 301, 505, 506, 507, 601, 602, 611];
const EDITS: &[i32] = &[102, 109, 117, 204, 302, 403, 501, 508, 513, 603, 612];

mod edit_menu;
mod paint;
pub(super) mod scale;
mod selection;
use paint::*;
use scale::px;

thread_local! {
    static ACTIVE:Cell<Option<FluentPalette>>=const{Cell::new(None)};
}
pub(in crate::win) struct Scope(Option<FluentPalette>);
impl Scope {
    pub fn enter(p: FluentPalette) -> Self {
        Self(ACTIVE.replace(Some(p)))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0)
    }
}
fn colour(rgb: Rgb) -> COLORREF {
    COLORREF(rgb.colorref())
}

fn field(p: FluentPalette) -> Rgb {
    if p.high_contrast {
        p.overlay
    } else {
        p.card.solid
    }
}
fn secondary(p: FluentPalette) -> Rgb {
    if p.high_contrast {
        p.text
    } else {
        p.text_secondary
    }
}
pub(super) fn panel(dc: HDC) -> HBRUSH {
    unsafe {
        if let Some(p) = ACTIVE.get() {
            SetDCBrushColor(dc, colour(p.base));
            HBRUSH(GetStockObject(DC_BRUSH).0)
        } else {
            GetSysColorBrush(COLOR_BTNFACE)
        }
    }
}
pub(super) fn divider(dc: HDC) -> HBRUSH {
    unsafe {
        if let Some(p) = ACTIVE.get() {
            SetDCBrushColor(dc, colour(p.accent));
            HBRUSH(GetStockObject(DC_BRUSH).0)
        } else {
            GetSysColorBrush(COLOR_HIGHLIGHT)
        }
    }
}

fn footer_action(h: HWND) -> bool {
    [403, 501, 513]
        .into_iter()
        .any(|id| unsafe { GetDlgItem(Some(h), id) }.is_ok())
}

fn footer(id: usize) -> bool {
    matches!(id, 2 | 119 | 120 | 205..=209 | 307 | 510 | 512 | 617)
}

pub(super) fn message(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
    let p = ACTIVE.get()?;
    unsafe {
        match m {
            WM_COMMAND if w.0 & 0xffff == 402 => {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                Some(1)
            }
            WM_DRAWITEM if COMBOS.contains(&(w.0 as i32)) || LISTS.contains(&(w.0 as i32)) => {
                let item = (l.0 as *const DRAWITEMSTRUCT).as_ref()?;
                row(item, p);
                Some(1)
            }
            WM_ERASEBKGND => {
                background(h, HDC(w.0 as *mut _), p);
                Some(1)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORDLG | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX
            | WM_CTLCOLORBTN => {
                let dc = HDC(w.0 as *mut _);
                let id = GetDlgCtrlID(HWND(l.0 as *mut _)) as usize;
                let bg = if id != 403
                    && (EDITS.contains(&(id as i32)) || LISTS.contains(&(id as i32)))
                {
                    field(p)
                } else if footer(id) || (id == 1 && footer_action(h)) {
                    p.base
                } else {
                    p.overlay
                };
                SetTextColor(
                    dc,
                    colour(if matches!(id, 110 | 210 | 307 | 509 | 607 | 609 | 616) {
                        secondary(p)
                    } else {
                        p.text
                    }),
                );
                SetBkColor(dc, colour(bg));
                SetDCBrushColor(dc, colour(bg));
                Some(GetStockObject(DC_BRUSH).0 as isize)
            }
            _ => None,
        }
    }
}

unsafe fn corners(h: HWND, p: FluentPalette) {
    let edge = colour(p.overlay_stroke.over(p.overlay));
    let _ = DwmSetWindowAttribute(
        h,
        DWMWA_BORDER_COLOR,
        (&edge as *const COLORREF).cast(),
        size_of::<COLORREF>() as u32,
    );
    let _ = DwmSetWindowAttribute(
        h,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        (&DWMWCP_ROUND as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
        size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
    );
}
pub(super) fn init(h: HWND) {
    let Some(p) = ACTIVE.get() else { return };
    let dark = super::super::dark(&p);
    unsafe {
        if GetDlgItem(Some(h), 401).is_ok() {
            super::super::style_frame(h, dark, super::super::titlebar::Backdrop::Solid);
            corners(h, p);
            let heading = get(h, 401);
            let title = if heading == "Kiln" {
                heading
            } else {
                format!("Kiln - {heading}")
            };
            let _ = SetWindowTextW(h, &HSTRING::from(title));
            scale::remember_font(h);
            let _ = SetWindowSubclass(h, Some(frame), 1, 0);
        }
        for &id in FACES {
            if let Ok(b) = GetDlgItem(Some(h), id) {
                let _ = SetWindowSubclass(b, Some(face), 2, id as usize);
            }
        }
        for &id in COMBOS {
            let Ok(combo) = GetDlgItem(Some(h), id) else {
                continue;
            };
            msg(h, id, CB_SETITEMHEIGHT, usize::MAX, px(h, 26) as isize);
            msg(h, id, CB_SETITEMHEIGHT, 0, px(h, 32) as isize);
            let mut info = COMBOBOXINFO {
                cbSize: size_of::<COMBOBOXINFO>() as u32,
                ..Default::default()
            };
            if GetComboBoxInfo(combo, &mut info).is_ok() {
                let list = info.hwndList;
                corners(list, p);
                if dark && !p.high_contrast {
                    let _ = SetWindowTheme(list, windows::core::w!("DarkMode_Explorer"), None);
                }
                let _ = SetWindowSubclass(list, Some(scroll), 3, 0);
            }
        }
        for &id in EDITS.iter().chain(LISTS) {
            if let Ok(c) = GetDlgItem(Some(h), id) {
                if dark && !p.high_contrast {
                    let _ = SetWindowTheme(c, windows::core::w!("DarkMode_Explorer"), None);
                }
                if LISTS.contains(&id) {
                    msg(h, id, LB_SETITEMHEIGHT, 0, px(h, 30) as isize);
                }
                let _ = SetWindowSubclass(c, Some(scroll), 3, id as usize);
            }
        }
    }
}

// Native mouse capture and keyboard interaction still belong to each control.
unsafe extern "system" fn frame(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if m == WM_NCHITTEST {
        let mut pt = POINT {
            x: l.0 as i16 as i32,
            y: (l.0 >> 16) as i16 as i32,
        };
        let _ = ScreenToClient(h, &mut pt);
        let mut client = RECT::default();
        let _ = GetClientRect(h, &mut client);
        if pt.y >= 0 && pt.y < px(h, 48) && pt.x < client.right - px(h, 64) {
            return LRESULT(HTCAPTION as isize);
        }
    }
    DefSubclassProc(h, m, w, l)
}

unsafe extern "system" fn scroll(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    id: usize,
) -> LRESULT {
    if selection::edit(id) {
        if let Some(result) = edit_menu::message(h, m, w, l) {
            return result;
        }
    }
    let result = DefSubclassProc(h, m, w, l);
    if selection::edit(id) && selection::changed(m, w) {
        if let Some(p) = ACTIVE.get() {
            let print = matches!(m, WM_PRINT | WM_PRINTCLIENT).then_some(HDC(w.0 as *mut _));
            selection::paint(h, print, p);
        }
    }
    if matches!(m, WM_SETFOCUS | WM_KILLFOCUS | WM_SHOWWINDOW | WM_ENABLE) && id != 0 {
        if let Ok(parent) = GetParent(h) {
            let _ = InvalidateRect(Some(parent), None, true);
        }
    }
    if matches!(
        m,
        WM_NCPAINT
            | WM_PAINT
            | WM_PRINT
            | WM_MOUSEWHEEL
            | WM_VSCROLL
            | WM_NCMOUSEMOVE
            | WM_NCLBUTTONUP
            | WM_NCLBUTTONDOWN
            | WM_KEYUP
    ) {
        if let Some(p) = ACTIVE.get().filter(|p| !p.high_contrast) {
            scrollbar(
                h,
                if m == WM_PRINT {
                    Some(HDC(w.0 as *mut _))
                } else {
                    None
                },
                id,
                p,
            );
        }
    }
    result
}

unsafe extern "system" fn face(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    id: usize,
) -> LRESULT {
    let Some(p) = ACTIVE.get() else {
        return DefSubclassProc(h, m, w, l);
    };
    if m == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if !matches!(m, WM_PAINT | WM_PRINT | WM_PRINTCLIENT) {
        if m == WM_MOUSEMOVE {
            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                ..Default::default()
            });
        }
        let r = DefSubclassProc(h, m, w, l);
        if matches!(
            m,
            WM_SETFOCUS
                | WM_KILLFOCUS
                | WM_ENABLE
                | WM_MOUSEMOVE
                | WM_MOUSELEAVE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_CAPTURECHANGED
                | WM_KEYDOWN
                | WM_KEYUP
                | WM_UPDATEUISTATE
                | WM_SETTEXT
        ) || (COMBOS.contains(&(id as i32))
            && matches!(m, CB_SETCURSEL | CB_SHOWDROPDOWN | CB_RESETCONTENT))
            || (CHECKS.contains(&(id as i32)) && m == BM_SETCHECK)
            || (id == 203 && m == WM_USER + 5)
        {
            let _ = InvalidateRect(Some(h), None, false);
        }
        return r;
    }
    let mut ps = PAINTSTRUCT::default();
    let dc = if m == WM_PAINT {
        BeginPaint(h, &mut ps)
    } else {
        HDC(w.0 as *mut _)
    };
    let saved = SaveDC(dc);
    control(h, dc, id, p);
    let _ = RestoreDC(dc, saved);
    if m == WM_PAINT {
        let _ = EndPaint(h, &ps);
    }
    LRESULT(0)
}

// Review new native controls when a resource changes, even in test runs
// that cannot show a dialog. This covers all compiled dialog templates.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_interactive_resource_control_has_a_theme_handler() {
        let rc = include_str!("../../../assets/kiln.rc");
        let mut seen = 0;
        for line in rc.lines().map(str::trim) {
            let Some((kind, rest)) = line.split_once(' ') else {
                continue;
            };
            if !matches!(
                kind,
                "CONTROL"
                    | "COMBOBOX"
                    | "PUSHBUTTON"
                    | "DEFPUSHBUTTON"
                    | "AUTOCHECKBOX"
                    | "CHECKBOX"
                    | "EDITTEXT"
                    | "LISTBOX"
                    | "RADIOBUTTON"
                    | "AUTORADIOBUTTON"
                    | "SCROLLBAR"
                    | "GROUPBOX"
            ) {
                continue;
            }
            let params = rest.rsplit_once("\",").map_or(rest, |(_, r)| r);
            let id: i32 = if kind == "CONTROL" {
                rest.split(',').nth(1).unwrap()
            } else {
                params.split(',').next().unwrap()
            }
            .trim()
            .parse()
            .unwrap();
            let themed = match kind {
                "DEFPUSHBUTTON" | "PUSHBUTTON" => FACES.contains(&id),
                "AUTOCHECKBOX" => FACES.contains(&id) && CHECKS.contains(&id),
                "COMBOBOX" => {
                    FACES.contains(&id) && COMBOS.contains(&id) && line.contains("KILN_CHOICES")
                }
                "CONTROL" if line.contains("\"Edit\"") => {
                    EDITS.contains(&id)
                        && (line.contains("KILN_FIELD") || line.contains("KILN_NOTES"))
                }
                "CONTROL" if line.contains("\"ListBox\"") => {
                    LISTS.contains(&id) && line.contains("KILN_LIST")
                }
                "CONTROL" if line.contains("\"msctls_trackbar32\"") => {
                    id == 203 && FACES.contains(&id)
                }
                "CONTROL" if line.contains("\"Static\"") => {
                    id == 202 && line.contains("SS_OWNERDRAW")
                }
                _ => false,
            };
            assert!(themed, "missing Kiln paint path for {line}");
            seen += 1;
        }
        assert!(seen >= 57, "expected the workflow and picker controls");
    }
}
