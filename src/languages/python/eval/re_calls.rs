//! The `re` module on the matcher of [`crate::languages::python::regex`]:
//! module functions, `re.Pattern` and `re.Match` methods and attributes.

use super::*;
use crate::languages::python::regex::{self, Fail, Mode, Regex, Spans};
use crate::languages::python::value::MatchVal;
use std::rc::Rc;

/// `re` functions the evaluator computes.
pub const RE_CALLS: &[&str] = &[
    "re.compile",
    "re.match",
    "re.search",
    "re.fullmatch",
    "re.findall",
    "re.finditer",
    "re.sub",
    "re.subn",
    "re.split",
];

/// `re` flag constants.
pub(super) fn re_constant(full: &str) -> Option<Value> {
    let v = match full {
        "re.I" | "re.IGNORECASE" => regex::IGNORECASE,
        "re.L" | "re.LOCALE" => regex::LOCALE,
        "re.M" | "re.MULTILINE" => regex::MULTILINE,
        "re.S" | "re.DOTALL" => regex::DOTALL,
        "re.U" | "re.UNICODE" => regex::UNICODE,
        "re.X" | "re.VERBOSE" => regex::VERBOSE,
        "re.A" | "re.ASCII" => regex::ASCII,
        "re.NOFLAG" => 0,
        _ => return None,
    };
    Some(Value::Int(i64::from(v)))
}

fn raise(exc: &str, msg: impl Into<String>) -> Abort {
    Abort::Raise {
        exc: exc.into(),
        msg: msg.into(),
    }
}

/// Positional and keyword arguments by name, in order.
fn bind(
    func: &str,
    names: &[&str],
    required: usize,
    args: Vec<Value>,
    kwargs: Vec<(String, Value)>,
) -> R<Vec<Option<Value>>> {
    if args.len() > names.len() {
        return Err(raise(
            "TypeError",
            format!(
                "{func}() takes at most {} arguments ({} given)",
                names.len(),
                args.len()
            ),
        ));
    }
    let mut out: Vec<Option<Value>> = args.into_iter().map(Some).collect();
    out.resize(names.len(), None);
    for (k, v) in kwargs {
        let Some(i) = names.iter().position(|n| *n == k) else {
            return Err(raise(
                "TypeError",
                format!("{func}() got an unexpected keyword argument '{k}'"),
            ));
        };
        if out[i].is_some() {
            return Err(raise(
                "TypeError",
                format!("argument for {func}() given by name ('{k}') and position"),
            ));
        }
        out[i] = Some(v);
    }
    if let Some(i) = out[..required].iter().position(Option::is_none) {
        return Err(raise(
            "TypeError",
            format!("{func}() missing required argument '{}'", names[i]),
        ));
    }
    Ok(out)
}

fn int_arg(v: &Option<Value>, default: i64) -> R<Option<i64>> {
    match v {
        None => Ok(Some(default)),
        Some(Value::Int(i)) => Ok(Some(*i)),
        Some(Value::Bool(b)) => Ok(Some(i64::from(*b))),
        Some(other) => Err(raise(
            "TypeError",
            format!(
                "'{}' object cannot be interpreted as an integer",
                other.type_name()
            ),
        )),
    }
}

/// The text a pattern is matched against.
fn subject(v: &Value) -> R<(Rc<str>, Rc<[char]>)> {
    match v {
        Value::Str(s) => Ok((s.clone(), s.chars().collect())),
        other => Err(raise(
            "TypeError",
            format!(
                "expected string or bytes-like object, got '{}'",
                other.type_name()
            ),
        )),
    }
}

/// `pos`/`endpos` as CPython clamps them.
fn clamp(i: i64, len: usize) -> usize {
    if i < 0 { 0 } else { (i as usize).min(len) }
}

