//! Text-only prompts can use the dialog controls even without a graphics
//! device. Keep the last-resort Windows dialogs if the resource fails too.
use super::*;
use crate::model::{Prompt, PromptButton};

pub(super) struct Notice<'a> {
    pub text: &'a str,
    pub action: Option<&'a str>,
    pub dismiss: &'a str,
}

impl<'a> Notice<'a> {
    pub fn confirmation(text: &'a str) -> Self {
        Self {
            text,
            action: Some("OK"),
            dismiss: "Cancel",
        }
    }
    pub fn message(text: &'a str) -> Self {
        Self {
            text,
            action: None,
            dismiss: "OK",
        }
    }
    fn show(&self, owner: Option<HWND>) -> Option<bool> {
        let _modal = system::Modal::open();
        // Both the labels and the notice live through the modal call.
        let answer = unsafe {
            skin::scale::show(
                Some(GetModuleHandleW(None).ok()?.into()),
                PCWSTR(313usize as *const u16),
                owner,
                Some(dialog),
                LPARAM(std::ptr::from_ref(self) as isize),
            )
        };
        match answer {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }
}

pub(super) fn proceed(owner: HWND, text: &str, action: &str, dismiss: &str) -> bool {
    Notice {
        text,
        action: Some(action),
        dismiss,
    }
    .show(Some(owner))
        == Some(true)
}

pub(super) fn confirm(owner: HWND, text: &str) -> bool {
    Notice::confirmation(text)
        .show(Some(owner))
        .unwrap_or(false)
}

/// Before the main window exists, read just the saved choice without
/// starting a settings writer or relying on the renderer being available.
pub(in crate::win) fn startup(text: &str) -> bool {
    let choice = crate::settings::default_path()
        .map(|p| Settings::load(&p).0.theme)
        .unwrap_or_default();
    let _scope = skin::Scope::enter(crate::theme::fluent::palette(
        system::high_contrast(),
        choice,
        system::system_light(),
    ));
    Notice::message(text).show(None).is_some()
}

pub(in crate::win) fn ask(
    owner: HWND,
    prompt: &Prompt,
    palette: crate::theme::fluent::FluentPalette,
) -> Option<PromptButton> {
    if prompt.buttons.len() != 2 || prompt.accent().is_none() {
        return None;
    }
    let action = prompt
        .buttons
        .iter()
        .copied()
        .find(|b| *b != PromptButton::Cancel)?;
    let text = match prompt.dialog_text() {
        Some(body) => format!("{}\r\n\r\n{body}", prompt.dialog_title()),
        None => prompt.dialog_title().to_owned(),
    };
    let _scope = skin::Scope::enter(palette);
    let notice = Notice {
        text: &text,
        action: Some(prompt.label(action)),
        dismiss: prompt.label(PromptButton::Cancel),
    };
    Some(if notice.show(Some(owner))? {
        action
    } else {
        PromptButton::Cancel
    })
}

pub(super) unsafe extern "system" fn dialog(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(v) = skin::message(h, m, w, l) {
        return v;
    }
    match m {
        WM_INITDIALOG => {
            let notice = &*(l.0 as *const Notice<'_>);
            set(h, 403, notice.text);
            set(h, 2, notice.dismiss);
            if let Some(label) = notice.action {
                set(h, 1, label);
            } else {
                enable(h, 1, false);
                show(h, 1, false);
            }
            skin::init(h);
            // Keep the visually last button safe on Enter. Returning FALSE
            // tells the dialog manager to keep the focus we assigned.
            if let Ok(cancel) = GetDlgItem(Some(h), 2) {
                SendMessageW(
                    h,
                    WM_NEXTDLGCTL,
                    Some(WPARAM(cancel.0 as usize)),
                    Some(LPARAM(1)),
                );
                return 0;
            }
        }
        WM_COMMAND if matches!(w.0 & 0xffff, 1 | 2) => {
            let _ = EndDialog(h, (w.0 & 0xffff) as isize);
        }
        WM_CLOSE => {
            let _ = EndDialog(h, 2);
        }
        _ => return 0,
    }
    1
}
