//! Calls outside the analyzed code that give the same for the same
//! arguments (`ast.walk(tree)`, `json.loads(text)`): made again, they stand
//! for the value they gave before, so a version that keeps the result and
//! one that makes the call again read the same.

use super::*;
use std::rc::Rc;

/// Functions of the standard library that compute from their arguments
/// alone. A name ending in `.` stands for every function of that module.
const FROM_ARGUMENTS: &[&str] = &[
    "ast.dump",
    "ast.get_docstring",
    "ast.get_source_segment",
    "ast.iter_child_nodes",
    "ast.iter_fields",
    "ast.literal_eval",
    "ast.parse",
    "ast.unparse",
    "ast.walk",
    "base64.b32decode",
    "base64.b32encode",
    "base64.b64decode",
    "base64.b64encode",
    "base64.urlsafe_b64decode",
    "base64.urlsafe_b64encode",
    "binascii.",
    "dataclasses.fields",
    "datetime.date.fromisoformat",
    "datetime.datetime.fromisoformat",
    "datetime.datetime.strptime",
    "fnmatch.",
    "html.escape",
    "html.unescape",
    "inspect.getdoc",
    "inspect.getmembers",
    "inspect.getsource",
    "inspect.signature",
    "ipaddress.",
    "json.dumps",
    "json.loads",
    "math.",
    "mimetypes.guess_type",
    "re.compile",
    "re.escape",
    "shlex.join",
    "shlex.quote",
    "shlex.split",
    "struct.pack",
    "struct.unpack",
    "textwrap.",
    "typing.get_args",
    "typing.get_origin",
    "typing.get_type_hints",
    "unicodedata.",
    "urllib.parse.",
    "uuid.UUID",
    "zlib.crc32",
];

/// Most calls of one run that are kept.
const KEPT: usize = 64;

/// Such a call, by its text, and the names its result has.
pub(super) struct Repeated {
    call: String,
    origin: String,
    asked: String,
    /// The values from outside it was given.
    given: Vec<Rc<value::Object>>,
    /// What is kept with its result (see `value::set_opaque_args`).
    opaque: Option<Vec<Value>>,
}

/// The values from outside among the arguments of a call.
fn outside<'a>(
    args: &'a [Val],
    kwargs: &'a [(String, Val)],
) -> impl Iterator<Item = &'a Rc<value::Object>> {
    let all = args.iter().chain(kwargs.iter().map(|(_, v)| v)).flatten();
    all.filter_map(|v| match v {
        Value::Object(o) => Some(o),
        _ => None,
    })
}

fn from_arguments(name: &str) -> bool {
    FROM_ARGUMENTS
        .iter()
        .any(|n| *n == name || n.ends_with('.') && name.starts_with(n))
}

impl Interp<'_> {
    /// The text of the call `name(args)`, when it gives the same each time.
    pub(super) fn repeatable(
        &self,
        name: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Option<String> {
        let plain = |v: &Val| match v {
            Some(Value::Object(o)) => value::is_placeholder(&o.class) && value::writes(o).is_none(),
            Some(v) => value::described_by_text(v),
            None => false,
        };
        let all = || args.iter().chain(kwargs.iter().map(|(_, v)| v));
        (from_arguments(name) && all().all(plain))
            .then(|| format!("{name}({})", arguments_text(args, kwargs)))
    }

    /// What the call `call` gave before in this run.
    pub(super) fn given_before(&self, call: &str, args: &[Val], kwargs: &[(String, Val)]) -> Val {
        // The text of a made-up input is that of its class.
        let same = |r: &&Repeated| {
            r.call == call
                && r.given.len() == outside(args, kwargs).count()
                && (r.given.iter().zip(outside(args, kwargs))).all(|(a, b)| {
                    Rc::ptr_eq(a, b) || a.class == b.class && value::is_external(&a.class)
                })
        };
        let known = self.repeated.iter().find(same)?;
        let result = value::external_named(&known.origin, &known.asked);
        if let Some(kept) = &known.opaque {
            value::set_opaque_args(&result, kept.clone());
        }
        Some(result)
    }

    /// Keeps the names of what the call `call` gave.
    pub(super) fn keep_repeated(
        &mut self,
        call: String,
        names: (&str, &str),
        args: &[Val],
        kwargs: &[(String, Val)],
        opaque: Option<Vec<Value>>,
    ) {
        if self.repeated.len() >= KEPT {
            return;
        }
        let given = outside(args, kwargs).cloned().collect();
        self.repeated.push(Repeated {
            call,
            origin: names.0.to_owned(),
            asked: names.1.to_owned(),
            given,
            opaque,
        });
    }

    /// Another call outside the analyzed code may change what it is given
    /// or called on: calls on those values may give something else now.
    pub(super) fn forget_repeated(&mut self, name: &str, args: &[Val], kwargs: &[(String, Val)]) {
        if self.repeated.is_empty() {
            return;
        }
        let mut text = name.to_owned();
        for v in args.iter().chain(kwargs.iter().map(|(_, v)| v)).flatten() {
            text.push('\n');
            text.push_str(&v.to_string());
        }
        self.repeated.retain(|r| {
            let mut names = r.given.iter().map(|o| value::placeholder_label(&o.class));
            !names.any(|name| text.contains(name))
        });
    }
}
