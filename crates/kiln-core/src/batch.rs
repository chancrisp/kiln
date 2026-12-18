//! A single measured byte ceiling for a set of results.
use crate::{
    job::{checked_input, out_dir_for, place, stem_of, WorkDir},
    CancelToken, Error, Kiln, Options, Progress, Result, Tool, ToolOptions,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn length(path: &Path) -> Result<u64> {
    fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| Error::io(path, e))
}

fn invalid(s: &str) -> Error {
    Error::ToolUnavailable(s.to_owned())
}

/// Preserve small files where possible. A square root gives large sources
/// more room without letting a single large input take nearly all of it.
fn allowance(size: u64, remaining: u64, count: usize, weight: f64, minimum: u64) -> Result<u64> {
    let free = remaining
        .checked_sub(count.saturating_sub(1) as u64)
        .filter(|&free| free >= minimum)
        .ok_or_else(|| invalid("The files need more room. Increase the total size."))?;
    let share = if count == 1 {
        free
    } else {
        (remaining as f64 * ((size as f64).sqrt() / weight)).round() as u64
    };
    Ok(share.max(minimum).min(size).min(free))
}

/// Prepare every result privately, checking the actual bytes before placing
/// the first. Originals which already fit are copied into the set unchanged.
pub fn fit(
    kiln: &Kiln,
    inputs: &[PathBuf],
    max: u64,
    opts: &Options,
    progress: &mut dyn FnMut(Progress),
    cancel: &CancelToken,
) -> Result<Vec<PathBuf>> {
    fit_reporting(
        kiln,
        inputs,
        max,
        opts,
        &mut |event| progress(Progress::Fraction(event.fraction)),
        cancel,
    )
}

/// A batch prepares all files privately before saving in selection order.
/// Only `output` events authorize a result. They are sent once, immediately
/// after placement, even if a later file fails or the user cancels.
pub struct FitEvent<'a> {
    pub input: &'a Path,
    pub saved: usize,
    pub fraction: f32,
    pub output: Option<&'a Path>,
}

