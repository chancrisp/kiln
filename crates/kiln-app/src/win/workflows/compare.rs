//! One shared, keyboard-operable divider over the real before/after images.
use super::super::thumbs;
use super::*;
use crate::previews::{Ask, Pixels};
use kiln_core::{
    workflow::{preview, Preview},
    Kind, Options,
};
use windows::Win32::{
    Graphics::Gdi::*,
    System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
    UI::Controls::{DRAWITEMSTRUCT, TBM_SETPOS, TBM_SETRANGE},
};
const TBM_GETPOS: u32 = WM_USER;
use std::path::Path;
pub(super) struct View {
    sample: Preview,
    images: Option<(Pixels, Pixels)>,
    play: bool,
}
pub(super) fn make(
    kiln: &Kiln,
    flow: &Workflow,
    input: &Path,
    opts: &Options,
    cancel: &CancelToken,
) -> Result<View, String> {
    let sample = preview(kiln, flow, input, opts, cancel).map_err(|e| e.to_string())?;
    let play = sample.video
        && kiln
            .registry()
            .format_of(&sample.after)
            .is_some_and(|f| f.kind == Kind::Video);
    let images = if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok() {
        let ask = Ask {
            side: 1280,
            square: false,
        };
        let a = thumbs::fetch(&sample.before, ask, false);
        let b = thumbs::fetch(&sample.after, ask, false);
        unsafe { CoUninitialize() };
        a.zip(b)
    } else {
        None
    };
    Ok(View {
        sample,
        images,
        play,
    })
}
struct Loading {
    cancel: CancelToken,
    worker: std::thread::JoinHandle<Result<View, String>>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(task) = &self.loading {
            task.cancel.cancel();
        }
    }
}

pub(super) struct Browser {
    kiln: Arc<Kiln>,
    flow: Workflow,
    inputs: Vec<PathBuf>,
    opts: Options,
    index: usize,
    position: isize,
    loading: Option<Loading>,
    view: Option<View>,
}
const TIMER: usize = 58;

impl Browser {
    pub(super) fn new(
        kiln: Arc<Kiln>,
        flow: Workflow,
        inputs: Vec<PathBuf>,
        opts: Options,
    ) -> Self {
        Self {
            kiln,
            flow,
            inputs,
            opts,
            index: 0,
            position: 50,
            loading: None,
            view: None,
        }
    }
    pub(super) fn show(self, owner: HWND) -> Result<(), String> {
        let state = RefCell::new(self);
        let result = unsafe {
            skin::scale::show(
                GetModuleHandleW(None).ok().map(Into::into),
                PCWSTR(311usize as *const u16),
                Some(owner),
                Some(dialog),
                LPARAM(std::ptr::from_ref(&state) as isize),
            )
        };
        if result < 0 {
            return Err("Couldn't open the preview.".into());
        }
        Ok(())
    }
    fn navigation(&self, h: HWND) {
        let many = self.inputs.len() > 1;
        show(h, 207, many);
        show(h, 208, many);
        if many {
            let previous = self.index > 0;
            let next = self.index + 1 < self.inputs.len();
            if previous {
                enable(h, 207, true);
            }
            if next {
                enable(h, 208, true);
            }
            if !previous {
                transfer_focus(h, 207, 208);
                enable(h, 207, false);
            }
            if !next {
                transfer_focus(h, 208, 207);
                enable(h, 208, false);
            }
        }
    }
    fn load(&mut self, h: HWND, index: usize) {
        let Some(path) = self.inputs.get(index).cloned() else {
            return;
        };
        if self.view.take().is_some() {
            self.position = msg(h, 203, TBM_GETPOS, 0, 0).clamp(0, 100);
        }
        self.index = index;
        let heading = if self.inputs.len() > 1 {
            format!("Preview   {} of {}", index + 1, self.inputs.len())
        } else {
            "Preview".to_owned()
        };
        set(h, 401, &heading);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        set(h, 210, &name);
        unsafe {
            let _ = SetWindowTextW(h, &HSTRING::from(format!("Kiln - {heading} - {name}")));
        }
        set(h, 201, "Loading preview…");
        set(h, 204, "");
        for id in [205, 206, 209] {
            transfer_focus(h, id, 204);
            show(h, id, false);
        }
        transfer_focus(h, 203, 204);
        enable(h, 203, false);
        redraw(h);
        // Navigation stays available during a slow decode. The timer reaps
        // the cancelled worker before starting only the latest requested file.
        if let Some(task) = &self.loading {
            task.cancel.cancel();
            self.navigation(h);
            return;
        }
        let kiln = self.kiln.clone();
        let flow = self.flow.clone();
        let opts = self.opts.clone();
        let cancel = CancelToken::new();
        let token = cancel.clone();
        match kiln_core::spawn_worker("Kiln preview", move || {
            make(&kiln, &flow, &path, &opts, &token)
        }) {
            Ok(worker) => {
                self.loading = Some(Loading { cancel, worker });
                if unsafe { SetTimer(Some(h), TIMER, 100, None) } == 0 {
                    if let Some(task) = self.loading.take() {
                        task.cancel.cancel();
                    }
                    self.failed(h, "Couldn't start the preview timer.");
                }
            }
            Err(e) => self.failed(h, &e.to_string()),
        }
        self.navigation(h);
    }
    fn failed(&self, h: HWND, reason: &str) {
        set(h, 201, "Couldn't preview this file.");
        set(h, 204, reason);
        show(h, 209, true);
    }
    fn poll(&mut self, h: HWND) {
        if !self
            .loading
            .as_ref()
            .is_some_and(|task| task.worker.is_finished())
        {
            return;
        }
        let _ = unsafe { KillTimer(Some(h), TIMER) };
        let Some(task) = self.loading.take() else {
            return;
        };
        if task.cancel.is_cancelled() {
            let _ = task.worker.join();
            self.load(h, self.index);
            return;
        }
        match task
            .worker
            .join()
            .unwrap_or_else(|_| Err("The preview stopped unexpectedly.".into()))
        {
            Ok(view) => {
                view.init(h);
                msg(h, 203, TBM_SETPOS, 1, self.position);
                self.view = Some(view);
            }
            Err(reason) => self.failed(h, &reason),
        }
        self.navigation(h);
        redraw(h);
    }
}

