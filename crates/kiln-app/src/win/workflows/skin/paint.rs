//! Drawing for the native workflow controls. Measurements are DIPs,
//! converted against the specific window on each paint.
use super::*;

pub(super) fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}
pub(super) fn inset(r: RECT, x: i32, y: i32) -> RECT {
    rect(r.left + x, r.top + y, r.right - x, r.bottom - y)
}

pub(super) unsafe fn fill(dc: HDC, r: RECT, c: Rgb) {
    SetDCBrushColor(dc, colour(c));
    FillRect(dc, &r, HBRUSH(GetStockObject(DC_BRUSH).0));
}
pub(super) unsafe fn rounded(dc: HDC, r: RECT, radius: i32, c: Rgb, edge: Rgb) {
    SelectObject(dc, GetStockObject(DC_BRUSH));
    SelectObject(dc, GetStockObject(DC_PEN));
    SetDCPenColor(dc, colour(edge));
    SetDCBrushColor(dc, colour(c));
    let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
}
unsafe fn focus(dc: HDC, r: RECT, p: FluentPalette, h: HWND) {
    let n = px(h, 2);
    let _ = SelectObject(dc, GetStockObject(NULL_BRUSH));
    let _ = SelectObject(dc, GetStockObject(DC_PEN));
    for i in 0..=n {
        SetDCPenColor(
            dc,
            colour(if i == n { p.focus_inner } else { p.focus_outer }),
        );
        let s = inset(r, i, i);
        let d = px(h, 8);
        let _ = RoundRect(dc, s.left, s.top, s.right, s.bottom, d, d);
    }
}
pub(super) unsafe fn text(dc: HDC, words: &str, mut r: RECT, c: Rgb, flags: DRAW_TEXT_FORMAT) {
    // Resetting a visible combo briefly paints a selection with no text.
    // Never pass an empty slice's dangling address to the GDI formatter.
    if words.is_empty() {
        return;
    }
    let mut data: Vec<u16> = words.encode_utf16().chain(Some(0)).collect();
    let count = data.len() - 1;
    SetTextColor(dc, colour(c));
    SetBkMode(dc, TRANSPARENT);
    DrawTextW(
        dc,
        &mut data[..count],
        &mut r,
        DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | flags,
    );
}
pub(super) unsafe fn font(dc: HDC, h: HWND) {
    let f = SendMessageW(h, WM_GETFONT, None, None);
    if f.0 != 0 {
        SelectObject(dc, HGDIOBJ(f.0 as *mut _));
    }
}
unsafe fn with_font(dc: HDC, h: HWND, family: &str, size: i32, weight: i32, draw: impl FnOnce()) {
    let f = CreateFontW(
        -px(h, size),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        0,
        &HSTRING::from(family),
    );
    if f.is_invalid() {
        draw();
        return;
    }
    let old = SelectObject(dc, f.into());
    draw();
    SelectObject(dc, old);
    let _ = DeleteObject(f.into());
}
pub(super) unsafe fn icon(dc: HDC, h: HWND, shape: &str, r: RECT, c: Rgb, size: i32) {
    with_font(dc, h, type_ramp::ICON_FAMILIES[1], size, 400, || {
        text(dc, shape, r, c, DT_CENTER | DT_NOPREFIX)
    })
}
unsafe fn bounds(h: HWND, id: i32) -> Option<RECT> {
    let c = GetDlgItem(Some(h), id).ok()?;
    if GetWindowLongW(c, GWL_STYLE) as u32 & WS_VISIBLE.0 == 0 {
        return None;
    }
    let mut at = POINT::default();
    let _ = ClientToScreen(h, &mut at);
    let mut r = RECT::default();
    GetWindowRect(c, &mut r).ok()?;
    Some(rect(
        r.left - at.x,
        r.top - at.y,
        r.right - at.x,
        r.bottom - at.y,
    ))
}

