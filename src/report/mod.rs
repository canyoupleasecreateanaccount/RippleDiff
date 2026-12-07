//! Writing reports: `analysis.json`, the offline `report.html`, `summary.md`
//! and `verify-prompt.md`.

pub mod html;
pub mod markdown;
pub mod prompt;

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::git::InputError;
use crate::model::AnalysisReport;

pub const ANALYSIS_FILE: &str = "analysis.json";
pub const SUMMARY_FILE: &str = "summary.md";
pub const PROMPT_FILE: &str = "verify-prompt.md";

/// Files RippleDiff may replace in an existing output directory.
const OWNED: &[&str] = &[ANALYSIS_FILE, html::HTML_FILE, SUMMARY_FILE, PROMPT_FILE];

/// Prefix of the temporary files that become the files above. One can be
/// left behind when a run is killed.
const TMP_PREFIX: &str = ".ripplediff-tmp-";

/// Refuse to write into a directory that holds anything RippleDiff did not
/// create (SDD §11: never overwrite unrelated files), or where one of its
/// own names is not a regular file: a symbolic link or a directory under
/// such a name was put there by someone else.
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
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !OWNED.contains(&name.as_ref()) && !name.starts_with(TMP_PREFIX) {
                return Err(InputError(format!(
                    "output directory {} contains {name}, which RippleDiff did not create; choose an empty or new directory",
                    dir.display()
                ))
                .into());
            }
            // The type of the entry itself: a symbolic link is not followed.
            if !entry.file_type()?.is_file() {
                return Err(InputError(format!(
                    "output directory {} contains {name}, which is not a regular file; remove it or choose an empty or new directory",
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

/// Write `dir/name` so that readers see the old or the new content, never a
/// part: the bytes go to a temporary file that then replaces the target.
///
/// The temporary file gets a random name and is created exclusively, so a
/// file or symbolic link planted in the directory is never written through;
/// the rename replaces the directory entry `name`, whatever it is.
pub(crate) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let target = dir.join(name);
    let mut builder = tempfile::Builder::new();
    builder.prefix(TMP_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // As for any new file: the umask decides who may read the report
        // (a temporary file is private to its owner by default).
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut tmp = builder
        .tempfile_in(dir)
        .with_context(|| format!("cannot create a temporary file in {}", dir.display()))?;
    tmp.write_all(bytes)
        .and_then(|()| tmp.flush())
        .with_context(|| format!("cannot write {}", tmp.path().display()))?;
    // On failure the temporary file is removed when the error is dropped.
    tmp.persist(&target)
        .map_err(|e| e.error)
        .with_context(|| format!("cannot write {}", target.display()))?;
    Ok(target)
}

/// Largest `analysis.json` written indented; a larger one is written
/// compact (indentation was a quarter of a 300 MB report).
const PRETTY_LIMIT: usize = 16 << 20;

/// Serialize deterministically and replace the file atomically.
pub fn write_json(dir: &Path, report: &AnalysisReport) -> Result<PathBuf> {
    let mut text = serde_json::to_vec(report).context("cannot serialize report")?;
    if text.len() <= PRETTY_LIMIT {
        text = serde_json::to_vec_pretty(report).context("cannot serialize report")?;
    }
    text.push(b'\n');
    write_atomic(dir, ANALYSIS_FILE, &text)
}

pub fn write_summary(
    dir: &Path,
    report: &AnalysisReport,
    artifact_url: Option<&str>,
) -> Result<PathBuf> {
    write_atomic(
        dir,
        SUMMARY_FILE,
        markdown::render(report, artifact_url).as_bytes(),
    )
}

/// Write the prompt that asks an LLM to check the findings
/// ([`prompt::render`]).
pub fn write_prompt(dir: &Path, text: &str) -> Result<PathBuf> {
    write_atomic(dir, PROMPT_FILE, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_replaces_the_file_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        write_atomic(dir.path(), "summary.md", b"first").unwrap();
        let path = write_atomic(dir.path(), "summary.md", b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["summary.md"]);
        prepare_output(dir.path()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_report_file_is_as_readable_as_any_new_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        std::fs::write(&plain, b"x").unwrap();
        let report = write_atomic(dir.path(), "summary.md", b"x").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&report), mode(&plain));
    }

    #[cfg(unix)]
    #[test]
    fn a_write_does_not_follow_a_planted_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        std::os::unix::fs::symlink(&victim, out.join("analysis.json")).unwrap();
        // The directory is refused before anything is written ...
        let refused = prepare_output(&out).unwrap_err();
        assert!(refused.downcast_ref::<InputError>().is_some());
        assert!(refused.to_string().contains("not a regular file"));
        // ... and a link that appears later is replaced, not followed.
        write_atomic(&out, "analysis.json", b"new").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        let written = out.join("analysis.json");
        assert!(written.symlink_metadata().unwrap().is_file());
        assert_eq!(std::fs::read(&written).unwrap(), b"new");
    }

    #[test]
    fn owned_names_must_be_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("analysis.json"), b"{}").unwrap();
        std::fs::write(dir.path().join(".ripplediff-tmp-left-over"), b"").unwrap();
        prepare_output(dir.path()).unwrap();
        std::fs::create_dir(dir.path().join("report.html")).unwrap();
        let refused = prepare_output(dir.path()).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("report.html, which is not a regular file")
        );
        // A directory under an owned name cannot be replaced either.
        assert!(write_atomic(dir.path(), "report.html", b"x").is_err());
        assert!(dir.path().join("report.html").is_dir());
    }
}
