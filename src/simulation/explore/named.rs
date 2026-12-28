//! Kinds of values by the names they have (`url`, `retries`, `is_open`),
//! for parameters, attributes and keys nothing else tells about.

use super::*;

/// The type tag that `name` suggests.
pub(super) fn kind_by_name(name: &str) -> Option<&'static str> {
    let name = name.trim_start_matches('_').to_ascii_lowercase();
    let words: Vec<&str> = name.split('_').filter(|w| !w.is_empty()).collect();
    let (first, last) = (*words.first()?, *words.last()?);
    // `is_open`, `use_cache`; not `use` or `with` alone.
    let asks = matches!(
        first,
        "is" | "has" | "use" | "should" | "enable" | "enabled" | "allow" | "can" | "skip" | "no"
    );
    let flag = matches!(
        name.as_str(),
        "verbose"
            | "debug"
            | "force"
            | "dry_run"
            | "quiet"
            | "recursive"
            | "strict"
            | "enabled"
            | "disabled"
            | "inplace"
            | "overwrite"
    );
    if flag || asks && words.len() > 1 {
        return Some("bool");
    }
    let text = matches!(
        last,
        "url"
            | "uri"
            | "path"
            | "name"
            | "filename"
            | "dirname"
            | "filepath"
            | "dir"
            | "directory"
            | "folder"
            | "text"
            | "title"
            | "message"
            | "msg"
            | "prompt"
            | "token"
            | "username"
            | "password"
            | "email"
            | "host"
            | "hostname"
            | "query"
            | "pattern"
            | "prefix"
            | "suffix"
            | "label"
            | "description"
            | "slug"
            | "lang"
            | "language"
            | "locale"
            | "command"
            | "cmd"
            | "sql"
            | "address"
            | "symbol"
            | "extension"
            | "ext"
            | "word"
            | "sentence"
            | "string"
            | "status"
            | "encoding"
            | "branch"
            | "repo"
    );
    if text {
        return Some("str");
    }
    let number = matches!(
        last,
        "n" | "num"
            | "count"
            | "counts"
            | "size"
            | "limit"
            | "offset"
            | "port"
            | "timeout"
            | "seconds"
            | "minutes"
            | "hours"
            | "days"
            | "width"
            | "height"
            | "idx"
            | "length"
            | "depth"
            | "steps"
            | "epoch"
            | "epochs"
            | "year"
            | "month"
            | "day"
            | "age"
            | "retries"
            | "attempts"
            | "attempt"
            | "total"
            | "capacity"
            | "duration"
    ) || matches!(first, "num" | "max" | "min" | "n") && words.len() > 1;
    number.then_some("int")
}

/// `candidates`, where `name` says what comes first for a value nothing
/// else tells about; some values of other kinds follow.
pub(super) fn candidates_named(
    ty: Option<&str>,
    name: &str,
    lits: &Literals,
    cap: usize,
    envs: &[&dyn SimEnv],
) -> Option<Vec<Value>> {
    let any = candidates(ty, lits, cap, envs)?;
    let Some(kind) = kind_by_name(name).filter(|_| ty.is_none()) else {
        return Some(any);
    };
    let mut out = candidates(Some(kind), lits, cap - cap / 4, envs)?;
    let of = std::mem::discriminant::<Value>;
    let others: Vec<Value> = (any.into_iter())
        .filter(|v| out.iter().all(|o| of(o) != of(v)))
        .take(cap / 4)
        .collect();
    out.extend(others);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_tell_the_kind_of_value() {
        for (name, kind) in [
            ("url", Some("str")),
            ("base_url", Some("str")),
            ("_file_path", Some("str")),
            ("max_items", Some("int")),
            ("max", None),
            ("retries", Some("int")),
            ("is_open", Some("bool")),
            ("use", None),
            ("data", None),
            ("n", Some("int")),
            ("_", None),
            ("", None),
        ] {
            assert_eq!(kind_by_name(name), kind, "{name}");
        }
        let lits = Literals::default();
        let url = candidates_named(None, "url", &lits, 8, &[]).unwrap();
        assert!(matches!(url[0], Value::Str(_)), "{url:?}");
        assert!(url.iter().any(|v| !matches!(v, Value::Str(_))));
        let typed = candidates_named(Some("int"), "url", &lits, 8, &[]).unwrap();
        assert!(typed.iter().all(|v| matches!(v, Value::Int(_))));
    }
}
