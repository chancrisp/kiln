//! Kiln's edits keep the Windows text store, caret, selection, scrolling
//! and IME. Colour only the selected spans, using the edit's own line
//! breaks and positions. Never change the system-wide highlight colours.
use super::*;
use windows::Win32::UI::Controls::{
    EM_GETFIRSTVISIBLELINE, EM_GETLINE, EM_GETSEL, EM_LINEFROMCHAR, EM_LINEINDEX, EM_LINELENGTH,
    EM_POSFROMCHAR, EM_SETSEL,
};

pub(super) fn edit(id: usize) -> bool {
    EDITS.contains(&(id as i32))
}

pub(super) fn changed(m: u32, w: WPARAM) -> bool {
    matches!(
        m,
        WM_PAINT
            | WM_PRINT
            | WM_PRINTCLIENT
            | WM_KEYDOWN
            | WM_KEYUP
            | WM_SETFOCUS
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_LBUTTONDBLCLK
            | WM_VSCROLL
            | WM_HSCROLL
            | WM_MOUSEWHEEL
            | EM_SETSEL
            | WM_UNDO
    ) || (m == WM_MOUSEMOVE && w.0 & 1 != 0)
}

pub(super) unsafe fn range(h: HWND) -> (u32, u32) {
    let (mut start, mut end) = (0u32, 0u32);
    SendMessageW(
        h,
        EM_GETSEL,
        Some(WPARAM(std::ptr::from_mut(&mut start) as usize)),
        Some(LPARAM(std::ptr::from_mut(&mut end) as isize)),
    );
    (start, end)
}

unsafe fn position(h: HWND, at: u32) -> Option<POINT> {
    let result = SendMessageW(h, EM_POSFROMCHAR, Some(WPARAM(at as usize)), None).0 as i32;
    (result != -1).then_some(POINT {
        x: result as i16 as i32,
        y: result >> 16,
    })
}

pub(super) unsafe fn paint(h: HWND, print: Option<HDC>, p: FluentPalette) {
    use windows::Win32::UI::WindowsAndMessaging::{HideCaret, ShowCaret};
    if p.high_contrast || GetFocus() != h {
        return;
    }
    let (start, end) = range(h);
    if start == end {
        return;
    }
    let dc = print.unwrap_or_else(|| GetDC(Some(h)));
    if dc.is_invalid() {
        return;
    }
    let save = SaveDC(dc);
    let hidden = print.is_none() && HideCaret(Some(h)).is_ok();
    if save != 0 {
        paint::font(dc, h);
        SetTextColor(dc, colour(p.on_accent));
        SetBkColor(dc, colour(p.accent));
        lines(h, dc, start, end);
        let _ = RestoreDC(dc, save);
    }
    if hidden {
        let _ = ShowCaret(Some(h));
    }
    if print.is_none() {
        ReleaseDC(Some(h), dc);
    }
}

unsafe fn lines(h: HWND, dc: HDC, start: u32, end: u32) {
    let param = |m, i: u32| SendMessageW(h, m, Some(WPARAM(i as usize)), None).0 as i32;
    let mut client = RECT::default();
    let mut metrics = TEXTMETRICW::default();
    if GetClientRect(h, &mut client).is_err()
        || !GetTextMetricsW(dc, &mut metrics).as_bool()
        || metrics.tmHeight <= 0
    {
        return;
    }
    let multiline = GetWindowLongW(h, GWL_STYLE) as u32 & ES_MULTILINE as u32 != 0;
    let top = if multiline {
        param(EM_GETFIRSTVISIBLELINE, 0)
    } else {
        0
    };
    let first = top.max(param(EM_LINEFROMCHAR, start));
    let last = (top + client.bottom / metrics.tmHeight).min(param(EM_LINEFROMCHAR, end - 1));
    for i in first..=last {
        let base = param(EM_LINEINDEX, i as u32);
        if base < 0 {
            continue;
        }
        let base = base as u32;
        let length = param(EM_LINELENGTH, base);
        // EM_GETLINE takes a WORD count. Leave unusual layouts to the
        // control if it can't describe their bounds without truncation.
        if !(1..=u16::MAX as i32).contains(&length) {
            continue;
        }
        let lo = start.max(base);
        let hi = end.min(base + length as u32);
        if hi <= lo {
            continue;
        }
        let Some(a) = position(h, lo) else { continue };
        let mut line = vec![0u16; length as usize];
        line[0] = length as u16;
        let n = SendMessageW(
            h,
            EM_GETLINE,
            Some(WPARAM(i as usize)),
            Some(LPARAM(line.as_mut_ptr() as isize)),
        )
        .0;
        if n != length as isize {
            continue;
        }
        let text = &line[(lo - base) as usize..(hi - base) as usize];
        if text.contains(&9) {
            continue;
        }
        let mut size = windows::Win32::Foundation::SIZE::default();
        if !GetTextExtentPoint32W(dc, text, &mut size).as_bool() {
            continue;
        }
        let right = position(h, hi)
            .filter(|b| b.y == a.y)
            // EDIT has no position for the end of the last line. Its
            // highlight can extend one pixel past the measured text on a
            // horizontally scrolled line. Never extend over a following glyph.
            .map_or(a.x + size.cx + i32::from(hi == base + length as u32), |b| {
                b.x
            });
        if right <= a.x {
            continue;
        }
        let area = RECT {
            left: a.x.max(0),
            right: right.min(client.right),
            top: a.y.max(0),
            bottom: (a.y + metrics.tmHeight).min(client.bottom),
        };
        if area.left < area.right && area.top < area.bottom {
            let _ = ExtTextOutW(
                dc,
                a.x,
                a.y,
                ETO_OPAQUE | ETO_CLIPPED,
                Some(&area),
                PCWSTR(text.as_ptr()),
                text.len() as u32,
                None,
            );
        }
    }
}