pub(super) unsafe fn background(h: HWND, dc: HDC, p: FluentPalette) {
    let saved = SaveDC(dc);
    let mut r = RECT::default();
    let _ = GetClientRect(h, &mut r);
    fill(dc, r, p.overlay);
    if let Some(c) = bounds(h, 2) {
        let y = c.top - px(h, 16);
        fill(dc, rect(0, y, r.right, r.bottom), p.base);
        fill(dc, rect(0, y, r.right, y + 1), p.divider.over(p.base));
    }
    // The two options apply to Save to and Watch folder. Keep Fit separate.
    if let Some(c) = bounds(h, 115) {
        let y = bounds(h, 118).map_or(c.bottom + px(h, 6), |fit| (c.bottom + fit.top) / 2);
        fill(
            dc,
            rect(c.left, y, r.right - c.left, y + 1),
            p.divider.over(p.overlay),
        );
    }
    for &id in EDITS.iter().chain(LISTS) {
        if id == 403 {
            continue;
        } // message body sits directly on the overlay
        let Some(b) = bounds(h, id) else { continue };
        let list = LISTS.contains(&id);
        let r = if list {
            inset(b, -px(h, 2), -px(h, 2))
        } else {
            inset(b, -px(h, 9), -px(h, 7))
        };
        let active = GetDlgItem(Some(h), id).is_ok_and(|c| GetFocus() == c);
        let bg = field(p);
        let edge = if p.high_contrast {
            p.text
        } else {
            p.field_stroke.over(bg)
        };
        rounded(dc, r, px(h, 4), bg, edge);
        if list && active && SendMessageW(h, WM_QUERYUISTATE, None, None).0 & 1 == 0 {
            focus(dc, inset(r, -px(h, 2), -px(h, 2)), p, h)
        }
        if !list && !matches!(id, 204 | 302 | 612) {
            let stroke = if active { p.accent } else { secondary(p) };
            let n = if active { px(h, 2) } else { 1 };
            let x = px(h, 3);
            fill(
                dc,
                rect(r.left + x, r.bottom - n, r.right - x, r.bottom),
                stroke,
            );
        }
    }
    let _ = RestoreDC(dc, saved);
}

unsafe fn choice(h: HWND, combo: bool, index: u32) -> String {
    if index == u32::MAX {
        return String::new();
    }
    let (size, read) = if combo {
        (CB_GETLBTEXTLEN, CB_GETLBTEXT)
    } else {
        (LB_GETTEXTLEN, LB_GETTEXT)
    };
    let index = Some(WPARAM(index as usize));
    let n = SendMessageW(h, size, index, None).0;
    if !(0..=65535).contains(&n) {
        return String::new();
    }
    let mut chars = vec![0u16; n as usize + 1];
    // Native HASSTRINGS controls, on the owning thread. No message pump
    // runs between reading the length and copying that same string.
    let got = SendMessageW(h, read, index, Some(LPARAM(chars.as_mut_ptr() as isize))).0;
    String::from_utf16_lossy(&chars[..got.clamp(0, n) as usize])
}
// Keep the prose in the control font, with only the extension in the
// same display face used by the inspector and the wheel.
unsafe fn step_label(h: HWND, dc: HDC, words: &str, r: RECT, ink: Rgb) {
    if let Some((_, code)) = words.rsplit_once(' ').filter(|(_, t)| {
        !t.is_empty()
            && t.len() <= 12
            && t.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    }) {
        let prefix = &words[..words.len() - code.len()];
        let mut size = windows::Win32::Foundation::SIZE::default();
        let data = prefix.encode_utf16().collect::<Vec<_>>();
        if !data.is_empty()
            && GetTextExtentPoint32W(dc, &data, &mut size).as_bool()
            && size.cx + px(h, 64) < r.right - r.left
        {
            text(dc, prefix, r, ink, DT_NOPREFIX);
            with_font(dc, h, type_ramp::HEADING_FAMILY, 14, 600, || {
                text(
                    dc,
                    code,
                    RECT {
                        left: r.left + size.cx,
                        ..r
                    },
                    ink,
                    DT_NOPREFIX,
                )
            });
            return;
        }
    }
    text(dc, words, r, ink, DT_NOPREFIX);
}

