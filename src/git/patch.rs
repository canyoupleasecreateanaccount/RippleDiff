//! Unified diffs (`git diff`, `git format-patch`, `diff -u`) applied in
//! memory to the files of a commit, for `--patch`.
//!
//! Nothing runs: the patch is parsed here, never handed to `git apply` or
//! `patch`. A hunk applies where its context and removed lines match
//! exactly, at the line its header names or the nearest line where they
//! do (as `git apply` without fuzz).

use std::collections::BTreeSet;

use anyhow::Result;

use super::{InputError, safe_relative};

/// How far from the line its header names a hunk is looked for.
const MAX_OFFSET: usize = 5_000;

/// What a patch does to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    /// The path before (`None` for a new file).
    pub old: Option<String>,
    /// The path after (`None` for a deleted file).
    pub new: Option<String>,
    pub hunks: Vec<Hunk>,
    /// A binary change (`GIT binary patch`, `Binary files ... differ`).
    pub binary: bool,
}

impl FilePatch {
    /// The path the patch is reported under: the new one, or the old one
    /// of a deleted file.
    pub fn path(&self) -> &str {
        self.new.as_deref().or(self.old.as_deref()).unwrap_or("")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    /// `' '`, `'-'` or `'+'` and the line without its newline.
    pub lines: Vec<(char, String)>,
    /// `\ No newline at end of file` after the last old or new line.
    pub old_no_newline: bool,
    pub new_no_newline: bool,
}

fn input(msg: String) -> anyhow::Error {
    InputError(msg).into()
}

/// `"a/x y"` as Git quotes a path with unusual characters.
fn unquote(p: &str) -> String {
    let Some(inner) = p.strip_prefix('"').and_then(|p| p.strip_suffix('"')) else {
        return p.to_owned();
    };
    let mut out = Vec::new();
    let mut chars = inner.bytes().peekable();
    while let Some(c) = chars.next() {
        if c != b'\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(d @ b'0'..=b'7') => {
                let mut v = u32::from(d - b'0');
                for _ in 0..2 {
                    if let Some(&n @ b'0'..=b'7') = chars.peek() {
                        v = v * 8 + u32::from(n - b'0');
                        chars.next();
                    }
                }
                out.push(u8::try_from(v).unwrap_or(b'?'));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The path of a `---`/`+++` line: `None` for `/dev/null`; a timestamp
/// after a tab (`diff -u`) is dropped.
fn side_path(rest: &str) -> Option<String> {
    let rest = rest
        .split('\t')
        .next()
        .unwrap_or(rest)
        .trim_end_matches('\r');
    let rest = if rest.starts_with('"') {
        rest.to_owned()
    } else {
        rest.trim_end().to_owned()
    };
    let p = unquote(&rest);
    (p != "/dev/null").then_some(p)
}

/// `-12,3` or `+7` of a hunk header.
fn range(s: &str) -> Option<(usize, usize)> {
    let s = &s[1..];
    match s.split_once(',') {
        Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    }
}

/// Parse every file of a patch. Mail headers and text before the first
/// file (`git format-patch`) are skipped.
pub fn parse(text: &str) -> Result<Vec<FilePatch>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut files: Vec<FilePatch> = Vec::new();
    // Paths from `diff --git a/x b/y`, used when `---`/`+++` are missing
    // (a rename or a mode change without content).
    let mut current: Option<FilePatch> = None;
    let mut git_prefix = false;
    let mut i = 0;
    let finish = |current: &mut Option<FilePatch>, files: &mut Vec<FilePatch>| {
        if let Some(f) = current.take() {
            files.push(f);
        }
    };
    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("diff --git ") {
            finish(&mut current, &mut files);
            // `a/x b/x`: split at the ` b/` that leaves the same path on
            // both sides when it can.
            let (old, new) = split_git_header(rest);
            git_prefix = old.starts_with("a/") && new.starts_with("b/");
            current = Some(FilePatch {
                old: Some(old),
                new: Some(new),
                hunks: Vec::new(),
                binary: false,
            });
            i += 1;
            continue;
        }
        if let Some(f) = current.as_mut() {
            if line.starts_with("new file mode") {
                f.old = None;
            } else if line.starts_with("deleted file mode") {
                f.new = None;
            } else if let Some(p) = line
                .strip_prefix("rename from ")
                .or_else(|| line.strip_prefix("copy from "))
            {
                f.old = Some(prefixed(&unquote(p), git_prefix, "a/"));
            } else if let Some(p) = line
                .strip_prefix("rename to ")
                .or_else(|| line.strip_prefix("copy to "))
            {
                f.new = Some(prefixed(&unquote(p), git_prefix, "b/"));
            } else if line.starts_with("GIT binary patch")
                || (line.starts_with("Binary files ") && line.ends_with(" differ"))
            {
                f.binary = true;
            }
        }
        if let (Some(old), Some(next)) = (line.strip_prefix("--- "), lines.get(i + 1))
            && let Some(new) = next.trim_end_matches('\r').strip_prefix("+++ ")
            && lines.get(i + 2).is_some_and(|l| l.starts_with("@@ "))
        {
            let (old, new) = (side_path(old), side_path(new));
            // A plain `diff -u` has no `diff --git` line: each `---`
            // starts a file. After `diff --git`, it names that file.
            let after_header = current.as_ref().is_some_and(|f| f.hunks.is_empty());
            if !after_header {
                finish(&mut current, &mut files);
                git_prefix = old.as_deref().is_none_or(|o| o.starts_with("a/"))
                    && new.as_deref().is_none_or(|n| n.starts_with("b/"))
                    && (old.is_some() || new.is_some());
                current = Some(FilePatch {
                    old: None,
                    new: None,
                    hunks: Vec::new(),
                    binary: false,
                });
            }
            let f = current.as_mut().expect("set above");
            f.old = old.map(|o| strip(&o, git_prefix, "a/"));
            f.new = new.map(|n| strip(&n, git_prefix, "b/"));
            i += 2;
            continue;
        }
        if line.starts_with("@@ ") {
            let Some(f) = current.as_mut() else {
                return Err(input(format!(
                    "patch line {}: a hunk outside a file",
                    i + 1
                )));
            };
            let (hunk, next) = parse_hunk(&lines, i)?;
            f.hunks.push(hunk);
            i = next;
            continue;
        }
        i += 1;
    }
    finish(&mut current, &mut files);
    for f in &mut files {
        if git_prefix_paths(f) {
            f.old = f.old.take().map(|o| strip(&o, true, "a/"));
            f.new = f.new.take().map(|n| strip(&n, true, "b/"));
        }
        for p in f.old.iter().chain(f.new.iter()) {
            if safe_relative(p).is_none() {
                return Err(input(format!("the patch names an unsafe path: {p:?}")));
            }
        }
    }
    files.retain(|f| f.old.is_some() || f.new.is_some());
    if files.is_empty() {
        return Err(input(
            "the patch changes no file (no `diff --git` or `---`/`+++` lines)".to_owned(),
        ));
    }
    let mut seen = BTreeSet::new();
    for f in &files {
        if !seen.insert(f.path().to_owned()) {
            return Err(input(format!(
                "the patch changes {} more than once",
                f.path()
            )));
        }
    }
    Ok(files)
}

/// Paths from a `diff --git` header still carry `a/` and `b/` when no
/// `---`/`+++` lines named the file (a rename, a mode change).
fn git_prefix_paths(f: &FilePatch) -> bool {
    f.hunks.is_empty()
        && f.old.as_deref().is_none_or(|o| o.starts_with("a/"))
        && f.new.as_deref().is_none_or(|n| n.starts_with("b/"))
        && (f.old.is_some() || f.new.is_some())
}

fn strip(p: &str, git_prefix: bool, prefix: &str) -> String {
    if git_prefix {
        p.strip_prefix(prefix).unwrap_or(p).to_owned()
    } else {
        p.to_owned()
    }
}

/// `rename from x` names the path without a prefix; it is kept as the
/// header's paths are until they are stripped.
fn prefixed(p: &str, git_prefix: bool, prefix: &str) -> String {
    if git_prefix {
        format!("{prefix}{p}")
    } else {
        p.to_owned()
    }
}

fn split_git_header(rest: &str) -> (String, String) {
    let rest = rest.trim_end_matches('\r');
    // `"a/x y" "b/x y"` or `"a/x y" b/z`.
    if let Some(inner) = rest.strip_prefix('"')
        && let Some(end) = inner.find("\" ")
    {
        let (a, b) = rest.split_at(end + 2);
        return (unquote(a), unquote(b.trim_start()));
    }
    let candidates: Vec<usize> = rest.match_indices(" b/").map(|(i, _)| i).collect();
    for &at in &candidates {
        let (a, b) = (&rest[..at], &rest[at + 1..]);
        if a.strip_prefix("a/") == b.strip_prefix("b/") {
            return (a.to_owned(), unquote(b));
        }
    }
    match candidates.first().or(rest.find(' ').as_ref()) {
        Some(&at) => (rest[..at].to_owned(), unquote(&rest[at + 1..])),
        None => (rest.to_owned(), rest.to_owned()),
    }
}

fn parse_hunk(lines: &[&str], at: usize) -> Result<(Hunk, usize)> {
    let header = lines[at].trim_end_matches('\r');
    let bad = || input(format!("patch line {}: bad hunk header {header:?}", at + 1));
    let mut parts = header.split(' ');
    parts.next();
    let (old_start, old_len) = parts
        .next()
        .filter(|p| p.starts_with('-'))
        .and_then(range)
        .ok_or_else(bad)?;
    let (new_start, new_len) = parts
        .next()
        .filter(|p| p.starts_with('+'))
        .and_then(range)
        .ok_or_else(bad)?;
    let mut hunk = Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        lines: Vec::new(),
        old_no_newline: false,
        new_no_newline: false,
    };
    let (mut old_seen, mut new_seen) = (0usize, 0usize);
    let mut i = at + 1;
    while i < lines.len() && (old_seen < old_len || new_seen < new_len) {
        let line = lines[i];
        let (kind, text) = match line.chars().next() {
            Some(c @ (' ' | '-' | '+')) => (c, &line[1..]),
            // An empty line is an empty context line (some tools trim
            // it), but not the end of the text.
            None if i + 1 < lines.len() => (' ', ""),
            None => break,
            Some('\\') => {
                i += 1;
                continue;
            }
            Some(_) => break,
        };
        match kind {
            ' ' => {
                old_seen += 1;
                new_seen += 1;
            }
            '-' => old_seen += 1,
            _ => new_seen += 1,
        }
        hunk.lines.push((kind, text.to_owned()));
        i += 1;
    }
    if old_seen != old_len || new_seen != new_len {
        return Err(input(format!(
            "patch line {}: the hunk {header:?} has {old_seen} old and {new_seen} new lines",
            at + 1
        )));
    }
    // `\ No newline at end of file` after the hunk's last lines.
    while i < lines.len() && lines[i].starts_with('\\') {
        let previous = hunk.lines.last().map(|l| l.0);
        match previous {
            Some('-') => hunk.old_no_newline = true,
            Some('+') => hunk.new_no_newline = true,
            _ => {
                hunk.old_no_newline = true;
                hunk.new_no_newline = true;
            }
        }
        i += 1;
    }
    Ok((hunk, i))
}

