//! Immutable Git snapshots (SDD §6).
//!
//! Reads committed tree and blob objects with `git ls-tree` and
//! `git cat-file --batch`. Never checks out, never changes branches, never
//! runs hooks, filters, textconv or external diff programs (blobs are read
//! raw). Symlinks and submodules are skipped, not followed. All Git calls
//! use an argument vector, never a shell.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// Files larger than this are skipped and reported (SDD §14, parsing DoS).
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// An input problem the user can fix (exit code 2).
#[derive(Debug)]
pub struct InputError(pub String);

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InputError {}

fn git_command(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        // Ignore system and global config so user settings cannot change
        // how objects are read; disable hooks defensively.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ]);
    cmd
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let out = git_command(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("failed to run git; is it installed and on PATH?")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8(out.stdout)
        .context("git output is not UTF-8")?
        .trim()
        .to_owned())
}

pub fn check_repository(repo: &Path) -> Result<()> {
    git(repo, &["rev-parse", "--git-dir"])
        .map(|_| ())
        .map_err(|e| InputError(format!("{} is not a Git repository: {e}", repo.display())).into())
}

/// Resolve a user-supplied ref to a full commit SHA.
pub fn resolve_commit(repo: &Path, refname: &str) -> Result<String> {
    if refname.is_empty() || refname.starts_with('-') || refname.chars().any(|c| c.is_control()) {
        return Err(InputError(format!("invalid ref {refname:?}")).into());
    }
    let spec = format!("{refname}^{{commit}}");
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ],
    )
    .map_err(|_| {
        InputError(format!(
            "ref {refname:?} does not name a commit in this repository"
        ))
        .into()
    })
}

pub fn merge_base(repo: &Path, base: &str, head: &str) -> Result<String> {
    git(repo, &["merge-base", "--end-of-options", base, head]).map_err(|_| {
        InputError(format!(
            "no merge-base between {base} and {head}. If this is a shallow clone, fetch more history \
             (for example `git fetch --unshallow` or a larger `fetch-depth` in CI), or use `--comparison direct`."
        ))
        .into()
    })
}

#[derive(Debug, Default)]
pub struct ExportStats {
    pub python_files: u64,
    pub skipped: Vec<(String, String)>,
}

/// A snapshot of the `.py` files of one commit, written to a private
/// temporary directory that is removed on drop.
pub struct Snapshot {
    pub sha: String,
    pub dir: tempfile::TempDir,
    pub files: Vec<String>,
    pub stats: ExportStats,
}

fn safe_relative(path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    if p.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(part) => out.push(part),
            _ => return None,
        }
    }
    Some(out)
}

pub fn export_python(repo: &Path, sha: &str) -> Result<Snapshot> {
    let listing = git_command(repo)
        .args([
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--long",
            "--end-of-options",
            sha,
        ])
        .stdin(Stdio::null())
        .output()
        .context("failed to run git ls-tree")?;
    if !listing.status.success() {
        bail!(
            "git ls-tree {sha}: {}",
            String::from_utf8_lossy(&listing.stderr).trim()
        );
    }
    let mut stats = ExportStats::default();
    let mut wanted: Vec<(String, String)> = Vec::new();
    for entry in listing.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8_lossy(entry);
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let fields: Vec<&str> = meta.split_whitespace().collect();
        let [mode, kind, object, size] = fields.as_slice() else {
            continue;
        };
        if !path.ends_with(".py") {
            continue;
        }
        let reason = match (*mode, *kind) {
            ("120000", _) => Some("symbolic link (not followed)".to_owned()),
            (_, "commit") => Some("submodule (not traversed)".to_owned()),
            (_, "blob") if size.parse::<u64>().unwrap_or(u64::MAX) > MAX_FILE_BYTES => {
                Some(format!("larger than {MAX_FILE_BYTES} bytes"))
            }
            (_, "blob") if safe_relative(path).is_none() => Some("unsafe path".to_owned()),
            (_, "blob") => None,
            _ => Some(format!("unsupported tree entry {kind}")),
        };
        match reason {
            Some(r) => stats.skipped.push((path.to_owned(), r)),
            None => wanted.push((object.to_string(), path.to_owned())),
        }
    }
    wanted.sort_by(|a, b| a.1.cmp(&b.1));

    let dir = tempfile::Builder::new()
        .prefix("ripplediff-")
        .tempdir()
        .context("cannot create temporary directory")?;
    let mut child = git_command(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("failed to run git cat-file")?;
    let mut stdin = child.stdin.take().context("git stdin")?;
    let requests: String = wanted
        .iter()
        .map(|(object, _)| format!("{object}\n"))
        .collect();
    let writer = std::thread::spawn(move || stdin.write_all(requests.as_bytes()));
    let mut reader = BufReader::new(child.stdout.take().context("git stdout")?);
    let mut files = Vec::new();
    for (object, path) in &wanted {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let parts: Vec<&str> = header.split_whitespace().collect();
        let [got, "blob", size] = parts.as_slice() else {
            bail!("unexpected cat-file header for {path}: {header:?}")
        };
        if got != object {
            bail!("cat-file returned {got} for {object}");
        }
        let size: usize = size.parse()?;
        let mut content = vec![0u8; size];
        reader.read_exact(&mut content)?;
        let mut newline = [0u8; 1];
        reader.read_exact(&mut newline)?;
        let rel = safe_relative(path).expect("checked above");
        let target = dir.path().join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, &content)?;
        files.push(path.clone());
    }
    writer
        .join()
        .map_err(|_| anyhow::anyhow!("git writer thread panicked"))??;
    let status = child.wait()?;
    if !status.success() {
        bail!("git cat-file failed");
    }
    stats.python_files = files.len() as u64;
    Ok(Snapshot {
        sha: sha.to_owned(),
        dir,
        files,
        stats,
    })
}
