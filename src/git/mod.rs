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

pub mod installed;
mod interrupt;
pub mod patch;

use installed::Installed;
pub use interrupt::TempDir;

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
    /// Files of installed packages, which are not read.
    pub installed: installed::LeftOut,
}

/// A snapshot of the `.py` files of one commit, written to a private
/// temporary directory that is removed on drop (and when the run is
/// interrupted).
pub struct Snapshot {
    pub sha: String,
    pub dir: TempDir,
    pub files: Vec<String>,
    pub stats: ExportStats,
    pub installed: Installed,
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

/// One entry of a commit's tree.
struct TreeEntry {
    mode: String,
    kind: String,
    object: String,
    /// `None` when Git could not tell (the object is not here).
    size: Option<u64>,
    path: String,
}

/// Every entry of the tree of `sha`, files of subdirectories included.
fn list_tree(repo: &Path, sha: &str) -> Result<Vec<TreeEntry>> {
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
    let mut entries = Vec::new();
    for entry in listing.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8_lossy(entry);
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let fields: Vec<&str> = meta.split_whitespace().collect();
        let [mode, kind, object, size] = fields.as_slice() else {
            continue;
        };
        entries.push(TreeEntry {
            mode: (*mode).to_owned(),
            kind: (*kind).to_owned(),
            object: (*object).to_owned(),
            // Git prints `-` for the size of a submodule and `BAD` for an
            // object it cannot read.
            size: size.parse().ok(),
            path: path.to_owned(),
        });
    }
    Ok(entries)
}

/// Why an entry is not read as a file, if it is not.
fn not_read(e: &TreeEntry, sha: &str) -> Result<Option<String>> {
    Ok(match (e.mode.as_str(), e.kind.as_str()) {
        ("120000", _) => Some("symbolic link (not followed)".to_owned()),
        (_, "commit") => Some("submodule (not traversed)".to_owned()),
        (_, "blob") => match e.size {
            None => {
                return Err(missing_objects(
                    sha,
                    &format!("the content of {} (object {}) is missing", e.path, e.object),
                ));
            }
            Some(size) if size > MAX_FILE_BYTES => {
                Some(format!("larger than {MAX_FILE_BYTES} bytes"))
            }
            Some(_) if safe_relative(&e.path).is_none() => Some("unsafe path".to_owned()),
            Some(_) => None,
        },
        (_, kind) => Some(format!("unsupported tree entry {kind}")),
    })
}

/// Read the blobs `wanted` (object, path) of `sha` with one
/// `git cat-file --batch`, giving each one's content to `sink` in order.
fn read_blobs(
    repo: &Path,
    sha: &str,
    wanted: &[(String, String)],
    mut sink: impl FnMut(&str, Vec<u8>) -> Result<()>,
) -> Result<()> {
    if wanted.is_empty() {
        return Ok(());
    }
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
    for (object, path) in wanted {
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
        sink(path, content)?;
    }
    writer
        .join()
        .map_err(|_| anyhow::anyhow!("git writer thread panicked"))??;
    let status = child.wait()?;
    if !status.success() {
        bail!("git cat-file failed");
    }
    Ok(())
}

/// `root` is the source root: what holds it is not taken for installed
/// packages.
pub fn export_python(repo: &Path, sha: &str, root: &str) -> Result<Snapshot> {
    let mut stats = ExportStats::default();
    let mut wanted: Vec<(String, String)> = Vec::new();
    let tree = list_tree(repo, sha)?;
    let installed = Installed::of(tree.iter().map(|e| e.path.as_str()), root);
    for e in tree {
        if !e.path.ends_with(".py") {
            continue;
        }
        if let Some(dir) = installed.dir_of(&e.path) {
            let files = stats.installed.entry(dir.to_owned()).or_default();
            files.insert(e.path, e.object);
            continue;
        }
        stats.objects.insert(e.path.clone(), e.object.clone());
        match not_read(&e, sha)? {
            Some(r) => stats.skipped.push((e.path, r)),
            None => wanted.push((e.object, e.path)),
        }
    }
    wanted.sort_by(|a, b| a.1.cmp(&b.1));

    let dir = TempDir::new()?;
    let mut files = Vec::new();
    read_blobs(repo, sha, &wanted, |path, content| {
        let rel = safe_relative(path).expect("checked above");
        dir.write(&rel, &content)?;
        files.push(path.to_owned());
        Ok(())
    })?;
    stats.python_files = files.len() as u64;
    Ok(Snapshot {
        sha: sha.to_owned(),
        dir,
        files,
        stats,
        installed,
    })
}

