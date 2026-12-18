//! Standard editing operations, painted like Kiln's other flyouts. Windows
//! keeps menu tracking, accessible item names and the actual text operations.
use super::*;
use windows::core::PWSTR;
use windows::Win32::{
    System::{DataExchange::IsClipboardFormatAvailable, Ole::CF_UNICODETEXT},
    UI::{
        Accessibility::{MSAAMENUINFO, MSAA_MENU_SIG},
        Controls::{EM_CANUNDO, EM_SETSEL, MEASUREITEMSTRUCT, ODS_GRAYED, ODS_NOACCEL, ODT_MENU},
        Input::KeyboardAndMouse::SetFocus,
    },
};

const ALL: u32 = EM_SETSEL;
const ADVANCED: u32 = WM_CONTEXTMENU;

struct Item {
    action: u32,
    label: &'static str,
    key: &'static str,
    glyph: &'static str,
}

const ITEMS: &[Item] = &[
    Item {
        action: WM_UNDO,
        label: "&Undo",
        key: "Ctrl+Z",
        glyph: "\u{e7a7}",
    },
    Item {
        action: WM_CUT,
        label: "Cu&t",
        key: "Ctrl+X",
        glyph: "\u{e8c6}",
    },
    Item {
        action: WM_COPY,
        label: "&Copy",
        key: "Ctrl+C",
        glyph: "\u{e8c8}",
    },
    Item {
        action: WM_PASTE,
        label: "&Paste",
        key: "Ctrl+V",
        glyph: "\u{e77f}",
    },
    Item {
        action: WM_CLEAR,
        label: "&Delete",
        key: "Del",
        glyph: "\u{e74d}",
    },
    Item {
        action: ALL,
        label: "Select &all",
        key: "Ctrl+A",
        glyph: "\u{e8b3}",
    },
    Item {
        action: ADVANCED,
        label: "&Windows text options…",
        key: "",
        glyph: "\u{e712}",
    },
];

fn item(id: u32) -> Option<&'static Item> {
    ITEMS.iter().find(|row| row.action == id)
}

fn visible(action: u32, readonly: bool) -> bool {
    !readonly || matches!(action, WM_COPY | ALL | ADVANCED)
}

unsafe fn enabled(h: HWND, action: u32) -> bool {
    match action {
        WM_UNDO => SendMessageW(h, EM_CANUNDO, None, None).0 != 0,
        WM_PASTE => IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok(),
        WM_COPY | WM_CUT | WM_CLEAR => {
            let (lo, hi) = selection::range(h);
            hi > lo
        }
        ALL => GetWindowTextLengthW(h) > 0,
        _ => true,
    }
}

unsafe fn anchor(h: HWND, at: LPARAM) -> POINT {
    if at.0 != -1 {
        return POINT {
            x: at.0 as i16 as i32,
            y: (at.0 >> 16) as i16 as i32,
        };
    }
    let mut point = POINT::default();
    let _ = GetCaretPos(&mut point);
    point.y += px(h, 18);
    let _ = ClientToScreen(h, &mut point);
    point
}