// The list keeps the full, searchable filename. A trailing separator
// identifies directories to both Windows accessibility and our renderer.
unsafe fn picker_row(
    d: &DRAWITEMSTRUCT,
    p: FluentPalette,
    h: HWND,
    words: &str,
    mut r: RECT,
    ink: Rgb,
    selected: bool,
) {
    let dc = d.hDC;
    let folder = words.ends_with('\\');
    let place = d.CtlID == 505;
    let tint = if selected || p.high_contrast {
        ink
    } else if place || folder {
        p.accent_text
    } else {
        secondary(p)
    };
    let shape = if place {
        char::from_u32(d.itemData as u32).unwrap_or('\u{e838}')
    } else if folder {
        crate::theme::fluent::glyph::SHOW_IN_FOLDER
    } else {
        char::from_u32(d.itemData as u32)
            .filter(|c| *c != '\0')
            .unwrap_or(crate::theme::fluent::glyph::PAGE)
    };
    let glyph = RECT {
        right: r.left + px(h, 18),
        ..r
    };
    icon(dc, h, &shape.to_string(), glyph, tint, 15);
    r.left = glyph.right + px(h, 9);
    if !place && !folder {
        if let Some(ext) = std::path::Path::new(words)
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| {
                !s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_alphanumeric())
            })
        {
            let code = RECT {
                left: r.right - px(h, 72),
                ..r
            };
            with_font(dc, h, type_ramp::HEADING_FAMILY, 13, 600, || {
                text(
                    dc,
                    &ext.to_ascii_uppercase(),
                    code,
                    tint,
                    DT_RIGHT | DT_NOPREFIX,
                );
            });
            r.right = code.left - px(h, 8);
        }
    }
    text(
        dc,
        if folder && !place {
            words.trim_end_matches('\\')
        } else {
            words
        },
        r,
        ink,
        DT_NOPREFIX,
    );
    if d.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0 != 0 && GetFocus() == h {
        focus(dc, inset(d.rcItem, px(h, 2), px(h, 1)), p, h);
    }
}

pub(super) unsafe fn row(d: &DRAWITEMSTRUCT, p: FluentPalette) {
    let combo = COMBOS.contains(&(d.CtlID as i32));
    let h = HWND(d.hwndItem.0);
    let selected = d.itemState.0 & ODS_SELECTED.0 != 0;
    let closed = combo && d.itemState.0 & ODS_COMBOBOXEDIT.0 != 0;
    let dc = d.hDC;
    let save = SaveDC(dc);
    let r = d.rcItem;
    let bg = if combo { p.overlay } else { field(p) };
    fill(dc, r, bg);
    let mut ink = p.text;
    if selected && !closed {
        let hi = if p.high_contrast {
            p.accent
        } else {
            p.selection.over(bg)
        };
        ink = if p.high_contrast {
            p.on_accent
        } else {
            p.on_selection
        };
        let line = inset(r, px(h, 2), px(h, 1));
        rounded(dc, line, px(h, 4), hi, hi);
        let cy = (r.top + r.bottom) / 2;
        let stripe = rect(
            line.left,
            cy - px(h, 8),
            line.left + px(h, 3),
            cy + px(h, 8),
        );
        let c = if p.high_contrast { ink } else { p.accent };
        rounded(dc, stripe, px(h, 2), c, c);
    }
    if d.itemState.0 & ODS_DISABLED.0 != 0 {
        ink = p.text_disabled;
    }
    font(dc, h);
    let words = choice(h, combo, d.itemID);
    let at = inset(r, px(h, 12), 0);
    if matches!(d.CtlID, 505..=507) && d.itemID != u32::MAX {
        picker_row(d, p, h, &words, at, ink, selected);
    } else if matches!(d.CtlID, 104 | 106) {
        step_label(h, dc, &words, at, ink)
    } else {
        text(dc, &words, at, ink, DT_NOPREFIX);
    }
    let _ = RestoreDC(dc, save);
}

