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

/// Bound the number of encoding attempts per input while
/// letting earlier allowances absorb later minimum-size failures.
const MAX_FILE_RETRIES: usize = 3;
const MAX_DONOR_SHRINKS: usize = 3;
const MAX_RECLAIM_ROUNDS: usize = 4;

struct Prepared {
    path: PathBuf,
    bytes: u64,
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

struct Stage<'a> {
    kiln: &'a Kiln,
    opts: &'a Options,
    work: &'a Path,
    cancel: &'a CancelToken,
}

impl Stage<'_> {
    fn prepare(
        &self,
        slot: &str,
        path: &Path,
        size: u64,
        cap: u64,
        on_progress: &mut dyn FnMut(f32),
    ) -> Result<Prepared> {
        let dir = self.work.join(slot);
        fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
        let out = if cap >= size {
            let temp = dir.join(path.file_name().ok_or_else(|| invalid("Choose a file."))?);
            fs::copy(path, &temp).map_err(|e| Error::io(&temp, e))?;
            temp
        } else {
            let options = Options {
                out_dir: Some(dir),
                tool: ToolOptions {
                    max_bytes: Some(cap),
                    ..ToolOptions::default()
                },
                ..self.opts.clone()
            };
            match self.kiln.run_tool_with(
                Tool::Smaller,
                &[path.to_path_buf()],
                &options,
                &mut |event| {
                    if let Progress::Fraction(f) = event {
                        on_progress(f);
                    }
                },
                self.cancel,
            ) {
                Ok(mut out) if out.len() == 1 => out.pop().unwrap(),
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
        Ok(Prepared {
            path: out,
            bytes: actual,
        })
    }
}

struct Planner<'a> {
    paths: &'a [PathBuf],
    sizes: &'a [u64],
    weights: Vec<f64>,
    max: u64,
    floors: Vec<u64>,
    shrinks: Vec<usize>,
    results: Vec<Option<Prepared>>,
    remaining: u64,
    next_attempt: u64,
    prep_progress: f32,
}

impl<'a> Planner<'a> {
    fn new(paths: &'a [PathBuf], sizes: &'a [u64], max: u64) -> Self {
        let n = paths.len();
        Self {
            paths,
            sizes,
            weights: sizes.iter().map(|&s| (s as f64).sqrt()).collect(),
            max,
            floors: vec![1; n],
            shrinks: vec![0; n],
            results: (0..n).map(|_| None).collect(),
            remaining: max,
            next_attempt: 0,
            prep_progress: 0.0,
        }
    }

