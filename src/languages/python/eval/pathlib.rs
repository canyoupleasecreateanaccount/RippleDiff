//! Pure paths of `pathlib` on Linux (`PurePosixPath`, and the pure part
//! of `Path`), as CPython 3.13 computes them. The evaluator keeps a path
//! object as a value from outside the analyzed code, so that what reads
//! the file system (`exists()`, `glob()`, `read_text()`) stays a question
//! for Explore; what only depends on the text of the path (`name`,
//! `suffix`, `parent`, `/`, `str()`, `==`) is computed from it here.

use crate::languages::python::value::Value;

/// The classes whose call makes a path from its arguments.
pub(super) const CONSTRUCTORS: &[&str] = &[
    "pathlib.Path",
    "pathlib.PosixPath",
    "pathlib.PurePath",
    "pathlib.PurePosixPath",
];

/// Calls of the path classes that make a path from the file system or the
/// environment: a path whose text is not known.
pub(super) const FROM_SYSTEM: &[&str] = &[
    "pathlib.Path.cwd",
    "pathlib.Path.home",
    "pathlib.PosixPath.cwd",
    "pathlib.PosixPath.home",
];

/// Methods of a path that give a path the file system decides.
pub(super) const SYSTEM_PATH_METHODS: &[&str] = &["resolve", "absolute", "expanduser", "readlink"];

/// The text of a path as `str(PurePosixPath(raw))` gives it.
pub(super) fn normalize(raw: &str) -> String {
    let root = if raw.starts_with("//") && !raw.starts_with("///") {
        "//"
    } else if raw.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = raw
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let text = format!("{root}{}", parts.join("/"));
    if text.is_empty() {
        ".".to_owned()
    } else {
        text
    }
}

/// `base / more`.
pub(super) fn join(base: &str, more: &str) -> String {
    if more.starts_with('/') || base == "." {
        normalize(more)
    } else {
        normalize(&format!("{base}/{more}"))
    }
}

/// The text of a path argument: a str, or a path whose text is known.
pub(super) fn segments<'a>(
    args: impl IntoIterator<Item = &'a Value>,
    known: &dyn Fn(&Value) -> Option<String>,
) -> Option<Vec<String>> {
    args.into_iter()
        .map(|a| match a {
            Value::Str(s) => Some(s.to_string()),
            other => known(other),
        })
        .collect()
}

/// `PurePosixPath(*segments)`.
pub(super) fn from_segments(segments: &[String]) -> String {
    segments.iter().fold(".".to_owned(), |p, s| join(&p, s))
}

fn root(path: &str) -> &str {
    if path.starts_with("//") && !path.starts_with("///") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    }
}

/// The parts after the root.
fn tail(path: &str) -> Vec<&str> {
    path[root(path).len()..]
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect()
}

fn name(path: &str) -> &str {
    tail(path).last().copied().unwrap_or("")
}

fn suffix(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => &name[i..],
        _ => "",
    }
}

fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => &name[..i],
        _ => name,
    }
}

fn parent(path: &str) -> String {
    let t = tail(path);
    if t.is_empty() {
        return path.to_owned();
    }
    let text = format!("{}{}", root(path), t[..t.len() - 1].join("/"));
    if text.is_empty() {
        ".".to_owned()
    } else {
        text
    }
}

/// What a read of attribute `attr` of a path gives.
pub(super) enum Read {
    Text(String),
    Path(String),
    Parts(Vec<String>),
}

/// Attribute `attr` of the path `path`, when it only depends on its text.
pub(super) fn attribute(path: &str, attr: &str) -> Option<Read> {
    let n = name(path);
    Some(match attr {
        "name" => Read::Text(n.to_owned()),
        "suffix" => Read::Text(suffix(n).to_owned()),
        "stem" => Read::Text(stem(n).to_owned()),
        "suffixes" => {
            if n.ends_with('.') {
                Read::Parts(Vec::new())
            } else {
                let trimmed = n.trim_start_matches('.');
                Read::Parts(
                    trimmed
                        .split('.')
                        .skip(1)
                        .map(|s| format!(".{s}"))
                        .collect(),
                )
            }
        }
        "parent" => Read::Path(parent(path)),
        "parts" => {
            let mut parts: Vec<String> = Vec::new();
            if !root(path).is_empty() {
                parts.push(root(path).to_owned());
            }
            parts.extend(tail(path).into_iter().map(str::to_owned));
            Read::Parts(parts)
        }
        "root" | "anchor" => Read::Text(root(path).to_owned()),
        "drive" => Read::Text(String::new()),
        _ => return None,
    })
}

