//! A single snapshot per operation. Workers never touch the dialog, and
//! fast encoders can't flood the UI queue with frame-by-frame updates.
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub(super) struct Meter(Arc<Mutex<Option<Reading>>>);

struct Reading {
    file: std::ffi::OsString,
    done: usize,
    total: usize,
    percent: usize,
    action: &'static str,
}

impl Meter {
    pub fn report(&self, path: &Path, done: usize, total: usize, fraction: f32) {
        if total == 0 {
            return;
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let file = path.file_name().unwrap_or(path.as_os_str());
        let fraction = if fraction.is_finite() {
            fraction.clamp(0., 1.)
        } else {
            0.
        };
        let percent = (((done as f64 + fraction as f64) * 100.0 / total as f64) as usize)
            .min(if done < total { 99 } else { 100 });
        if let Some(last) = state
            .as_mut()
            .filter(|r| r.total == total && r.done == done && r.file == file)
        {
            last.percent = last.percent.max(percent);
        } else {
            *state = Some(Reading {
                file: file.to_owned(),
                done,
                total,
                percent,
                action: "processed",
            });
        }
    }
    pub fn fit(&self, path: &Path, saved: usize, total: usize, fraction: f32) {
        if total == 0 {
            return;
        }
        let fraction = if fraction.is_finite() {
            fraction.clamp(0., 1.)
        } else {
            0.
        };
        let percent = ((fraction * 100.) as usize).min(if saved < total { 99 } else { 100 });
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Reading {
            file: path.file_name().unwrap_or(path.as_os_str()).to_owned(),
            done: saved,
            total,
            percent,
            action: if saved == 0 && fraction < 0.9 {
                "preparing"
            } else {
                "saved"
            },
        });
    }
    pub fn line(&self) -> Option<String> {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let r = state.as_ref()?;
        if r.action == "preparing" {
            return Some(format!(
                "{}%   ·   Preparing {} {}   ·   {}",
                r.percent,
                r.total,
                if r.total == 1 { "file" } else { "files" },
                r.file.to_string_lossy()
            ));
        }
        Some(format!(
            "{}%   ·   {} of {} {}   ·   {}",
            r.percent,
            r.done,
            r.total,
            r.action,
            r.file.to_string_lossy()
        ))
    }
    pub fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measured_progress_keeps_a_filename_without_its_private_path() {
        let meter = Meter::default();
        let path = Path::new("private/photo.png");
        assert!(meter.line().is_none());
        meter.report(path, 1, 4, 0.5);
        meter.report(path, 1, 4, 0.1);
        assert_eq!(
            meter.line().unwrap(),
            "37%   ·   1 of 4 processed   ·   photo.png"
        );
        meter.report(path, 3, 4, 1.);
        assert!(meter.line().unwrap().starts_with("99%"));
        meter.report(path, 4, 4, 0.);
        assert!(meter.line().unwrap().starts_with("100%"));
        meter.fit(path, 0, 4, 0.75);
        assert_eq!(
            meter.line().unwrap(),
            "75%   ·   Preparing 4 files   ·   photo.png"
        );
        meter.fit(path, 1, 4, 0.925);
        assert!(meter.line().unwrap().contains("1 of 4 saved"));
        meter.clear();
        assert!(meter.line().is_none());
    }
}