    fn report_prep(
        &mut self,
        progress: &mut dyn FnMut(FitEvent<'_>),
        input: &Path,
        candidate: f32,
    ) {
        if candidate.is_finite() {
            self.prep_progress = self.prep_progress.max(candidate.clamp(0.0, 0.9));
        }
        progress(FitEvent {
            input,
            saved: 0,
            fraction: self.prep_progress,
            output: None,
        });
    }

    /// Reclaim budget from earlier prepared files when a later file discovers a
    /// higher minimum (including original-copy fallback). Uses floor-aware
    /// water-filling so earlier files only shrink when above their updated share
    /// and never exceed bounded per-donor work.
    fn reclaim(
        &mut self,
        stage: &Stage<'_>,
        pending_floors: u64,
        pending_weight: f64,
        progress: &mut dyn FnMut(FitEvent<'_>),
    ) -> Result<()> {
        for _ in 0..MAX_RECLAIM_ROUNDS {
            if self.remaining >= pending_floors {
                return Ok(());
            }
            if stage.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let mut total_eff_floor = pending_floors;
            let mut active_done = Vec::new();
            let mut active_weight = pending_weight;
            for (j, slot) in self.results.iter().enumerate() {
                let Some(prepared) = slot else { continue };
                let frozen =
                    self.shrinks[j] >= MAX_DONOR_SHRINKS || prepared.bytes <= self.floors[j];
                let eff = if frozen {
                    prepared.bytes
                } else {
                    active_done.push(j);
                    active_weight += self.weights[j];
                    self.floors[j]
                };
                total_eff_floor = total_eff_floor
                    .checked_add(eff)
                    .ok_or_else(|| invalid("The files need more room. Increase the total size."))?;
            }
            if total_eff_floor > self.max || active_done.is_empty() {
                return Err(invalid(
                    "The files need more room. Increase the total size.",
                ));
            }
            let mut spare = self.max - total_eff_floor;
            let mut rem_weight = active_weight;
            // Visit shallow donors first so any unused surplus flows to deeper
            // donors and pending files.
            active_done.sort_by_key(|&j| {
                let actual = self.results[j].as_ref().map_or(0, |p| p.bytes);
                (actual.saturating_sub(self.floors[j]), j)
            });
            let mut progressed = false;
            for j in active_done {
                if self.remaining >= pending_floors {
                    return Ok(());
                }
                if stage.cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let actual = self.results[j].as_ref().map_or(0, |p| p.bytes);
                let w = self.weights[j];
                let share = if rem_weight > 0.0 {
                    ((spare as f64) * (w / rem_weight)).floor() as u64
                } else {
                    0
                }
                .min(spare);
                rem_weight = (rem_weight - w).max(0.0);
                let target = self.floors[j].saturating_add(share).min(self.sizes[j]);
                if target >= actual {
                    spare = spare.saturating_sub(actual.saturating_sub(self.floors[j]));
                    continue;
                }
                spare = spare.saturating_sub(share);
                self.shrinks[j] += 1;
                progressed = true;
                let slot_name = format!("{j}-{}", self.next_attempt);
                self.next_attempt += 1;
                let path = &self.paths[j];
                let current_progress = self.prep_progress;
                progress(FitEvent {
                    input: path,
                    saved: 0,
                    fraction: current_progress,
                    output: None,
                });
                let mut hold = |_f: f32| {
                    progress(FitEvent {
                        input: path,
                        saved: 0,
                        fraction: current_progress,
                        output: None,
                    });
                };
                match stage.prepare(&slot_name, path, self.sizes[j], target, &mut hold) {
                    Ok(prepared) => {
                        let saved = actual.saturating_sub(prepared.bytes);
                        self.remaining += saved;
                        if let Some(old) = self.results[j].replace(prepared) {
                            let _ = fs::remove_file(&old.path);
                        }
                    }
                    Err(Error::OutOfReach { smallest, .. }) if smallest > target => {
                        self.floors[j] = self.floors[j].max(smallest.min(actual));
                    }
                    Err(Error::OutOfReach { .. } | Error::NothingToDo(_)) => {
                        self.floors[j] = self.floors[j].max(actual);
                    }
                    Err(e) => return Err(e),
                }
            }
            if self.remaining >= pending_floors {
                return Ok(());
            }
            if !progressed {
                return Err(invalid(
                    "The files need more room. Increase the total size.",
                ));
            }
        }
        if self.remaining >= pending_floors {
            Ok(())
        } else {
            Err(invalid(
                "The files need more room. Increase the total size.",
            ))
        }
    }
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
    let stage = Stage {
        kiln,
        opts,
        work: work.path(),
        cancel,
    };
    let mut planner = Planner::new(&paths, &sizes, max);
    let mut weight: f64 = planner.weights.iter().sum();
    let mut order: Vec<_> = (0..paths.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(sizes[i]));
    let mut attempts = 0;
    let mut high_water = 0.0f32;
    while let Some(&i) = order.last() {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        // Only the current file has been attempted. Each later file still reserves one byte.
        let other_floors = (order.len() - 1) as u64;
        let cap = allowance(
            sizes[i],
            planner.remaining,
            order.len(),
            weight,
            planner.floors[i],
        )?;
        let p = &paths[i];
        let done = paths.len() - order.len();
        let total_files = paths.len() as f32;
        planner.report_prep(
            progress,
            p,
            0.9 * ((done as f32 + high_water) / total_files),
        );
        let slot_name = format!("{i}-{}", planner.next_attempt);
        planner.next_attempt += 1;
        let attempt = {
            let prep_ref = &mut planner.prep_progress;
            let mut on_progress = |f: f32| {
                let clamped = if f.is_finite() {
                    f.clamp(0.0, 0.99)
                } else {
                    0.0
                };
                high_water = high_water.max(clamped);
                let candidate = 0.9 * ((done as f32 + high_water) / total_files);
                if candidate.is_finite() {
                    *prep_ref = prep_ref.max(candidate.clamp(0.0, 0.9));
                }
                progress(FitEvent {
                    input: p,
                    saved: 0,
                    fraction: *prep_ref,
                    output: None,
                });
            };
            stage.prepare(&slot_name, p, sizes[i], cap, &mut on_progress)
        };
        let prepared = match attempt {
            Ok(prepared) => prepared,
            Err(Error::OutOfReach { smallest, .. })
                if smallest > cap && attempts < MAX_FILE_RETRIES =>
            {
                planner.floors[i] = planner.floors[i].max(smallest.min(sizes[i]));
                attempts += 1;
                let pending_floors = other_floors
                    .checked_add(planner.floors[i])
                    .ok_or_else(|| invalid("The files need more room. Increase the total size."))?;
                if planner.remaining < pending_floors {
                    planner.reclaim(&stage, pending_floors, weight, progress)?;
                }
                continue;
            }
            Err(Error::NothingToDo(_)) if attempts < MAX_FILE_RETRIES => {
                planner.floors[i] = sizes[i];
                attempts += 1;
                let pending_floors = other_floors
                    .checked_add(planner.floors[i])
                    .ok_or_else(|| invalid("The files need more room. Increase the total size."))?;
                if planner.remaining < pending_floors {
                    planner.reclaim(&stage, pending_floors, weight, progress)?;
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        planner.remaining -= prepared.bytes;
        planner.results[i] = Some(prepared);
        attempts = 0;
        weight = (weight - planner.weights[i]).max(0.0);
        order.pop();
        high_water = 0.0;
        planner.report_prep(progress, p, 0.9 * ((done + 1) as f32 / total_files));
    }
    let mut total = 0u64;
    for item in &planner.results {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let prepared = item.as_ref().ok_or_else(|| invalid("Missing a result."))?;
        let actual = length(&prepared.path)?;
        if actual == 0 || actual > prepared.bytes {
            return Err(invalid(
                "A result missed its size limit. Increase the total size.",
            ));
        }
        total = total
            .checked_add(actual)
            .filter(|&sum| sum <= max)
            .ok_or_else(|| invalid("The files need more room. Increase the total size."))?;
    }
    let mut saved = Vec::with_capacity(paths.len());
    for (i, item) in planner.results.into_iter().enumerate() {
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
        let out = item.ok_or_else(|| invalid("Missing a result."))?.path;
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

    fn deterministic_noisy_jpeg(path: &Path, width: u32, height: u32) {
        let mut seed = 0x9e37_79b9u32;
        let img = image::RgbImage::from_fn(width, height, |_, _| {
            let mut next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            };
            image::Rgb([next(), next(), next()])
        });
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
            .encode_image(&img)
            .unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn incompressible_pdf(kiln: &Kiln, dir: &Path) -> PathBuf {
        use lopdf::dictionary;
        let raw = dir.join("note.pdf");
        let mut doc = lopdf::Document::with_version("1.7");
        let mut seed = 0x1234_5678u32;
        let payload: Vec<u8> = (0..16_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let content_id = doc.add_object(lopdf::Stream::new(dictionary! {}, payload));
        let pages_id = doc.new_object_id();
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Count" => 1i64,
                "Kids" => vec![lopdf::Object::Reference(page_id)],
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        doc.prune_objects();
        doc.renumber_objects();
        doc.compress();
        doc.save(&raw).unwrap();

        let probe_dir = dir.join("pdf-probe");
        fs::create_dir(&probe_dir).unwrap();
        let raw_len = length(&raw).unwrap();
        let probe_opts = Options {
            out_dir: Some(probe_dir),
            tool: ToolOptions {
                max_bytes: Some(raw_len - 1),
                ..ToolOptions::default()
            },
            ..Options::default()
        };
        match kiln.run_tool(Tool::Smaller, std::slice::from_ref(&raw), &probe_opts) {
            Ok(mut out) => out.pop().unwrap(),
            Err(Error::NothingToDo(_)) => raw,
            Err(e) => panic!("unexpected PDF probe failure: {e:?}"),
        }
    }

    #[test]
    fn feasible_combined_budget_reclaims_earlier_allowance_for_noisy_jpeg() {
        let kiln = Kiln::new();
        let d = tempfile::tempdir().unwrap();
        let photo_png = d.path().join("photo.png");
        fs::write(
            &photo_png,
            include_bytes!("../../../tests/fixtures/photo.png"),
        )
        .unwrap();
        let noise_jpg = d.path().join("noise.jpg");
        deterministic_noisy_jpeg(&noise_jpg, 112, 112);
        assert!(length(&noise_jpg).unwrap() > length(&photo_png).unwrap());

        let single_out = d.path().join("single");
        fs::create_dir(&single_out).unwrap();
        let single_opts = Options {
            out_dir: Some(single_out),
            ..Options::default()
        };
        let png_only = fit(
            &kiln,
            std::slice::from_ref(&photo_png),
            300,
            &single_opts,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
        let png_min = length(&png_only[0]).unwrap();
        assert!(png_min <= 300);

        let mut jpg_fail = None;
        let mut jpg_ok = None;
        for cap in [500, 650, 800, 950, 1050, 1200, 1400, 1600, 2000] {
            match fit(
                &kiln,
                std::slice::from_ref(&noise_jpg),
                cap,
                &single_opts,
                &mut |_| {},
                &CancelToken::new(),
            ) {
                Ok(_) => {
                    jpg_ok = Some(cap);
                    break;
                }
                Err(_) => jpg_fail = Some(cap),
            }
        }
        let jpg_fail = jpg_fail.expect("noisy JPEG should fail at 500 bytes");
        let jpg_ok = jpg_ok.expect("noisy JPEG should fit within 2000 bytes");

        // Tight budget where the initial greedy PNG share leaves the noisy JPEG
        // below its minimum, requiring bounded redistribution.
        let budget = png_min + jpg_ok + 40;
        let out = d.path().join("out");
        fs::create_dir(&out).unwrap();
        let opts = Options {
            out_dir: Some(out.clone()),
            ..Options::default()
        };
        let inputs = [photo_png.clone(), noise_jpg.clone()];
        let mut previous = 0.0f32;
        let mut published = 0usize;
        let files = fit_reporting(
            &kiln,
            &inputs,
            budget,
            &opts,
            &mut |event| {
                assert!((previous..=1.0).contains(&event.fraction));
                previous = event.fraction;
                if let Some(path) = event.output {
                    published += 1;
                    assert!(path.is_file());
                    assert_eq!(event.input, inputs[event.saved - 1]);
                } else if published == 0 {
                    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
                }
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(previous, 1.0);
        assert_eq!(files.len(), 2);
        let total: u64 = files.iter().map(|p| length(p).unwrap()).sum();
        assert!(total <= budget, "{total} > {budget}");

        // An infeasible budget must fail without publishing any file.
        let impossible_out = d.path().join("impossible");
        fs::create_dir(&impossible_out).unwrap();
        let impossible_opts = Options {
            out_dir: Some(impossible_out.clone()),
            ..Options::default()
        };
        assert!(fit(
            &kiln,
            &inputs,
            jpg_fail,
            &impossible_opts,
            &mut |_| {},
            &CancelToken::new(),
        )
        .is_err());
        assert_eq!(fs::read_dir(&impossible_out).unwrap().count(), 0);
    }

    #[test]
    fn mixed_types_redistribute_for_original_copy_fallback_without_premature_delivery() {
        let kiln = Kiln::new();
        let d = tempfile::tempdir().unwrap();
        let photo_png = d.path().join("photo.png");
        fs::write(
            &photo_png,
            include_bytes!("../../../tests/fixtures/photo.png"),
        )
        .unwrap();
        let webp_dir = d.path().join("webp-src");
        fs::create_dir(&webp_dir).unwrap();
        let pic_webp = kiln
            .convert(
                &photo_png,
                "webp",
                &Options {
                    out_dir: Some(webp_dir),
                    ..Options::default()
                },
            )
            .unwrap();
        let note_pdf = incompressible_pdf(&kiln, d.path());
        let pdf_len = length(&note_pdf).unwrap();
        assert!(pdf_len > length(&photo_png).unwrap());
        assert!(pdf_len > length(&pic_webp).unwrap());

        // Put the PDF first in selection order while it is largest (prepared last).
        // Pass 1 gives PNG and WEBP generous shares, starving the incompressible PDF;
        // redistribution must shrink PNG/WEBP and copy the PDF unchanged.
        let inputs = [note_pdf.clone(), photo_png.clone(), pic_webp.clone()];
        let budget = pdf_len + 1_800;
        let out = d.path().join("out");
        fs::create_dir(&out).unwrap();
        let opts = Options {
            out_dir: Some(out.clone()),
            ..Options::default()
        };
        let mut previous = 0.0f32;
        let mut published = 0usize;
        let files = fit_reporting(
            &kiln,
            &inputs,
            budget,
            &opts,
            &mut |event| {
                assert!((previous..=1.0).contains(&event.fraction));
                previous = event.fraction;
                if let Some(path) = event.output {
                    published += 1;
                    assert!(path.is_file());
                    assert_eq!(event.input, inputs[event.saved - 1]);
                } else if published == 0 {
                    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
                }
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(previous, 1.0);
        assert_eq!(files.len(), 3);
        let total: u64 = files.iter().map(|p| length(p).unwrap()).sum();
        assert!(total <= budget, "{total} > {budget}");
        // The incompressible PDF fell back to an exact copy of the original.
        assert_eq!(fs::read(&files[0]).unwrap(), fs::read(&note_pdf).unwrap());

        // Smaller than the incompressible PDF alone cannot fit and publishes nothing.
        let too_small = d.path().join("too-small");
        fs::create_dir(&too_small).unwrap();
        let small_opts = Options {
            out_dir: Some(too_small.clone()),
            ..Options::default()
        };
        assert!(fit(
            &kiln,
            &inputs,
            pdf_len - 1,
            &small_opts,
            &mut |_| {},
            &CancelToken::new(),
        )
        .is_err());
        assert_eq!(fs::read_dir(&too_small).unwrap().count(), 0);
    }

    #[test]
    fn cancellation_during_preparation_publishes_nothing() {
        let kiln = Kiln::new();
        let d = tempfile::tempdir().unwrap();
        let photo_png = d.path().join("photo.png");
        fs::write(
            &photo_png,
            include_bytes!("../../../tests/fixtures/photo.png"),
        )
        .unwrap();
        let noise_jpg = d.path().join("noise.jpg");
        deterministic_noisy_jpeg(&noise_jpg, 112, 112);
        let out = d.path().join("out");
        fs::create_dir(&out).unwrap();
        let opts = Options {
            out_dir: Some(out.clone()),
            ..Options::default()
        };
        let cancel = CancelToken::new();
        let result = fit_reporting(
            &kiln,
            &[photo_png, noise_jpg],
            10_000,
            &opts,
            &mut |event| {
                assert!(event.output.is_none());
                cancel.cancel();
            },
            &cancel,
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }
}
