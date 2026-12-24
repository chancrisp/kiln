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
    if cancel.is_cancelled() {
        return Err(kiln_core::Error::Cancelled.to_string());
    }
    let sample = preview(kiln, flow, input, opts, cancel).map_err(|e| e.to_string())?;
    if cancel.is_cancelled() {
        return Err(kiln_core::Error::Cancelled.to_string());
    }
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
        let a = (!cancel.is_cancelled())
            .then(|| thumbs::fetch(&sample.before, ask, false))
            .flatten();
        let b = (!cancel.is_cancelled())
            .then(|| thumbs::fetch(&sample.after, ask, false))
            .flatten();
        unsafe { CoUninitialize() };
        a.zip(b)
    } else {
        None
    };
    if cancel.is_cancelled() {
        return Err(kiln_core::Error::Cancelled.to_string());
    }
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

/// Drops retired previews off the UI thread so temporary-folder retries on
/// external player handles never stall dialog navigation or closing.
#[derive(Default)]
struct Cleaner {
    tx: Option<std::sync::mpsc::Sender<View>>,
    #[cfg(test)]
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Cleaner {
    fn retire(&mut self, mut view: View) {
        if let Some(tx) = &self.tx {
            match tx.send(view) {
                Ok(()) => return,
                Err(err) => {
                    view = err.0;
                    self.tx = None;
                }
            }
        }
        let (tx, rx) = std::sync::mpsc::channel::<View>();
        let spawn = std::thread::Builder::new()
            .name("Kiln preview cleanup".into())
            .spawn(move || while rx.recv().is_ok() {});
        if let Ok(handle) = spawn {
            #[cfg(test)]
            {
                self.worker = Some(handle);
            }
            #[cfg(not(test))]
            let _ = handle;
            if tx.send(view).is_ok() {
                self.tx = Some(tx);
            }
        }
    }

    #[cfg(test)]
    fn finish(mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(task) = self.loading.take() {
            task.cancel.cancel();
        }
        if let Some(view) = self.view.take() {
            self.cleaner.retire(view);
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
    cleaner: Cleaner,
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
            cleaner: Cleaner::default(),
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
        if let Some(previous) = self.view.take() {
            self.position = msg(h, 203, TBM_GETPOS, 0, 0).clamp(0, 100);
            self.cleaner.retire(previous);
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
            if let Ok(Ok(view)) = task.worker.join() {
                self.cleaner.retire(view);
            }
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
                if let Some(previous) = self.view.replace(view) {
                    self.cleaner.retire(previous);
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::windows::fs::OpenOptionsExt,
        time::{Duration, Instant},
    };

    fn photo_fixture(dir: &Path) -> (PathBuf, Options, Workflow) {
        let input = dir.join("photo.png");
        fs::write(
            &input,
            include_bytes!("../../../../../tests/fixtures/photo.png"),
        )
        .unwrap();
        let opts = Options {
            temp_root: Some(dir.join("tmp")),
            ..Options::default()
        };
        let flow = Workflow::new(
            "Photo".into(),
            vec![WorkflowStep::convert("jpg", &opts)],
            false,
        );
        (input, opts, flow)
    }

    #[test]
    fn retiring_a_locked_preview_does_not_block_the_caller() {
        let d = tempfile::tempdir().unwrap();
        let (input, opts, flow) = photo_fixture(d.path());
        let kiln = Kiln::new();
        let sample = preview(&kiln, &flow, &input, &opts, &CancelToken::new()).unwrap();
        let work_dir = sample.after.parent().unwrap().to_path_buf();
        // Hold the preview file without delete sharing, as an external player
        // does, so synchronous WorkDir cleanup would block through its retries.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&sample.after)
            .unwrap();
        let view = View {
            sample,
            images: None,
            play: false,
        };
        let mut cleaner = Cleaner::default();
        let start = Instant::now();
        cleaner.retire(view);
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(150),
            "retiring a locked preview blocked for {elapsed:?}"
        );
        drop(held);
        cleaner.finish();
        assert!(!work_dir.exists());
    }

    #[test]
    fn dropping_browser_with_a_locked_preview_returns_without_waiting() {
        let d = tempfile::tempdir().unwrap();
        let (input, opts, flow) = photo_fixture(d.path());
        let kiln = Arc::new(Kiln::new());
        let sample = preview(&kiln, &flow, &input, &opts, &CancelToken::new()).unwrap();
        let work_dir = sample.after.parent().unwrap().to_path_buf();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&sample.after)
            .unwrap();
        let mut browser = Browser::new(kiln, flow, vec![input], opts);
        browser.view = Some(View {
            sample,
            images: None,
            play: false,
        });
        let start = Instant::now();
        drop(browser);
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(150),
            "dropping a browser with a locked preview blocked for {elapsed:?}"
        );
        drop(held);
        let deadline = Instant::now() + Duration::from_secs(2);
        while work_dir.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!work_dir.exists());
    }

    #[test]
    fn cancelled_make_stops_without_creating_preview() {
        let d = tempfile::tempdir().unwrap();
        let (input, opts, flow) = photo_fixture(d.path());
        let scratch = opts.temp_root.clone().unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = match make(&Kiln::new(), &flow, &input, &opts, &cancel) {
            Ok(_) => panic!("expected cancelled preview to fail"),
            Err(err) => err,
        };
        assert!(err.contains("Cancelled"), "{err}");
        assert!(!scratch.exists());
    }
}
