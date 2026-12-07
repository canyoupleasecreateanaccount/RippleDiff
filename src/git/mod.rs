//! Immutable Git snapshots (SDD §6).
//!
//! Reads committed tree and blob objects with `git ls-tree` and
//! `git cat-file --batch`. Never checks out, never changes branches, never
//! runs hooks, filters, textconv or external diff programs (blobs are read
//! raw). Symlinks and submodules are skipped, not followed. All Git calls
//! use an argument vector, never a shell.
//!
//! Never fetches: objects are read from the local store only, so a partial
//! clone cannot make a read reach the network or start a remote helper. An
//! object that is not there is an input error that says what to fetch.
//!
//! Git refuses a repository that another user owns, because its
//! `.git/config` could name programs to run. RippleDiff reads such a
//! repository when `--repo` names its top-level directory (the usual case
//! for a checkout mounted into a container): the four commands used here
//! (`rev-parse`, `merge-base`, `ls-tree`, `cat-file --batch`) start no
//! program named by the repository configuration once hooks, the file
//! system monitor, the pager and every transport are switched off, which
//! `git_command` does. A repository found in a parent directory of `--repo`
//! is still refused.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// Files larger than this are skipped and reported (SDD §14, parsing DoS).
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

pub use crate::error::InputError;

/// A path that names nothing, for settings that must not point at a file.
const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// What to do about objects that are not in the local repository.
const FETCH_ADVICE: &str = "RippleDiff reads objects from the local repository and never fetches. \
If this is a partial clone (`--filter`), fetch the objects of both commits first, for example \
`git fetch --refetch --no-filter origin`, or clone without `--filter`.";