impl Interp<'_> {
    /// Run the matcher with the remaining step budget.
    fn re_run<T>(&mut self, f: impl FnOnce(&mut u64) -> Result<T, Fail>) -> R<Result<T, String>> {
        let left = self.limits.max_steps.saturating_sub(self.steps);
        let mut budget = left.min(5_000_000);
        let start = budget;
        let r = f(&mut budget);
        self.steps += start - budget;
        match r {
            Ok(v) => Ok(Ok(v)),
            Err(Fail::Unsupported(u)) => Ok(Err(u.0)),
            Err(Fail::Budget) => Err(Abort::Budget(
                "a regular expression ran over the step budget".into(),
            )),
        }
    }

    fn re_compile(&mut self, pattern: &Value, flags: i64) -> R<Option<Rc<Regex>>> {
        match pattern {
            Value::Pattern(r) => {
                if flags != 0 {
                    return Err(raise(
                        "ValueError",
                        "cannot process flags argument with a compiled pattern",
                    ));
                }
                Ok(Some(r.clone()))
            }
            Value::Str(s) => {
                let Ok(flags) = u32::try_from(flags) else {
                    self.unknown(
                        "these regular expression flags are outside the simulation subset",
                    );
                    return Ok(None);
                };
                match regex::compile(s, flags) {
                    Ok(r) => Ok(Some(Rc::new(r))),
                    Err(why) => {
                        self.unknown(format!("re: {why}"));
                        Ok(None)
                    }
                }
            }
            other => Err(raise(
                "TypeError",
                format!(
                    "first argument must be string or compiled pattern, not {}",
                    other.type_name()
                ),
            )),
        }
    }

    pub(super) fn re_call(
        &mut self,
        name: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
        depth: usize,
    ) -> R<Val> {
        let func = name.trim_start_matches("re.");
        let (names, required): (&[&str], usize) = match func {
            "compile" => (&["pattern", "flags"], 1),
            "sub" | "subn" => (&["pattern", "repl", "string", "count", "flags"], 3),
            "split" => (&["pattern", "string", "maxsplit", "flags"], 2),
            _ => (&["pattern", "string", "flags"], 2),
        };
        let a = bind(func, names, required, args, kwargs)?;
        let flag_slot = names.iter().position(|n| *n == "flags").unwrap_or(1);
        let Some(flags) = int_arg(&a[flag_slot], 0)? else {
            return Ok(None);
        };
        let pattern = a[0].clone().unwrap_or(Value::None);
        let Some(re) = self.re_compile(&pattern, flags)? else {
            return Ok(None);
        };
        if func == "compile" {
            return Ok(Some(Value::Pattern(re)));
        }
        let rest: Vec<Value> = a[1..]
            .iter()
            .enumerate()
            .filter(|(i, _)| i + 1 != flag_slot)
            .map_while(|(_, v)| v.clone())
            .collect();
        self.pattern_method(&re, func, rest, Vec::new(), depth)
    }

    /// A method of a compiled pattern.
    pub(super) fn pattern_method(
        &mut self,
        re: &Rc<Regex>,
        method: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
        depth: usize,
    ) -> R<Val> {
        // Text from outside the analyzed code: a value named by the
        // pattern and the call, like the text of such values.
        let at = match method {
            "match" | "search" | "fullmatch" | "findall" | "finditer" | "split" => Some(0),
            "sub" | "subn" => Some(1),
            _ => None,
        };
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
        if let Some(at) = at
            && kwargs.is_empty()
            && args.get(at).is_some_and(outside)
            && args
                .iter()
                .all(|a| outside(a) || matches!(a, Value::Str(_) | Value::Int(_)))
        {
            let mut pieces = vec![Value::Pattern(re.clone())];
            pieces.extend(args);
            return Ok(self.external_text(&format!("re.{method}"), pieces));
        }
        match method {
            "match" | "search" | "fullmatch" | "findall" | "finditer" => {
                let a = bind(method, &["string", "pos", "endpos"], 1, args, kwargs)?;
                let (string, text) = subject(a[0].as_ref().unwrap_or(&Value::None))?;
                let (Some(pos), Some(endpos)) = (int_arg(&a[1], 0)?, int_arg(&a[2], i64::MAX)?)
                else {
                    return Ok(None);
                };
                let (pos, endpos) = (clamp(pos, text.len()), clamp(endpos, text.len()));
                let mk = |spans: Spans| {
                    Value::Match(Rc::new(MatchVal {
                        re: re.clone(),
                        string: string.clone(),
                        text: text.clone(),
                        spans,
                        pos,
                        endpos,
                    }))
                };
                match method {
                    "findall" | "finditer" => {
                        let sub: Vec<char> = text[..endpos.max(pos)].to_vec();
                        let r = self.re_run(|b| find_from(re, &sub, pos, b))?;
                        let all = match r {
                            Ok(all) => all,
                            Err(why) => return Ok(self.unknown(format!("re: {why}"))),
                        };
                        if method == "finditer" {
                            let items = all.into_iter().map(mk).collect();
                            return Ok(Some(Value::generator(
                                "finditer",
                                items,
                                value::GenEnd::Done,
                            )));
                        }
                        let items = all
                            .iter()
                            .map(|spans| findall_item(re, &text, spans))
                            .collect();
                        Ok(Some(Value::list(items)))
                    }
                    _ => {
                        let mode = match method {
                            "match" => Mode::Match,
                            "fullmatch" => Mode::Full,
                            _ => Mode::Search,
                        };
                        let r = self.re_run(|b| re.find(&text, pos, endpos, mode, None, b))?;
                        match r {
                            Ok(Some(spans)) => Ok(Some(mk(spans))),
                            Ok(None) => Ok(Some(Value::None)),
                            Err(why) => Ok(self.unknown(format!("re: {why}"))),
                        }
                    }
                }
            }
            "sub" | "subn" => {
                let a = bind(method, &["repl", "string", "count"], 2, args, kwargs)?;
                let repl = a[0].clone().unwrap_or(Value::None);
                let (string, text) = subject(a[1].as_ref().unwrap_or(&Value::None))?;
                let Some(count) = int_arg(&a[2], 0)? else {
                    return Ok(None);
                };
                let limit = usize::try_from(count.max(0)).unwrap_or(usize::MAX);
                let r = self.re_run(|b| re.find_all(&text, limit, b))?;
                let all = match r {
                    Ok(all) => all,
                    Err(why) => return Ok(self.unknown(format!("re: {why}"))),
                };
                let template = match &repl {
                    Value::Str(t) => match parse_template(re, t) {
                        Ok(t) => Some(t),
                        Err(why) => return Ok(self.unknown(format!("re: {why}"))),
                    },
                    Value::Func(_) | Value::Class(_) => None,
                    other => {
                        return Err(raise(
                            "TypeError",
                            format!("expected str instance, {} found", other.type_name()),
                        ));
                    }
                };
                let mut out = String::new();
                let mut last = 0;
                let n = all.len();
                for spans in all {
                    let (s, e) = (spans[0].unwrap_or(0), spans[1].unwrap_or(0));
                    out.extend(&text[last..s]);
                    match &template {
                        Some(t) => out.push_str(&expand(t, &text, &spans)),
                        None => {
                            self.step()?;
                            let m = Value::Match(Rc::new(MatchVal {
                                re: re.clone(),
                                string: string.clone(),
                                text: text.clone(),
                                spans: spans.clone(),
                                pos: 0,
                                endpos: text.len(),
                            }));
                            match self.call_value(&repl, vec![Some(m)], Vec::new(), depth + 1)? {
                                Some(Value::Str(r)) => out.push_str(&r),
                                Some(other) => {
                                    return Err(raise(
                                        "TypeError",
                                        format!(
                                            "expected str instance, {} found",
                                            other.type_name()
                                        ),
                                    ));
                                }
                                None => return Ok(None),
                            }
                        }
                    }
                    last = e;
                }
                out.extend(&text[last..]);
                let s = Value::str(&out);
                Ok(Some(if method == "subn" {
                    Value::tuple(vec![s, Value::Int(n as i64)])
                } else {
                    s
                }))
            }
            "split" => {
                let a = bind(method, &["string", "maxsplit"], 1, args, kwargs)?;
                let (_, text) = subject(a[0].as_ref().unwrap_or(&Value::None))?;
                let Some(maxsplit) = int_arg(&a[1], 0)? else {
                    return Ok(None);
                };
                if maxsplit < 0 {
                    return Ok(Some(Value::list(vec![Value::str(
                        &text.iter().collect::<String>(),
                    )])));
                }
                let r = self.re_run(|b| re.find_all(&text, maxsplit as usize, b))?;
                let all = match r {
                    Ok(all) => all,
                    Err(why) => return Ok(self.unknown(format!("re: {why}"))),
                };
                let mut out = Vec::new();
                let mut last = 0;
                for spans in all {
                    let (s, e) = (spans[0].unwrap_or(0), spans[1].unwrap_or(0));
                    out.push(Value::str(&text[last..s].iter().collect::<String>()));
                    for g in 1..=re.groups {
                        out.push(group_value(&text, &spans, g).unwrap_or(Value::None));
                    }
                    last = e;
                }
                out.push(Value::str(&text[last..].iter().collect::<String>()));
                Ok(Some(Value::list(out)))
            }
            other => Ok(self.unknown(format!(
                "re.Pattern.{other}() is outside the simulation subset"
            ))),
        }
    }

    /// A method of a match.
    pub(super) fn match_method(
        &mut self,
        m: &Rc<MatchVal>,
        method: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
    ) -> R<Val> {
        let index = |g: &Value| -> R<usize> {
            let i = match g {
                Value::Int(i) if *i >= 0 && (*i as usize) <= m.re.groups => Some(*i as usize),
                Value::Bool(b) => Some(usize::from(*b)),
                Value::Str(name) => m.re.group_index(name),
                _ => None,
            };
            i.ok_or_else(|| raise("IndexError", "no such group"))
        };
        let get = |g: usize| group_value(&m.text, &m.spans, g);
        match method {
            "group" => {
                if !kwargs.is_empty() {
                    return Err(raise("TypeError", "group() takes no keyword arguments"));
                }
                match args.as_slice() {
                    [] => Ok(Some(get(0).unwrap_or(Value::None))),
                    [g] => Ok(Some(get(index(g)?).unwrap_or(Value::None))),
                    many => {
                        let mut out = Vec::new();
                        for g in many {
                            out.push(get(index(g)?).unwrap_or(Value::None));
                        }
                        Ok(Some(Value::tuple(out)))
                    }
                }
            }
            "groups" | "groupdict" => {
                let a = bind(method, &["default"], 0, args, kwargs)?;
                let default = a[0].clone().unwrap_or(Value::None);
                if method == "groups" {
                    let out = (1..=m.re.groups)
                        .map(|g| get(g).unwrap_or_else(|| default.clone()))
                        .collect();
                    return Ok(Some(Value::tuple(out)));
                }
                let out =
                    m.re.names
                        .iter()
                        .map(|(n, g)| (Value::str(n), get(*g).unwrap_or_else(|| default.clone())))
                        .collect();
                Ok(Some(Value::dict(out)))
            }
            "start" | "end" | "span" => {
                if !kwargs.is_empty() {
                    return Err(raise(
                        "TypeError",
                        format!("{method}() takes no keyword arguments"),
                    ));
                }
                let g = match args.as_slice() {
                    [] => 0,
                    [g] => index(g)?,
                    _ => {
                        return Err(raise(
                            "TypeError",
                            format!("{method} expected at most 1 argument, got {}", args.len()),
                        ));
                    }
                };
                let (s, e) = match (m.spans[2 * g], m.spans[2 * g + 1]) {
                    (Some(s), Some(e)) => (s as i64, e as i64),
                    _ => (-1, -1),
                };
                Ok(Some(match method {
                    "start" => Value::Int(s),
                    "end" => Value::Int(e),
                    _ => Value::tuple(vec![Value::Int(s), Value::Int(e)]),
                }))
            }
            "expand" => {
                let a = bind(method, &["template"], 1, args, kwargs)?;
                let Some(Value::Str(t)) = &a[0] else {
                    return Ok(self.unknown("Match.expand() of a non-str template"));
                };
                match parse_template(&m.re, t) {
                    Ok(t) => Ok(Some(Value::str(&expand(&t, &m.text, &m.spans)))),
                    Err(why) => Ok(self.unknown(format!("re: {why}"))),
                }
            }
            "__getitem__" => match args.as_slice() {
                [g] => Ok(Some(get(index(g)?).unwrap_or(Value::None))),
                _ => Err(raise("TypeError", "expected 1 argument")),
            },
            other => Ok(self.unknown(format!(
                "re.Match.{other}() is outside the simulation subset"
            ))),
        }
    }
}

