//! Writing reports: `analysis.json`, the offline `report.html` and `summary.md`.

pub mod html;
pub mod markdown;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::git::InputError;
use crate::model::AnalysisReport;

pub const ANALYSIS_FILE: &str = "analysis.json";

/// Files RippleDiff may replace in an existing output directory.
const OWNED: &[&str] = &[ANALYSIS_FILE, "report.html", "summary.md"];

/// Refuse to write into a directory that holds anything RippleDiff did not
/// create (SDD §11: never overwrite unrelated files).
pub fn prepare_output(dir: &Path) -> Result<()> {
    if dir.exists() {
        if !dir.is_dir() {
            return Err(InputError(format!(
                "output path {} exists and is not a directory",
                dir.display()
            ))
            .into());
        }
        for entry in std::fs::read_dir(dir)? {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if !OWNED.contains(&name.as_ref()) && !name.starts_with(".ripplediff-tmp-") {
                return Err(InputError(format!(
                    "output directory {} contains {name}, which RippleDiff did not create; choose an empty or new directory",
                    dir.display()
                ))
                .into());
            }
        }
    } else {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    Ok(())
}

/// Serialize deterministically and replace the file atomically.
pub fn write_json(dir: &Path, report: &AnalysisReport) -> Result<PathBuf> {
    let mut text = serde_json::to_string_pretty(report).context("cannot serialize report")?;
    text.push('\n');
    let target = dir.join(ANALYSIS_FILE);
    let tmp = dir.join(format!(".ripplediff-tmp-{}", std::process::id()));
    std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, &target).with_context(|| format!("cannot write {}", target.display()))?;
    Ok(target)
}

pub const SUMMARY_FILE: &str = "summary.md";

pub fn write_summary(
    dir: &Path,
    report: &AnalysisReport,
    artifact_url: Option<&str>,
) -> Result<PathBuf> {
    let target = dir.join(SUMMARY_FILE);
    let tmp = dir.join(format!(".ripplediff-tmp-md-{}", std::process::id()));
    std::fs::write(&tmp, markdown::render(report, artifact_url))
        .with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, &target).with_context(|| format!("cannot write {}", target.display()))?;
    Ok(target)
}