/// Report preparation and delivery separately. Reserve the last tenth of
/// progress for saving. Only the last successful save can report 100%.
pub fn fit_reporting(
    kiln: &Kiln,
    inputs: &[PathBuf],
    max: u64,
    opts: &Options,
    progress: &mut dyn FnMut(FitEvent<'_>),
    cancel: &CancelToken,
) -> Result<Vec<PathBuf>> {
    if inputs.is_empty() || max == 0 {
        return Err(invalid("Choose files and a total size."));
    }
    let mut paths = vec![];
    let mut sizes = vec![];
    let mut dirs = vec![];
    for input in inputs {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let p = checked_input(input)?;
        if !kiln.tools_for(&[&p]).contains(&Tool::Smaller) {
            return Err(invalid("Choose files that support Make smaller."));
        }
        dirs.push(out_dir_for(&p, opts)?);
        let size = length(&p)?;
        if size == 0 {
            return Err(invalid("One of the files is empty."));
        }
        sizes.push(size);
        paths.push(p);
    }
    let work = WorkDir::for_options(opts)?;
    let mut minimum = 1;
    let mut weight = sizes.iter().map(|&n| (n as f64).sqrt()).sum::<f64>();
    let mut results = vec![None; paths.len()];
    let mut remaining = max;
    let mut order: Vec<_> = (0..paths.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(sizes[i]));
    let mut attempts = 0;
    let mut high_water = 0.0f32;
    while let Some(&i) = order.last() {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let cap = allowance(sizes[i], remaining, order.len(), weight, minimum)?;
        let p = &paths[i];
        let done = paths.len() - order.len();
        let mut preparing = |fraction| {
            progress(FitEvent {
                input: p,
                saved: 0,
                fraction: 0.9 * ((done as f32 + fraction) / paths.len() as f32),
                output: None,
            })
        };
        preparing(high_water);
        let dir = work.path().join(i.to_string());
        fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
        let out = if cap >= sizes[i] {
            let temp = dir.join(p.file_name().ok_or_else(|| invalid("Choose a file."))?);
            fs::copy(p, &temp).map_err(|e| Error::io(&temp, e))?;
            temp
        } else {
            let options = Options {
                out_dir: Some(dir),
                tool: ToolOptions {
                    max_bytes: Some(cap),
                    ..ToolOptions::default()
                },
                ..opts.clone()
            };
            match kiln.run_tool_with(
                Tool::Smaller,
                std::slice::from_ref(p),
                &options,
                &mut |event| {
                    if let Progress::Fraction(f) = event {
                        high_water = high_water.max(f.min(0.99));
                        preparing(high_water);
                    }
                },
                cancel,
            ) {
                Ok(mut out) if out.len() == 1 => out.pop().unwrap(),
                Err(Error::OutOfReach { smallest, .. }) if smallest > cap && attempts < 2 => {
                    minimum = smallest.min(sizes[i]);
                    attempts += 1;
                    continue;
                }
                Err(Error::NothingToDo(_)) if attempts < 2 => {
                    minimum = sizes[i];
                    attempts += 1;
                    continue;
                }
                Err(e) => return Err(e),
                _ => return Err(invalid("Expected one result per file.")),
            }
        };
        let actual = length(&out)?;
        if actual == 0 || actual > cap {
            return Err(invalid(
                "A result missed its size limit. Increase the total size.",
            ));
        }
        remaining -= actual;
        results[i] = Some(out);
        attempts = 0;
        minimum = 1;
        weight -= (sizes[i] as f64).sqrt();
        order.pop();
        high_water = 0.0;
        preparing(1.0);
    }
    let mut saved = Vec::with_capacity(paths.len());
    for (i, out) in results.into_iter().enumerate() {
        let report = |count, output| FitEvent {
            input: &paths[i],
            saved: count,
            fraction: if count == paths.len() {
                1.0
            } else {
                (0.9 + 0.1 * count as f32 / paths.len() as f32).min(0.999_999)
            },
            output,
        };
        progress(report(i, None));
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let out = out.ok_or_else(|| invalid("Missing a result."))?;
        let ext = out
            .extension()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("Missing a format."))?;
        let path = place(&out, &dirs[i], &stem_of(&paths[i]), ext)?;
        progress(report(i + 1, Some(&path)));
        saved.push(path);
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_single_budget_favours_smaller_files_without_discarding_large_ones() {
        assert_eq!(allowance(100, 2000, 2, 110., 1).unwrap(), 100);
        let first = allowance(400, 1200, 3, 140., 1).unwrap();
        let second = allowance(1600, 1200 - first, 2, 120., 1).unwrap();
        let last = allowance(6400, 1200 - first - second, 1, 80., 1).unwrap();
        assert!(first < second && second < last);
        assert_eq!(first + second + last, 1200);
        assert!(allowance(100, 29, 2, 30., 29).is_err());
    }
    #[test]
    fn cancellation_during_delivery_keeps_only_reported_files() {
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("out");
        fs::create_dir(&dest).unwrap();
        let opts = Options {
            out_dir: Some(dest.clone()),
            ..Default::default()
        };
        let inputs = ["one.jpg", "two.jpg"].map(|name| d.path().join(name));
        for input in &inputs {
            fs::write(input, include_bytes!("../../../tests/fixtures/sample.jpg")).unwrap();
        }
        let cancel = CancelToken::new();
        let mut delivered = vec![];
        let result = fit_reporting(
            &Kiln::new(),
            &inputs,
            10_000_000,
            &opts,
            &mut |event| {
                assert!(event.fraction < 1.);
                if let Some(output) = event.output {
                    delivered.push(output.to_owned());
                    cancel.cancel();
                }
            },
            &cancel,
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(delivered, [dest.join("one.jpg")]);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    }

    #[test]
    fn the_set_fits_or_no_file_is_published() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("out");
        fs::create_dir(&out).unwrap();
        let opts = Options {
            out_dir: Some(out.clone()),
            ..Options::default()
        };
        let inputs: Vec<_> = (1..=3)
            .map(|i| {
                let p = d.path().join(format!("photo{i}.jpg"));
                image::RgbImage::from_fn(i * 192, 192, |x, y| {
                    image::Rgb([(x * y) as u8, x as u8, y as u8])
                })
                .save(&p)
                .unwrap();
                p
            })
            .collect();
        let run = |max| {
            fit(
                &Kiln::new(),
                &inputs,
                max,
                &opts,
                &mut |_| {},
                &CancelToken::new(),
            )
        };
        let size = |paths: &[PathBuf]| paths.iter().map(|p| length(p).unwrap()).sum::<u64>();
        let original = size(&inputs);
        assert!(run(10).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        let mut order = Vec::new();
        let mut previous = 0.0;
        let mut reversed = inputs.clone();
        reversed.reverse();
        let files = fit_reporting(
            &Kiln::new(),
            &reversed,
            original * 3 / 4,
            &opts,
            &mut |event| {
                assert!((previous..=1.0).contains(&event.fraction));
                previous = event.fraction;
                if let Some(path) = event.output {
                    assert!(path.is_file());
                    assert_eq!(event.input, reversed[event.saved - 1]);
                } else if event.fraction < 0.9
                    && order.last().is_none_or(|last| last != event.input)
                {
                    order.push(event.input.to_owned())
                }
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(order, inputs);
        assert_eq!(previous, 1.0);
        assert_eq!(files.len(), 3);
        assert!(size(&files) <= original * 3 / 4);
        assert_eq!(size(&inputs), original);
    }
}