pub(super) unsafe fn control(h: HWND, dc: HDC, id: usize, p: FluentPalette) {
    let mut r = RECT::default();
    let _ = GetClientRect(h, &mut r);
    let mut pt = POINT::default();
    let enabled = IsWindowEnabled(h).as_bool();
    let hot = enabled
        && GetCursorPos(&mut pt).is_ok()
        && ScreenToClient(h, &mut pt).as_bool()
        && pt.x >= 0
        && pt.y >= 0
        && pt.x < r.right
        && pt.y < r.bottom;
    let combo = COMBOS.contains(&(id as i32));
    let pressed = if combo {
        SendMessageW(h, CB_GETDROPPEDSTATE, None, None).0 != 0
    } else {
        !matches!(id, 203 | 401) && SendMessageW(h, BM_GETSTATE, None, None).0 & 4 != 0
    };
    let confirm = id == 1 && GetParent(h).is_ok_and(footer_action);
    let base = if footer(id) || confirm {
        p.base
    } else {
        p.overlay
    };
    let normal = if !enabled {
        p.text_disabled
    } else {
        p.control_text
    };
    let bg = if pressed {
        p.control_pressed
    } else if hot {
        p.control_hover
    } else {
        p.control
    };
    let bg = bg.over(base);
    let edge = if p.high_contrast {
        p.text
    } else if hot {
        p.control_hover_stroke.over(bg)
    } else {
        p.control_stroke.over(bg)
    };
    let cy = r.bottom / 2;
    let mut name = [0u16; 256];
    let n = GetWindowTextW(h, &mut name) as usize;
    let words = String::from_utf16_lossy(&name[..n]);
    let cues = if SendMessageW(h, WM_QUERYUISTATE, None, None).0 & 2 != 0 {
        DT_HIDEPREFIX
    } else {
        DT_LEFT
    };
    font(dc, h);
    fill(dc, r, base);
    match id {
        401 => {
            with_font(dc, h, type_ramp::HEADING_FAMILY, 22, 600, || {
                text(dc, &words, r, p.text, DT_NOPREFIX)
            });
        }
        402 => {
            if hot {
                rounded(dc, r, px(h, 4), p.close_hover, p.close_hover);
            }
            icon(
                dc,
                h,
                "\u{e8bb}",
                r,
                if hot {
                    p.on_close_hover
                } else {
                    p.text_secondary
                },
                12,
            );
        }
        _ if CHECKS.contains(&(id as i32)) => {
            let checked = SendMessageW(h, BM_GETCHECK, None, None).0 == 1;
            let width = px(h, 18);
            let b = rect(
                px(h, 3),
                cy - width / 2,
                px(h, 3) + width,
                cy - width / 2 + width,
            );
            let accent = if !enabled {
                p.text_disabled
            } else if hot {
                p.accent_hover
            } else {
                p.accent
            };
            if checked {
                rounded(dc, b, px(h, 4), accent, accent);
                icon(dc, h, "\u{e73e}", b, p.on_accent, 13);
            } else {
                let line = if p.high_contrast {
                    p.text
                } else if hot {
                    p.accent_text
                } else {
                    p.strong_stroke.over(base)
                };
                rounded(dc, b, px(h, 4), bg, line);
            }
            text(
                dc,
                &words,
                rect(b.right + px(h, 8), 0, r.right, r.bottom),
                normal,
                cues,
            );
        }
        _ if combo => {
            rounded(dc, r, px(h, 4), bg, if pressed { p.accent } else { edge });
            let i = SendMessageW(h, CB_GETCURSEL, None, None).0 as u32;
            let words = choice(h, true, i);
            let label = rect(px(h, 12), 0, r.right - px(h, 34), r.bottom);
            if id == 106 {
                step_label(h, dc, &words, label, normal)
            } else {
                text(dc, &words, label, normal, DT_NOPREFIX);
            }
            let x = rect(r.right - px(h, 32), 0, r.right, r.bottom);
            icon(
                dc,
                h,
                if pressed { "\u{e70e}" } else { "\u{e70d}" },
                x,
                if enabled { secondary(p) } else { normal },
                11,
            );
        }
        203 => {
            let mut knob = RECT::default();
            SendMessageW(
                h,
                TBM_GETTHUMBRECT,
                None,
                Some(LPARAM((&mut knob as *mut RECT) as isize)),
            );
            let x = (knob.left + knob.right) / 2;
            let c = if enabled { p.accent } else { p.text_disabled };
            let rail = p.strong_stroke.over(base);
            let track = inset(rect(0, cy - px(h, 2), r.right, cy + px(h, 2)), px(h, 8), 0);
            rounded(dc, track, px(h, 2), rail, rail);
            if x > track.left {
                rounded(dc, RECT { right: x, ..track }, px(h, 2), c, c);
            }
            let rad = px(h, 10);
            let grip = rect(x - rad, cy - rad, x + rad, cy + rad);
            rounded(dc, grip, rad, p.overlay, rail);
            let n = px(h, if hot { 3 } else { 4 });
            rounded(dc, inset(grip, n, n), rad - n, c, c);
        }
        _ => {
            // Confirmation prompts put keyboard focus on the safe choice.
            // Keep a single dismiss button neutral, as on Help.
            let notice = GetParent(h)
                .ok()
                .filter(|parent| GetDlgItem(Some(*parent), 403).is_ok());
            let primary = enabled
                && match notice {
                    Some(parent) => {
                        id == 2
                            && GetDlgItem(Some(parent), 1)
                                .is_ok_and(|a| IsWindowEnabled(a).as_bool())
                    }
                    None => id == 1,
                };
            let (bg, border, ink) = if primary {
                let c = if pressed || hot {
                    p.accent_hover
                } else {
                    p.accent
                };
                (c, c, p.on_accent)
            } else {
                (bg, edge, normal)
            };
            rounded(dc, r, px(h, 4), bg, border);
            if matches!(id, 502 | 503) {
                icon(
                    dc,
                    h,
                    if id == 502 { "\u{e72b}" } else { "\u{e74a}" },
                    r,
                    ink,
                    15,
                );
            } else {
                text(dc, &words, r, ink, DT_CENTER | cues);
            }
        }
    }
    // Respect Windows' keyboard cue state. Mouse clicks should leave
    // only the hover/pressed colours, never a stranded keyboard outline.
    if GetFocus() == h && SendMessageW(h, WM_QUERYUISTATE, None, None).0 & 1 == 0 {
        focus(dc, r, p, h);
    }
}