/// At most this many changed files are read for the scans of
/// `changed_files` (secrets, configuration); the rest are counted.
pub const MAX_SCANNED_FILES: usize = 2_000;

/// A file of any kind that the comparison changed, as text. `None` for
/// the side that does not have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Changed text files and why the others were left out.
#[derive(Debug, Default)]
pub struct ChangedFiles {
    pub files: Vec<ChangedFile>,
    /// (path, reason) of changed files not read: binary, too large, a
    /// link, past `MAX_SCANNED_FILES`.
    pub skipped: Vec<(String, String)>,
}

/// Text of a blob, or why it is not text.
fn as_text(content: Vec<u8>) -> std::result::Result<String, &'static str> {
    if content.contains(&0) {
        return Err("binary");
    }
    String::from_utf8(content).map_err(|_| "not UTF-8 text")
}

/// The files, of every kind, that differ between `base` and `head`: their
/// text on each side. Read from the object store like the snapshots.
pub fn changed_files(repo: &Path, base: &str, head: &str) -> Result<ChangedFiles> {
    let before = list_tree(repo, base)?;
    let after = list_tree(repo, head)?;
    let objects = |entries: &[TreeEntry]| -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|e| (e.path.clone(), e.object.clone()))
            .collect()
    };
    let (old, new) = (objects(&before), objects(&after));
    let changed: std::collections::BTreeSet<&String> = old
        .keys()
        .chain(new.keys())
        .filter(|p| old.get(*p) != new.get(*p))
        .collect();
    let mut out = ChangedFiles::default();
    let mut read: BTreeMap<String, ChangedFile> = BTreeMap::new();
    for path in &changed {
        if read.len() >= MAX_SCANNED_FILES {
            out.skipped.push((
                (*path).clone(),
                format!("more than {MAX_SCANNED_FILES} changed files"),
            ));
            continue;
        }
        read.insert(
            (*path).clone(),
            ChangedFile {
                path: (*path).clone(),
                before: None,
                after: None,
            },
        );
    }
    for (sha, entries, after_side) in [(base, &before, false), (head, &after, true)] {
        let mut wanted = Vec::new();
        for e in entries.iter().filter(|e| read.contains_key(&e.path)) {
            match not_read(e, sha) {
                Ok(None) => wanted.push((e.object.clone(), e.path.clone())),
                Ok(Some(reason)) => out.skipped.push((e.path.clone(), reason)),
                Err(e) => return Err(e),
            }
        }
        read_blobs(repo, sha, &wanted, |path, content| {
            match as_text(content) {
                Ok(text) => {
                    if let Some(f) = read.get_mut(path) {
                        if after_side {
                            f.after = Some(text);
                        } else {
                            f.before = Some(text);
                        }
                    }
                }
                Err(reason) => out.skipped.push((path.to_owned(), reason.to_owned())),
            }
            Ok(())
        })?;
    }
    let skipped: std::collections::BTreeSet<String> =
        out.skipped.iter().map(|(p, _)| p.clone()).collect();
    out.files = read
        .into_values()
        .filter(|f| !skipped.contains(&f.path) && (f.before.is_some() || f.after.is_some()))
        .collect();
    out.skipped.sort();
    out.skipped.dedup();
    Ok(out)
}

/// The text of the files `paths` in `sha` (those that are there and are
/// text), for a patch to change.
pub fn read_files(
    repo: &Path,
    sha: &str,
    paths: &std::collections::BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    let mut wanted = Vec::new();
    for e in list_tree(repo, sha)? {
        if paths.contains(&e.path) && not_read(&e, sha)?.is_none() {
            wanted.push((e.object, e.path));
        }
    }
    let mut out = BTreeMap::new();
    read_blobs(repo, sha, &wanted, |path, content| {
        if let Ok(text) = as_text(content) {
            out.insert(path.to_owned(), text);
        }
        Ok(())
    })?;
    Ok(out)
}

