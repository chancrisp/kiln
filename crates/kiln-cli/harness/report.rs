//! The report: a summary table of every pair, then the details.

use std::fmt::Write as _;

use crate::compare::Feature;
use crate::corpus::Origin;

/// One pair's results.
pub struct Row {
    pub origin: Origin,
    pub src_id: String,
    pub src_ext: String,
    pub target: String,
    pub text_pandoc: Option<f64>,
    pub text_lo: Option<f64>,
    /// `None` when structure was not compared.
    pub structure: Option<Vec<(Feature, usize, usize)>>,
    /// Kiln's page count, LibreOffice's.
    pub pages: Option<(usize, usize)>,
    pub mad: Option<f64>,
    pub contact_sheet: Option<String>,
    pub notes: Vec<String>,
    /// What stopped this pair passing; only fixtures have any.
    pub failures: Vec<String>,
    /// Why a fixture pair has no reference and is on the allow-list.
    pub allowed: Option<String>,
    /// The text of Kiln's output read back by Kiln, against the source.
    pub self_check: Option<f64>,
}

impl Row {
    pub fn name(&self) -> String {
        format!("{} {} to {}", self.src_id, self.src_ext, self.target)
    }
}

fn score(s: Option<f64>) -> String {
    s.map_or("-".to_string(), |v| format!("{v:.3}"))
}

fn structure_cell(row: &Row) -> String {
    match &row.structure {
        None => "-".to_string(),
        Some(d) if d.is_empty() => "equal".to_string(),
        Some(d) => d
            .iter()
            .map(|(f, k, r)| format!("{} {k}/{r}", f.name()))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn summary_table(rows: &[&Row], out: &mut String) {
    out.push_str(
        "| Pair | Text vs Pandoc | Text vs LibreOffice | Structure (Kiln/Pandoc) | Pages (Kiln/LO) | Visual MAD |\n|---|---|---|---|---|---|\n",
    );
    for r in rows {
        let pages = r.pages.map_or("-".to_string(), |(k, l)| format!("{k}/{l}"));
        let mad = r.mad.map_or("-".to_string(), |m| format!("{m:.4}"));
        let mark = if r.failures.is_empty() {
            ""
        } else {
            " **FAIL**"
        };
        let mark = match (r.allowed.is_some(), r.self_check) {
            (true, Some(s)) => format!("{mark} (self-check {s:.3})"),
            (true, None) => format!("{mark} (self-check n/a)"),
            _ => mark.to_string(),
        };
        let _ = writeln!(
            out,
            "| {}{mark} | {} | {} | {} | {pages} | {mad} |",
            r.name(),
            score(r.text_pandoc),
            score(r.text_lo),
            structure_cell(r),
        );
    }
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let v: Vec<f64> = values.collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// The whole report as Markdown.
pub fn render(rows: &[Row], run_notes: &[String]) -> String {
    let mut out = String::from("# Document quality harness\n\n");
    let failed: Vec<&Row> = rows.iter().filter(|r| !r.failures.is_empty()).collect();
    let fixtures = rows.iter().filter(|r| r.origin == Origin::Fixture).count();
    let _ = writeln!(
        out,
        "{} pairs: {fixtures} fixture, {} generated, {} real. Gates (fixtures only): text 0.98 against Pandoc, 0.95 against LibreOffice, equal structure counts where the target holds the feature, valid output. **{} fixture pairs fail.**\n",
        rows.len(),
        rows.iter().filter(|r| r.origin == Origin::Generated).count(),
        rows.iter().filter(|r| r.origin == Origin::Real).count(),
        failed.len(),
    );
    let allowed: Vec<&Row> = rows.iter().filter(|r| r.allowed.is_some()).collect();
    if !allowed.is_empty() {
        let _ = writeln!(
            out,
            "{} fixture pairs have no reference and are on the allow-list; each is held to a self-check instead (Kiln's output read back by Kiln, text against the source's, at least 0.98):\n",
            allowed.len()
        );
        let mut reasons: Vec<String> = allowed
            .iter()
            .map(|r| format!("{}: {}", r.src_ext, r.allowed.clone().unwrap_or_default()))
            .collect();
        reasons.sort();
        reasons.dedup();
        for why in reasons {
            let _ = writeln!(out, "- {why}");
        }
        out.push('\n');
    }
    for note in run_notes {
        let _ = writeln!(out, "- {note}");
    }
    if !run_notes.is_empty() {
        out.push('\n');
    }
    for (origin, title) in [
        (Origin::Fixture, "Fixtures"),
        (Origin::Generated, "Generated corpus"),
        (Origin::Real, "Real files"),
    ] {
        let part: Vec<&Row> = rows.iter().filter(|r| r.origin == origin).collect();
        if part.is_empty() {
            continue;
        }
        let _ = writeln!(out, "## Summary: {title}\n");
        summary_table(&part, &mut out);
        out.push('\n');
        if origin != Origin::Fixture {
            let _ = writeln!(
                out,
                "Mean text against Pandoc {}, against LibreOffice {}; mean visual difference {}.\n",
                score(mean(part.iter().filter_map(|r| r.text_pandoc))),
                score(mean(part.iter().filter_map(|r| r.text_lo))),
                mean(part.iter().filter_map(|r| r.mad))
                    .map_or("-".to_string(), |m| format!("{m:.4}")),
            );
        }
    }
    out.push_str("## Gate failures\n\n");
    if failed.is_empty() {
        out.push_str("None.\n\n");
    }
    for r in &failed {
        let _ = writeln!(out, "- {}", r.name());
        for f in &r.failures {
            let _ = writeln!(out, "  - {f}");
        }
    }
    out.push_str("\n## Details\n\n");
    for r in rows
        .iter()
        .filter(|r| !r.notes.is_empty() || r.contact_sheet.is_some())
    {
        let _ = writeln!(out, "### {} ({})\n", r.name(), r.origin.name());
        if let Some(sheet) = &r.contact_sheet {
            let _ = writeln!(
                out,
                "- Contact sheet: {sheet} (Kiln left, LibreOffice right)"
            );
        }
        for n in &r.notes {
            let _ = writeln!(out, "- {n}");
        }
        out.push('\n');
    }
    out
}
