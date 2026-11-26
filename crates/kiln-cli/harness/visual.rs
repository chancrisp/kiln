//! The pages of two PDFs, side by side. Kiln renders both through
//! `kiln convert x.pdf png`, so the same renderer draws each.

use std::path::{Path, PathBuf};

use image::imageops::{self, FilterType};
use image::{GrayImage, Rgb, RgbImage};

use crate::tools::Tools;

/// The width every page is scaled to before they are compared.
const WIDTH: u32 = 600;
/// How many pages a contact sheet shows.
const SHEET_PAGES: usize = 3;

/// How two PDFs compare.
pub struct Visual {
    pub kiln_pages: usize,
    pub other_pages: usize,
    /// The mean absolute difference of the pages both have, 0 to 1, or
    /// `None` when they have no page in common.
    pub mad: Option<f64>,
}

/// One PNG per page of the PDF, in `dir`.
pub fn render(tools: &Tools, pdf: &Path, dir: &Path) -> Result<Vec<PathBuf>, String> {
    tools.kiln_convert(pdf, "png", dir)
}

fn load(path: &Path) -> Result<RgbImage, String> {
    let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let img = img.to_rgb8();
    let height =
        (u64::from(img.height()) * u64::from(WIDTH) / u64::from(img.width().max(1))).max(1) as u32;
    Ok(imageops::resize(&img, WIDTH, height, FilterType::Triangle))
}

/// The mean absolute difference of two pages in grey, over the taller one,
/// the shorter padded with white.
fn page_mad(a: &RgbImage, b: &RgbImage) -> f64 {
    let height = a.height().max(b.height());
    let grey = |img: &RgbImage| -> GrayImage {
        let mut out = GrayImage::from_pixel(WIDTH, height, image::Luma([255]));
        let g = imageops::grayscale(img);
        imageops::replace(&mut out, &g, 0, 0);
        out
    };
    let (ga, gb) = (grey(a), grey(b));
    let sum: u64 = ga
        .pixels()
        .zip(gb.pixels())
        .map(|(x, y)| u64::from(x.0[0].abs_diff(y.0[0])))
        .sum();
    sum as f64 / (255.0 * f64::from(WIDTH) * f64::from(height))
}

/// Compares the rendered pages of Kiln's PDF with another's, and writes a
/// contact sheet of the first pages to `sheet` when given: Kiln's page on the
/// left of each row and the other's on the right.
pub fn compare(
    kiln: &[PathBuf],
    other: &[PathBuf],
    sheet: Option<&Path>,
) -> Result<Visual, String> {
    let mut diffs = Vec::new();
    let mut rows: Vec<(Option<RgbImage>, Option<RgbImage>)> = Vec::new();
    for i in 0..kiln.len().max(other.len()) {
        let a = kiln.get(i).map(|p| load(p)).transpose()?;
        let b = other.get(i).map(|p| load(p)).transpose()?;
        if let (Some(a), Some(b)) = (&a, &b) {
            diffs.push(page_mad(a, b));
        }
        if i < SHEET_PAGES {
            rows.push((a, b));
        }
    }
    if let Some(path) = sheet {
        write_sheet(&rows, path)?;
    }
    Ok(Visual {
        kiln_pages: kiln.len(),
        other_pages: other.len(),
        mad: (!diffs.is_empty()).then(|| diffs.iter().sum::<f64>() / diffs.len() as f64),
    })
}

fn write_sheet(rows: &[(Option<RgbImage>, Option<RgbImage>)], path: &Path) -> Result<(), String> {
    const GAP: u32 = 8;
    let heights: Vec<u32> = rows
        .iter()
        .map(|(a, b)| {
            a.as_ref()
                .map_or(0, RgbImage::height)
                .max(b.as_ref().map_or(0, RgbImage::height))
        })
        .collect();
    let total = heights.iter().sum::<u32>() + GAP * (rows.len() as u32 + 1);
    let mut sheet = RgbImage::from_pixel(WIDTH * 2 + GAP * 3, total.max(1), Rgb([120, 120, 120]));
    let mut y = GAP;
    for ((a, b), h) in rows.iter().zip(&heights) {
        if let Some(a) = a {
            imageops::replace(&mut sheet, a, i64::from(GAP), i64::from(y));
        }
        if let Some(b) = b {
            imageops::replace(&mut sheet, b, i64::from(WIDTH + GAP * 2), i64::from(y));
        }
        y += h + GAP;
    }
    sheet.save(path).map_err(|e| e.to_string())
}