/// Lines of a file, and whether it ends with a newline.
fn split(text: &str) -> (Vec<&str>, bool) {
    if text.is_empty() {
        return (Vec::new(), true);
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    let newline = lines.last() == Some(&"");
    if newline {
        lines.pop();
    }
    (lines, newline)
}

/// Apply `patch` to `old` (the file before, `None` when there is none).
/// `None` when the patch deletes the file.
pub fn apply(old: Option<&str>, patch: &FilePatch) -> Result<Option<String>> {
    let path = patch.path();
    if patch.binary {
        return Err(input(format!("the patch changes {path} as a binary file")));
    }
    if patch.new.is_none() {
        return Ok(None);
    }
    let text = match (old, &patch.old) {
        (Some(t), Some(_)) => t,
        (None, None) => "",
        (Some(_), None) => {
            return Err(input(format!(
                "the patch adds {path}, which the base commit has"
            )));
        }
        (None, Some(o)) => {
            return Err(input(format!(
                "the patch changes {o}, which the base commit does not have"
            )));
        }
    };
    let (old_lines, mut newline) = split(text);
    let mut out: Vec<String> = Vec::new();
    let mut pos = 0usize;
    for (n, h) in patch.hunks.iter().enumerate() {
        let want: Vec<&str> = h
            .lines
            .iter()
            .filter(|l| l.0 != '+')
            .map(|l| l.1.as_str())
            .collect();
        // A hunk without old lines (`-U0`) goes after line `old_start`.
        let expected = if h.old_len == 0 {
            h.old_start
        } else {
            h.old_start.saturating_sub(1)
        }
        .max(pos);
        let fits = |at: usize| {
            at + want.len() <= old_lines.len() && old_lines[at..at + want.len()] == want[..]
        };
        let found = (0..=MAX_OFFSET).find_map(|d| {
            [expected.checked_add(d), expected.checked_sub(d)]
                .into_iter()
                .flatten()
                .find(|&at| at >= pos && fits(at))
        });
        let Some(at) = found else {
            return Err(input(format!(
                "hunk {} of the patch for {path} (at line {}) does not apply to the base commit",
                n + 1,
                h.old_start
            )));
        };
        out.extend(old_lines[pos..at].iter().map(|l| (*l).to_owned()));
        out.extend(h.lines.iter().filter(|l| l.0 != '-').map(|l| l.1.clone()));
        pos = at + want.len();
        if pos == old_lines.len() {
            newline = !h.new_no_newline;
        }
    }
    out.extend(old_lines[pos..].iter().map(|l| (*l).to_owned()));
    let mut result = out.join("\n");
    if newline && !out.is_empty() {
        result.push('\n');
    }
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIT: &str = "From 1234 Mon Sep 17 00:00:00 2001\nSubject: [PATCH] change\n\n---\n a.py | 2 +-\n\ndiff --git a/a.py b/a.py\nindex 111..222 100644\n--- a/a.py\n+++ b/a.py\n@@ -1,3 +1,3 @@\n def f(x):\n-    return x + 1\n+    return x + 2\n \ndiff --git a/new.py b/new.py\nnew file mode 100644\n--- /dev/null\n+++ b/new.py\n@@ -0,0 +1,2 @@\n+X = 1\n+Y = 2\n\\ No newline at end of file\ndiff --git a/gone.py b/gone.py\ndeleted file mode 100644\n--- a/gone.py\n+++ /dev/null\n@@ -1 +0,0 @@\n-Z = 3\ndiff --git a/old name.py b/new name.py\nsimilarity index 100%\nrename from old name.py\nrename to new name.py\n-- \n2.43.0\n";

    #[test]
    fn git_patches_are_parsed_and_applied() {
        let files = parse(GIT).unwrap();
        let paths: Vec<(Option<&str>, Option<&str>)> = files
            .iter()
            .map(|f| (f.old.as_deref(), f.new.as_deref()))
            .collect();
        assert_eq!(
            paths,
            [
                (Some("a.py"), Some("a.py")),
                (None, Some("new.py")),
                (Some("gone.py"), None),
                (Some("old name.py"), Some("new name.py")),
            ]
        );
        let a = apply(
            Some("def f(x):\n    return x + 1\n\nprint(f(1))\n"),
            &files[0],
        )
        .unwrap();
        assert_eq!(
            a.as_deref(),
            Some("def f(x):\n    return x + 2\n\nprint(f(1))\n")
        );
        assert_eq!(
            apply(None, &files[1]).unwrap().as_deref(),
            Some("X = 1\nY = 2")
        );
        assert_eq!(apply(Some("Z = 3\n"), &files[2]).unwrap(), None);
        assert_eq!(
            apply(Some("W = 1\n"), &files[3]).unwrap().as_deref(),
            Some("W = 1\n")
        );
    }

    #[test]
    fn hunks_apply_where_their_context_moved() {
        let patch = "--- a/m.py\n+++ b/m.py\n@@ -2,2 +2,2 @@\n a = 1\n-b = 2\n+b = 3\n";
        let files = parse(patch).unwrap();
        assert_eq!(files[0].path(), "m.py");
        // Two lines were added above the hunk since the patch was made.
        let out = apply(Some("# x\n# y\n# z\na = 1\nb = 2\n"), &files[0]).unwrap();
        assert_eq!(out.as_deref(), Some("# x\n# y\n# z\na = 1\nb = 3\n"));
        let err = apply(Some("a = 1\nb = 4\n"), &files[0]).unwrap_err();
        assert!(err.to_string().contains("does not apply"), "{err}");
    }

    #[test]
    fn plain_diffs_and_unsafe_paths() {
        let plain = "--- m.py\t2024-01-01 00:00:00\n+++ m.py\t2024-01-02 00:00:00\n@@ -1 +1 @@\n-a = 1\n+a = 2\n";
        let files = parse(plain).unwrap();
        assert_eq!(files[0].path(), "m.py");
        assert_eq!(
            apply(Some("a = 1\n"), &files[0]).unwrap().as_deref(),
            Some("a = 2\n")
        );
        let crlf = "--- a/m.py\n+++ b/m.py\n@@ -1 +1 @@\n-a = 1\r\n+a = 2\r\n";
        let files = parse(crlf).unwrap();
        assert_eq!(
            apply(Some("a = 1\r\n"), &files[0]).unwrap().as_deref(),
            Some("a = 2\r\n")
        );
        let unsafe_path = "--- a/../x.py\n+++ b/../x.py\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(parse(unsafe_path).is_err());
        assert!(parse("no patch here\n").is_err());
        let short = "--- a/m.py\n+++ b/m.py\n@@ -1,2 +1,2 @@\n-a\n+b\n";
        assert!(parse(short).is_err());
    }
}