fn redraw(h: HWND) {
    unsafe {
        if let Ok(c) = GetDlgItem(Some(h), 202) {
            let _ = InvalidateRect(Some(c), None, false);
        }
    }
}

impl View {
    fn init(&self, h: HWND) {
        let s = &self.sample;
        let amount = |n| kiln_core::about(n);
        let delta = if s.output_bytes <= s.original_bytes {
            format!("{} smaller", amount(s.original_bytes - s.output_bytes))
        } else {
            format!("{} larger", amount(s.output_bytes - s.original_bytes))
        };
        set(
            h,
            201,
            &format!(
                "{} → {}{}   ·   {delta}",
                amount(s.original_bytes),
                if s.estimated { "about " } else { "" },
                amount(s.output_bytes)
            ),
        );
        let mut lines = s.warnings.clone();
        if s.estimated {
            lines.insert(
                0,
                "Estimated from a short video sample. The full file can differ.".into(),
            );
        }
        if self.images.is_none() {
            lines.push("Windows couldn't show a picture for both files.".into())
        }
        set(h, 204, &lines.join("\r\n"));
        show(h, 205, self.play);
        show(h, 206, self.play);
        enable(h, 203, self.images.is_some());
        msg(h, 203, TBM_SETRANGE, 1, 100 << 16);
        msg(h, 203, TBM_SETPOS, 1, 50);
    }
    fn paint(&self, h: HWND, d: &DRAWITEMSTRUCT) {
        let w = d.rcItem.right;
        let height = d.rcItem.bottom;
        let pos = msg(h, 203, TBM_GETPOS, 0, 0).clamp(0, 100) as i32;
        let split = w * pos / 100;
        unsafe {
            FillRect(d.hDC, &d.rcItem, skin::panel(d.hDC));
            let Some((a, b)) = &self.images else { return };
            for (image, left, right) in [(a, 0, split), (b, split, w)] {
                if right <= left || image.width == 0 || image.height == 0 {
                    continue;
                }
                let scale =
                    (w as f64 / image.width as f64).min(height as f64 / image.height as f64);
                let width = (image.width as f64 * scale) as i32;
                let tall = (image.height as f64 * scale) as i32;
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: image.width as i32,
                        biHeight: -(image.height as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let save = SaveDC(d.hDC);
                if save == 0 {
                    continue;
                }
                let _ = IntersectClipRect(d.hDC, left, 0, right, height);
                SetStretchBltMode(d.hDC, HALFTONE);
                StretchDIBits(
                    d.hDC,
                    (w - width) / 2,
                    (height - tall) / 2,
                    width,
                    tall,
                    0,
                    0,
                    image.width as i32,
                    image.height as i32,
                    Some(image.bgra.as_ptr().cast()),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                let _ = RestoreDC(d.hDC, save);
            }
            if (1..w).contains(&split) {
                let mut line = d.rcItem;
                line.left = split - 1;
                line.right = split + 1;
                FillRect(d.hDC, &line, skin::divider(d.hDC));
            }
        }
    }
}
pub(super) unsafe extern "system" fn dialog(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(v) = skin::message(h, m, w, l) {
        return v;
    }
    if m == WM_INITDIALOG {
        skin::init(h);
        SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Browser>;
    let Some(cell) = ptr.as_ref() else { return 0 };
    let Ok(mut browser) = cell.try_borrow_mut() else {
        return 0;
    };
    match m {
        WM_INITDIALOG => browser.load(h, 0),
        WM_TIMER if w.0 == TIMER => browser.poll(h),
        WM_CLOSE => {
            let _ = EndDialog(h, 0);
        }
        WM_COMMAND => match w.0 & 0xffff {
            1 | 2 => {
                let _ = EndDialog(h, 0);
            }
            id @ (205 | 206) => {
                let Some(view) = browser.view.as_ref().filter(|v| v.play) else {
                    return 0;
                };
                let path = if id == 205 {
                    &view.sample.before
                } else {
                    &view.sample.after
                };
                if !system::open_file(h, path) {
                    set(h, 204, "Couldn't open the video player.")
                }
            }
            id @ (207..=209) => {
                let i = browser.index;
                browser.load(
                    h,
                    match id {
                        207 => i.saturating_sub(1),
                        208 => i + 1,
                        _ => i,
                    },
                );
            }
            _ => return 0,
        },
        WM_HSCROLL => redraw(h),
        WM_DRAWITEM if w.0 == 202 => {
            if let Some(d) = (l.0 as *const DRAWITEMSTRUCT).as_ref() {
                if let Some(view) = &browser.view {
                    view.paint(h, d)
                } else {
                    FillRect(d.hDC, &d.rcItem, skin::panel(d.hDC));
                }
            }
        }
        _ => return 0,
    }
    1
}
