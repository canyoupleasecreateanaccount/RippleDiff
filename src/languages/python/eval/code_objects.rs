//! What a call of a function uses of the function object: code may set
//! `f.__defaults__`, `f.__kwdefaults__` and `f.__code__`. And the
//! attributes of code objects and of other objects of the standard library.

use super::value::{self, FuncVal, Object, Value};
use super::{Interp, LOGGER_NOOPS, LOGGER_STATE, Val, builtin_func};

/// The attributes of a function a call of it uses.
const CALL_PARTS: [&str; 3] = ["__code__", "__defaults__", "__kwdefaults__"];

/// The class of `f.__code__`.
pub(super) const CODE: &str = "types.CodeType";

/// Hidden attributes of a code object: the function it was read from, and
/// whether `replace()` changed what it does.
const FUNCTION: &str = "(function)";
const REPLACED: &str = "(replaced)";

/// The parameters whose defaults code has set, with the default each has
/// now (`Some(None)`: one that is not known), or that it has none.
pub(super) type Defaults = Vec<(String, Option<Val>)>;

/// The names of the attributes of objects of the standard library the run
/// makes, without those with two underscores (CPython 3.13).
pub(super) fn library_attrs(class: &str) -> Option<&'static [&'static str]> {
    Some(match class {
        "logging.Logger" => &[
            "_cache",
            "_log",
            "addFilter",
            "addHandler",
            "callHandlers",
            "critical",
            "debug",
            "disabled",
            "error",
            "exception",
            "fatal",
            "filter",
            "filters",
            "findCaller",
            "getChild",
            "getChildren",
            "getEffectiveLevel",
            "handle",
            "handlers",
            "hasHandlers",
            "info",
            "isEnabledFor",
            "level",
            "log",
            "makeRecord",
            "manager",
            "name",
            "parent",
            "propagate",
            "removeFilter",
            "removeHandler",
            "root",
            "setLevel",
            "warn",
            "warning",
        ],
        "threading.Lock" => &[
            "_at_fork_reinit",
            "acquire",
            "acquire_lock",
            "locked",
            "locked_lock",
            "release",
            "release_lock",
        ],
        "threading.RLock" => &[
            "_acquire_restore",
            "_at_fork_reinit",
            "_is_owned",
            "_recursion_count",
            "_release_save",
            "acquire",
            "release",
        ],
        "warnings.catch_warnings" => &["_entered", "_filter", "_module", "_record"],
        "contextlib.nullcontext" => &["_abc_impl", "enter_result"],
        "contextlib.suppress" => &["_abc_impl", "_exceptions"],
        "asyncio.Lock" => &[
            "_get_loop",
            "_locked",
            "_loop",
            "_waiters",
            "_wake_up_first",
            "acquire",
            "locked",
            "release",
        ],
        "asyncio.Event" => &[
            "_get_loop",
            "_loop",
            "_value",
            "_waiters",
            "clear",
            "is_set",
            "set",
            "wait",
        ],
        "asyncio.Semaphore" => &[
            "_get_loop",
            "_loop",
            "_value",
            "_waiters",
            "_wake_up_next",
            "acquire",
            "locked",
            "release",
        ],
        "asyncio.BoundedSemaphore" => &[
            "_bound_value",
            "_get_loop",
            "_loop",
            "_value",
            "_waiters",
            "_wake_up_next",
            "acquire",
            "locked",
            "release",
        ],
        "io.StringIO" => &[
            "_checkClosed",
            "_checkReadable",
            "_checkSeekable",
            "_checkWritable",
            "close",
            "closed",
            "detach",
            "encoding",
            "errors",
            "fileno",
            "flush",
            "getvalue",
            "isatty",
            "line_buffering",
            "newlines",
            "read",
            "readable",
            "readline",
            "readlines",
            "seek",
            "seekable",
            "tell",
            "truncate",
            "writable",
            "write",
            "writelines",
        ],
        "io.BytesIO" => &[
            "_checkClosed",
            "_checkReadable",
            "_checkSeekable",
            "_checkWritable",
            "close",
            "closed",
            "detach",
            "fileno",
            "flush",
            "getbuffer",
            "getvalue",
            "isatty",
            "read",
            "read1",
            "readable",
            "readinto",
            "readinto1",
            "readline",
            "readlines",
            "seek",
            "seekable",
            "tell",
            "truncate",
            "writable",
            "write",
            "writelines",
        ],
        CODE => &[
            "_co_code_adaptive",
            "_varname_from_oparg",
            "co_argcount",
            "co_cellvars",
            "co_code",
            "co_consts",
            "co_exceptiontable",
            "co_filename",
            "co_firstlineno",
            "co_flags",
            "co_freevars",
            "co_kwonlyargcount",
            "co_lines",
            "co_linetable",
            "co_lnotab",
            "co_name",
            "co_names",
            "co_nlocals",
            "co_positions",
            "co_posonlyargcount",
            "co_qualname",
            "co_stacksize",
            "co_varnames",
            "replace",
        ],
        "traceback" => &["tb_frame", "tb_lasti", "tb_lineno", "tb_next"],
        _ => return None,
    })
}