/// What a call of a pure method gives: a str, a bool, a path, or the
/// exception CPython raises.
pub(super) enum Call {
    Text(String),
    Bool(bool),
    Path(String),
    Raise(&'static str, String),
}

fn repr(s: &str) -> String {
    Value::str(s).to_string()
}

fn with_name(path: &str, new: &str, cls: &str) -> Call {
    if name(path).is_empty() {
        return Call::Raise(
            "ValueError",
            format!("{cls}({}) has an empty name", repr(path)),
        );
    }
    if new.is_empty() || new.contains('/') || new == "." {
        return Call::Raise("ValueError", format!("Invalid name {}", repr(new)));
    }
    Call::Path(join(&parent(path), new))
}

/// Method `method` of the path `path` with the texts of its arguments
/// (`args`), when it only depends on the texts; `cls` is the class name
/// errors show. `None` for any other method or arguments.
pub(super) fn method(path: &str, method: &str, args: &[String], cls: &str) -> Option<Call> {
    Some(match (method, args) {
        ("as_posix" | "__str__" | "__fspath__", []) => Call::Text(path.to_owned()),
        ("is_absolute", []) => Call::Bool(!root(path).is_empty()),
        ("joinpath", more) => Call::Path(more.iter().fold(path.to_owned(), |p, s| join(&p, s))),
        ("with_name", [new]) => with_name(path, new, cls),
        ("with_stem", [new]) => {
            let n = name(path);
            with_name(path, &format!("{new}{}", suffix(n)), cls)
        }
        ("with_suffix", [new]) => {
            if !new.is_empty() && (!new.starts_with('.') || new == "." || new.contains('/')) {
                return Some(Call::Raise(
                    "ValueError",
                    format!("Invalid suffix {}", repr(new)),
                ));
            }
            let n = name(path);
            if n.is_empty() {
                return Some(Call::Raise(
                    "ValueError",
                    format!("{cls}({}) has an empty name", repr(path)),
                ));
            }
            Call::Path(join(&parent(path), &format!("{}{new}", stem(n))))
        }
        ("relative_to" | "is_relative_to", [other]) => {
            let other = normalize(other);
            let (a, b) = (tail(path), tail(&other));
            let inside = root(path) == root(&other)
                && (other == "." && root(path).is_empty()
                    || b.len() <= a.len() && a[..b.len()] == b[..]);
            if method == "is_relative_to" {
                Call::Bool(inside)
            } else if inside {
                let rest = if other == "." { &a[..] } else { &a[b.len()..] };
                Call::Path(normalize(&rest.join("/")))
            } else {
                Call::Raise(
                    "ValueError",
                    format!("{} is not in the subpath of {}", repr(path), repr(&other)),
                )
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(r: Option<Read>) -> String {
        match r {
            Some(Read::Text(s) | Read::Path(s)) => s,
            Some(Read::Parts(p)) => format!("{p:?}"),
            None => "-".into(),
        }
    }

    #[test]
    fn paths_follow_cpython() {
        // Values checked against CPython 3.13 `PurePosixPath`.
        assert_eq!(normalize(""), ".");
        assert_eq!(normalize("a//b/./c/"), "a/b/c");
        assert_eq!(normalize("//a"), "//a");
        assert_eq!(normalize("///a"), "/a");
        assert_eq!(normalize("./"), ".");
        assert_eq!(join("a", "/b"), "/b");
        assert_eq!(join(".", "b"), "b");
        assert_eq!(from_segments(&["a".into(), "b/c".into()]), "a/b/c");
        assert_eq!(from_segments(&[]), ".");
        assert_eq!(text(attribute("a/b.tar.gz", "suffix")), ".gz");
        assert_eq!(text(attribute("a/b.tar.gz", "stem")), "b.tar");
        assert_eq!(
            text(attribute("a/b.tar.gz", "suffixes")),
            "[\".tar\", \".gz\"]"
        );
        assert_eq!(text(attribute("a/.bashrc", "suffix")), "");
        assert_eq!(text(attribute("a/.bashrc", "suffixes")), "[]");
        assert_eq!(text(attribute("a/b.", "suffix")), "");
        assert_eq!(text(attribute("a/b.", "stem")), "b.");
        assert_eq!(text(attribute("a/b.", "suffixes")), "[]");
        assert_eq!(text(attribute("/", "name")), "");
        assert_eq!(text(attribute("/", "parent")), "/");
        assert_eq!(text(attribute("/a", "parent")), "/");
        assert_eq!(text(attribute("a", "parent")), ".");
        assert_eq!(text(attribute(".", "parent")), ".");
        assert_eq!(text(attribute("/a/b", "parts")), "[\"/\", \"a\", \"b\"]");
        assert_eq!(text(attribute(".", "parts")), "[]");
        let call = |p: &str, m: &str, a: &[&str]| match method(
            p,
            m,
            &a.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "PurePosixPath",
        ) {
            Some(Call::Text(s) | Call::Path(s)) => s,
            Some(Call::Bool(b)) => b.to_string(),
            Some(Call::Raise(e, m)) => format!("{e}: {m}"),
            None => "-".into(),
        };
        assert_eq!(call("a/b.txt", "with_suffix", &[".md"]), "a/b.md");
        assert_eq!(call("a/b.txt", "with_suffix", &[""]), "a/b");
        assert_eq!(
            call("a/b", "with_suffix", &["md"]),
            "ValueError: Invalid suffix 'md'"
        );
        assert_eq!(
            call("/", "with_name", &["x"]),
            "ValueError: PurePosixPath('/') has an empty name"
        );
        assert_eq!(call("a/b.txt", "with_stem", &["c"]), "a/c.txt");
        assert_eq!(call("/a/b/c", "relative_to", &["/a"]), "b/c");
        assert_eq!(call("/a", "relative_to", &["/a"]), ".");
        assert_eq!(call("a/b", "relative_to", &["."]), "a/b");
        assert_eq!(
            call("/a/b", "relative_to", &["/c"]),
            "ValueError: '/a/b' is not in the subpath of '/c'"
        );
        assert_eq!(call("a/b", "is_relative_to", &["a"]), "true");
        assert_eq!(call("a", "joinpath", &["b", "/c", "d"]), "/c/d");
    }
}