/// `safe.directory=<dir>` for the directory the user named.
///
/// Git compares the value with the top-level directory it finds (the Git
/// directory of a bare repository) as a real path, so only that directory
/// is trusted: not a repository found above it.
fn safe_directory(repo: &Path) -> Option<OsString> {
    let dir = std::fs::canonicalize(repo).ok()?;
    let mut setting = OsString::from("safe.directory=");
    if cfg!(windows) {
        // Git writes `C:/dir`, not the verbatim `\\?\C:\dir`.
        let dir = dir.to_str()?;
        let dir = dir.strip_prefix(r"\\?\").unwrap_or(dir);
        setting.push(dir.replace('\\', "/"));
    } else {
        setting.push(dir);
    }
    Some(setting)
}

fn git_command(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        // Ignore system and global config so user settings cannot change
        // how objects are read; disable hooks defensively.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_TERMINAL_PROMPT", "0")
        // A partial clone fetches a missing object when it is read. Never
        // fetch, and for a Git that does not know the first variable allow
        // no transport: the list holds only the empty name. The repository
        // configuration cannot override either.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", ":")
        .arg("--no-pager")
        .arg("-c")
        .arg(format!("core.hooksPath={NULL_DEVICE}"))
        .args(["-c", "core.fsmonitor=false"]);
    if let Some(setting) = safe_directory(repo) {
        cmd.arg("-c").arg(setting);
    }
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

/// The error for objects of `sha` that Git could not read without fetching.
fn missing_objects(sha: &str, detail: &str) -> anyhow::Error {
    InputError(format!(
        "commit {sha} is not complete in this repository: {detail}. {FETCH_ADVICE}"
    ))
    .into()
}

pub fn check_repository(repo: &Path) -> Result<()> {
    git(repo, &["rev-parse", "--git-dir"])
        .map(|_| ())
        .map_err(|e| {
            let message = e.to_string();
            // Git's advice (`git config --global --add safe.directory ...`)
            // has no effect here: the global configuration is not read.
            let message = if message.contains("dubious ownership") {
                format!(
                    "{} is inside a Git repository that another user owns. RippleDiff reads \
                     such a repository only when --repo names its top-level directory; Git's \
                     `safe.directory` setting has no effect, because RippleDiff does not read \
                     the global Git configuration.",
                    repo.display()
                )
            } else {
                format!("{} is not a Git repository: {message}", repo.display())
            };
            InputError(message).into()
        })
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
    /// Object id of every `.py` entry, skipped ones included: tells which
    /// files the comparison changed.
    pub objects: BTreeMap<String, String>,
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
        let stderr = String::from_utf8_lossy(&listing.stderr);
        // A tree, or a blob whose size `--long` asks for, is not here and
        // Git was not allowed to fetch it.
        if stderr.contains("promisor remote") || stderr.contains("not allowed") {
            let detail = stderr.lines().last().unwrap_or("").trim();
            return Err(missing_objects(
                sha,
                detail.strip_prefix("fatal: ").unwrap_or(detail),
            ));
        }
        bail!("git ls-tree {sha}: {}", stderr.trim());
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
        stats.objects.insert(path.to_owned(), (*object).to_owned());
        let reason = match (*mode, *kind) {
            ("120000", _) => Some("symbolic link (not followed)".to_owned()),
            (_, "commit") => Some("submodule (not traversed)".to_owned()),
            (_, "blob") => match size.parse::<u64>() {
                // Git prints `BAD` for the size of an object it cannot read.
                Err(_) => {
                    return Err(missing_objects(
                        sha,
                        &format!("the content of {path} (object {object}) is missing"),
                    ));
                }
                Ok(size) if size > MAX_FILE_BYTES => {
                    Some(format!("larger than {MAX_FILE_BYTES} bytes"))
                }
                Ok(_) if safe_relative(path).is_none() => Some("unsafe path".to_owned()),
                Ok(_) => None,
            },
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
        // Git explains here why it cannot read an object; the error below
        // says what to do about it.
        .stderr(Stdio::null())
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
        // Git answers `<object> missing`, or stops without an answer when
        // it would have to fetch the object.
        if parts.is_empty() || matches!(parts.as_slice(), [_, "missing"]) {
            // Git may still be waiting for requests: do not wait for it.
            let _ = child.kill();
            let _ = child.wait();
            return Err(missing_objects(
                sha,
                &format!("Git could not read the content of {path} (object {object})"),
            ));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn env(cmd: &Command, name: &str) -> Option<String> {
        cmd.get_envs()
            .find(|(k, _)| *k == name)
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn only_the_named_directory_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        std::fs::create_dir(real.join("repo")).unwrap();
        // Named through `..`: Git compares real paths.
        let named = real.join("repo").join("..").join("repo");
        let args = args(&git_command(&named));
        let trusted: Vec<&String> = args
            .iter()
            .filter(|a| a.starts_with("safe.directory="))
            .collect();
        if cfg!(windows) {
            assert_eq!(trusted.len(), 1);
            assert!(trusted[0].ends_with("/repo") && !trusted[0].contains('\\'));
            assert!(!trusted[0].contains('?'));
        } else {
            let expected = format!("safe.directory={}", real.join("repo").display());
            assert_eq!(trusted, [&expected]);
        }
        // The setting follows its own `-c`, before any subcommand.
        let at = args.iter().position(|a| a == trusted[0]).unwrap();
        assert_eq!(args[at - 1], "-c");
        assert!(!args.iter().any(|a| a.contains("safe.directory=*")));
        // A directory that does not exist is not trusted by name.
        let args = self::args(&git_command(&real.join("missing")));
        assert!(!args.iter().any(|a| a.starts_with("safe.directory")));
    }

    #[test]
    fn git_is_run_without_fetching_hooks_or_user_config() {
        let cmd = git_command(Path::new("."));
        assert_eq!(env(&cmd, "GIT_NO_LAZY_FETCH").as_deref(), Some("1"));
        assert_eq!(env(&cmd, "GIT_ALLOW_PROTOCOL").as_deref(), Some(":"));
        assert_eq!(env(&cmd, "GIT_CONFIG_NOSYSTEM").as_deref(), Some("1"));
        assert_eq!(env(&cmd, "GIT_CONFIG_GLOBAL").as_deref(), Some(NULL_DEVICE));
        assert_eq!(env(&cmd, "GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
        let args = args(&cmd);
        assert!(args.contains(&"--no-pager".to_owned()));
        assert!(args.contains(&format!("core.hooksPath={NULL_DEVICE}")));
        assert!(args.contains(&"core.fsmonitor=false".to_owned()));
        // `/dev/null` is an ordinary missing path on Windows.
        assert_eq!(NULL_DEVICE, if cfg!(windows) { "NUL" } else { "/dev/null" });
    }
}