// Called only on a dialog's edit control, never with App borrowed. The
// advanced option passes the original request through to the edit itself.
unsafe fn popup(h: HWND, at: LPARAM, p: FluentPalette) -> Option<LRESULT> {
    if GetFocus() != h {
        let _ = SetFocus(Some(h));
    }
    let point = anchor(h, at);
    let readonly = GetWindowLongW(h, GWL_STYLE) as u32 & ES_READONLY as u32 != 0;
    let labels: Vec<_> = ITEMS
        .iter()
        .map(|row| HSTRING::from(row.label.replace('&', "")))
        .collect();
    // Preallocate both collections: MSAA may ask for their contents until
    // the menu is destroyed, including during the nested message loop.
    let names: Vec<_> = labels
        .iter()
        .map(|label| MSAAMENUINFO {
            dwMSAASignature: MSAA_MENU_SIG as u32,
            cchWText: label.len() as u32,
            pszWText: PWSTR(label.as_ptr().cast_mut()),
        })
        .collect();
    let menu = CreatePopupMenu().ok()?;
    let brush = CreateSolidBrush(colour(p.overlay));
    let track = || -> windows::core::Result<u32> {
        SetMenuInfo(
            menu,
            &MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND,
                hbrBack: brush,
                ..Default::default()
            },
        )?;
        for (row, name) in ITEMS.iter().zip(&names) {
            if !visible(row.action, readonly) {
                continue;
            }
            InsertMenuItemW(
                menu,
                u32::MAX,
                true,
                &MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_ID | MIIM_FTYPE | MIIM_STATE | MIIM_DATA,
                    fType: MFT_OWNERDRAW,
                    fState: if enabled(h, row.action) {
                        MFS_ENABLED
                    } else {
                        MFS_DISABLED
                    },
                    wID: row.action,
                    dwItemData: std::ptr::from_ref(name) as usize,
                    ..Default::default()
                },
            )?;
        }
        Ok(TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_WORKAREA).0,
            point.x,
            point.y,
            h,
            None,
        )
        .0 as u32)
    };
    let chosen = track();
    let _ = DestroyMenu(menu);
    let _ = DeleteObject(brush.into());
    if !IsWindow(Some(h)).as_bool() {
        return Some(LRESULT(0));
    }
    match chosen.ok()? {
        ADVANCED => return None,
        ALL => {
            SendMessageW(h, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        action if item(action).is_some() => {
            SendMessageW(h, action, None, None);
        }
        _ => {}
    }
    Some(LRESULT(0))
}

pub(super) unsafe fn message(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let p = ACTIVE.get()?;
    match m {
        WM_CONTEXTMENU => popup(h, l, p),
        WM_CHAR if w.0 == 1 => {
            SendMessageW(h, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            Some(LRESULT(0))
        }
        WM_MEASUREITEM if w.0 == 0 => {
            let info = (l.0 as *mut MEASUREITEMSTRUCT).as_mut()?;
            if info.CtlType != ODT_MENU {
                return None;
            }
            let row = item(info.itemID)?;
            info.itemWidth = px(h, 216) as u32;
            info.itemHeight = px(h, if row.action == ADVANCED { 39 } else { 34 }) as u32;
            Some(LRESULT(1))
        }
        WM_DRAWITEM if w.0 == 0 => {
            let d = (l.0 as *const DRAWITEMSTRUCT).as_ref()?;
            if d.CtlType != ODT_MENU {
                return None;
            }
            let row = item(d.itemID)?;
            let dc = d.hDC;
            let saved = SaveDC(dc);
            let mut r = d.rcItem;
            fill(dc, r, p.overlay);
            if row.action == ADVANCED {
                let y = r.top + px(h, 2);
                fill(
                    dc,
                    rect(r.left + px(h, 8), y, r.right - px(h, 8), y + 1),
                    p.divider.over(p.overlay),
                );
                r.top += px(h, 5);
            }
            let disabled = d.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
            let selected = !disabled && d.itemState.0 & ODS_SELECTED.0 != 0;
            let ink = if disabled {
                p.text_disabled
            } else if selected {
                p.on_selection
            } else {
                p.text
            };
            if selected {
                let hover = p.selection.over(p.overlay);
                rounded(dc, inset(r, px(h, 4), px(h, 1)), px(h, 4), hover, hover);
            }
            font(dc, h);
            let cue = if d.itemState.0 & ODS_NOACCEL.0 != 0 {
                DT_HIDEPREFIX
            } else {
                DT_LEFT
            };
            let accent = if selected && !p.high_contrast {
                p.accent_text
            } else {
                ink
            };
            let g = RECT {
                left: r.left + px(h, 12),
                right: r.left + px(h, 32),
                ..r
            };
            icon(dc, h, row.glyph, g, accent, 15);
            let label = RECT {
                left: g.right + px(h, 9),
                right: r.right - px(h, 14),
                ..r
            };
            text(dc, row.label, label, ink, cue);
            text(
                dc,
                row.key,
                label,
                if !selected && !disabled {
                    secondary(p)
                } else {
                    ink
                },
                DT_RIGHT | DT_NOPREFIX,
            );
            let _ = RestoreDC(dc, saved);
            Some(LRESULT(1))
        }
        WM_MENUCHAR => {
            let menu = HMENU(l.0 as *mut _);
            let ch = char::from_u32(w.0 as u32 & 0xffff)?;
            for n in 0..GetMenuItemCount(Some(menu)) {
                let row = item(GetMenuItemID(menu, n))?;
                let key = row.label.split_once('&')?.1.chars().next()?;
                if ch.eq_ignore_ascii_case(&key) && enabled(h, row.action) {
                    return Some(LRESULT(((MNC_EXECUTE << 16) | n as u32) as isize));
                }
            }
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_text_only_offers_safe_commands_and_windows_options() {
        let actions = |readonly| {
            ITEMS
                .iter()
                .filter(|row| visible(row.action, readonly))
                .map(|row| row.action)
                .collect::<Vec<_>>()
        };
        assert_eq!(actions(true), [WM_COPY, ALL, ADVANCED]);
        assert_eq!(
            actions(false),
            [WM_UNDO, WM_CUT, WM_COPY, WM_PASTE, WM_CLEAR, ALL, ADVANCED]
        );
        let mut keys = std::collections::HashSet::new();
        for row in ITEMS {
            assert!(keys.insert(
                row.label
                    .split_once('&')
                    .unwrap()
                    .1
                    .chars()
                    .next()
                    .unwrap()
                    .to_ascii_lowercase()
            ));
        }
    }
}
