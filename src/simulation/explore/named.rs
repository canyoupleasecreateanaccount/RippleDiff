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

pub(super) fn may_be_text(ty: Option<&str>) -> bool {
    ty.is_none_or(|t| t.trim_start_matches("optional:") == "str")
}

/// Names of encodings, then `values`.
pub(super) fn encodings_first(values: Vec<Value>, cap: usize) -> Vec<Value> {
    let mut out: Vec<Value> = ["utf-8", "latin-1", "ascii"].map(Value::str).into();
    for v in values {
        push(&mut out, v);
    }
    out.truncate(cap.max(3));
    out
}

/// Whether `function` gives `param` to a call as the name of an encoding
/// (`text.encode(param)`, `open(path, encoding=param)`).
pub(super) fn names_encoding(function: &StmtFunctionDef, param: &str) -> bool {
    struct Uses<'a> {
        param: &'a str,
        found: bool,
    }
    impl Visitor<'_> for Uses<'_> {
        fn visit_expr(&mut self, expr: &Expr) {
            if let Expr::Call(c) = expr {
                let is_param = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == self.param);
                let coded = matches!(c.func.as_ref(),
                    Expr::Attribute(a) if matches!(a.attr.as_str(), "encode" | "decode"));
                self.found |= coded && c.arguments.args.first().is_some_and(is_param)
                    || c.arguments.keywords.iter().any(|k| {
                        k.arg.as_ref().is_some_and(|a| a.as_str() == "encoding")
                            && is_param(&k.value)
                    });
            }
            walk_expr(self, expr);
        }
    }
    let mut uses = Uses {
        param,
        found: false,
    };
    uses.visit_body(&function.body);
    uses.found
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
    let last = name.rsplit('_').next().unwrap_or(name).to_ascii_lowercase();
    if matches!(&*last, "encoding" | "charset" | "codec") && may_be_text(ty) {
        return Some(encodings_first(any, cap));
    }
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