/// `pattern.attr` and `match.attr`.
pub(super) fn re_attribute(v: &Value, attr: &str) -> Option<Value> {
    match v {
        Value::Pattern(r) => Some(match attr {
            "pattern" => Value::str(&r.pattern),
            "flags" => Value::Int(i64::from(r.flags)),
            "groups" => Value::Int(r.groups as i64),
            "groupindex" => Value::dict(
                r.names
                    .iter()
                    .map(|(n, g)| (Value::str(n), Value::Int(*g as i64)))
                    .collect(),
            ),
            _ => return None,
        }),
        Value::Match(m) => Some(match attr {
            "string" => Value::Str(m.string.clone()),
            "re" => Value::Pattern(m.re.clone()),
            "pos" => Value::Int(m.pos as i64),
            "endpos" => Value::Int(m.endpos as i64),
            _ => return None,
        }),
        _ => None,
    }
}

fn group_value(text: &[char], spans: &Spans, g: usize) -> Option<Value> {
    match (spans.get(2 * g)?, spans.get(2 * g + 1)?) {
        (Some(s), Some(e)) => Some(Value::str(&text[*s..*e].iter().collect::<String>())),
        _ => None,
    }
}

/// `findall` and `finditer` from `pos` (the text is already cut at
/// `endpos`).
fn find_from(re: &Regex, text: &[char], pos: usize, budget: &mut u64) -> Result<Vec<Spans>, Fail> {
    let mut out = Vec::new();
    let mut at = pos;
    let mut refuse = None;
    while at <= text.len() {
        let Some(m) = re.find(text, at, text.len(), Mode::Search, refuse, budget)? else {
            break;
        };
        let (s, e) = (m[0].unwrap_or(at), m[1].unwrap_or(at));
        refuse = (s == e).then_some(e);
        at = e;
        out.push(m);
    }
    Ok(out)
}