impl Interp<'_> {
    /// Whether setting `name` on a function changes what calls of it do.
    pub(super) fn note_part(&mut self, name: &str) {
        self.parts_set |= CALL_PARTS.contains(&name);
    }

    /// The defaults code has set on `f`; why they, or the code a call
    /// runs, are not known.
    pub(super) fn set_defaults(&mut self, f: &FuncVal) -> Result<Defaults, String> {
        if !self.parts_set {
            return Ok(Vec::new());
        }
        if self.one_function(f) {
            return self.set_defaults_of(&f.symbol);
        }
        let parts = CALL_PARTS.map(|n| f.attr(n).map(Some));
        self.defaults_from(&f.symbol, parts, f.lambda.is_some())
    }

    /// The same for the function `symbol` of a module or a class.
    pub(super) fn set_defaults_of(&mut self, symbol: &str) -> Result<Defaults, String> {
        let parts = CALL_PARTS.map(|n| self.stored_in(symbol, n, None));
        self.defaults_from(symbol, parts, false)
    }

    fn defaults_from(
        &mut self,
        symbol: &str,
        [code, positional, keyword]: [Option<Val>; 3],
        lambda: bool,
    ) -> Result<Defaults, String> {
        let why = |part: &str| {
            format!("{symbol}.{part} was set to a value that is outside the simulation subset")
        };
        let same = |o: &Object| {
            o.class == CODE
                && o.get(REPLACED).is_none()
                && matches!(o.get(FUNCTION), Some(Value::Str(s)) if &*s == symbol)
        };
        match code {
            None => {}
            Some(Some(Value::Object(o))) if same(&o) => {}
            Some(_) => return Err(why("__code__")),
        }
        if positional.is_none() && keyword.is_none() {
            return Ok(Vec::new());
        }
        let Some((def, ..)) = self.snap.function(symbol).filter(|_| !lambda) else {
            return Err(why("__defaults__"));
        };
        let mut out = Vec::new();
        if let Some(set) = positional {
            let given = match set {
                Some(Value::None) => Vec::new(),
                Some(Value::Tuple(t)) => t.iter().cloned().collect(),
                _ => return Err(why("__defaults__")),
            };
            let p = &def.parameters;
            let names: Vec<&str> = p
                .posonlyargs
                .iter()
                .chain(&p.args)
                .map(|p| p.parameter.name.as_str())
                .collect();
            let Some(first) = names.len().checked_sub(given.len()) else {
                return Err(why("__defaults__"));
            };
            for (i, name) in names.into_iter().enumerate() {
                let v = i.checked_sub(first).map(|i| Some(given[i].clone()));
                out.push((name.to_owned(), v));
            }
        }
        if let Some(set) = keyword {
            let given: Vec<(Value, Value)> = match set {
                Some(Value::None) => Vec::new(),
                Some(Value::Dict(d)) => d.borrow().iter().cloned().collect(),
                _ => return Err(why("__kwdefaults__")),
            };
            for p in &def.parameters.kwonlyargs {
                let name = p.parameter.name.as_str();
                let is = |k: &Value| matches!(k, Value::Str(s) if &**s == name);
                let v = given.iter().find(|(k, _)| is(k));
                out.push((name.to_owned(), v.map(|(_, v)| Some(v.clone()))));
            }
        }
        Ok(out)
    }

    /// Notes on a new code object which function it is of.
    pub(super) fn note_function(o: &Object, symbol: &str) {
        o.set(FUNCTION, Value::str(symbol));
    }

    /// `code.co_filename`, `code.co_firstlineno`: where the function is
    /// written is no part of what it does, so both come from outside.
    fn code_attribute(&mut self, o: &Object, name: &str) -> Option<Val> {
        let Some(Value::Str(symbol)) = o.get(FUNCTION) else {
            return None;
        };
        matches!(name, "co_filename" | "co_firstlineno")
            .then(|| self.external_name(&format!("{symbol}.__code__.{name}")))
    }

    /// `code.replace(co_name=...)`: a copy with other values.
    pub(super) fn replaced_code(&mut self, o: &Object, kwargs: &[(String, Val)]) -> Val {
        let made = value::plain_object(CODE);
        let Value::Object(new) = &made else {
            unreachable!()
        };
        for (name, v) in o.attrs.borrow().iter() {
            new.set(name, v.clone());
        }
        for (name, why) in o.unknown_list() {
            new.set_unknown(&name, why);
        }
        for (name, v) in kwargs {
            let known = library_attrs(CODE).is_some_and(|a| a.contains(&name.as_str()));
            if !known || !name.starts_with("co_") {
                return self.unknown(format!(
                    "replace({name}=...) of a code object is outside the simulation subset"
                ));
            }
            let told = ["co_name", "co_qualname", "co_filename", "co_firstlineno"];
            if !told.contains(&name.as_str()) {
                new.set(REPLACED, Value::Bool(true));
            }
            match v {
                Some(v) => new.set(name, v.clone()),
                None => new.set_unknown(name, "it was replaced by an unknown value".into()),
            }
        }
        Some(made)
    }

    /// The attribute `name` of an object of the standard library the run
    /// made, which has no value for it. `None`: the object has none.
    pub(super) fn library_attribute(&mut self, o: &Object, name: &str) -> Option<Val> {
        if o.class == CODE
            && let Some(v) = self.code_attribute(o, name)
        {
            return Some(v);
        }
        if o.class == "logging.Logger" {
            // `writer(log.debug)`: a logging method held in a value logs
            // nothing the run follows, as when called.
            if LOGGER_NOOPS.contains(&name) {
                return Some(Some(builtin_func(&format!("logging.Logger.{name}"))));
            }
            // What a program set up (`log.handlers`, `log.level`): not
            // known, the same for the same logger.
            if LOGGER_STATE.contains(&name) {
                let of = match o.get("name") {
                    Some(Value::Str(n)) => format!("logging.getLogger('{n}').{name}"),
                    _ => format!("logging.Logger.{name}"),
                };
                return Some(self.external_name(&of));
            }
        }
        if self.library_lacks(o, name) {
            return None;
        }
        Some(self.unknown(format!(
            "attribute .{name} of a {} is outside the simulation subset",
            o.class
        )))
    }

    /// Whether an object of the standard library surely has no attribute
    /// `name`.
    fn library_lacks(&self, o: &Object, name: &str) -> bool {
        if o.class == "logging.Logger" {
            return !name.starts_with("__") && self.added_to_loggers(name);
        }
        !super::is_opaque_stdlib_object(&o.class)
            || library_attrs(&o.class).is_some_and(|a| !a.contains(&name))
    }
}

/// Whether the import of a module sets a part of a function calls use.
pub(super) fn set_at_import(snap: &dyn super::SimEnv) -> bool {
    let names = &snap.enums().class_changed_names;
    CALL_PARTS.iter().any(|n| names.contains(*n))
}