pub(super) unsafe fn scrollbar(h: HWND, print: Option<HDC>, id: usize, p: FluentPalette) {
    let mut wnd = RECT::default();
    if GetWindowRect(h, &mut wnd).is_err() {
        return;
    }
    let mut bar = SCROLLBARINFO {
        cbSize: size_of::<SCROLLBARINFO>() as u32,
        ..Default::default()
    };
    let has_bar = GetWindowLongW(h, GWL_STYLE) as u32 & WS_VSCROLL.0 != 0
        && GetScrollBarInfo(h, OBJID_VSCROLL, &mut bar).is_ok();
    if !has_bar && id != 0 {
        return;
    }
    let dc = print.unwrap_or_else(|| GetWindowDC(Some(h)));
    if dc.is_invalid() {
        return;
    }
    let save = SaveDC(dc);
    let bg = if id == 0 || id == 403 {
        p.overlay
    } else {
        field(p)
    };
    if id == 0 {
        let w = wnd.right - wnd.left;
        let b = wnd.bottom - wnd.top;
        let c = p.overlay_stroke.over(bg);
        for edge in [
            rect(0, 0, w, 1),
            rect(0, 0, 1, b),
            rect(0, b - 1, w, b),
            rect(w - 1, 0, w, b),
        ] {
            fill(dc, edge, c);
        }
    }
    if has_bar {
        let r = bar.rcScrollBar;
        let track = rect(
            r.left - wnd.left,
            r.top - wnd.top,
            r.right - wnd.left,
            r.bottom - wnd.top,
        );
        let x = (track.right + track.left) / 2;
        fill(dc, track, bg);
        let mut info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE,
            ..Default::default()
        };
        if GetScrollInfo(h, SB_VERT, &mut info).is_ok()
            && info.nMax - info.nMin < info.nPage.max(1) as i32
        {
            let _ = RestoreDC(dc, save);
            if print.is_none() {
                ReleaseDC(Some(h), dc);
            }
            return;
        }
        let c = secondary(p);
        let half = px(h, 2);
        if bar.xyThumbBottom > bar.xyThumbTop {
            rounded(
                dc,
                rect(
                    x - half,
                    track.top + bar.xyThumbTop,
                    x + half,
                    track.top + bar.xyThumbBottom,
                ),
                half,
                c,
                c,
            );
        }
        icon(
            dc,
            h,
            "\u{e70e}",
            RECT {
                bottom: track.top + bar.dxyLineButton,
                ..track
            },
            c,
            9,
        );
        icon(
            dc,
            h,
            "\u{e70d}",
            RECT {
                top: track.bottom - bar.dxyLineButton,
                ..track
            },
            c,
            9,
        );
    }
    let _ = RestoreDC(dc, save);
    if print.is_none() {
        ReleaseDC(Some(h), dc);
    }
}