/// One item of `findall`: the match, its only group, or a tuple of groups
/// (`''` for groups that did not take part).
fn findall_item(re: &Regex, text: &[char], spans: &Spans) -> Value {
    let text_of = |g| group_value(text, spans, g).unwrap_or_else(|| Value::str(""));
    match re.groups {
        0 => text_of(0),
        1 => text_of(1),
        n => Value::tuple((1..=n).map(text_of).collect()),
    }
}

enum Piece {
    Text(String),
    Group(usize),
}

/// A replacement template: text and group references.
fn parse_template(re: &Regex, t: &str) -> Result<Vec<Piece>, String> {
    let chars: Vec<char> = t.chars().collect();
    let mut out = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    let group = |g: usize| -> Result<usize, String> {
        if g <= re.groups {
            Ok(g)
        } else {
            Err("an invalid group reference in the template is a pattern error".into())
        }
    };
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c != '\\' {
            text.push(c);
            continue;
        }
        let Some(&e) = chars.get(i) else {
            return Err("a trailing backslash in the template is a pattern error".into());
        };
        i += 1;
        let piece = match e {
            'g' => {
                if chars.get(i) != Some(&'<') {
                    return Err("a bad \\g reference is a pattern error".into());
                }
                let close = chars[i..]
                    .iter()
                    .position(|&x| x == '>')
                    .ok_or("an unterminated group name is a pattern error")?;
                let name: String = chars[i + 1..i + close].iter().collect();
                i += close + 1;
                let g = if !name.is_empty() && name.chars().all(|x| x.is_ascii_digit()) {
                    name.parse::<usize>()
                        .map_err(|_| "a bad group number".to_owned())?
                } else {
                    re.group_index(&name)
                        .ok_or("an unknown group name in the template is a pattern error")?
                };
                Some(group(g)?)
            }
            '1'..='9' => {
                let mut g = e.to_digit(10).unwrap_or(0) as usize;
                if let Some(d) = chars.get(i).and_then(|d| d.to_digit(10)) {
                    if chars.get(i + 1).is_some_and(|x| x.is_digit(8)) && e <= '7' && d <= 7 {
                        return Err(
                            "octal escapes in templates are outside the simulation subset".into(),
                        );
                    }
                    g = g * 10 + d as usize;
                    i += 1;
                }
                Some(group(g)?)
            }
            'n' => {
                text.push('\n');
                None
            }
            't' => {
                text.push('\t');
                None
            }
            'r' => {
                text.push('\r');
                None
            }
            'f' => {
                text.push('\x0c');
                None
            }
            'v' => {
                text.push('\x0b');
                None
            }
            'a' => {
                text.push('\x07');
                None
            }
            'b' => {
                text.push('\x08');
                None
            }
            '\\' => {
                text.push('\\');
                None
            }
            e if e.is_ascii_alphanumeric() => {
                return Err(format!(
                    "the template escape \\{e} is outside the simulation subset"
                ));
            }
            e => {
                // Other escapes stay as written.
                text.push('\\');
                text.push(e);
                None
            }
        };
        if let Some(g) = piece {
            if !text.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut text)));
            }
            out.push(Piece::Group(g));
        }
    }
    if !text.is_empty() {
        out.push(Piece::Text(text));
    }
    Ok(out)
}

/// A template filled in (groups that did not take part are empty).
fn expand(t: &[Piece], text: &[char], spans: &Spans) -> String {
    let mut out = String::new();
    for p in t {
        match p {
            Piece::Text(s) => out.push_str(s),
            Piece::Group(g) => {
                if let (Some(Some(s)), Some(Some(e))) = (spans.get(2 * g), spans.get(2 * g + 1)) {
                    out.extend(&text[*s..*e]);
                }
            }
        }
    }
    out
}