/// A 40-hex digest of `parts`, in place of a commit id for a snapshot that
/// is not a commit (a patch applied to one).
pub fn digest(parts: &[&[u8]]) -> String {
    let mut out = String::new();
    for seed in [
        0xcbf2_9ce4_8422_2325u64,
        0x8422_2325_cbf2_9ce4,
        0x9e37_79b9_7f4a_7c15,
    ] {
        let mut h = seed;
        for part in parts {
            for b in part.iter().chain(&[0xff]) {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        out.push_str(&format!("{h:016x}"));
    }
    out.truncate(40);
    out
}

/// The snapshot `base` with `patch` applied, as a snapshot of its own
/// (`id` in place of a commit), and every file the patch changes, of any
/// kind, as text for the scans. Files of other kinds are read from `sha`
/// (the commit of `base`).
///
/// A patch that does not apply to a Python file is an input error; one
/// that does not apply to another file, or changes a binary file, leaves
/// that file out of the scans.
pub fn apply_patch(
    repo: &Path,
    base: &Snapshot,
    patch: &[patch::FilePatch],
    id: &str,
) -> Result<(Snapshot, ChangedFiles)> {
    let left_out = |p: &str| base.installed.dir_of(p).map(str::to_owned);
    let read = |p: &str| p.ends_with(".py") && left_out(p).is_none();
    let py = |p: &Option<String>| p.as_deref().is_some_and(read);
    let other: std::collections::BTreeSet<String> = patch
        .iter()
        .filter(|f| !py(&f.old))
        .filter_map(|f| f.old.clone())
        .collect();
    let other_text = if other.is_empty() {
        BTreeMap::new()
    } else {
        read_files(repo, &base.sha, &other)?
    };
    let skipped: BTreeMap<&str, &str> = base
        .stats
        .skipped
        .iter()
        .map(|(p, r)| (p.as_str(), r.as_str()))
        .collect();
    let removed: std::collections::BTreeSet<&str> =
        patch.iter().filter_map(|f| f.old.as_deref()).collect();
    let dir = TempDir::new()?;
    let write = |path: &str, content: &[u8]| -> Result<()> {
        let rel = safe_relative(path).ok_or_else(|| InputError(format!("unsafe path {path:?}")))?;
        dir.write(&rel, content)?;
        Ok(())
    };
    let mut files: Vec<String> = Vec::new();
    for f in &base.files {
        if !removed.contains(f.as_str()) {
            write(f, &std::fs::read(base.dir.path().join(f))?)?;
            files.push(f.clone());
        }
    }
    let mut stats = ExportStats {
        python_files: 0,
        skipped: base
            .stats
            .skipped
            .iter()
            .filter(|(p, _)| !removed.contains(p.as_str()))
            .cloned()
            .collect(),
        objects: base.stats.objects.clone(),
        installed: base.stats.installed.clone(),
    };
    let mut changed = ChangedFiles::default();
    for f in patch {
        let path = f.path().to_owned();
        let python = py(&f.old) || py(&f.new);
        let old_text: Option<String> = match &f.old {
            None => None,
            Some(o) if read(o) => {
                if let Some(reason) = skipped.get(o.as_str()) {
                    return Err(InputError(format!(
                        "the patch changes {o}, which RippleDiff does not read ({reason})"
                    ))
                    .into());
                }
                Some(
                    std::fs::read_to_string(base.dir.path().join(o)).map_err(|_| {
                        InputError(format!(
                            "the patch changes {o}, which the base commit does not have"
                        ))
                    })?,
                )
            }
            Some(o) => other_text.get(o).cloned(),
        };
        let applied = match patch::apply(old_text.as_deref(), f) {
            Ok(a) => a,
            Err(e) if python => return Err(e),
            Err(e) => {
                changed.skipped.push((path, format!("{e:#}")));
                continue;
            }
        };
        if let Some(o) = &f.old {
            stats.objects.remove(o);
        }
        for (path, new) in [(&f.old, false), (&f.new, true)] {
            if let Some(p) = path.as_ref().filter(|p| p.ends_with(".py"))
                && let Some(dir) = left_out(p)
            {
                let files = stats.installed.entry(dir).or_default();
                match new {
                    true => files.insert(p.clone(), format!("patch:{id}")),
                    false => files.remove(p),
                };
            }
        }
        if let (Some(n), Some(text)) = (&f.new, &applied)
            && read(n)
        {
            write(n, text.as_bytes())?;
            files.push(n.clone());
            stats
                .objects
                .insert(n.clone(), format!("patch:{}", digest(&[text.as_bytes()])));
        }
        changed.files.push(ChangedFile {
            path,
            before: old_text,
            after: applied,
        });
    }
    files.sort();
    files.dedup();
    stats.python_files = files.len() as u64;
    changed.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((
        Snapshot {
            sha: id.to_owned(),
            dir,
            files,
            stats,
            installed: base.installed.clone(),
        },
        changed,
    ))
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
