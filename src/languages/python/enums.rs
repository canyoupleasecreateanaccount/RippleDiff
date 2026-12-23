//! Names a function can read without running module code: Enum classes
//! and module constants of a snapshot, and the imports that refer to them.
//!
//! A module constant is a top-level name assigned exactly once, directly in
//! the module body, to a literal or an expression of literals and earlier
//! constants, and never declared `global` or deleted anywhere in the module.
//!
//! An Enum class is a module-level class whose bases resolve to
//! `enum.Enum`, `enum.IntEnum` or `enum.StrEnum` (optionally with an `int`
//! or `str` mixin), or to another Enum class without members. Members are
//! class-body assignments of literals or `auto()`; a member whose value
//! equals an earlier one is an alias of it, as in CPython. Names are
//! resolved through module-level imports and class definitions only:
//! nothing is executed.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{self as ast, Expr, Number, Stmt, UnaryOp};
use serde::{Deserialize, Serialize};

use super::ParsedModule;
use super::value::{EnumKind, EnumMember, Value, equals};

/// A member value as stored in a slice bundle.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum Lit {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Lit>),
    Tuple(Vec<Lit>),
    Dict(Vec<(Lit, Lit)>),
    /// `Decimal` by its string form.
    Decimal(String),
    /// An int beyond i64, as decimal digits.
    BigInt(String),
    Date(i32, u32, u32),
    /// Year, month, day, hour, minute, second, microsecond.
    DateTime([i64; 7]),
    /// Days, seconds, microseconds.
    TimeDelta([i64; 3]),
    /// A set (false) or frozenset (true) of unique items.
    Set(Vec<Lit>, bool),
    /// A builtin type as a value (`string_types = (str,)`).
    Class(String),
    /// A member of an Enum class of the analyzed code.
    Enum {
        class: String,
        name: String,
        kind: EnumKind,
        mixin: bool,
        member: Option<Box<Lit>>,
    },
}

impl Lit {
    /// A fresh value (containers are new objects on every read).
    pub fn value(&self) -> Value {
        match self {
            Lit::None => Value::None,
            Lit::Bool(b) => Value::Bool(*b),
            Lit::Int(i) => Value::Int(*i),
            Lit::Float(f) => Value::Float(*f),
            Lit::Str(s) => Value::str(s),
            Lit::List(items) => Value::list(items.iter().map(Lit::value).collect()),
            Lit::Tuple(items) => Value::tuple(items.iter().map(Lit::value).collect()),
            Lit::Class(c) => Value::Class(c.as_str().into()),
            Lit::Enum {
                class,
                name,
                kind,
                mixin,
                member,
            } => Value::Enum(Rc::new(EnumMember {
                class: class.clone(),
                name: name.clone(),
                kind: *kind,
                mixin: *mixin,
                value: member.as_ref().map(|m| m.value()),
            })),
            Lit::Dict(items) => {
                Value::dict(items.iter().map(|(k, v)| (k.value(), v.value())).collect())
            }
            Lit::Set(items, frozen) => Value::Set(
                Rc::new(crate::languages::python::watch::Tracked::new(
                    items.iter().map(Lit::value).collect(),
                )),
                *frozen,
            ),
            Lit::BigInt(s) => s
                .parse::<num_bigint::BigInt>()
                .map_or(Value::None, super::value::int_value),
            Lit::Decimal(s) => match super::decimal::Dec::parse(s) {
                Ok(d) => Value::Decimal(Rc::new(d)),
                Err(_) => Value::None,
            },
            Lit::Date(y, m, d) => Value::Date(super::dates::Date {
                year: *y,
                month: *m,
                day: *d,
            }),
            Lit::DateTime(p) => {
                let date = super::dates::Date {
                    year: p[0] as i32,
                    month: p[1] as u32,
                    day: p[2] as u32,
                };
                Value::DateTime(super::dates::DateTime {
                    date,
                    hour: p[3] as u32,
                    minute: p[4] as u32,
                    second: p[5] as u32,
                    micro: p[6] as u32,
                })
            }
            Lit::TimeDelta(p) => Value::TimeDelta(super::dates::TimeDelta {
                days: p[0],
                seconds: p[1],
                micro: p[2],
            }),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MemberDef {
    pub name: String,
    /// `None` when the value is not a literal.
    pub value: Option<Lit>,
    /// Where the class writes a value that is not a literal
    /// (`PUSH = SettingsFrame.PUSH`), as offsets in its module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<(u32, u32)>,
    /// The canonical member when this name is an alias.
    pub alias_of: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EnumDef {
    pub kind: EnumKind,
    #[serde(default)]
    pub mixin: bool,
    pub members: Vec<MemberDef>,
    /// Functions defined in the class body (`__lt__`, ...).
    #[serde(default)]
    pub methods: Vec<String>,
    /// Decorated with `functools.total_ordering`.
    #[serde(default)]
    pub total_ordering: bool,
    /// The module that defines the class.
    #[serde(default)]
    pub module: String,
}

/// Enum classes (by canonical symbol) and, per module, what its top-level
/// names refer to (local name -> dotted target).
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
pub struct EnumIndex {
    pub classes: BTreeMap<String, EnumDef>,
    /// Module constants by full symbol (`pkg.config.MAX_TOTAL`).
    #[serde(default)]
    pub constants: BTreeMap<String, Lit>,
    /// Classes whose instances can be simulated, by full symbol.
    #[serde(default)]
    pub records: BTreeMap<String, RecordDef>,
    /// The same for classes defined inside functions (`mod.make.Handler`),
    /// whose methods read the variables of the call that defines them.
    #[serde(default)]
    pub local_records: BTreeMap<String, RecordDef>,
    /// Whether some class of the analyzed code has `no_repr`.
    #[serde(default)]
    pub hides_text: bool,
    /// Module-level dicts of flags (`kw_only = {"kw_only": True}`), given
    /// to a decorator with `**`; only while the index is built.
    #[serde(skip)]
    flag_dicts: BTreeMap<String, Vec<(String, bool)>>,
    /// Module-level type aliases (`String = Union[str, bytes]`) as
    /// annotation text, for exploration.
    #[serde(default)]
    pub type_aliases: BTreeMap<String, String>,
    /// Type aliases bound only for type checkers (`if TYPE_CHECKING: Word
    /// = Annotated[str, ...]`, a class at run time): annotations mean
    /// them, for exploration.
    #[serde(default)]
    pub annotation_aliases: BTreeMap<String, String>,
    #[serde(default)]
    aliases: BTreeMap<String, BTreeMap<String, String>>,
    /// Module-level objects by full symbol.
    #[serde(default)]
    pub module_objects: BTreeMap<String, ModuleObject>,
    /// Initial values of module names that functions rebind with `global`.
    #[serde(default)]
    pub global_initials: BTreeMap<String, Lit>,
    /// Other module names assigned once, never changed in place, by full
    /// symbol: the byte range of the assigned expression, which the
    /// evaluator computes when a run first reads the name.
    #[serde(default)]
    pub module_exprs: BTreeMap<String, [u32; 2]>,
    /// Module names assigned once whose object something may change at
    /// import time (`@registry.add`, `setup()`): not computed.
    #[serde(default)]
    pub module_changed: std::collections::BTreeSet<String>,
    /// For names of `module_changed`: the digest of the text of the module
    /// that binds the name, of the modules that change it at import time
    /// and of the module of its class. The same digest in both versions
    /// means the same code built and changed the object: it is then one
    /// value from outside the run, the same in both.
    #[serde(default)]
    pub module_changed_digest: BTreeMap<String, String>,
    /// Top-level statements of a module that change, after binding it, a
    /// name of `module_exprs` or `module_objects` (`SPECS.update({...})`):
    /// their byte ranges in order, which a run executes after computing it.
    #[serde(default)]
    pub module_updates: BTreeMap<String, Vec<[u32; 2]>>,
    /// Module names assigned once whose object only gets attributes stored
    /// on it at import time (`settings.KEY = ...`): built, with those
    /// attributes unknown.
    #[serde(default)]
    pub module_stored: BTreeMap<String, Vec<String>>,
    /// Module names bound more than once at import time, each time to a
    /// literal or a value from outside the analyzed code (`client = None`,
    /// then `if URL: client = create_client(URL)`; `try: import redis;
    /// HAS_REDIS = True` / `except ImportError: HAS_REDIS = False`): which
    /// binding applies depends on the environment, so the name is a value
    /// from outside. The digest of the binding statements' text tells two
    /// versions' values apart when that code differs.
    #[serde(default)]
    pub module_external: BTreeMap<String, String>,
    /// Module names that functions read and that are bound by code the
    /// simulation does not run for them: at import time in ways the
    /// indexes above do not model (`CACHE_PATH = ROOT / "cache"` with a
    /// rebinding elsewhere, `QAS, DOCS = read(path)`, under `if __name__ ==
    /// "__main__":`), or by functions through `global`. Such a name is a
    /// value from outside the run. The digest covers the binding
    /// statements and, transitively, the top-level statements of the
    /// analyzed modules they read names of, so two versions share the
    /// value only when none of that code differs.
    #[serde(default)]
    pub module_bound: BTreeMap<String, String>,
    /// The same digest of the names in `module_objects` and `module_exprs`,
    /// for one whose value the run cannot compute.
    #[serde(default)]
    pub module_digest: BTreeMap<String, String>,
    /// Modules outside the analyzed code imported with `from mod import *`,
    /// by importing module: a name found nowhere else comes from there.
    #[serde(default)]
    pub star_outside: BTreeMap<String, Vec<String>>,
    /// Dotted names of the analyzed modules (modules as values).
    #[serde(default)]
    pub modules: std::collections::BTreeSet<String>,
}

/// A module-level object built by a constructor call with constant
/// arguments (`MISSING = object()`, `T = TType()`), built once per run.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ModuleObject {
    /// The dotted symbol of the class or function called, or `object`.
    pub class: String,
    pub args: Vec<Lit>,
    pub kwargs: Vec<(String, Lit)>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    /// `@dataclass`: generated `__init__`, `__eq__`, `__repr__`.
    Dataclass,
    /// `class P(NamedTuple)`: an immutable tuple with named fields.
    NamedTuple,
    /// Any other class: `__init__` runs in the evaluator.
    Plain,
}

/// A field default: none, a literal, or an expression not evaluated.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum FieldDefault {
    Required,
    Literal(Lit),
    /// `field(default_factory=time.time)`: the dotted name of the callable,
    /// called with no arguments for each object.
    Factory(String),
    /// `field(default_factory=lambda: deque(maxlen=20))`: the lambda's
    /// range in `module`; its body is evaluated in the module's scope for
    /// each object.
    Lambda {
        module: String,
        start: u32,
        end: u32,
    },
    /// `pad: Pad = Pad()`, `size: int = 2**20`: the range of the expression
    /// in `module`, computed once, when the class is defined.
    Expr {
        module: String,
        start: u32,
        end: u32,
    },
    Opaque,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub default: FieldDefault,
    /// Annotation source text, for exploration.
    pub annotation: Option<String>,
    /// `__init__` takes it by name only (`kw_only=True`, after `_: KW_ONLY`).
    #[serde(default)]
    pub kw_only: bool,
    /// `field(init=False)`: not a parameter of `__init__`.
    #[serde(default)]
    pub no_init: bool,
    /// `field(repr=False)` and `field(compare=False)`.
    #[serde(default)]
    pub no_repr: bool,
    #[serde(default)]
    pub no_compare: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RecordDef {
    pub kind: RecordKind,
    /// Module that defines the class (for resolving annotations).
    pub module: String,
    /// Fields of dataclasses and NamedTuples, including inherited ones.
    pub fields: Vec<FieldDef>,
    pub frozen: bool,
    pub order: bool,
    /// `eq=True` (the default) for dataclasses.
    pub eq: bool,
    /// Base classes that are records, nearest first (single inheritance).
    pub bases: Vec<String>,
    /// Function names defined in the class body, with their decorators
    /// (`property`, `staticmethod`, `classmethod` or empty).
    pub methods: BTreeMap<String, String>,
    /// Class-level constants (`RATE = 0.2` in the body).
    pub class_attrs: BTreeMap<String, Lit>,
    /// Other class-level names assigned once from an expression that reads
    /// no name of the class body (`_parse = re.compile(...)`): the range of
    /// the expression, computed in the module's scope when first read.
    #[serde(default)]
    pub class_exprs: BTreeMap<String, [u32; 2]>,
    /// Why instances cannot be simulated (custom `__getattr__`, unknown base...).
    pub opaque: Option<String>,
    /// Decorated with `functools.total_ordering`.
    #[serde(default)]
    pub total_ordering: bool,
    /// More than one base class of its own.
    #[serde(default)]
    pub multiple_bases: bool,
    /// `bases` is the method resolution order (C3) after the class itself;
    /// when false it follows only the first base of each class.
    #[serde(default)]
    pub mro: bool,
    /// A builtin exception base (`class ParseError(ValueError)`), own or
    /// inherited.
    #[serde(default)]
    pub exception_base: Option<String>,
    /// Class decorators the index does not understand, by name, each with
    /// whether it is called (`@register("x")`): they may replace methods.
    #[serde(default)]
    pub class_decorators: Vec<(String, bool)>,
    /// Class-body aliases of methods (`__radd__ = __add__`).
    #[serde(default)]
    pub method_aliases: BTreeMap<String, String>,
    /// Properties with a setter: name -> the setter's name in its symbol
    /// (`celsius#2`, after the getter).
    #[serde(default)]
    pub property_setters: BTreeMap<String, String>,
    /// The symbols (`name#2`) of methods the body defines more than once:
    /// the last definition is the class's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repeated: BTreeMap<String, String>,
    /// Derives from `abc.ABC` or has `metaclass=ABCMeta`.
    #[serde(default)]
    pub abc: bool,
    /// Derives from `type` itself: a metaclass.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub of_type: bool,
    /// The metaclass of the analyzed code this class has, own or inherited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metaclass: Option<String>,
    /// Methods decorated with `@abstractmethod` in this class body.
    #[serde(default)]
    pub abstract_methods: std::collections::BTreeSet<String>,
    /// Every name the class body binds (defs, assignments, annotations
    /// with a value), which overrides an abstract method of a base.
    #[serde(default)]
    pub body_names: std::collections::BTreeSet<String>,
    /// Abstract methods of `collections.abc` bases (`Mapping`: `__getitem__`,
    /// `__iter__`, `__len__`).
    #[serde(default)]
    pub abstract_inherited: std::collections::BTreeSet<String>,
    /// Generated by `attrs` (`@attr.s`, `@define`, `@frozen`) instead of
    /// `dataclasses`: `__attrs_post_init__`, its frozen error text.
    #[serde(default)]
    pub attrs: bool,
    /// `__slots__` from `attrs` (`@define` by default) or from
    /// `@dataclass(slots=True)`: no other instance attributes.
    #[serde(default)]
    pub slots: bool,
    /// `@dataclass(repr=False)`: the text of an object is `object`'s.
    #[serde(default)]
    pub no_repr: bool,
    /// Annotations of a plain class body without `ClassVar` (`email: str`
    /// in a pydantic model): the declared kinds of its attributes, source
    /// text by name, for exploration and for the fields a pydantic model's
    /// `__init__` sets.
    #[serde(default)]
    pub annotations: BTreeMap<String, String>,
}

impl RecordDef {
    /// The fields the generated repr leaves out.
    pub(crate) fn unshown(&self) -> Vec<String> {
        let out = self.fields.iter().filter(|f| f.no_repr);
        out.map(|f| f.name.clone()).collect()
    }

    /// The fields the generated `==`, `<` and hash leave out.
    pub(crate) fn uncompared(&self) -> Vec<String> {
        let out = self.fields.iter().filter(|f| f.no_compare);
        out.map(|f| f.name.clone()).collect()
    }

    /// Whether its method `name` receives the class first: a class method,
    /// or `__new__`, which a call of the class gives it.
    pub fn takes_class(&self, name: &str) -> bool {
        name == "__new__" && self.methods.contains_key(name)
            || self.methods.get(name).is_some_and(|k| k == "classmethod")
    }

    /// A dataclass whose body defines `__init__`: `dataclasses` keeps that
    /// method and generates none, so objects are built by it (and no
    /// `__post_init__` runs), while `==`, `repr` and `fields()` still
    /// follow the fields.
    pub fn own_init(&self) -> bool {
        self.kind == RecordKind::Dataclass && !self.attrs && self.methods.contains_key("__init__")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AttrsStyle {
    /// `@attr.s`: fields are `attr.ib()` unless `auto_attribs=True`.
    Classic,
    /// `@define` / `@mutable`.
    Define,
    /// `@frozen`.
    Frozen,
}

fn attrs_style(decorator: &str) -> Option<AttrsStyle> {
    Some(match decorator {
        "attr.s" | "attr.attrs" | "attr.attributes" => AttrsStyle::Classic,
        "attr.define" | "attr.mutable" | "attrs.define" | "attrs.mutable" => AttrsStyle::Define,
        "attr.frozen" | "attrs.frozen" => AttrsStyle::Frozen,
        _ => return None,
    })
}

/// A fresh value of a default factory (`list`, `dict`, ..., or a lambda
/// returning a literal).
fn factory_lit(factory: &Expr) -> Option<Lit> {
    Some(match factory {
        Expr::Lambda(l) if l.parameters.is_none() => literal(&l.body)?,
        factory => match dotted(factory)?.as_slice() {
            ["list"] => Lit::List(Vec::new()),
            ["dict"] => Lit::Dict(Vec::new()),
            ["tuple"] => Lit::Tuple(Vec::new()),
            ["str"] => Lit::Str(String::new()),
            ["int"] => Lit::Int(0),
            ["float"] => Lit::Float(0.0),
            ["bool"] => Lit::Bool(false),
            ["set"] => Lit::Set(Vec::new(), false),
            ["frozenset"] => Lit::Set(Vec::new(), true),
            _ => return None,
        },
    })
}

/// Abstract methods of a `collections.abc` class (CPython 3.13).
fn abc_abstract_methods(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "Mapping" => &["__getitem__", "__iter__", "__len__"],
        "MutableMapping" => &[
            "__delitem__",
            "__getitem__",
            "__iter__",
            "__len__",
            "__setitem__",
        ],
        "Sequence" | "ByteString" => &["__getitem__", "__len__"],
        "MutableSequence" => &[
            "__delitem__",
            "__getitem__",
            "__len__",
            "__setitem__",
            "insert",
        ],
        "Set" | "AbstractSet" | "Collection" => &["__contains__", "__iter__", "__len__"],
        "MutableSet" => &["__contains__", "__iter__", "__len__", "add", "discard"],
        "Iterable" => &["__iter__"],
        "Iterator" => &["__next__"],
        "Container" => &["__contains__"],
        "Sized" => &["__len__"],
        "Hashable" => &["__hash__"],
        "Callable" => &["__call__"],
        "Reversible" => &["__iter__", "__reversed__"],
        "Generator" => &["send", "throw"],
        "Awaitable" => &["__await__"],
        "AsyncIterable" => &["__aiter__"],
        "AsyncIterator" => &["__anext__"],
        "Coroutine" => &["__await__", "send", "throw"],
        "AsyncGenerator" => &["asend", "athrow"],
        "KeysView" | "ItemsView" | "ValuesView" | "MappingView" => &[],
        _ => return None,
    })
}

/// Dunder methods whose presence changes behavior the evaluator models
/// itself (comparison, truthiness, attribute access, arithmetic...).
fn behavior_dunder(name: &str) -> bool {
    // It changes what every attribute read means (`__getattr__` only answers
    // what the usual lookup does not find, and is called then).
    name == "__getattribute__"
}

/// Hooks the evaluator calls for the objects of plain classes; the methods
/// `dataclasses`, `attrs` and `NamedTuple` generate do not go with them.
const OBJECT_HOOKS: &[&str] = &["__new__", "__setattr__", "__delattr__"];

/// A class keyword (`class Hero(SQLModel, table=True)`) goes to the
/// `__init_subclass__` or the metaclass of a base.
const CLASS_KEYWORDS: &str = "class keyword arguments";
const METACLASS: &str = "a metaclass or class keyword arguments";

/// Dunders the evaluator calls instead of its own rules.
pub const CUSTOM_DUNDERS: &[&str] = &[
    "__eq__", "__ne__", "__lt__", "__le__", "__gt__", "__ge__", "__hash__", "__bool__", "__len__",
];

/// Names stored at module scope (not inside defs or classes) with their
/// store count, and names declared `global` or deleted anywhere.
#[derive(Default)]
struct Stores {
    counts: BTreeMap<String, u32>,
    unsafe_names: std::collections::BTreeSet<String>,
    /// Names some function declares `global`.
    globals: std::collections::BTreeSet<String>,
    /// What may change objects at import time: attribute stores (`app.x =
    /// 1`), decorators (`@registry.add`) and method calls run then.
    changed: Vec<Touch>,
    /// Bare names called at import time (module level, class bodies,
    /// decorators).
    import_calls: std::collections::BTreeSet<String>,
    /// What a module-level function may change, by function.
    fn_receivers: BTreeMap<String, Vec<Touch>>,
    current_fn: Option<String>,
    /// Module-level classes, with the plain names of their bases.
    classes: BTreeMap<String, Vec<String>>,
    /// What a method of a module-level class may change, by
    /// `Class.method`.
    method_receivers: BTreeMap<String, Vec<Touch>>,
    /// Attributes a method uses on its first parameter, by `Class.method`.
    self_attrs: BTreeMap<String, std::collections::BTreeSet<String>>,
    /// Methods that pass their first parameter on (`register(self)`).
    escapes: std::collections::BTreeSet<String>,
    /// `Class.method` and the name of its first parameter, in a method.
    current_method: Option<(String, String)>,
    /// Module names assigned an object of a module-level class
    /// (`pool = Pool()`), with that class.
    instances: BTreeMap<String, String>,
    /// Reads of a name, and reads of it as the base of an attribute, at
    /// import time (`None`) or in a module-level function or class: one
    /// read other than as a base (`register(pool)`, `with pool:`) may run
    /// any method of the object.
    reads: BTreeMap<(Option<String>, String), (u32, u32)>,
    depth: u32,
    fn_depth: u32,
}

/// A change, or a method call that may be one, to an object reached from
/// a name: `parts` is the dotted receiver (`["cfg", "settings"]` of
/// `cfg.settings.x = 1`, only the first name when it is not a plain dotted
/// chain), `method` the method called on it (`None`: a store, a decorator
/// or a call on something reached from it), `stored` the attribute stored
/// into a plain name (`cfg.X = 1`, which rebinds `X` of module `cfg`).
#[derive(Clone, Debug)]
struct Touch {
    parts: Vec<String>,
    method: Option<String>,
    stored: Option<String>,
}

impl Touch {
    fn of(receiver: &Expr, method: Option<&str>, stored: Option<&str>) -> Option<Touch> {
        match dotted(receiver) {
            Some(parts) => Some(Touch {
                parts: parts.iter().map(|p| (*p).to_owned()).collect(),
                method: method.map(str::to_owned),
                stored: stored.map(str::to_owned),
            }),
            None => root_name(receiver).map(|r| Touch {
                parts: vec![r.to_owned()],
                method: None,
                stored: None,
            }),
        }
    }

    fn name(name: &str) -> Touch {
        Touch {
            parts: vec![name.to_owned()],
            method: None,
            stored: None,
        }
    }

    fn root(&self) -> &str {
        &self.parts[0]
    }
}

impl Stores {
    /// A change at import time, or in a function, when that function runs
    /// at import time.
    fn touch(&mut self, t: Option<Touch>) {
        let Some(t) = t else { return };
        if self.fn_depth == 0 {
            self.changed.push(t);
        } else if let Some((m, _)) = &self.current_method {
            self.method_receivers.entry(m.clone()).or_default().push(t);
        } else if let Some(f) = &self.current_fn {
            self.fn_receivers.entry(f.clone()).or_default().push(t);
        }
    }

    /// The module-level class `class` and its bases defined in the module.
    fn class_chain(&self, class: &str) -> Vec<String> {
        let mut chain = vec![class.to_owned()];
        let mut i = 0;
        while i < chain.len() {
            for b in self.classes.get(&chain[i]).into_iter().flatten() {
                if self.classes.contains_key(b) && !chain.contains(b) {
                    chain.push(b.clone());
                }
            }
            i += 1;
        }
        chain
    }

    /// What any method of `class` (or of its bases in the module) may
    /// change.
    fn all_method_touches(&self, class: &str) -> Vec<Touch> {
        let mut out = Vec::new();
        for c in self.class_chain(class) {
            let prefix = format!("{c}.");
            for (k, t) in &self.method_receivers {
                if k.starts_with(&prefix) && !k[prefix.len()..].contains('.') {
                    out.extend(t.iter().cloned());
                }
            }
            out.extend(self.fn_receivers.get(&c).into_iter().flatten().cloned());
        }
        out
    }

    /// What building an object of `class` may change: its constructor
    /// methods and the methods they use on `self`, or every method when one
    /// of those passes `self` on.
    fn construction_touches(&self, class: &str) -> Vec<Touch> {
        let chain = self.class_chain(class);
        let mut todo: Vec<String> = ["__new__", "__init__", "__post_init__"]
            .map(str::to_owned)
            .to_vec();
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        while let Some(m) = todo.pop() {
            if !seen.insert(m.clone()) {
                continue;
            }
            for c in &chain {
                let key = format!("{c}.{m}");
                if self.escapes.contains(&key) {
                    return self.all_method_touches(class);
                }
                out.extend(
                    self.method_receivers
                        .get(&key)
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                todo.extend(self.self_attrs.get(&key).into_iter().flatten().cloned());
            }
        }
        // Nested classes and other definitions in the class body.
        for c in &chain {
            out.extend(self.fn_receivers.get(c).into_iter().flatten().cloned());
        }
        out
    }

    /// Whether something at import time may change what `name` holds.
    fn changes(&self, name: &str) -> bool {
        self.changed.iter().any(|t| t.root() == name)
    }
}

/// The name an attribute or item chain starts from (`a` of `a.b[0].c`).
fn root_name(mut e: &Expr) -> Option<&str> {
    loop {
        match e {
            Expr::Attribute(a) => e = &a.value,
            Expr::Subscript(s) => e = &s.value,
            Expr::Call(c) => e = &c.func,
            Expr::Name(n) => return Some(n.id.as_str()),
            _ => return None,
        }
    }
}

impl<'a> ruff_python_ast::visitor::Visitor<'a> for Stores {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        // `pool = Pool()` at module level.
        if self.depth == 0 {
            let bound = match stmt {
                Stmt::Assign(a) if a.targets.len() == 1 => Some((&a.targets[0], Some(&*a.value))),
                Stmt::AnnAssign(a) => Some((&*a.target, a.value.as_deref())),
                _ => None,
            };
            if let Some((Expr::Name(t), Some(Expr::Call(c)))) = bound
                && let Expr::Name(f) = c.func.as_ref()
                && self.classes.contains_key(f.id.as_str())
            {
                self.instances.insert(t.id.to_string(), f.id.to_string());
            }
        }
        match stmt {
            Stmt::Global(g) => {
                self.unsafe_names
                    .extend(g.names.iter().map(|n| n.id.to_string()));
                self.globals
                    .extend(g.names.iter().map(|n| n.id.to_string()));
            }
            Stmt::Delete(d) => {
                for t in &d.targets {
                    if let Expr::Name(n) = t {
                        self.changed.push(Touch::name(n.id.as_str()));
                        self.unsafe_names.insert(n.id.to_string());
                    }
                }
            }
            Stmt::Import(i) if self.depth == 0 => {
                for a in &i.names {
                    let local = a.asname.as_ref().map_or_else(
                        || a.name.id.split('.').next().unwrap_or("").to_owned(),
                        |n| n.id.to_string(),
                    );
                    *self.counts.entry(local).or_default() += 1;
                }
            }
            Stmt::ImportFrom(f) if self.depth == 0 => {
                for a in &f.names {
                    let local = a.asname.as_ref().unwrap_or(&a.name).id.to_string();
                    *self.counts.entry(local).or_default() += 1;
                }
            }
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                let decorators = match stmt {
                    Stmt::FunctionDef(f) => &f.decorator_list,
                    Stmt::ClassDef(c) => &c.decorator_list,
                    _ => unreachable!(),
                };
                for d in decorators {
                    let mut e = &d.expression;
                    while let Expr::Call(c) = e {
                        e = &c.func;
                    }
                    if let Some(parts) = dotted(e) {
                        // `@router.get(...)` registers on `router`.
                        let receiver = match e {
                            Expr::Attribute(a) => a.value.as_ref(),
                            other => other,
                        };
                        self.changed.extend(Touch::of(receiver, None, None));
                        if parts.len() == 1 {
                            self.import_calls.insert(parts[0].to_owned());
                        }
                    }
                }
                let is_fn = matches!(stmt, Stmt::FunctionDef(_));
                let saved_fn = self.current_fn.clone();
                let saved_method = self.current_method.clone();
                if self.depth == 0 {
                    let name = match stmt {
                        Stmt::FunctionDef(f) => f.name.id.to_string(),
                        Stmt::ClassDef(c) => c.name.id.to_string(),
                        _ => unreachable!(),
                    };
                    if let Stmt::ClassDef(c) = stmt {
                        let bases = c
                            .bases()
                            .iter()
                            .filter_map(|b| match b {
                                Expr::Name(n) => Some(n.id.to_string()),
                                _ => None,
                            })
                            .collect();
                        self.classes.insert(name.clone(), bases);
                    }
                    // Methods run when the class is used at import time.
                    self.current_fn = Some(name.clone());
                    *self.counts.entry(name).or_default() += 1;
                } else if self.depth == 1
                    && self.current_method.is_none()
                    && let Stmt::FunctionDef(f) = stmt
                    && let Some(class) = &self.current_fn
                    && self.classes.contains_key(class)
                {
                    // A method of a module-level class, kept apart: building
                    // an object runs only some of them.
                    let this = f
                        .parameters
                        .iter()
                        .next()
                        .map(|p| p.name().to_string())
                        .unwrap_or_default();
                    self.current_method = Some((format!("{class}.{}", f.name.id), this));
                }
                self.depth += 1;
                self.fn_depth += u32::from(is_fn);
                ruff_python_ast::visitor::walk_stmt(self, stmt);
                self.fn_depth -= u32::from(is_fn);
                self.depth -= 1;
                self.current_fn = saved_fn;
                self.current_method = saved_method;
                return;
            }
            _ => {}
        }
        ruff_python_ast::visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.depth == 0
            && let Expr::Name(n) = expr
            && n.ctx == ast::ExprContext::Store
        {
            *self.counts.entry(n.id.to_string()).or_default() += 1;
        }
        // How names are read, for objects built at import time.
        let context = if self.fn_depth == 0 {
            None
        } else {
            self.current_fn.clone()
        };
        match expr {
            Expr::Name(n) if n.ctx == ast::ExprContext::Load => {
                self.reads.entry((context, n.id.to_string())).or_default().0 += 1;
            }
            Expr::Attribute(a) => {
                if let Expr::Name(n) = a.value.as_ref() {
                    self.reads.entry((context, n.id.to_string())).or_default().1 += 1;
                }
            }
            _ => {}
        }
        // What a method uses on `self`, and whether it passes `self` on.
        let mut on_self = false;
        if let Some((key, this)) = &self.current_method {
            match expr {
                Expr::Attribute(a) if matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == this) =>
                {
                    on_self = true;
                    self.self_attrs
                        .entry(key.clone())
                        .or_default()
                        .insert(a.attr.id.to_string());
                }
                Expr::Name(n) if n.id.as_str() == this && n.ctx == ast::ExprContext::Load => {
                    self.escapes.insert(key.clone());
                }
                _ => {}
            }
        }
        // Method calls run at import time change their receiver; those in
        // a function change it when the function runs at import time.
        if let Expr::Call(c) = expr {
            match c.func.as_ref() {
                Expr::Attribute(a) => {
                    self.touch(Touch::of(&a.value, Some(a.attr.id.as_str()), None));
                }
                Expr::Name(n) if self.fn_depth == 0 => {
                    self.import_calls.insert(n.id.to_string());
                }
                _ => {}
            }
        }
        // A container changed in place anywhere is not a constant.
        match expr {
            Expr::Attribute(a) if a.ctx != ast::ExprContext::Load => {
                self.touch(Touch::of(&a.value, None, Some(a.attr.id.as_str())));
            }
            Expr::Subscript(s) if s.ctx != ast::ExprContext::Load => {
                self.touch(Touch::of(&s.value, None, None));
                if let Expr::Name(n) = s.value.as_ref() {
                    self.unsafe_names.insert(n.id.to_string());
                }
            }
            Expr::Call(c) => {
                if let Expr::Attribute(a) = c.func.as_ref()
                    && let Expr::Name(n) = a.value.as_ref()
                    && matches!(
                        a.attr.id.as_str(),
                        "append"
                            | "extend"
                            | "insert"
                            | "pop"
                            | "remove"
                            | "clear"
                            | "update"
                            | "setdefault"
                            | "popitem"
                            | "sort"
                            | "reverse"
                            | "add"
                            | "discard"
                    )
                {
                    self.unsafe_names.insert(n.id.to_string());
                }
            }
            _ => {}
        }
        // `self.x`: its only part is `self`, which is not passed on here.
        if on_self {
            return;
        }
        ruff_python_ast::visitor::walk_expr(self, expr);
    }
}

/// Value of a constant expression: literals, unary and binary operators,
/// and earlier constants of the same module.
/// Builtin types a module constant may hold as values.
const BUILTIN_TYPES: &[&str] = &[
    "int",
    "float",
    "str",
    "bool",
    "bytes",
    "bytearray",
    "list",
    "tuple",
    "dict",
    "set",
    "frozenset",
    "type",
    "object",
];

fn const_eval(
    expr: &Expr,
    known: &BTreeMap<String, Lit>,
    aliases: &BTreeMap<String, String>,
) -> Option<Value> {
    use super::value::{BinOp, Flow, binop, negate};
    if let Some(l) = literal(expr) {
        return Some(l.value());
    }
    if let Expr::Name(n) = expr
        && BUILTIN_TYPES.contains(&n.id.as_str())
        && !aliases.contains_key(n.id.as_str())
        && !known.contains_key(n.id.as_str())
    {
        return Some(Value::Class(n.id.as_str().into()));
    }
    // `Color.RED`: Enum members (found after the classes are known).
    if let Some(parts) = dotted(expr)
        && parts.len() > 1
        && let Some(l) = known.get(&parts.join("."))
    {
        return Some(l.value());
    }
    // `sys.platform`, `os.sep`, `math.pi`, `from os import sep`: the
    // platform the simulation assumes.
    if let Some(parts) = dotted(expr)
        && !known.contains_key(parts[0])
        && let Some(root) = aliases.get(parts[0])
    {
        let full = std::iter::once(root.as_str())
            .chain(parts[1..].iter().copied())
            .collect::<Vec<_>>()
            .join(".");
        if let Some(v) = super::eval::stdlib_constant(&full) {
            return Some(v);
        }
    }
    let flow = match expr {
        Expr::Call(c) => {
            // tuple(...), list(...), len(...), sorted(...) of constants.
            if let Expr::Name(n) = c.func.as_ref()
                && !aliases.contains_key(n.id.as_str())
                && c.arguments.keywords.is_empty()
                && let [arg] = &*c.arguments.args
                && matches!(
                    n.id.as_str(),
                    "tuple" | "list" | "len" | "sorted" | "frozenset" | "set"
                )
            {
                let v = const_eval(arg, known, aliases)?;
                if matches!(n.id.as_str(), "set" | "frozenset") {
                    let items = super::value::iterate_unordered(&v).ok()?;
                    return match super::value::make_set(items, n.id.as_str() == "frozenset") {
                        Flow::Value(v) => Some(v),
                        _ => None,
                    };
                }
                let items = super::value::iterate(&v).ok()?;
                return match n.id.as_str() {
                    "tuple" => Some(Value::tuple(items)),
                    "list" => Some(Value::list(items)),
                    "len" => Some(Value::Int(items.len() as i64)),
                    "sorted" => match super::value::sorted(items) {
                        Flow::Value(v) => Some(v),
                        _ => None,
                    },
                    _ => None,
                };
            }
            // range(n), range(a, b[, step]) of int constants.
            if let Expr::Name(n) = c.func.as_ref()
                && n.id.as_str() == "range"
                && !aliases.contains_key("range")
                && !known.contains_key("range")
                && c.arguments.keywords.is_empty()
                && (1..=3).contains(&c.arguments.args.len())
            {
                let mut xs = Vec::new();
                for a in &*c.arguments.args {
                    match const_eval(a, known, aliases)? {
                        Value::Int(i) => xs.push(i),
                        _ => return None,
                    }
                }
                return match xs.as_slice() {
                    [stop] => Some(Value::Range(0, *stop, 1)),
                    [start, stop] => Some(Value::Range(*start, *stop, 1)),
                    [start, stop, step] if *step != 0 => Some(Value::Range(*start, *stop, *step)),
                    _ => None,
                };
            }
            return const_call(c, aliases);
        }
        Expr::ListComp(lc) => {
            let [g] = &*lc.generators else { return None };
            let Expr::Name(var) = &g.target else {
                return None;
            };
            let items = super::value::iterate(&const_eval(&g.iter, known, aliases)?).ok()?;
            let mut out = Vec::new();
            for item in items {
                let mut scope = known.clone();
                scope.insert(var.id.to_string(), Lit::from_value(&item)?);
                let mut keep = true;
                for cond in &g.ifs {
                    keep &= const_eval(cond, &scope, aliases)?.truthy();
                }
                if keep {
                    out.push(const_eval(&lc.elt, &scope, aliases)?);
                }
            }
            return (out.len() <= super::value::MAX_ITEMS).then(|| Value::list(out));
        }
        Expr::Subscript(s) => {
            let obj = const_eval(&s.value, known, aliases)?;
            if let Expr::Slice(sl) = s.slice.as_ref() {
                let b = |e: &Option<Box<Expr>>| match e {
                    Some(e) => const_eval(e, known, aliases),
                    None => Some(Value::None),
                };
                super::value::slice(&obj, &b(&sl.lower)?, &b(&sl.upper)?, &b(&sl.step)?)
            } else {
                super::value::index(&obj, &const_eval(&s.slice, known, aliases)?)
            }
        }
        Expr::Name(n) => return known.get(n.id.as_str()).map(Lit::value),
        Expr::List(l) => {
            let items = l
                .elts
                .iter()
                .map(|e| const_eval(e, known, aliases))
                .collect::<Option<Vec<_>>>()?;
            return (items.len() <= super::value::MAX_ITEMS).then(|| Value::list(items));
        }
        Expr::Set(l) => {
            let items = l
                .elts
                .iter()
                .map(|e| const_eval(e, known, aliases))
                .collect::<Option<Vec<_>>>()?;
            return match super::value::make_set(items, false) {
                Flow::Value(v) => Some(v),
                _ => None,
            };
        }
        Expr::Tuple(l) => {
            let items = l
                .elts
                .iter()
                .map(|e| const_eval(e, known, aliases))
                .collect::<Option<Vec<_>>>()?;
            return (items.len() <= super::value::MAX_ITEMS).then(|| Value::tuple(items));
        }
        Expr::Dict(d) => {
            let out = Value::dict(Vec::new());
            let Value::Dict(cell) = &out else { return None };
            for item in &d.items {
                let k = const_eval(item.key.as_ref()?, known, aliases)?;
                let v = const_eval(&item.value, known, aliases)?;
                if !matches!(super::value::dict_set(cell, k, v), Flow::Value(_)) {
                    return None;
                }
            }
            return Some(out);
        }
        Expr::UnaryOp(u) => {
            let v = const_eval(&u.operand, known, aliases)?;
            match u.op {
                UnaryOp::USub => negate(&v),
                UnaryOp::Not => Flow::Value(Value::Bool(!v.truthy())),
                UnaryOp::Invert
                    if matches!(v, Value::Int(_) | Value::Bool(_) | Value::BigInt(_)) =>
                {
                    super::value::bitop("^", &v, &Value::Int(-1))
                }
                UnaryOp::UAdd if matches!(v, Value::Int(_) | Value::Float(_)) => Flow::Value(v),
                _ => return None,
            }
        }
        // `A and B`, `A or B` of constants: the deciding operand.
        Expr::BoolOp(b) => {
            let and = b.op == ast::BoolOp::And;
            let mut last = None;
            for e in &b.values {
                let v = const_eval(e, known, aliases)?;
                let decided = v.truthy() != and;
                last = Some(v);
                if decided {
                    break;
                }
            }
            Flow::Value(last?)
        }
        Expr::If(i) => {
            let test = const_eval(&i.test, known, aliases)?;
            let branch = if test.truthy() { &i.body } else { &i.orelse };
            return const_eval(branch, known, aliases);
        }
        Expr::Compare(c) if c.ops.len() == 1 => {
            use super::value::{CmpOp, compare};
            let l = const_eval(&c.operands[0], known, aliases)?;
            let r = const_eval(&c.operands[1], known, aliases)?;
            let op = match c.ops[0] {
                ast::CmpOp::Eq => CmpOp::Eq,
                ast::CmpOp::NotEq => CmpOp::NotEq,
                ast::CmpOp::Lt => CmpOp::Lt,
                ast::CmpOp::LtE => CmpOp::LtE,
                ast::CmpOp::Gt => CmpOp::Gt,
                ast::CmpOp::GtE => CmpOp::GtE,
                _ => return None,
            };
            compare(op, &l, &r)
        }
        Expr::BinOp(b)
            if matches!(
                b.op,
                ast::Operator::BitAnd
                    | ast::Operator::BitOr
                    | ast::Operator::BitXor
                    | ast::Operator::LShift
                    | ast::Operator::RShift
            ) =>
        {
            let sym = match b.op {
                ast::Operator::BitAnd => "&",
                ast::Operator::BitOr => "|",
                ast::Operator::BitXor => "^",
                ast::Operator::LShift => "<<",
                _ => ">>",
            };
            super::value::bitop(
                sym,
                &const_eval(&b.left, known, aliases)?,
                &const_eval(&b.right, known, aliases)?,
            )
        }
        Expr::BinOp(b) => {
            let op = match b.op {
                ast::Operator::Add => BinOp::Add,
                ast::Operator::Sub => BinOp::Sub,
                ast::Operator::Mult => BinOp::Mul,
                ast::Operator::Div => BinOp::Div,
                ast::Operator::FloorDiv => BinOp::FloorDiv,
                ast::Operator::Mod => BinOp::Mod,
                ast::Operator::Pow => BinOp::Pow,
                _ => return None,
            };
            binop(
                op,
                &const_eval(&b.left, known, aliases)?,
                &const_eval(&b.right, known, aliases)?,
            )
        }
        _ => return None,
    };
    match flow {
        Flow::Value(v) => Some(v),
        _ => None,
    }
}

impl Value {
    /// A fresh value of a literal (for defaults read from a record).
    pub fn from_json_lit(l: &Lit) -> Value {
        l.value()
    }
}

impl Lit {
    pub fn from_value(v: &Value) -> Option<Lit> {
        Some(match v {
            Value::None => Lit::None,
            Value::Bool(b) => Lit::Bool(*b),
            Value::Int(i) => Lit::Int(*i),
            Value::Float(f) => Lit::Float(*f),
            Value::Str(s) => Lit::Str(s.to_string()),
            Value::List(l) => Lit::List(
                l.borrow()
                    .iter()
                    .map(Lit::from_value)
                    .collect::<Option<_>>()?,
            ),
            Value::Tuple(items) => {
                Lit::Tuple(items.iter().map(Lit::from_value).collect::<Option<_>>()?)
            }
            Value::Gen(_)
            | Value::Coro(_)
            | Value::Module(_)
            | Value::Pattern(_)
            | Value::Bytes(_)
            | Value::Match(_) => return None,
            Value::Set(items, frozen) => Lit::Set(
                items
                    .borrow()
                    .iter()
                    .map(Lit::from_value)
                    .collect::<Option<_>>()?,
                *frozen,
            ),
            Value::Dict(d) => Lit::Dict(
                d.borrow()
                    .iter()
                    .map(|(k, v)| Some((Lit::from_value(k)?, Lit::from_value(v)?)))
                    .collect::<Option<_>>()?,
            ),
            Value::Decimal(d) => Lit::Decimal(d.to_sci_string()),
            Value::BigInt(b) => Lit::BigInt(b.to_string()),
            Value::Date(d) => Lit::Date(d.year, d.month, d.day),
            Value::DateTime(d) => Lit::DateTime([
                d.date.year as i64,
                d.date.month as i64,
                d.date.day as i64,
                d.hour as i64,
                d.minute as i64,
                d.second as i64,
                d.micro as i64,
            ]),
            Value::TimeDelta(d) => Lit::TimeDelta([d.days, d.seconds, d.micro]),
            Value::Class(c) if BUILTIN_TYPES.contains(&&**c) => Lit::Class(c.to_string()),
            Value::Enum(m) => Lit::Enum {
                class: m.class.clone(),
                name: m.name.clone(),
                kind: m.kind,
                mixin: m.mixin,
                member: match &m.value {
                    Some(v) => Some(Box::new(Lit::from_value(v)?)),
                    None => None,
                },
            },
            Value::Range(..)
            | Value::View(..)
            | Value::Object(_)
            | Value::Class(_)
            | Value::Func(_)
            | Value::New(_)
            | Value::Slice(_) => return None,
        })
    }
}

fn module_constants(m: &ParsedModule, aliases: &BTreeMap<String, String>) -> BTreeMap<String, Lit> {
    module_constants_with(m, aliases, &BTreeMap::new())
}

/// `module_constants`, with dotted names (`Color.RED`) known beforehand.
fn module_constants_with(
    m: &ParsedModule,
    aliases: &BTreeMap<String, String>,
    seed: &BTreeMap<String, Lit>,
) -> BTreeMap<String, Lit> {
    use ruff_python_ast::visitor::Visitor;
    let mut stores = Stores::default();
    for stmt in super::effective_body(&m.ast.body) {
        stores.visit_stmt(stmt);
    }
    let mut out = seed.clone();
    for stmt in super::effective_body(&m.ast.body) {
        // `A, B, C = range(3)`, `X, Y = "x", 2`: one constant per name.
        if let Stmt::Assign(a) = stmt
            && let [
                Expr::Tuple(ast::ExprTuple { elts, .. }) | Expr::List(ast::ExprList { elts, .. }),
            ] = a.targets.as_slice()
            && elts.iter().all(|e| {
                matches!(e, Expr::Name(n) if stores.counts.get(n.id.as_str()) == Some(&1)
                    && !stores.unsafe_names.contains(n.id.as_str()))
            })
            && let Some(v) = const_eval(&a.value, &out, aliases)
        {
            let items: Option<Vec<Value>> = match &v {
                Value::Tuple(t) => Some(t.to_vec()),
                Value::List(l) => Some(l.borrow().to_vec()),
                Value::Range(start, stop, step) if *step != 0 => {
                    let mut xs = Vec::new();
                    let mut i = *start;
                    while (*step > 0 && i < *stop) || (*step < 0 && i > *stop) {
                        xs.push(Value::Int(i));
                        i += step;
                        if xs.len() > elts.len() {
                            break;
                        }
                    }
                    Some(xs)
                }
                _ => None,
            };
            if let Some(items) = items.filter(|xs| xs.len() == elts.len()) {
                for (e, item) in elts.iter().zip(items) {
                    if let (Expr::Name(n), Some(lit)) = (e, Lit::from_value(&item)) {
                        out.insert(n.id.to_string(), lit);
                    }
                }
            }
            continue;
        }
        let (name, value) = match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] => (n.id.as_str(), a.value.as_ref()),
                _ => continue,
            },
            Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                (Expr::Name(n), Some(v)) => (n.id.as_str(), v.as_ref()),
                _ => continue,
            },
            _ => continue,
        };
        if stores.counts.get(name) != Some(&1) || stores.unsafe_names.contains(name) {
            continue;
        }
        if let Some(lit) = const_eval(value, &out, aliases)
            .as_ref()
            .and_then(Lit::from_value)
        {
            out.insert(name.to_owned(), lit);
        } else if let Some(b) = super::version_truth(value, &m.ast.body, 0) {
            // `PY2 = sys.version_info[0] == 2`
            out.insert(name.to_owned(), Lit::Bool(b));
        }
    }
    out.retain(|k, _| !k.contains('.'));
    out
}

/// The module-level name a top-level statement changes in place in a way
/// a run can repeat: `X.method(...)`, `X[key] = value`, or a `try` of only
/// such statements on one name whose handlers only `pass`.
fn updated_name(stmt: &Stmt) -> Option<&str> {
    match stmt {
        Stmt::Expr(e) => match e.value.as_ref() {
            Expr::Call(c) => match c.func.as_ref() {
                Expr::Attribute(a) => match a.value.as_ref() {
                    Expr::Name(n) => Some(n.id.as_str()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        },
        Stmt::Assign(a) => match a.targets.as_slice() {
            [Expr::Subscript(s)] => match s.value.as_ref() {
                Expr::Name(n) => Some(n.id.as_str()),
                _ => None,
            },
            _ => None,
        },
        Stmt::Try(t)
            if !t.body.is_empty()
                && t.orelse.is_empty()
                && t.finalbody.is_empty()
                && !t.is_star
                && t.handlers.iter().all(|h| {
                    let ast::ExceptHandler::ExceptHandler(h) = h;
                    h.body.iter().all(|s| matches!(s, Stmt::Pass(_)))
                }) =>
        {
            let names: Vec<&str> = t.body.iter().map(updated_name).collect::<Option<_>>()?;
            let first = *names.first()?;
            names.iter().all(|n| *n == first).then_some(first)
        }
        _ => None,
    }
}

/// Top-level statements of module `m` that change, after binding it, a
/// name the module binds once to a dict, list or set display, a
/// comprehension, or an object of a class or factory of the analyzed code
/// (`SPECS = {...}` then `SPECS.update({...})`; `limiter = Limiter()` then
/// `limiter.cleanup()`): by name, their byte ranges in order. A run
/// computes the name, then runs these as the import does (`modules`: the
/// modules of the analyzed code).
fn import_updates(
    m: &ParsedModule,
    aliases: &BTreeMap<String, String>,
    modules: &std::collections::BTreeSet<String>,
) -> BTreeMap<String, Vec<[u32; 2]>> {
    use ruff_python_ast::visitor::Visitor;
    let body = super::effective_body(&m.ast.body);
    let mut stores = Stores::default();
    for stmt in &body {
        stores.visit_stmt(stmt);
    }
    let analyzed = |target: &str| {
        let mut t = target;
        while let Some((prefix, _)) = t.rsplit_once('.') {
            if modules.contains(prefix) {
                return true;
            }
            t = prefix;
        }
        false
    };
    let updatable = |value: &Expr| match value {
        Expr::Dict(_)
        | Expr::List(_)
        | Expr::Set(_)
        | Expr::DictComp(_)
        | Expr::ListComp(_)
        | Expr::SetComp(_) => true,
        Expr::Call(c) => dotted(&c.func).is_some_and(|p| match aliases.get(p[0]) {
            Some(target) => analyzed(target),
            None => matches!(p.as_slice(), ["dict" | "list" | "set"]),
        }),
        _ => false,
    };
    let mut bound = std::collections::BTreeSet::new();
    let mut out: BTreeMap<String, Vec<[u32; 2]>> = BTreeMap::new();
    for stmt in body {
        let binding = match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] => Some((n.id.as_str(), a.value.as_ref())),
                _ => None,
            },
            Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                (Expr::Name(n), Some(v)) => Some((n.id.as_str(), v.as_ref())),
                _ => None,
            },
            _ => None,
        };
        if let Some((name, value)) = binding {
            if stores.counts.get(name) == Some(&1)
                && !stores.globals.contains(name)
                && updatable(value)
            {
                bound.insert(name);
            }
            continue;
        }
        if let Some(name) = updated_name(stmt)
            && bound.contains(name)
        {
            let r = ruff_text_size::Ranged::range(stmt);
            out.entry(name.to_owned())
                .or_default()
                .push([u32::from(r.start()), u32::from(r.end())]);
        }
    }
    out
}

/// What all modules change at import time (see `changed_names`), with
/// names re-exported by a module (`from .config import settings` in a
/// package) followed to where they are bound.
/// Modules of tests, examples and stand-alone scripts are not imported by
/// the code they exercise: what they change at import time is left out.
fn changed_everywhere(
    modules: &BTreeMap<String, ParsedModule>,
    aliases: &BTreeMap<&String, BTreeMap<String, String>>,
    names: &std::collections::BTreeSet<String>,
) -> (Changed, Contributors) {
    let mut out: Changed = BTreeMap::new();
    let mut contributors: Contributors = BTreeMap::new();
    for (name, m) in modules {
        if not_imported_by_product(name) {
            continue;
        }
        let stars: Vec<String> = super::effective_body(&m.ast.body)
            .into_iter()
            .filter_map(|stmt| match stmt {
                Stmt::ImportFrom(f) if f.names.iter().any(|a| a.name.id.as_str() == "*") => {
                    absolute(
                        name,
                        is_package(m),
                        f.level,
                        f.module.as_ref().map(|x| x.id.as_str()),
                    )
                }
                _ => None,
            })
            .collect();
        for (mut full, method) in changed_names(name, m, &aliases[name], &stars, names) {
            for _ in 0..8 {
                contributors
                    .entry(full.clone())
                    .or_default()
                    .insert(name.clone());
                let entry = out
                    .entry(full.clone())
                    .or_insert_with(|| Some(Default::default()));
                match (&method, entry.as_mut()) {
                    (Some(meth), Some(set)) => {
                        set.insert(meth.clone());
                    }
                    (None, _) => *entry = None,
                    (Some(_), None) => {}
                }
                let Some((module, local)) = full.rsplit_once('.') else {
                    break;
                };
                match modules
                    .get_key_value(module)
                    .and_then(|(k, _)| aliases.get(k))
                    .and_then(|a| a.get(local))
                {
                    Some(next) if *next != full => full = next.clone(),
                    _ => break,
                }
            }
        }
    }
    (out, contributors)
}

/// Module names, by full symbol, whose object module `name` may change at
/// import time (attribute and item stores, method calls and decorators run
/// at import time, also inside functions or classes used then), or rebinds
/// (`global`, `del`). A name imported from another module is changed there
/// (`aliases`: the module's imports and own names; `stars`: the modules it
/// imports `*` from). Each maps to the methods called directly on it, or to
/// `None` when something else may change it.
fn changed_names(
    name: &str,
    m: &ParsedModule,
    aliases: &BTreeMap<String, String>,
    stars: &[String],
    modules: &std::collections::BTreeSet<String>,
) -> Vec<(String, Option<String>)> {
    use ruff_python_ast::visitor::Visitor;
    // Statements a run repeats after computing the name they change: only
    // what they compute from may change something else.
    fn visit_update(stores: &mut Stores, stmt: &Stmt) {
        match stmt {
            Stmt::Expr(e) => {
                if let Expr::Call(c) = e.value.as_ref() {
                    for a in &c.arguments.args {
                        stores.visit_expr(a);
                    }
                    for k in &c.arguments.keywords {
                        stores.visit_expr(&k.value);
                    }
                }
            }
            Stmt::Assign(a) => {
                if let [Expr::Subscript(s)] = a.targets.as_slice() {
                    stores.visit_expr(&s.slice);
                }
                stores.visit_expr(&a.value);
            }
            Stmt::Try(t) => t.body.iter().for_each(|s| visit_update(stores, s)),
            _ => {}
        }
    }
    let updates: std::collections::BTreeSet<[u32; 2]> = import_updates(m, aliases, modules)
        .into_values()
        .flatten()
        .collect();
    let mut stores = Stores::default();
    // Names whose methods those statements call.
    let mut updated = Vec::new();
    for stmt in super::effective_body(&m.ast.body) {
        let r = ruff_text_size::Ranged::range(stmt);
        if updates.contains(&[u32::from(r.start()), u32::from(r.end())]) {
            visit_update(&mut stores, stmt);
            updated.extend(updated_name(stmt).map(str::to_owned));
        } else {
            stores.visit_stmt(stmt);
        }
    }
    let mut touches = std::mem::take(&mut stores.changed);
    touches.extend(stores.globals.iter().map(|g| Touch::name(g)));
    for f in &stores.import_calls {
        if let Some(r) = stores.fn_receivers.get(f) {
            touches.extend(r.iter().cloned());
        }
        // Building an object runs its constructor methods.
        if stores.classes.contains_key(f) {
            touches.extend(stores.construction_touches(f));
        }
    }
    // A method called at import time on a module-level class or on an
    // object built from one (`pool.start()`): any of its methods may run.
    let mut used = std::collections::BTreeSet::new();
    let passed = stores
        .reads
        .iter()
        .filter(|((at, _), (all, bases))| {
            all > bases && at.as_ref().is_none_or(|f| stores.import_calls.contains(f))
        })
        .map(|((_, name), _)| name.clone());
    let seeds: Vec<String> = updated.into_iter().chain(passed).collect();
    for name in seeds {
        if let Some(c) = stores.instances.get(&name).cloned()
            && used.insert(c.clone())
        {
            touches.extend(stores.all_method_touches(&c));
        }
    }
    let mut i = 0;
    while i < touches.len() {
        let root = touches[i].root();
        let class = if stores.classes.contains_key(root) {
            Some(root.to_owned())
        } else {
            stores.instances.get(root).cloned()
        };
        if let Some(c) = class
            && used.insert(c.clone())
        {
            touches.extend(stores.all_method_touches(&c));
        }
        i += 1;
    }
    let mut out = Vec::new();
    for t in touches {
        let head = t.root();
        // A method called on the name itself, or an attribute stored on it
        // (`settings.KEY = ...`, written `=KEY`).
        let direct = |rest: usize| match (&t.method, &t.stored) {
            _ if rest != 0 => None,
            (Some(m), None) => Some(m.clone()),
            (None, Some(attr)) => Some(format!("{STORED}{attr}")),
            _ => None,
        };
        match aliases.get(head) {
            // A module of the analyzed code (`import pkg.config as cfg`):
            // the name after the longest module prefix.
            Some(target) if modules.contains(target) => {
                let mut base = target.clone();
                let mut i = 1;
                while i < t.parts.len() && modules.contains(&format!("{base}.{}", t.parts[i])) {
                    base = format!("{base}.{}", t.parts[i]);
                    i += 1;
                }
                if let Some(n) = t.parts.get(i) {
                    out.push((format!("{base}.{n}"), direct(t.parts.len() - i - 1)));
                } else if let Some(n) = &t.stored {
                    out.push((format!("{base}.{n}"), None));
                }
            }
            alias => {
                let m = direct(t.parts.len() - 1);
                if let Some(target) = alias {
                    out.push((target.clone(), m.clone()));
                }
                out.push((format!("{name}.{head}"), m.clone()));
                if alias.is_none() {
                    for s in stars {
                        out.push((format!("{s}.{head}"), m.clone()));
                    }
                }
            }
        }
    }
    out
}

/// Methods of `dict`, `list`, `set` and `frozenset` that do not change
/// the object they are called on.
const READING_METHODS: &[&str] = &[
    "get",
    "keys",
    "items",
    "values",
    "copy",
    "count",
    "index",
    "union",
    "intersection",
    "difference",
    "symmetric_difference",
    "issubset",
    "issuperset",
    "isdisjoint",
    "__contains__",
    "__len__",
    "__getitem__",
    "__iter__",
];

/// Whether calling `methods` on the value of `value` leaves that value as
/// it was: it is immutable (strings, numbers, tuples, compiled patterns,
/// paths: `DATA_DIR.mkdir()` changes the disk, not the path), or a dict,
/// list or set built by a literal or a comprehension and the methods only
/// read it. `bound` gives the expressions of other names the module
/// assigns once.
fn harmless_calls(
    value: &Expr,
    methods: &std::collections::BTreeSet<String>,
    aliases: &BTreeMap<String, String>,
    bound: &BTreeMap<&str, &Expr>,
) -> bool {
    if immutable_value(value, aliases, bound, 0) {
        return true;
    }
    let container = match value {
        Expr::Dict(_)
        | Expr::List(_)
        | Expr::Set(_)
        | Expr::DictComp(_)
        | Expr::ListComp(_)
        | Expr::SetComp(_) => true,
        Expr::Call(c) => {
            dotted(&c.func).is_some_and(|p| matches!(p.as_slice(), ["dict" | "list" | "set"]))
                && !aliases.contains_key("dict")
                && !aliases.contains_key("list")
                && !aliases.contains_key("set")
        }
        _ => false,
    };
    container
        && methods
            .iter()
            .all(|m| READING_METHODS.contains(&m.as_str()))
}

/// Whether `e` gives an immutable value: a literal, a tuple of such, a
/// compiled pattern (`re.compile`), a path (`pathlib.Path(...)`, its
/// `/`, `.parent`, `.resolve()` and the like), or a name the module binds
/// once to one of these.
fn immutable_value(
    e: &Expr,
    aliases: &BTreeMap<String, String>,
    bound: &BTreeMap<&str, &Expr>,
    depth: u8,
) -> bool {
    if depth > 8 {
        return false;
    }
    let full = |f: &Expr| -> Option<String> {
        let parts = dotted(f)?;
        let base = aliases.get(parts[0])?;
        Some(
            std::iter::once(base.as_str())
                .chain(parts[1..].iter().copied())
                .collect::<Vec<_>>()
                .join("."),
        )
    };
    let again = |e: &Expr| immutable_value(e, aliases, bound, depth + 1);
    match e {
        Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_)
        | Expr::FString(_) => true,
        Expr::Tuple(t) => t.elts.iter().all(again),
        Expr::Name(n) => match n.id.as_str() {
            "__file__" | "__name__" => true,
            id => bound.get(id).is_some_and(|v| again(v)),
        },
        Expr::BinOp(b) => {
            matches!(
                b.op,
                ast::Operator::Div | ast::Operator::Add | ast::Operator::Mod | ast::Operator::Mult
            ) && again(&b.left)
                && again(&b.right)
        }
        Expr::Attribute(a) => {
            matches!(
                a.attr.id.as_str(),
                "parent" | "name" | "stem" | "suffix" | "anchor"
            ) && again(&a.value)
        }
        Expr::Subscript(s) => {
            matches!(s.value.as_ref(), Expr::Attribute(a) if a.attr.id.as_str() == "parents" && again(&a.value))
                && matches!(s.slice.as_ref(), Expr::NumberLiteral(_))
        }
        Expr::Call(c) => match c.func.as_ref() {
            Expr::Attribute(a)
                if matches!(
                    a.attr.id.as_str(),
                    "resolve"
                        | "expanduser"
                        | "absolute"
                        | "with_suffix"
                        | "with_name"
                        | "with_stem"
                        | "joinpath"
                        | "relative_to"
                        | "lower"
                        | "upper"
                        | "strip"
                        | "lstrip"
                        | "rstrip"
                        | "replace"
                        | "format"
                ) && again(&a.value) =>
            {
                true
            }
            f => {
                full(f).is_some_and(|f| {
                    matches!(
                        f.as_str(),
                        "re.compile"
                            | "pathlib.Path"
                            | "pathlib.PurePath"
                            | "pathlib.PosixPath"
                            | "pathlib.PurePosixPath"
                            | "pathlib.WindowsPath"
                            | "pathlib.PureWindowsPath"
                    )
                }) || dotted(f).is_some_and(|p| {
                    matches!(
                        p.as_slice(),
                        ["str" | "int" | "float" | "bool" | "bytes" | "frozenset" | "tuple"]
                    ) && !aliases.contains_key(p[0])
                })
            }
        },
        _ => false,
    }
}

/// Names bound more than once at module level (also inside `if`, `try`
/// and `with`), each time to a literal or to a value from outside the
/// analyzed code, at least once conditionally or from outside, never in a
/// loop and never declared `global` in a function: which binding applies
/// depends on the environment. Each maps to the digest of the text of the
/// top-level statements that bind it and of those that bind the names they
/// read, transitively, so a change to any of them tells the versions apart.
fn environment_bindings(
    m: &ParsedModule,
    aliases: &BTreeMap<String, String>,
    modules: &std::collections::BTreeSet<String>,
) -> BTreeMap<String, String> {
    use ruff_python_ast::visitor::Visitor;
    /// Whether `e` is a literal or a value from outside the analyzed code:
    /// a name, attribute or call (without lambdas) whose dotted head is an
    /// import of a module outside it, or a boolean, comparison or literal
    /// subscript of such values.
    fn plain(
        e: &Expr,
        aliases: &BTreeMap<String, String>,
        modules: &std::collections::BTreeSet<String>,
        consts: &std::collections::BTreeSet<String>,
    ) -> (bool, bool) {
        let leaf = |e: &Expr| -> bool {
            let head = match e {
                Expr::Call(c) => {
                    if c.arguments
                        .args
                        .iter()
                        .chain(c.arguments.keywords.iter().map(|k| &k.value))
                        .any(|a| matches!(a, Expr::Lambda(_)))
                    {
                        return false;
                    }
                    c.func.as_ref()
                }
                other => other,
            };
            let Some(parts) = dotted(head) else {
                return false;
            };
            let Some(target) = aliases.get(parts[0]) else {
                return false;
            };
            !modules.iter().any(|m| {
                target == m
                    || target.starts_with(&format!("{m}."))
                    || m.starts_with(&format!("{target}."))
            })
        };
        match e {
            Expr::NoneLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::NumberLiteral(_)
            | Expr::StringLiteral(_)
            | Expr::BytesLiteral(_) => (true, false),
            // A module constant bound once to a literal
            // (`_VERSION_1 = "1"`, then `_FLAVOR = _VERSION_1`).
            Expr::Name(n) if consts.contains(n.id.as_str()) => (true, false),
            Expr::BoolOp(b) => b.values.iter().fold((true, false), |(ok, out), v| {
                let (o, x) = plain(v, aliases, modules, consts);
                (ok && o, out || x)
            }),
            Expr::Compare(c) => c.operands.iter().fold((true, false), |(ok, out), v| {
                let (o, x) = plain(v, aliases, modules, consts);
                (ok && o, out || x)
            }),
            Expr::UnaryOp(u) if u.op == UnaryOp::Not => plain(&u.operand, aliases, modules, consts),
            Expr::Subscript(sub) if literal(&sub.slice).is_some() => {
                let (ok, out) = plain(&sub.value, aliases, modules, consts);
                (ok && out, out)
            }
            other => {
                let ok = leaf(other);
                (ok, ok)
            }
        }
    }
    // name -> (bindings, all plain, some conditional or from outside,
    // top-level statement indices)
    type Found = (u32, bool, bool, std::collections::BTreeSet<usize>);
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    fn walk<'a>(
        stmts: &'a [Stmt],
        top: usize,
        nested: bool,
        out: &mut Vec<(usize, bool, &'a Stmt)>,
    ) {
        for stmt in stmts {
            match stmt {
                Stmt::If(s) => {
                    walk(&s.body, top, true, out);
                    for c in &s.elif_else_clauses {
                        walk(&c.body, top, true, out);
                    }
                }
                Stmt::Try(t) => {
                    walk(&t.body, top, true, out);
                    for h in &t.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        walk(&h.body, top, true, out);
                    }
                    walk(&t.orelse, top, true, out);
                    walk(&t.finalbody, top, true, out);
                }
                Stmt::With(w) => walk(&w.body, top, true, out),
                other => out.push((top, nested, other)),
            }
        }
    }
    let mut flat = Vec::new();
    for (i, stmt) in m.ast.body.iter().enumerate() {
        walk(std::slice::from_ref(stmt), i, false, &mut flat);
    }
    // Every store at module level (loops, imports, defs, `with ... as`,
    // `:=`) counts: a name bound anywhere else than by the assignments
    // below is not one of these.
    let mut stores = Stores::default();
    for stmt in &m.ast.body {
        stores.visit_stmt(stmt);
    }
    let consts: std::collections::BTreeSet<String> = m
        .ast
        .body
        .iter()
        .filter_map(|stmt| match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] if literal(&a.value).is_some() => Some(n.id.to_string()),
                _ => None,
            },
            _ => None,
        })
        .filter(|n| {
            stores.counts.get(n) == Some(&1)
                && !stores.globals.contains(n)
                && !stores.unsafe_names.contains(n)
                && !stores.changes(n)
        })
        .collect();
    let mut bind = |name: &str, (ok, out): (bool, bool), nested: bool, top: usize| {
        let e = found
            .entry(name.to_owned())
            .or_insert((0, true, false, Default::default()));
        e.0 += 1;
        e.1 &= ok;
        e.2 |= nested || out;
        e.3.insert(top);
    };
    for &(top, nested, stmt) in &flat {
        match stmt {
            Stmt::Assign(a) => {
                for t in &a.targets {
                    match t {
                        Expr::Name(n) if a.targets.len() == 1 => {
                            bind(
                                n.id.as_str(),
                                plain(&a.value, aliases, modules, &consts),
                                nested,
                                top,
                            );
                        }
                        other => {
                            let mut names = Vec::new();
                            target_names(other, &mut names);
                            for n in names {
                                bind(&n, (false, false), nested, top);
                            }
                        }
                    }
                }
            }
            Stmt::AnnAssign(a) => {
                if let (Expr::Name(n), Some(v)) = (a.target.as_ref(), &a.value) {
                    bind(
                        n.id.as_str(),
                        plain(v, aliases, modules, &consts),
                        nested,
                        top,
                    );
                }
            }
            _ => {}
        }
    }
    let names: Vec<(String, std::collections::BTreeSet<usize>)> = found
        .into_iter()
        .filter(|(name, (count, ok, either, _))| {
            *count > 1
                && *ok
                && *either
                && stores.counts.get(name) == Some(count)
                && !stores.globals.contains(name)
                && !stores.unsafe_names.contains(name)
                && !stores.changes(name)
        })
        .map(|(name, (_, _, _, tops))| (name, tops))
        .collect();
    if names.is_empty() {
        return BTreeMap::new();
    }
    /// Names read anywhere in a statement.
    #[derive(Default)]
    struct Reads(std::collections::BTreeSet<String>);
    impl<'a> Visitor<'a> for Reads {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Name(n) = expr
                && n.ctx == ast::ExprContext::Load
            {
                self.0.insert(n.id.to_string());
            }
            ruff_python_ast::visitor::walk_expr(self, expr);
        }
    }
    let body = &m.ast.body;
    let bound: Vec<std::collections::BTreeSet<String>> = body
        .iter()
        .map(|stmt| {
            let mut st = Stores::default();
            st.visit_stmt(stmt);
            st.counts.into_keys().collect()
        })
        .collect();
    let reads: Vec<std::collections::BTreeSet<String>> = body
        .iter()
        .map(|stmt| {
            let mut r = Reads::default();
            r.visit_stmt(stmt);
            r.0
        })
        .collect();
    names
        .into_iter()
        .map(|(name, mut tops)| {
            loop {
                let wanted: std::collections::BTreeSet<&String> =
                    tops.iter().flat_map(|&i| reads[i].iter()).collect();
                let more: Vec<usize> = (0..body.len())
                    .filter(|j| !tops.contains(j) && bound[*j].iter().any(|n| wanted.contains(n)))
                    .collect();
                if more.is_empty() {
                    break;
                }
                tops.extend(more);
            }
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for i in tops {
                let r = ruff_text_size::Ranged::range(&body[i]);
                for b in m.text[usize::from(r.start())..usize::from(r.end())].bytes() {
                    hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            (name, format!("{:08x}", hash as u32))
        })
        .collect()
}

/// The names a class defined inside functions may read from them.
#[derive(Clone, Default)]
struct LocalScope {
    names: std::collections::BTreeSet<String>,
    /// Classes defined once in a function, by name, with their symbols.
    classes: BTreeMap<String, String>,
}

/// The statements of a function body, those in its blocks too.
pub(super) fn statements_of(body: &[Stmt]) -> Vec<&Stmt> {
    use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
    struct All<'a>(Vec<&'a Stmt>);
    impl<'a> StatementVisitor<'a> for All<'a> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            self.0.push(stmt);
            if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                walk_stmt(self, stmt);
            }
        }
    }
    let mut all = All(Vec::new());
    all.visit_body(body);
    all.0
}

/// The most top-level statements one digest of `module_bound` may cover:
/// a name whose binding reaches more code stays unknown.
const MAX_BOUND_STATEMENTS: usize = 400;

/// See `EnumIndex::module_bound`.
fn module_bound(
    modules: &BTreeMap<String, ParsedModule>,
    all_aliases: &BTreeMap<&String, BTreeMap<String, String>>,
    analyzed: &std::collections::BTreeSet<String>,
    known: &dyn Fn(&str) -> bool,
) -> BTreeMap<String, String> {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    use std::collections::{BTreeSet, HashSet};
    /// What one top-level statement binds and reads. `values`: names bound
    /// to a computed value (assignments, loop and `with` targets, `:=`, and
    /// names its functions assign through `global`); `bound`: those and
    /// the names of defs, classes and imports; `reads`: names and dotted
    /// pairs (`mod.name`) read anywhere in it.
    #[derive(Default)]
    struct Top {
        values: HashSet<String>,
        bound: HashSet<String>,
        reads: HashSet<String>,
    }
    struct V<'t> {
        top: &'t mut Top,
        depth: u32,
        /// Inside a comprehension, whose targets are its own.
        comprehension: u32,
    }
    /// Names a function body assigns, with the names it declares `global`.
    #[derive(Default)]
    struct Assigned {
        stores: HashSet<String>,
        globals: HashSet<String>,
    }
    impl<'a> Visitor<'a> for Assigned {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Global(g) => self
                    .globals
                    .extend(g.names.iter().map(|n| n.id.to_string())),
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Name(n) = expr
                && n.ctx == ast::ExprContext::Store
            {
                self.stores.insert(n.id.to_string());
            }
            walk_expr(self, expr);
        }
    }
    impl<'a> Visitor<'a> for V<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(f) => {
                    if self.depth == 0 {
                        self.top.bound.insert(f.name.id.to_string());
                    }
                    let mut a = Assigned::default();
                    for s in &f.body {
                        a.visit_stmt(s);
                    }
                    for g in a.globals.intersection(&a.stores) {
                        self.top.values.insert(g.clone());
                        self.top.bound.insert(g.clone());
                    }
                    self.depth += 1;
                    walk_stmt(self, stmt);
                    self.depth -= 1;
                }
                Stmt::ClassDef(c) => {
                    if self.depth == 0 {
                        self.top.bound.insert(c.name.id.to_string());
                    }
                    self.depth += 1;
                    walk_stmt(self, stmt);
                    self.depth -= 1;
                }
                Stmt::Import(i) if self.depth == 0 => {
                    for a in &i.names {
                        self.top.bound.insert(a.asname.as_ref().map_or_else(
                            || a.name.id.split('.').next().unwrap_or("").to_owned(),
                            |n| n.id.to_string(),
                        ));
                    }
                }
                Stmt::ImportFrom(f) if self.depth == 0 => {
                    for a in &f.names {
                        self.top
                            .bound
                            .insert(a.asname.as_ref().unwrap_or(&a.name).id.to_string());
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Name(n) if n.ctx == ast::ExprContext::Load => {
                    self.top.reads.insert(n.id.to_string());
                }
                Expr::Name(n) if self.depth == 0 && self.comprehension == 0 => {
                    self.top.values.insert(n.id.to_string());
                    self.top.bound.insert(n.id.to_string());
                }
                Expr::Attribute(a) => {
                    if let Expr::Name(n) = a.value.as_ref() {
                        self.top.reads.insert(format!("{}.{}", n.id, a.attr.id));
                    }
                }
                Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                    self.comprehension += 1;
                    walk_expr(self, expr);
                    self.comprehension -= 1;
                    return;
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let tops: BTreeMap<&str, Vec<Top>> = modules
        .iter()
        .map(|(name, m)| {
            let all = m
                .ast
                .body
                .iter()
                .map(|stmt| {
                    let mut top = Top::default();
                    V {
                        top: &mut top,
                        depth: 0,
                        comprehension: 0,
                    }
                    .visit_stmt(stmt);
                    top
                })
                .collect();
            (name.as_str(), all)
        })
        .collect();
    // name -> top-level statements binding it, by module.
    let binders: BTreeMap<&str, HashMap<&str, Vec<usize>>> = tops
        .iter()
        .map(|(m, all)| {
            let mut by: HashMap<&str, Vec<usize>> = HashMap::new();
            for (i, t) in all.iter().enumerate() {
                for n in &t.bound {
                    by.entry(n.as_str()).or_default().push(i);
                }
            }
            (*m, by)
        })
        .collect();
    let mut out = BTreeMap::new();
    for (module, all) in &tops {
        // Read in functions, by other module-level code or, for all this
        // module knows, by code that imports it with `*`.
        let read: HashSet<&str> = all
            .iter()
            .flat_map(|t| t.reads.iter().map(String::as_str))
            .collect();
        let candidates: BTreeSet<&str> = all
            .iter()
            .flat_map(|t| t.values.iter().map(String::as_str))
            .filter(|n| {
                (read.contains(n) || !n.starts_with('_')) && !known(&format!("{module}.{n}"))
            })
            .collect();
        let empty = BTreeMap::new();
        let aliases_of = |m: &str| -> &BTreeMap<String, String> {
            all_aliases
                .iter()
                .find(|(k, _)| k.as_str() == m)
                .map_or(&empty, |(_, a)| a)
        };
        'names: for name in candidates {
            let mut seen: BTreeSet<(&str, usize)> = BTreeSet::new();
            let mut work: Vec<(&str, usize)> = binders[module][name]
                .iter()
                .map(|&i| (*module, i))
                .collect();
            while let Some((m, i)) = work.pop() {
                if !seen.insert((m, i)) {
                    continue;
                }
                if seen.len() > MAX_BOUND_STATEMENTS {
                    continue 'names;
                }
                let aliases = aliases_of(m);
                for r in &tops[m][i].reads {
                    let mut add = |owner: &str, n: &str| {
                        if let Some((key, by)) = binders.get_key_value(owner)
                            && let Some(js) = by.get(n)
                        {
                            work.extend(js.iter().map(|&j| (*key, j)));
                        }
                    };
                    let (head, attr) = match r.split_once('.') {
                        Some((h, a)) => (h, Some(a)),
                        None => (r.as_str(), None),
                    };
                    if attr.is_none() {
                        add(m, head);
                    }
                    let Some(full) = aliases.get(head) else {
                        continue;
                    };
                    match attr {
                        Some(a) if analyzed.contains(full) => add(full, a),
                        Some(_) => {}
                        None => {
                            if let Some((owner, n)) = full.rsplit_once('.')
                                && analyzed.contains(owner)
                            {
                                add(owner, n);
                            }
                        }
                    }
                }
            }
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for (m, i) in &seen {
                let module = &modules[*m];
                let r = ruff_text_size::Ranged::range(&module.ast.body[*i]);
                for b in m
                    .bytes()
                    .chain(module.text[usize::from(r.start())..usize::from(r.end())].bytes())
                {
                    hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            out.insert(format!("{module}.{name}"), format!("{:08x}", hash as u32));
        }
    }
    out
}

/// `base.name`; just `name` at the top (`from .. import name` in a module
/// of a top-level package whose directory is a package too).
fn member(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}.{name}")
    }
}

/// The names an assignment target binds (`a`, `a, (b, *c)`).
fn target_names(target: &Expr, out: &mut Vec<String>) {
    match target {
        Expr::Name(n) => out.push(n.id.to_string()),
        Expr::Tuple(t) => t.elts.iter().for_each(|e| target_names(e, out)),
        Expr::List(l) => l.elts.iter().for_each(|e| target_names(e, out)),
        Expr::Starred(s) => target_names(&s.value, out),
        _ => {}
    }
}

type ModuleState = (
    BTreeMap<String, ModuleObject>,
    BTreeMap<String, Lit>,
    BTreeMap<String, [u32; 2]>,
    BTreeMap<String, String>,
    BTreeMap<String, Vec<String>>,
);

/// What some module may change at import time, by full symbol: the
/// methods called directly on it, or `None` for any other change.
type Changed = BTreeMap<String, Option<std::collections::BTreeSet<String>>>;

/// The modules whose import-time code changes a name of [`Changed`].
type Contributors = BTreeMap<String, std::collections::BTreeSet<String>>;

/// A module of tests, examples, docs, benchmarks or stand-alone scripts
/// (`tests.test_api`, `scripts.check_memory`, `conftest`): no module of
/// the product imports it.
pub(crate) fn not_imported_by_product(module: &str) -> bool {
    module.split('.').any(|p| {
        matches!(
            p,
            "tests"
                | "test"
                | "testing"
                | "conftest"
                | "examples"
                | "example"
                | "docs"
                | "benchmarks"
                | "benchmark"
                | "scripts"
                | "script"
        ) || p.starts_with("test_")
            || p.ends_with("_test")
            || p.ends_with("_tests")
    })
}

/// FNV-1a digest of some texts, as hex.
fn text_digest<'t>(texts: impl IntoIterator<Item = &'t str>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for text in texts {
        for b in text.bytes().chain(std::iter::once(0)) {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// How an attribute stored on a module-level name at import time is
/// written among the methods called on it in [`Changed`].
const STORED: char = '=';

/// How the opacity reason of a class decorator the index does not
/// understand starts.
const CLASS_DECORATOR: &str = "class decorator @";

/// Module-level objects built by constructor calls with constant arguments,
/// initial values of names that functions rebind with `global`, and the
/// expressions of other names assigned once and never changed (`changed`:
/// what any module changes).
fn module_state(
    module: &str,
    m: &ParsedModule,
    aliases: &BTreeMap<String, String>,
    constants: &BTreeMap<String, Lit>,
    changed: &Changed,
) -> ModuleState {
    use ruff_python_ast::visitor::Visitor;
    let mut stores = Stores::default();
    for stmt in super::effective_body(&m.ast.body) {
        stores.visit_stmt(stmt);
    }
    let mut objects = BTreeMap::new();
    let mut initials = BTreeMap::new();
    let mut exprs = BTreeMap::new();
    let mut skipped = BTreeMap::new();
    let mut stored_attrs = BTreeMap::new();
    let lit = |e: &Expr| {
        const_eval(e, constants, aliases)
            .as_ref()
            .and_then(Lit::from_value)
    };
    // Names assigned once, with their expressions.
    let bound: BTreeMap<&str, &Expr> = super::effective_body(&m.ast.body)
        .into_iter()
        .filter_map(|stmt| match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] => Some((n.id.as_str(), a.value.as_ref())),
                _ => None,
            },
            Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                (Expr::Name(n), Some(v)) => Some((n.id.as_str(), v.as_ref())),
                _ => None,
            },
            _ => None,
        })
        .filter(|(n, _)| stores.counts.get(*n) == Some(&1))
        .collect();
    for stmt in super::effective_body(&m.ast.body) {
        let (name, value) = match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] => (n.id.as_str(), a.value.as_ref()),
                _ => continue,
            },
            Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                (Expr::Name(n), Some(v)) => (n.id.as_str(), v.as_ref()),
                _ => continue,
            },
            _ => continue,
        };
        if stores.counts.get(name) != Some(&1) {
            continue;
        }
        if stores.globals.contains(name) {
            if let Some(v) = lit(value) {
                initials.insert(name.to_owned(), v);
            }
            continue;
        }
        // Changed in place only while functions run: built once per run,
        // the run's own changes are kept (`_cache = {}`, `_reg = Reg()`).
        if constants.contains_key(name) {
            continue;
        }
        // Attributes stored on the object at import time do not change
        // the rest of it: the object is built, and those attributes are
        // unknown (`settings = Settings()`, then `settings.KEY = ...`).
        let (is_changed, stored) = match changed.get(&format!("{module}.{name}")) {
            None => (false, Vec::new()),
            Some(None) => (true, Vec::new()),
            Some(Some(methods)) => {
                let (stored, calls): (std::collections::BTreeSet<String>, _) =
                    methods.iter().cloned().partition(|m| m.starts_with(STORED));
                let stored: Vec<String> = stored
                    .iter()
                    .map(|m| m[STORED.len_utf8()..].to_owned())
                    .collect();
                let changed = !calls.is_empty() && !harmless_calls(value, &calls, aliases, &bound);
                (changed, stored)
            }
        };
        if !is_changed && !stored.is_empty() {
            stored_attrs.insert(name.to_owned(), stored);
        }
        let expr_ok = !is_changed && !matches!(value, Expr::Lambda(_));
        let r = ruff_text_size::Ranged::range(value);
        let range = [u32::from(r.start()), u32::from(r.end())];
        match module_object(value, aliases, &lit) {
            // An object something changes at import time is not rebuilt.
            // A logger configured or used then (`logger.setLevel()`,
            // `logger.info()`) is still the same opaque logger.
            Some(o) if is_changed && o.class != "logging.getLogger" => {
                skipped.insert(name.to_owned(), o.class);
            }
            Some(o) => {
                objects.insert(name.to_owned(), o);
            }
            None if expr_ok => {
                exprs.insert(name.to_owned(), range);
            }
            None if is_changed => {
                skipped.insert(name.to_owned(), String::new());
            }
            None => {}
        }
    }
    (objects, initials, exprs, skipped, stored_attrs)
}

/// `X = Class(constants)`, `X = factory(constants)`, `X = object()`.
fn module_object(
    value: &Expr,
    aliases: &BTreeMap<String, String>,
    lit: &dyn Fn(&Expr) -> Option<Lit>,
) -> Option<ModuleObject> {
    let Expr::Call(c) = value else { return None };
    let parts = dotted(&c.func)?;
    let class = match aliases.get(parts[0]) {
        Some(base) => std::iter::once(base.as_str())
            .chain(parts[1..].iter().copied())
            .collect::<Vec<_>>()
            .join("."),
        None if parts == ["object"] => "object".to_owned(),
        None => return None,
    };
    // `logger = logging.getLogger(__name__)`: the logger is the same
    // opaque object whatever its name.
    if class == "logging.getLogger" {
        return Some(ModuleObject {
            class,
            args: Vec::new(),
            kwargs: Vec::new(),
        });
    }
    let args = c
        .arguments
        .args
        .iter()
        .map(lit)
        .collect::<Option<Vec<_>>>()?;
    let kwargs = c
        .arguments
        .keywords
        .iter()
        .map(|k| Some((k.arg.as_ref()?.id.to_string(), lit(&k.value)?)))
        .collect::<Option<Vec<_>>>()?;
    Some(ModuleObject {
        class,
        args,
        kwargs,
    })
}

/// A module's `__all__` when it is a literal list or tuple of strings.
pub(super) fn literal_all(m: &ParsedModule) -> Option<Vec<String>> {
    m.ast.body.iter().rev().find_map(|stmt| {
        let Stmt::Assign(a) = stmt else { return None };
        let [Expr::Name(n)] = a.targets.as_slice() else {
            return None;
        };
        if n.id.as_str() != "__all__" {
            return None;
        }
        let items = match a.value.as_ref() {
            Expr::List(l) => &l.elts,
            Expr::Tuple(t) => &t.elts,
            _ => return None,
        };
        items
            .iter()
            .map(|e| match e {
                Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
                _ => None,
            })
            .collect()
    })
}

pub(super) fn is_package(m: &ParsedModule) -> bool {
    m.path.ends_with("__init__.py")
}

/// Absolute module of `from <level dots><module> import ...` in `current`.
pub(super) fn absolute(
    current: &str,
    package: bool,
    level: u32,
    module: Option<&str>,
) -> Option<String> {
    let mut base: Vec<&str> = current.split('.').collect();
    if level > 0 {
        // A module's package is its parent; a package is its own.
        let drop = level as usize - usize::from(package);
        if drop > base.len() {
            return None;
        }
        base.truncate(base.len() - drop);
        if let Some(m) = module {
            base.extend(m.split('.'));
        }
        Some(base.join("."))
    } else {
        module.map(str::to_owned)
    }
}

fn module_aliases(name: &str, m: &ParsedModule) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for stmt in super::effective_body(&m.ast.body) {
        match stmt {
            Stmt::Import(i) => {
                for a in &i.names {
                    let full = a.name.id.to_string();
                    match &a.asname {
                        Some(as_) => out.insert(as_.id.to_string(), full),
                        None => {
                            let first = full.split('.').next().unwrap_or(&full).to_owned();
                            out.insert(first.clone(), first)
                        }
                    };
                }
            }
            Stmt::ImportFrom(f) => {
                let Some(base) = absolute(
                    name,
                    is_package(m),
                    f.level,
                    f.module.as_ref().map(|x| x.id.as_str()),
                ) else {
                    continue;
                };
                for a in &f.names {
                    if a.name.id.as_str() == "*" {
                        continue;
                    }
                    let local = a.asname.as_ref().unwrap_or(&a.name).id.to_string();
                    out.insert(local, member(&base, a.name.id.as_str()));
                }
            }
            Stmt::ClassDef(c) => {
                out.insert(c.name.id.to_string(), format!("{name}.{}", c.name.id));
            }
            Stmt::FunctionDef(f) => {
                out.insert(f.name.id.to_string(), format!("{name}.{}", f.name.id));
            }
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] => {
                    out.insert(n.id.to_string(), format!("{name}.{}", n.id));
                }
                // `A, B = ...`: module-level names too.
                [
                    Expr::Tuple(ast::ExprTuple { elts, .. })
                    | Expr::List(ast::ExprList { elts, .. }),
                ] => {
                    for e in elts {
                        if let Expr::Name(n) = e {
                            out.insert(n.id.to_string(), format!("{name}.{}", n.id));
                        }
                    }
                }
                _ => {}
            },
            Stmt::AnnAssign(a) => {
                if let Expr::Name(n) = a.target.as_ref() {
                    out.insert(n.id.to_string(), format!("{name}.{}", n.id));
                }
            }
            _ => {}
        }
    }
    out
}

/// Dotted parts of a Name/Attribute chain (`a.b.C` -> ["a", "b", "C"]).
pub fn dotted(expr: &Expr) -> Option<Vec<&str>> {
    match expr {
        Expr::Name(n) => Some(vec![n.id.as_str()]),
        Expr::Attribute(a) => {
            let mut v = dotted(&a.value)?;
            v.push(a.attr.id.as_str());
            Some(v)
        }
        _ => None,
    }
}

/// `field(default=<literal>)` or `field(default_factory=list)` (also
/// `dict`, `tuple`, `str`, `int`, `float`, `bool` or a lambda returning a
/// literal): a fresh literal value per instance. Options that change the
/// generated `__init__` (`init`, `kw_only`) stay opaque.
/// A tuple of literals (`("a", "b")`, nested tuples too): immutable, so
/// a field default that every object may share.
fn literal_tuple(expr: &Expr) -> Option<Lit> {
    let Expr::Tuple(t) = expr else { return None };
    t.elts
        .iter()
        .map(|e| literal(e).or_else(|| literal_tuple(e)))
        .collect::<Option<Vec<_>>>()
        .map(Lit::Tuple)
}

fn field_call_default(expr: &Expr) -> Option<Lit> {
    let Expr::Call(call) = expr else { return None };
    let name = dotted(&call.func)?;
    if name != ["field"] && name != ["dataclasses", "field"] {
        return None;
    }
    if !call.arguments.args.is_empty() {
        return None;
    }
    let mut default = None;
    for k in call.arguments.keywords.iter() {
        match k.arg.as_ref()?.as_str() {
            "default" => default = Some(literal(&k.value)?),
            "default_factory" => default = Some(factory_lit(&k.value)?),
            "hash" | "metadata" | "doc" => {}
            "kw_only" | "init" | "repr" | "compare"
                if matches!(literal(&k.value), Some(Lit::Bool(_))) => {}
            _ => return None,
        }
    }
    default
}

/// How a `field(...)` default enters the generated `__init__`.
#[derive(Default)]
struct FieldOptions {
    kw_only: Option<bool>,
    no_init: bool,
    no_repr: bool,
    no_compare: bool,
    /// `field(...)` without a default.
    required: bool,
}

fn field_options(expr: &Expr) -> FieldOptions {
    let mut out = FieldOptions::default();
    let Expr::Call(call) = expr else { return out };
    if !dotted(&call.func).is_some_and(|n| n == ["field"] || n == ["dataclasses", "field"]) {
        return out;
    }
    out.required = call.arguments.args.is_empty()
        && call.arguments.keywords.iter().all(|k| {
            k.arg.as_ref().is_some_and(|a| {
                matches!(a.as_str(), "kw_only" | "init" | "hash" | "metadata" | "doc")
                    || matches!(a.as_str(), "repr" | "compare")
                        && matches!(literal(&k.value), Some(Lit::Bool(_)))
            })
        });
    for k in &call.arguments.keywords {
        let (Some(name), Expr::BooleanLiteral(b)) = (&k.arg, &k.value) else {
            continue;
        };
        match name.as_str() {
            "kw_only" => out.kw_only = Some(b.value),
            "init" => out.no_init = !b.value,
            "repr" => out.no_repr = !b.value,
            "compare" => out.no_compare = !b.value,
            _ => {}
        }
    }
    out
}

fn literal(expr: &Expr) -> Option<Lit> {
    match expr {
        Expr::NumberLiteral(n) => match &n.value {
            Number::Int(i) => i.as_i64().map(Lit::Int),
            Number::Float(f) => Some(Lit::Float(*f)),
            Number::Complex { .. } => None,
        },
        Expr::BooleanLiteral(b) => Some(Lit::Bool(b.value)),
        Expr::NoneLiteral(_) => Some(Lit::None),
        Expr::StringLiteral(s) => Some(Lit::Str(s.value.to_str().to_owned())),
        Expr::UnaryOp(u) if u.op == UnaryOp::USub => match literal(&u.operand)? {
            Lit::Int(i) => i.checked_neg().map(Lit::Int),
            Lit::Float(f) => Some(Lit::Float(-f)),
            _ => None,
        },
        _ => None,
    }
}

fn is_auto(expr: &Expr) -> bool {
    match expr {
        Expr::Call(c) if c.arguments.is_empty() => {
            dotted(&c.func).is_some_and(|d| d.last() == Some(&"auto"))
        }
        _ => false,
    }
}

impl EnumIndex {
    /// Find Enum classes in all modules of a snapshot.
    pub fn build(modules: &BTreeMap<String, ParsedModule>) -> EnumIndex {
        let mut index = EnumIndex {
            modules: modules.keys().cloned().collect(),
            ..EnumIndex::default()
        };
        let all_aliases: BTreeMap<&String, BTreeMap<String, String>> = modules
            .iter()
            .map(|(name, m)| (name, module_aliases(name, m)))
            .collect();
        let (changed, contributors) = changed_everywhere(modules, &all_aliases, &index.modules);
        for (name, m) in modules {
            let aliases = all_aliases[name].clone();
            let constants = module_constants(m, &aliases);
            for stmt in super::effective_body(&m.ast.body) {
                let (target, value) = match stmt {
                    Stmt::Assign(a) => match a.targets.as_slice() {
                        [Expr::Name(n)] => (n.id.as_str(), a.value.as_ref()),
                        _ => continue,
                    },
                    Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                        (Expr::Name(n), Some(v)) => (n.id.as_str(), v.as_ref()),
                        _ => continue,
                    },
                    _ => continue,
                };
                let typing = match value {
                    Expr::Subscript(s) => dotted(&s.value).is_some_and(|p| {
                        matches!(
                            *p.last().unwrap_or(&""),
                            "Union"
                                | "Optional"
                                | "List"
                                | "Dict"
                                | "Tuple"
                                | "Sequence"
                                | "Mapping"
                                | "Literal"
                                | "list"
                                | "dict"
                                | "tuple"
                                | "Iterable"
                        )
                    }),
                    Expr::BinOp(b) => b.op == ast::Operator::BitOr,
                    // `text_type = str`: an alias of a builtin type, assigned
                    // once at module level.
                    Expr::Name(n) => {
                        matches!(
                            n.id.as_str(),
                            "int" | "float" | "str" | "bool" | "bytes" | "bytearray" | "list"
                                | "tuple" | "dict" | "set" | "frozenset" | "type" | "object"
                        ) && super::effective_body(&m.ast.body)
                            .into_iter()
                            .filter(|s| matches!(s, Stmt::Assign(a) if a.targets.iter().any(|t| matches!(t, Expr::Name(x) if x.id.as_str() == target))))
                            .count()
                            == 1
                    }
                    _ => false,
                };
                if typing {
                    index
                        .type_aliases
                        .insert(format!("{name}.{target}"), text_of(name, value));
                }
            }
            // `if TYPE_CHECKING:` bodies are left out of the module's
            // effective body; their typing aliases are what annotations
            // mean.
            for stmt in &m.ast.body {
                let Stmt::If(s) = stmt else { continue };
                if !dotted(&s.test).is_some_and(|p| p.last() == Some(&"TYPE_CHECKING")) {
                    continue;
                }
                for stmt in &s.body {
                    let (target, value) = match stmt {
                        Stmt::Assign(a) => match a.targets.as_slice() {
                            [Expr::Name(n)] => (n.id.as_str(), a.value.as_ref()),
                            _ => continue,
                        },
                        Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                            (Expr::Name(n), Some(v)) => (n.id.as_str(), v.as_ref()),
                            _ => continue,
                        },
                        _ => continue,
                    };
                    let typing = match value {
                        Expr::Subscript(s) => dotted(&s.value).is_some_and(|p| {
                            matches!(
                                *p.last().unwrap_or(&""),
                                "Annotated" | "Union" | "Optional" | "Literal"
                            )
                        }),
                        Expr::BinOp(b) => b.op == ast::Operator::BitOr,
                        _ => false,
                    };
                    if typing {
                        index
                            .annotation_aliases
                            .insert(format!("{name}.{target}"), text_of(name, value));
                    }
                }
            }
            for (k, digest) in environment_bindings(m, &aliases, &index.modules) {
                index.module_external.insert(format!("{name}.{k}"), digest);
            }
            let (objects, initials, exprs, skipped, stored) =
                module_state(name, m, &aliases, &constants, &changed);
            for (k, class) in skipped {
                let full = format!("{name}.{k}");
                // The module of the object's class, when it is analyzed.
                let class_module = (1..class.split('.').count())
                    .rev()
                    .map(|n| class.split('.').take(n).collect::<Vec<_>>().join("."))
                    .find(|m| modules.contains_key(m));
                let mut sources: std::collections::BTreeSet<&String> =
                    contributors.get(&full).into_iter().flatten().collect();
                sources.insert(name);
                if let Some(c) = &class_module
                    && let Some((key, _)) = modules.get_key_value(c)
                {
                    sources.insert(key);
                }
                let digest = text_digest(
                    sources
                        .iter()
                        .flat_map(|m| [m.as_str(), modules[*m].text.as_str()]),
                );
                index.module_changed_digest.insert(full.clone(), digest);
                index.module_changed.insert(full);
            }
            for (k, attrs) in stored {
                index.module_stored.insert(format!("{name}.{k}"), attrs);
            }
            for (k, ranges) in import_updates(m, &aliases, &index.modules) {
                index.module_updates.insert(format!("{name}.{k}"), ranges);
            }
            for (k, v) in exprs {
                index.module_exprs.insert(format!("{name}.{k}"), v);
            }
            index.aliases.insert(name.clone(), aliases);
            for (k, v) in objects {
                index.module_objects.insert(format!("{name}.{k}"), v);
            }
            for (k, v) in initials {
                index.global_initials.insert(format!("{name}.{k}"), v);
            }
            for (k, v) in constants {
                index.constants.insert(format!("{name}.{k}"), v);
            }
        }
        // `from pkg.mod import *`: the public names of that module (its
        // `__all__` when it is a literal list), repeated for chains.
        let stars: Vec<(String, String)> = modules
            .iter()
            .flat_map(|(name, m)| {
                super::effective_body(&m.ast.body)
                    .into_iter()
                    .filter_map(move |stmt| match stmt {
                        Stmt::ImportFrom(f)
                            if f.names.iter().any(|a| a.name.id.as_str() == "*") =>
                        {
                            absolute(
                                name,
                                is_package(m),
                                f.level,
                                f.module.as_ref().map(|x| x.id.as_str()),
                            )
                            .map(|base| (name.clone(), base))
                        }
                        _ => None,
                    })
            })
            .collect();
        for (name, base) in &stars {
            let inside = index.modules.iter().any(|m| {
                m == base
                    || m.starts_with(&format!("{base}."))
                    || base.starts_with(&format!("{m}."))
            });
            if !inside {
                index
                    .star_outside
                    .entry(name.clone())
                    .or_default()
                    .push(base.clone());
            }
        }
        let known = |full: &str| {
            index.constants.contains_key(full)
                || index.module_objects.contains_key(full)
                || index.global_initials.contains_key(full)
                || index.module_exprs.contains_key(full)
                || index.module_external.contains_key(full)
        };
        // A name with a value the run computes, or an object it builds, may
        // turn out to be out of its reach.
        let computed = |full: &str| {
            index.module_objects.contains_key(full) || index.module_exprs.contains_key(full)
        };
        let bound = module_bound(modules, &all_aliases, &index.modules, &|full| {
            known(full) && !computed(full)
        });
        let (computed, bound) = bound.into_iter().partition(|(full, _)| computed(full));
        index.module_bound = bound;
        index.module_digest = computed;
        for _ in 0..3 {
            for (name, base) in &stars {
                let Some(source) = index.aliases.get(base).cloned() else {
                    continue;
                };
                let exported = modules.get(base).and_then(literal_all);
                let target = index.aliases.entry(name.clone()).or_default();
                for (local, full) in source {
                    let public = match &exported {
                        Some(all) => all.contains(&local),
                        None => !local.starts_with('_'),
                    };
                    if public {
                        target.entry(local).or_insert(full);
                    }
                }
            }
        }
        // Classes whose bases include an Enum class found so far; repeat so
        // that a subclass of an Enum defined later is found too.
        for _ in 0..4 {
            let before = index.classes.len();
            for (name, m) in modules {
                for stmt in super::effective_body(&m.ast.body) {
                    if let Stmt::ClassDef(c) = stmt {
                        let symbol = format!("{name}.{}", c.name.id);
                        if !index.classes.contains_key(&symbol)
                            && let Some((kind, mixin)) = index.enum_kind(name, c)
                        {
                            let mut def = members(kind, c);
                            def.mixin = mixin;
                            def.module = name.clone();
                            def.methods = c
                                .body
                                .iter()
                                .filter_map(|s| match s {
                                    Stmt::FunctionDef(f) => Some(f.name.id.to_string()),
                                    _ => None,
                                })
                                .collect();
                            def.total_ordering = c.decorator_list.iter().any(|d| {
                                dotted(&d.expression)
                                    .and_then(|p| index.resolve(name, &p))
                                    .as_deref()
                                    == Some("functools.total_ordering")
                            });
                            index.classes.insert(symbol, def);
                        }
                    }
                }
            }
            if index.classes.len() == before {
                break;
            }
        }
        // Module constants that hold Enum members (`DEFAULT = Color.RED`,
        // `{"a": Color.RED}`), now that the Enum classes are known.
        if !index.classes.is_empty() {
            for (name, m) in modules {
                let Some(aliases) = index.aliases.get(name) else {
                    continue;
                };
                let mut seed = BTreeMap::new();
                let locals = aliases.iter().map(|(l, f)| (l.clone(), f.clone())).chain(
                    index.classes.keys().filter_map(|c| {
                        let (module, local) = c.rsplit_once('.')?;
                        (module == name).then(|| (local.to_owned(), c.clone()))
                    }),
                );
                for (local, full) in locals {
                    let Some(def) = index.classes.get(&full) else {
                        continue;
                    };
                    for mem in &def.members {
                        if let Some(v) = index.member(&full, &mem.name)
                            && let Some(l) = Lit::from_value(&v)
                        {
                            seed.insert(format!("{local}.{}", mem.name), l);
                        }
                    }
                }
                if seed.is_empty() {
                    continue;
                }
                for (k, v) in module_constants_with(m, aliases, &seed) {
                    index.constants.entry(format!("{name}.{k}")).or_insert(v);
                }
            }
        }
        for (name, m) in modules {
            for stmt in super::effective_body(&m.ast.body) {
                // `if sys.version_info < (3, 10): opts = {} else: opts =
                // {"kw_only": True}`: the branch that gives options.
                let branches: Vec<&[Stmt]> = match stmt {
                    Stmt::If(s) => std::iter::once(&s.body[..])
                        .chain(s.elif_else_clauses.iter().map(|c| &c.body[..]))
                        .collect(),
                    other => vec![std::slice::from_ref(other)],
                };
                for (target, flags) in branches.into_iter().flatten().filter_map(flag_dict) {
                    let full = format!("{name}.{target}");
                    let conditional = matches!(stmt, Stmt::If(_));
                    if !(conditional && flags.is_empty() && index.flag_dicts.contains_key(&full)) {
                        index.flag_dicts.insert(full, flags);
                    }
                }
            }
        }
        for (name, m) in modules {
            for stmt in super::effective_body(&m.ast.body) {
                if let Stmt::ClassDef(c) = stmt {
                    let symbol = format!("{name}.{}", c.name.id);
                    if !index.classes.contains_key(&symbol) {
                        let def = index.record(name, c, None);
                        index.records.insert(symbol, def);
                    }
                }
                // `Point = namedtuple("Point", "x y")`.
                if let Stmt::Assign(a) = stmt
                    && let [Expr::Name(target)] = a.targets.as_slice()
                    && let Some(def) =
                        index.namedtuple_call(name, Some(target.id.as_str()), &a.value)
                {
                    let symbol = format!("{name}.{}", target.id);
                    index.records.entry(symbol).or_insert(def);
                }
            }
        }
        // Classes defined inside functions, among the others until their
        // bases are known.
        let locals = index.local_classes(modules);
        let local_names: Vec<String> = locals.iter().map(|(s, _)| s.clone()).collect();
        index.records.extend(locals);
        // A class decorator of the analyzed code that gives the class back
        // and only reads, stores or registers it leaves the class as written
        // (`@unicode_compatible` returning `cls` under Python 3).
        for rec in index.records.values_mut() {
            if !rec
                .opaque
                .as_deref()
                .is_some_and(|o| o.starts_with(CLASS_DECORATOR))
            {
                continue;
            }
            let keeps = |(name, called): &(String, bool)| {
                let Some((module, func)) = name.rsplit_once('.') else {
                    return false;
                };
                let Some(m) = modules.get(module) else {
                    return false;
                };
                super::effective_body(&m.ast.body).into_iter().any(|s| {
                    matches!(s, Stmt::FunctionDef(f) if f.name.as_str() == func
                    && if *called {
                        super::eval::returns_class_keeper(f)
                    } else {
                        super::eval::keeps_class(f)
                    })
                })
            };
            let own = |path: &str| {
                let mut path = path;
                loop {
                    if modules.contains_key(path) {
                        return true;
                    }
                    match path.rsplit_once('.') {
                        Some((parent, _)) => path = parent,
                        None => return false,
                    }
                }
            };
            let rest: Vec<(String, bool)> = rec
                .class_decorators
                .iter()
                .filter(|d| !keeps(d))
                .cloned()
                .collect();
            // A decorator from outside the analyzed code
            // (`@as_declarative()`, `@register_pytree_node_class`): what it
            // adds to the class is not known, as what a base class outside
            // the analyzed code gives. One that may write the constructor
            // (annotated fields and no `__init__`) changes how objects are
            // made.
            let makes_init = rec.kind == RecordKind::Plain
                && !rec.annotations.is_empty()
                && !rec.methods.contains_key("__init__");
            if rest.is_empty() {
                rec.opaque = None;
                rec.class_decorators.clear();
            } else if !makes_init
                && rest
                    .iter()
                    .all(|(name, _)| !name.starts_with('?') && name.contains('.') && !own(name))
            {
                rec.opaque = None;
                rec.class_decorators.clear();
                rec.bases.extend(rest.into_iter().map(|(name, called)| {
                    if called { format!("{name}()") } else { name }
                }));
                rec.multiple_bases = rec.bases.len() > 1;
            }
        }
        // Inherit fields, methods and opacity from record bases (nearest first).
        let symbols: Vec<String> = index.records.keys().cloned().collect();
        let direct: HashMap<String, Vec<String>> = index
            .records
            .iter()
            .map(|(k, r)| (k.clone(), r.bases.clone()))
            .collect();
        // Class keywords go to a base class outside the analyzed code, as
        // its constructor does, unless an `__init_subclass__` of the
        // analyzed code takes them.
        for s in &symbols {
            if index.records[s].opaque.as_deref() != Some(CLASS_KEYWORDS) {
                continue;
            }
            let (mut todo, mut seen) = (direct[s].clone(), std::collections::BTreeSet::new());
            let (mut outside, mut taken) = (false, false);
            while let Some(b) = todo.pop() {
                if !seen.insert(b.clone()) {
                    continue;
                }
                match index.records.get(&b) {
                    Some(r) => {
                        taken |= r.methods.contains_key("__init_subclass__");
                        todo.extend(r.bases.iter().cloned());
                    }
                    None => outside = true,
                }
            }
            index.records.get_mut(s).expect("record").opaque =
                (!outside || taken).then(|| METACLASS.to_owned());
        }
        // A metaclass of the analyzed code that only says what calling the
        // class does (`__call__` of a singleton) or adds methods of the
        // class: instances are made as the run follows it.
        let followed: Vec<(String, String)> = symbols
            .iter()
            .filter_map(|s| {
                let r = &index.records[s];
                let m = r.metaclass.as_ref()?;
                index
                    .follows_metaclass(m, &direct)
                    .then(|| (s.clone(), m.clone()))
            })
            .collect();
        for (s, _) in &followed {
            let rec = index.records.get_mut(s).expect("record");
            if rec.opaque.as_deref() == Some(METACLASS) {
                rec.opaque = None;
            }
        }
        for r in index.records.values_mut() {
            if r.opaque.is_some() {
                r.metaclass = None;
            }
        }
        let own_metaclass: HashMap<String, String> = followed.into_iter().collect();
        for s in &symbols {
            // Python's method resolution order (C3) over record bases; the
            // first-base chain when it does not exist.
            let exact = c3_mro(s, &direct, 0);
            let mro = exact.is_some();
            let chain = match exact {
                Some(mut mro) => {
                    mro.remove(0);
                    mro
                }
                None => {
                    let mut chain = Vec::new();
                    let mut cur = index.records[s].bases.first().cloned();
                    while let Some(b) = cur {
                        if chain.contains(&b) || chain.len() > 16 {
                            break;
                        }
                        cur = index.records.get(&b).and_then(|r| r.bases.first().cloned());
                        chain.push(b);
                    }
                    chain
                }
            };
            let mut fields: Vec<FieldDef> = Vec::new();
            let mut opaque = index.records[s].opaque.clone();
            let inherited_exception = chain
                .iter()
                .find_map(|b| index.records.get(b).and_then(|r| r.exception_base.clone()));
            // A subclass without @dataclass inherits the generated methods
            // of the nearest dataclass or NamedTuple base.
            let inherited = chain.iter().find_map(|b| {
                index
                    .records
                    .get(b)
                    .filter(|r| r.kind != RecordKind::Plain)
                    .map(|r| (r.kind, r.frozen, r.eq, r.order, r.attrs, r.slots))
            });
            for b in chain.iter().rev() {
                if let Some(r) = index.records.get(b) {
                    for f in &r.fields {
                        fields.retain(|x| x.name != f.name);
                        fields.push(f.clone());
                    }
                    if opaque.is_none() {
                        opaque = r.opaque.clone();
                    }
                }
            }
            let rec = index.records.get_mut(s).expect("record");
            for f in std::mem::take(&mut rec.fields) {
                fields.retain(|x| x.name != f.name);
                fields.push(f);
            }
            rec.fields = fields;
            if rec.metaclass.is_none() {
                rec.metaclass = chain.iter().find_map(|b| own_metaclass.get(b).cloned());
            }
            rec.bases = chain;
            rec.mro = mro;
            rec.opaque = opaque;
            if rec.exception_base.is_none() {
                rec.exception_base = inherited_exception;
            }
            if rec.kind == RecordKind::Plain
                && let Some((kind, frozen, eq, order, attrs, _)) = inherited
            {
                if rec.methods.contains_key("__init__") {
                    rec.opaque =
                        Some("a custom __init__ in a dataclass or NamedTuple subclass".into());
                }
                rec.kind = kind;
                rec.frozen = frozen;
                rec.eq = eq;
                rec.order = order;
                // A plain subclass of a slotted attrs class has a `__dict__`.
                rec.attrs = attrs;
            }
            let hooks = |r: &RecordDef| {
                OBJECT_HOOKS
                    .iter()
                    .find(|h| r.methods.contains_key(**h))
                    .copied()
            };
            if index.records[s].kind != RecordKind::Plain && index.records[s].opaque.is_none() {
                let rec = &index.records[s];
                let hook = hooks(rec).or_else(|| {
                    rec.bases
                        .iter()
                        .find_map(|b| index.records.get(b).and_then(hooks))
                });
                if let Some(hook) = hook {
                    index.records.get_mut(s).expect("record").opaque =
                        Some(format!("a custom {hook}"));
                }
            }
        }
        index.hides_text = index.records.values().any(|r| r.no_repr);
        index.flag_dicts.clear();
        for s in local_names {
            if let Some(r) = index.records.remove(&s) {
                index.local_records.insert(s, r);
            }
        }
        index
    }

    /// The classes defined inside functions, by symbol: those defined once
    /// by a name in their function, with a body of methods and plain
    /// assignments.
    fn local_classes(&self, modules: &BTreeMap<String, ParsedModule>) -> Vec<(String, RecordDef)> {
        let mut found = Vec::new();
        for (name, m) in modules {
            let mut todo = Vec::new();
            for stmt in super::effective_body(&m.ast.body) {
                todo.push((stmt, name.clone(), None));
            }
            while let Some((stmt, scope, around)) = todo.pop() {
                let around: Option<std::rc::Rc<LocalScope>> = around;
                match stmt {
                    Stmt::FunctionDef(f) => {
                        let scope = format!("{scope}.{}", f.name.id);
                        let mut own = around.as_deref().cloned().unwrap_or_default();
                        let bound = super::flow::local_names(f);
                        own.classes.retain(|n, _| !bound.contains(n));
                        own.names.extend(bound);
                        let inner = statements_of(&f.body);
                        let classes: Vec<&str> = inner
                            .iter()
                            .filter_map(|s| match s {
                                Stmt::ClassDef(c) => Some(c.name.id.as_str()),
                                _ => None,
                            })
                            .collect();
                        for c in &classes {
                            if classes.iter().filter(|x| *x == c).count() == 1 {
                                own.classes.insert((*c).to_owned(), format!("{scope}.{c}"));
                            }
                        }
                        let own = std::rc::Rc::new(own);
                        for s in inner {
                            todo.push((s, scope.clone(), Some(own.clone())));
                        }
                    }
                    Stmt::ClassDef(c) => {
                        let symbol = format!("{scope}.{}", c.name.id);
                        if let Some(l) = &around
                            && l.classes.get(c.name.id.as_str()) == Some(&symbol)
                            && let Some(def) = self.local_record(name, c, l)
                        {
                            found.push((symbol.clone(), def));
                        }
                        for s in &c.body {
                            // A class body's names are not visible in its
                            // methods.
                            if matches!(s, Stmt::FunctionDef(_)) {
                                todo.push((s, symbol.clone(), around.clone()));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        found
    }

    /// The record of a class defined inside a function, `None` when its
    /// body does more than the index describes.
    fn local_record(
        &self,
        module: &str,
        c: &ast::StmtClassDef,
        around: &LocalScope,
    ) -> Option<RecordDef> {
        if self.enum_kind(module, c).is_some() {
            return None;
        }
        let mut def = self.record(module, c, Some(around));
        let local = |e: &Expr| expr_names(e).iter().any(|n| around.names.contains(n));
        let calls = |e: &Expr| {
            use ruff_python_ast::visitor::{Visitor, walk_expr};
            struct Calls(bool);
            impl<'a> Visitor<'a> for Calls {
                fn visit_expr(&mut self, e: &'a Expr) {
                    self.0 |= matches!(
                        e,
                        Expr::Call(_) | Expr::Await(_) | Expr::Yield(_) | Expr::Named(_)
                    );
                    walk_expr(self, e);
                }
            }
            let mut v = Calls(false);
            v.visit_expr(e);
            v.0
        };
        for stmt in &c.body {
            match stmt {
                Stmt::Pass(_) => {}
                Stmt::Expr(e)
                    if matches!(&*e.value, Expr::StringLiteral(_) | Expr::EllipsisLiteral(_)) => {}
                Stmt::FunctionDef(f) => {
                    let p = &f.parameters;
                    let defaults = p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs);
                    if defaults
                        .filter_map(|d| d.default.as_deref())
                        .chain(f.decorator_list.iter().map(|d| &d.expression))
                        .any(local)
                    {
                        def.opaque = Some(
                            "a default or a decorator of a method that reads a variable of the function around the class".into(),
                        );
                    }
                }
                Stmt::Assign(a) => {
                    let [Expr::Name(n)] = a.targets.as_slice() else {
                        return None;
                    };
                    let name = n.id.as_str();
                    if local(&a.value) {
                        def.class_attrs.remove(name);
                    }
                    if !def.class_exprs.contains_key(name)
                        && !def.class_attrs.contains_key(name)
                        && calls(&a.value)
                    {
                        return None;
                    }
                }
                Stmt::AnnAssign(a) => {
                    let Expr::Name(n) = a.target.as_ref() else {
                        return None;
                    };
                    let name = n.id.as_str();
                    let Some(value) = a.value.as_deref() else {
                        continue;
                    };
                    if local(value) {
                        def.class_attrs.remove(name);
                        for f in def.fields.iter_mut().filter(|f| f.name == name) {
                            f.default = FieldDefault::Opaque;
                        }
                    }
                    if def.kind == RecordKind::Plain && calls(value) {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        // Its repr names the function around it (`make.<locals>.Point(x=1)`).
        def.no_repr |= def.kind == RecordKind::Dataclass;
        Some(def)
    }

    /// A class-body constant: a literal or an expression of literals,
    /// earlier class constants and module constants.
    fn class_const(
        &self,
        module: &str,
        class_attrs: &BTreeMap<String, Lit>,
        expr: &Expr,
    ) -> Option<Lit> {
        let empty = BTreeMap::new();
        let aliases = self.aliases.get(module).unwrap_or(&empty);
        let mut known: BTreeMap<String, Lit> = BTreeMap::new();
        for (k, full) in aliases {
            if let Some(v) = self.constants.get(full) {
                known.insert(k.clone(), v.clone());
            }
        }
        known.extend(class_attrs.iter().map(|(k, v)| (k.clone(), v.clone())));
        const_eval(expr, &known, aliases)
            .as_ref()
            .and_then(Lit::from_value)
    }

    /// `attr.ib(...)`, `attr.attrib(...)` or `attrs.field(...)`.
    fn is_attr_ib(&self, module: &str, expr: &Expr) -> bool {
        let Expr::Call(call) = expr else { return false };
        dotted(&call.func)
            .and_then(|p| self.resolve(module, &p))
            .is_some_and(|f| {
                matches!(
                    f.as_str(),
                    "attr.ib" | "attr.attrib" | "attr.attr" | "attr.field" | "attrs.field"
                )
            })
    }

    /// `attrs.Factory(list)`.
    fn attrs_factory(&self, module: &str, expr: &Expr) -> Option<Option<Lit>> {
        let Expr::Call(call) = expr else { return None };
        let f = dotted(&call.func).and_then(|p| self.resolve(module, &p))?;
        if f != "attr.Factory" && f != "attrs.Factory" {
            return None;
        }
        Some(
            match (
                call.arguments.args.as_ref(),
                call.arguments.keywords.is_empty(),
            ) {
                ([factory], true) => factory_lit(factory),
                _ => None,
            },
        )
    }

    /// The callable of `field(default_factory=f)` with no other option
    /// that changes the generated methods: by its dotted name, or a lambda
    /// with no parameters.
    fn field_factory(&self, module: &str, expr: &Expr) -> Option<FieldDefault> {
        let Expr::Call(call) = expr else { return None };
        let name = dotted(&call.func)?;
        if (name != ["field"] && name != ["dataclasses", "field"])
            || !call.arguments.args.is_empty()
        {
            return None;
        }
        let mut factory = None;
        for k in call.arguments.keywords.iter() {
            match k.arg.as_ref()?.as_str() {
                "default_factory" => factory = Some(&k.value),
                "hash" | "metadata" | "doc" => {}
                "kw_only" | "init" | "repr" | "compare"
                    if matches!(literal(&k.value), Some(Lit::Bool(_))) => {}
                _ => return None,
            }
        }
        let factory = factory?;
        if let Expr::Lambda(l) = factory {
            return l.parameters.is_none().then(|| FieldDefault::Lambda {
                module: module.to_owned(),
                start: u32::from(l.range.start()),
                end: u32::from(l.range.end()),
            });
        }
        // An import or a `def` or class of this module (builtins such as
        // `set` are not resolved, and stay not known).
        self.resolve(module, &dotted(factory)?)
            .map(FieldDefault::Factory)
    }

    /// The default of a field given by another expression, or by
    /// `field(default=...)` with no option that changes the generated
    /// methods.
    fn computed_default(&self, module: &str, expr: &Expr) -> Option<FieldDefault> {
        let mut expr = expr;
        if let Expr::Call(call) = expr
            && let Some(name) = dotted(&call.func)
            && (name == ["field"] || name == ["dataclasses", "field"])
        {
            if !call.arguments.args.is_empty() {
                return None;
            }
            let mut default = None;
            for k in call.arguments.keywords.iter() {
                match k.arg.as_ref()?.as_str() {
                    "default" => default = Some(&k.value),
                    "hash" | "metadata" | "doc" => {}
                    "kw_only" | "init" | "repr" | "compare"
                        if matches!(literal(&k.value), Some(Lit::Bool(_))) => {}
                    _ => return None,
                }
            }
            expr = default?;
        }
        let range = ruff_text_size::Ranged::range(expr);
        Some(FieldDefault::Expr {
            module: module.to_owned(),
            start: u32::from(range.start()),
            end: u32::from(range.end()),
        })
    }

    /// The default of an attrs field, or why its `__init__` differs from
    /// what the evaluator generates (validators, converters, ...).
    fn attrs_default(&self, module: &str, v: &Expr) -> Result<FieldDefault, String> {
        if let Some(l) = literal(v) {
            return Ok(FieldDefault::Literal(l));
        }
        if let Some(f) = self.attrs_factory(module, v) {
            return Ok(f.map_or(FieldDefault::Opaque, FieldDefault::Literal));
        }
        if !self.is_attr_ib(module, v) {
            return Ok(FieldDefault::Opaque);
        }
        let Expr::Call(call) = v else {
            return Ok(FieldDefault::Opaque);
        };
        let mut default = FieldDefault::Required;
        let value = |e: &Expr| {
            literal(e)
                .map(FieldDefault::Literal)
                .or_else(|| {
                    self.attrs_factory(module, e)
                        .map(|f| f.map_or(FieldDefault::Opaque, FieldDefault::Literal))
                })
                .unwrap_or(FieldDefault::Opaque)
        };
        match call.arguments.args.as_ref() {
            [] => {}
            [d] => default = value(d),
            _ => return Err("attr.ib() with positional options".into()),
        }
        for k in call.arguments.keywords.iter() {
            let Some(arg) = k.arg.as_ref() else {
                return Err("attr.ib(**options)".into());
            };
            match arg.as_str() {
                "default" => default = value(&k.value),
                "factory" => {
                    default =
                        factory_lit(&k.value).map_or(FieldDefault::Opaque, FieldDefault::Literal)
                }
                "type" | "metadata" | "hash" => {}
                "repr" | "eq" | "order" | "cmp" | "init"
                    if matches!(literal(&k.value), Some(Lit::Bool(true))) => {}
                other => return Err(format!("attrs field option {other}")),
            }
        }
        Ok(default)
    }

    /// What the evaluator knows about a class definition.
    /// A record for `collections.namedtuple("Name", "a b", defaults=...)`
    /// assigned to `Name`: literal field names (a string or a list of
    /// strings) and literal defaults for the last fields.
    fn namedtuple_call(
        &self,
        module: &str,
        target: Option<&str>,
        value: &Expr,
    ) -> Option<RecordDef> {
        let Expr::Call(call) = value else {
            return None;
        };
        let full = dotted(&call.func).and_then(|p| self.resolve(module, &p))?;
        if full != "collections.namedtuple" {
            return None;
        }
        let [Expr::StringLiteral(type_name), spec] = call.arguments.args.as_ref() else {
            return None;
        };
        if target.is_some_and(|t| type_name.value.to_str() != t) {
            return None;
        }
        let names: Vec<String> = match spec {
            Expr::StringLiteral(s) => s
                .value
                .to_str()
                .replace(',', " ")
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            Expr::List(ast::ExprList { elts, .. }) | Expr::Tuple(ast::ExprTuple { elts, .. }) => {
                let mut out = Vec::new();
                for e in elts {
                    let Expr::StringLiteral(s) = e else {
                        return None;
                    };
                    out.push(s.value.to_str().to_owned());
                }
                out
            }
            _ => return None,
        };
        let valid = |n: &String| {
            !n.starts_with('_')
                && n.chars().next().is_some_and(|c| c.is_alphabetic())
                && n.chars().all(|c| c.is_alphanumeric() || c == '_')
        };
        if names.is_empty() || !names.iter().all(valid) {
            return None;
        }
        let mut defaults: Vec<Lit> = Vec::new();
        for k in &call.arguments.keywords {
            match (k.arg.as_ref().map(|a| a.id.as_str()), &k.value) {
                (Some("defaults"), Expr::List(ast::ExprList { elts, .. }))
                | (Some("defaults"), Expr::Tuple(ast::ExprTuple { elts, .. })) => {
                    for e in elts {
                        defaults.push(literal(e)?);
                    }
                }
                _ => return None,
            }
        }
        if defaults.len() > names.len() {
            return None;
        }
        let first_default = names.len() - defaults.len();
        let fields = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| FieldDef {
                name,
                default: if i >= first_default {
                    FieldDefault::Literal(defaults[i - first_default].clone())
                } else {
                    FieldDefault::Required
                },
                annotation: None,
                kw_only: false,
                no_init: false,
                no_repr: false,
                no_compare: false,
            })
            .collect();
        Some(RecordDef {
            kind: RecordKind::NamedTuple,
            module: module.to_owned(),
            fields,
            frozen: false,
            order: false,
            eq: true,
            bases: Vec::new(),
            methods: BTreeMap::new(),
            class_attrs: BTreeMap::new(),
            class_exprs: BTreeMap::new(),
            opaque: None,
            total_ordering: false,
            multiple_bases: false,
            mro: false,
            method_aliases: BTreeMap::new(),
            property_setters: BTreeMap::new(),
            repeated: BTreeMap::new(),
            exception_base: None,
            class_decorators: Vec::new(),
            abc: false,
            of_type: false,
            metaclass: None,
            abstract_methods: Default::default(),
            body_names: Default::default(),
            abstract_inherited: Default::default(),
            attrs: false,
            slots: false,
            no_repr: false,
            annotations: BTreeMap::new(),
        })
    }

    /// A base class written as a call outside the analyzed code
    /// (`declarative_base()`, `lib.make_base(Mixin)`): a class of that code,
    /// named by the call.
    fn called_base(&self, module: &str, base: &Expr) -> Option<String> {
        let Expr::Call(call) = base else { return None };
        let full = self.resolve(module, &dotted(&call.func)?)?;
        let own = |path: &str| {
            let mut path = path;
            loop {
                if self.modules.contains(path) {
                    return true;
                }
                match path.rsplit_once('.') {
                    Some((parent, _)) => path = parent,
                    None => return false,
                }
            }
        };
        (!own(&full)
            && !matches!(
                full.as_str(),
                "collections.namedtuple" | "typing.NamedTuple"
            ))
        .then(|| format!("{full}()"))
    }

    /// What a class body gives `name`: a constant, or an expression of
    /// `candidates`. A mutable literal is one object every instance
    /// shares, kept for the run like an expression.
    fn class_value<'a>(
        &self,
        module: &str,
        def: &mut RecordDef,
        name: &str,
        value: &'a Expr,
        candidates: &mut Vec<(String, [u32; 2], &'a Expr)>,
    ) {
        let mutable = matches!(value, Expr::List(_) | Expr::Dict(_) | Expr::Set(_));
        if !mutable && let Some(v) = self.class_const(module, &def.class_attrs, value) {
            def.class_attrs.insert(name.to_owned(), v);
        } else {
            let r = ruff_text_size::Ranged::range(value);
            candidates.push((name.to_owned(), [r.start().into(), r.end().into()], value));
        }
    }

    /// `around`: the names of the functions a class is defined in.
    fn record(
        &self,
        module: &str,
        c: &ast::StmtClassDef,
        around: Option<&LocalScope>,
    ) -> RecordDef {
        let resolve = |parts: &[&str]| match around {
            Some(l) if l.names.contains(parts[0]) => match parts {
                [name] => l.classes.get(*name).cloned(),
                _ => None,
            },
            _ => self.resolve(module, parts),
        };
        let mut def = RecordDef {
            kind: RecordKind::Plain,
            module: module.to_owned(),
            fields: Vec::new(),
            frozen: false,
            order: false,
            eq: true,
            bases: Vec::new(),
            methods: BTreeMap::new(),
            class_attrs: BTreeMap::new(),
            class_exprs: BTreeMap::new(),
            opaque: None,
            total_ordering: false,
            multiple_bases: false,
            mro: false,
            method_aliases: BTreeMap::new(),
            property_setters: BTreeMap::new(),
            repeated: BTreeMap::new(),
            exception_base: None,
            class_decorators: Vec::new(),
            abc: false,
            of_type: false,
            metaclass: None,
            abstract_methods: Default::default(),
            body_names: Default::default(),
            abstract_inherited: Default::default(),
            attrs: false,
            slots: false,
            no_repr: false,
            annotations: BTreeMap::new(),
        };
        // `auto_attribs` of an attrs class: `None` guesses from the body.
        let mut attrs_auto: Option<bool> = None;
        // `@dataclass(kw_only=True)`, and the fields after `_: KW_ONLY`.
        let mut kw_only = false;
        for d in &c.decorator_list {
            let (func, kwargs) = match &d.expression {
                Expr::Call(call) => (call.func.as_ref(), Some(&call.arguments.keywords)),
                other => (other, None),
            };
            let resolved = dotted(func).and_then(|p| resolve(&p));
            if matches!(resolved.as_deref(), Some("dataclasses.dataclass")) {
                def.kind = RecordKind::Dataclass;
                let mut flags: Vec<(&str, bool)> = Vec::new();
                for k in kwargs.into_iter().flatten() {
                    match (&k.arg, &k.value) {
                        (Some(a), Expr::BooleanLiteral(b)) => flags.push((a.id.as_str(), b.value)),
                        // `slots=sys.version_info >= (3, 10)`: only what
                        // the class can hold depends on it.
                        (Some(a), _) if a.id.as_str() == "slots" => {}
                        // `@dataclass(**options)` with a module-level dict
                        // of flags.
                        (None, e)
                            if let Some(held) = dotted(e)
                                .and_then(|p| match (resolve(&p), p.as_slice()) {
                                    (None, [name])
                                        if !around.is_some_and(|l| l.names.contains(*name)) =>
                                    {
                                        Some(format!("{module}.{name}"))
                                    }
                                    (full, _) => full,
                                })
                                .and_then(|full| self.flag_dicts.get(&full)) =>
                        {
                            flags.extend(held.iter().map(|(k, v)| (k.as_str(), *v)));
                        }
                        _ => {
                            def.opaque = Some("dataclass options other than literal flags".into());
                        }
                    }
                }
                for flag in flags {
                    match flag {
                        ("frozen", v) => def.frozen = v,
                        ("order", v) => def.order = v,
                        ("eq", v) => def.eq = v,
                        ("slots", v) => def.slots = v,
                        ("kw_only", v) => kw_only = v,
                        ("repr", v) => def.no_repr = !v,
                        ("init" | "unsafe_hash" | "match_args", v)
                            if v != (flag.0 != "unsafe_hash") =>
                        {
                            def.opaque = Some(format!("dataclass option {}", flag.0));
                        }
                        _ => {}
                    }
                }
            } else if let Some(style) = resolved.as_deref().and_then(attrs_style) {
                def.kind = RecordKind::Dataclass;
                def.attrs = true;
                let classic = style == AttrsStyle::Classic;
                def.order = classic;
                def.slots = !classic;
                def.frozen = style == AttrsStyle::Frozen;
                attrs_auto = (classic).then_some(false);
                let mut order_given = false;
                for k in kwargs.into_iter().flatten() {
                    let flag = match (&k.arg, &k.value) {
                        (Some(a), Expr::BooleanLiteral(b)) => (a.id.as_str(), b.value),
                        _ => {
                            def.opaque = Some("attrs options other than literal flags".into());
                            continue;
                        }
                    };
                    match flag {
                        ("frozen", v) => def.frozen = v,
                        ("order", v) => {
                            def.order = v;
                            order_given = true;
                        }
                        ("eq", v) => def.eq = v,
                        ("auto_attribs", v) => attrs_auto = Some(v),
                        ("slots", v) => def.slots = v,
                        ("weakref_slot" | "collect_by_mro" | "getstate_setstate", _) => {}
                        _ => def.opaque = Some(format!("attrs option {}", flag.0)),
                    }
                }
                if !def.eq && !order_given {
                    def.order = false;
                }
            } else if matches!(resolved.as_deref(), Some("functools.total_ordering")) {
                def.total_ordering = true;
            } else if matches!(
                resolved.as_deref(),
                Some(
                    "typing.final"
                        | "typing_extensions.final"
                        | "typing.runtime_checkable"
                        | "typing_extensions.runtime_checkable"
                )
            ) {
                // Markers for type checkers: no runtime behavior.
            } else if matches!(
                resolved.as_deref(),
                Some(
                    "six.python_2_unicode_compatible"
                        | "django.utils.encoding.python_2_unicode_compatible"
                        | "django.utils.six.python_2_unicode_compatible"
                        | "future.utils.python_2_unicode_compatible"
                )
            ) {
                // Gives the class back unchanged under Python 3.
            } else {
                let known = resolved.is_some();
                let name = resolved.unwrap_or_else(|| {
                    dotted(func)
                        .map(|p| p.join("."))
                        .unwrap_or_else(|| "?".into())
                });
                // Another reason found first stays: the build drops this
                // one again where the decorator keeps the class.
                if def.opaque.is_none() {
                    def.opaque = Some(format!("{CLASS_DECORATOR}{name}"));
                }
                def.class_decorators.push((
                    if known { name } else { format!("?{name}") },
                    matches!(d.expression, Expr::Call(_)),
                ));
            }
        }
        for base in c.bases() {
            // `Generic[T]` adds no behavior, and `Base[int]` is `Base`.
            let base = match base {
                Expr::Subscript(s) => &*s.value,
                other => other,
            };
            let Some(parts) = dotted(base) else {
                // `class Point(namedtuple("Point", "x y"))` with its own
                // methods: a named tuple of those fields.
                let annotated = c.body.iter().any(|s| matches!(s, Stmt::AnnAssign(_)));
                match self.called_base(module, base) {
                    Some(outside) => def.bases.push(outside),
                    None if !annotated
                        && c.bases().len() == 1
                        && let Some(fields) = self.namedtuple_call(module, None, base) =>
                    {
                        def.kind = RecordKind::NamedTuple;
                        def.fields = fields.fields;
                    }
                    None => def.opaque = Some("an unsupported base class".into()),
                }
                continue;
            };
            if matches!(*parts.last().unwrap_or(&""), "Generic" | "Protocol") {
                continue;
            }
            if let Some(abstracts) = resolve(&parts)
                .as_deref()
                .and_then(|r| {
                    r.strip_prefix("collections.abc.")
                        .or_else(|| r.strip_prefix("typing."))
                })
                .and_then(abc_abstract_methods)
            {
                def.abc = true;
                def.abstract_inherited
                    .extend(abstracts.iter().map(|m| (*m).to_owned()));
            }
            match resolve(&parts).as_deref() {
                Some("typing.NamedTuple") => def.kind = RecordKind::NamedTuple,
                Some("abc.ABC") => def.abc = true,
                Some("typing.Generic" | "typing.Protocol") => {}
                // The builtin containers under their `typing` names.
                Some(
                    "typing.List" | "typing.Dict" | "typing.Set" | "typing.FrozenSet"
                    | "typing.Tuple" | "typing.Type",
                ) => def.opaque = Some(format!("base class {}", parts.join("."))),
                _ if parts == ["object"] => {}
                None if parts == ["type"] => {
                    def.of_type = true;
                    def.opaque = Some("base class type".into());
                }
                None if around.is_some_and(|l| l.names.contains(parts[0])) => {
                    def.opaque =
                        Some("a base class that is a variable of the function around it".into());
                }
                None if parts.len() == 1
                    && crate::languages::python::eval::is_builtin_exception(parts[0]) =>
                {
                    def.exception_base = Some(parts[0].to_owned());
                }
                Some(other) if !self.classes.contains_key(other) => {
                    def.bases.push(other.to_owned())
                }
                _ => def.opaque = Some(format!("base class {}", parts.join("."))),
            }
        }
        def.multiple_bases = def.bases.len() > 1;
        // `metaclass=ABCMeta` only forbids instantiating abstract classes.
        for k in c.arguments.iter().flat_map(|a| a.keywords.iter()) {
            let abc = k.arg.as_ref().is_some_and(|a| a.id.as_str() == "metaclass")
                && dotted(&k.value)
                    .and_then(|p| resolve(&p))
                    .is_some_and(|m| m == "abc.ABCMeta");
            if abc {
                def.abc = true;
            } else if k.arg.as_ref().is_none_or(|a| a.id.as_str() == "metaclass") {
                def.metaclass = k
                    .arg
                    .as_ref()
                    .and_then(|_| dotted(&k.value))
                    .and_then(|p| resolve(&p));
                def.opaque.get_or_insert_with(|| METACLASS.into());
            } else if def.opaque.is_none() {
                def.opaque = Some(CLASS_KEYWORDS.into());
            }
        }
        let attrs_auto = def.attrs.then(|| {
            let has_ann = c.body.iter().any(|s| {
                matches!(s, Stmt::AnnAssign(a) if matches!(a.target.as_ref(), Expr::Name(_))
                    && !text_of(module, a.annotation.as_ref()).contains("ClassVar"))
            });
            let unannotated_ib = c
                .body
                .iter()
                .any(|s| matches!(s, Stmt::Assign(a) if self.is_attr_ib(module, &a.value)));
            let auto = attrs_auto.unwrap_or(has_ann && !unannotated_ib);
            if auto && unannotated_ib {
                def.opaque =
                    Some("an attr.ib() without an annotation in an auto_attribs class".into());
            }
            auto
        });
        let overload_stub = |f: &ast::StmtFunctionDef| {
            f.decorator_list.iter().any(|d| {
                dotted(&d.expression)
                    .filter(|p| p.last() == Some(&"overload"))
                    .and_then(|p| self.resolve(module, &p))
                    .is_some_and(|full| {
                        matches!(
                            full.as_str(),
                            "typing.overload" | "typing_extensions.overload"
                        )
                    })
            })
        };
        // Defs with the same name get `#2`, `#3`, ... in their symbols.
        let mut def_count: BTreeMap<String, u32> = BTreeMap::new();
        let symbol_of = |name: &str, n: u32| match n {
            1 => name.to_owned(),
            n => format!("{name}#{n}"),
        };
        // Properties made by a call (`x = property(get_x)`).
        let mut called: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let mut expr_candidates: Vec<(String, [u32; 2], &Expr)> = Vec::new();
        for stmt in &c.body {
            match stmt {
                Stmt::FunctionDef(f) => {
                    let name = f.name.id.to_string();
                    // `@overload` signatures have no symbol of their own.
                    let n = {
                        let n = def_count.entry(name.clone()).or_insert(0);
                        *n += u32::from(!overload_stub(f));
                        *n
                    };
                    if f.decorator_list.iter().any(|d| {
                        dotted(&d.expression)
                            .is_some_and(|p| p.len() == 2 && p[0] == name && p[1] == "setter")
                    }) && (def.methods.get(&name).is_some_and(|k| k == "property")
                        || called.contains(name.as_str()))
                    {
                        let symbol = symbol_of(&name, n);
                        def.property_setters.insert(name.clone(), symbol);
                    }
                    if behavior_dunder(&name) {
                        def.opaque = Some(format!("a custom {name}"));
                    }
                    if def.attrs
                        && (matches!(
                            name.as_str(),
                            "__init__"
                                | "__repr__"
                                | "__eq__"
                                | "__ne__"
                                | "__lt__"
                                | "__le__"
                                | "__gt__"
                                | "__ge__"
                                | "__hash__"
                        ) || f.decorator_list.iter().any(|d| {
                            matches!(
                                dotted(&d.expression).as_deref(),
                                Some([_, "default" | "validator"])
                            )
                        }))
                    {
                        def.opaque = Some(format!("{name} in an attrs class"));
                    }
                    // Class and static methods without a decorator.
                    let mut kind = match name.as_str() {
                        "__new__" => "staticmethod".to_owned(),
                        "__init_subclass__" | "__class_getitem__" => "classmethod".to_owned(),
                        _ => String::new(),
                    };
                    def.body_names.insert(name.clone());
                    for d in &f.decorator_list {
                        // `@abstractmethod` keeps the kind the others give.
                        if dotted(&d.expression)
                            .and_then(|p| self.resolve(module, &p))
                            .is_some_and(|r| r == "abc.abstractmethod")
                        {
                            def.abstract_methods.insert(name.clone());
                            continue;
                        }
                        if dotted(&d.expression)
                            .and_then(|p| self.resolve(module, &p))
                            .is_some_and(|r| r == "functools.cached_property")
                        {
                            kind = "cached_property".into();
                            continue;
                        }
                        match dotted(&d.expression).as_deref() {
                            Some(["property"]) => kind = "property".into(),
                            Some(["staticmethod"]) => kind = "staticmethod".into(),
                            Some(["classmethod"]) => kind = "classmethod".into(),
                            Some([.., "setter" | "deleter"]) => kind = "setter".into(),
                            _ => kind = "decorated".into(),
                        }
                    }
                    // A setter or deleter does not replace its property.
                    if !(kind == "setter"
                        && def.methods.get(&name).is_some_and(|k| k == "property"))
                    {
                        if n > 1 && !overload_stub(f) {
                            def.repeated.insert(name.clone(), symbol_of(&name, n));
                        }
                        def.methods.insert(name, kind);
                    }
                }
                Stmt::AnnAssign(a) => {
                    let Expr::Name(n) = a.target.as_ref() else {
                        continue;
                    };
                    if a.value.is_some() {
                        def.body_names.insert(n.id.to_string());
                    }
                    let ann = &text_of(module, a.annotation.as_ref());
                    if def.kind == RecordKind::Dataclass
                        && !def.attrs
                        && (ann == "KW_ONLY" || ann.ends_with(".KW_ONLY"))
                    {
                        kw_only = true;
                        continue;
                    }
                    // `field(default=0, repr=False, init=False)`.
                    let options = match a.value.as_deref() {
                        Some(v) if def.kind == RecordKind::Dataclass && !def.attrs => {
                            field_options(v)
                        }
                        _ => FieldOptions::default(),
                    };
                    if ann.starts_with("ClassVar") || ann.contains(".ClassVar") {
                        if let Some(v) = a.value.as_deref() {
                            self.class_value(module, &mut def, &n.id, v, &mut expr_candidates);
                        }
                        continue;
                    }
                    let attrs_field = attrs_auto == Some(true)
                        || a.value
                            .as_deref()
                            .is_some_and(|v| self.is_attr_ib(module, v));
                    if def.kind == RecordKind::Plain {
                        def.annotations.insert(n.id.to_string(), ann.clone());
                    }
                    if def.kind == RecordKind::Plain || (def.attrs && !attrs_field) {
                        if let Some(v) = a.value.as_deref() {
                            self.class_value(module, &mut def, &n.id, v, &mut expr_candidates);
                        }
                        continue;
                    }
                    let default = match a.value.as_deref() {
                        None => FieldDefault::Required,
                        Some(v) if def.attrs => match self.attrs_default(module, v) {
                            Ok(d) => d,
                            Err(why) => {
                                def.opaque = Some(why);
                                FieldDefault::Opaque
                            }
                        },
                        Some(v) => match literal(v)
                            .or_else(|| literal_tuple(v))
                            .or_else(|| field_call_default(v))
                        {
                            Some(l) => FieldDefault::Literal(l),
                            None if options.required => FieldDefault::Required,
                            None => self
                                .field_factory(module, v)
                                .or_else(|| self.computed_default(module, v))
                                .unwrap_or(FieldDefault::Opaque),
                        },
                    };
                    def.fields.push(FieldDef {
                        name: n.id.to_string(),
                        default,
                        annotation: Some(ann.clone()),
                        kw_only: options.kw_only.unwrap_or(kw_only),
                        no_init: options.no_init,
                        no_repr: options.no_repr,
                        no_compare: options.no_compare,
                    });
                }
                Stmt::Assign(a) => {
                    for t in &a.targets {
                        if let Expr::Name(n) = t {
                            def.body_names.insert(n.id.to_string());
                        }
                    }
                    // `x = property(get_x, set_x)`
                    if let [Expr::Name(n)] = a.targets.as_slice()
                        && let Expr::Call(c) = a.value.as_ref()
                        && matches!(c.func.as_ref(), Expr::Name(f) if f.id.as_str() == "property")
                    {
                        called.insert(n.id.as_str());
                        if let Some(set) = super::on_classes::setter_given(&a.value)
                            && let Some(count) = def_count.get(set)
                        {
                            let symbol = symbol_of(set, *count);
                            def.property_setters.insert(n.id.to_string(), symbol);
                        }
                    }
                    // `x = attr.ib(...)` in an attrs class: a field.
                    if def.attrs
                        && let [Expr::Name(n)] = a.targets.as_slice()
                        && self.is_attr_ib(module, &a.value)
                    {
                        let default = match self.attrs_default(module, &a.value) {
                            Ok(d) => d,
                            Err(why) => {
                                def.opaque = Some(why);
                                FieldDefault::Opaque
                            }
                        };
                        def.fields.push(FieldDef {
                            name: n.id.to_string(),
                            default,
                            annotation: None,
                            kw_only: false,
                            no_init: false,
                            no_repr: false,
                            no_compare: false,
                        });
                        continue;
                    }
                    if let [Expr::Name(n)] = a.targets.as_slice()
                        && let Expr::Name(target) = a.value.as_ref()
                        && def.methods.contains_key(target.id.as_str())
                    {
                        let target = def
                            .method_aliases
                            .get(target.id.as_str())
                            .cloned()
                            .unwrap_or_else(|| target.id.to_string());
                        def.method_aliases.insert(n.id.to_string(), target);
                        continue;
                    }
                    if let [Expr::Name(n)] = a.targets.as_slice() {
                        self.class_value(module, &mut def, &n.id, &a.value, &mut expr_candidates);
                    }
                }
                _ => {}
            }
        }
        // `__x` in a class body is mangled to `_Class__x`.
        if def
            .fields
            .iter()
            .any(|f| f.name.starts_with("__") && !f.name.ends_with("__"))
        {
            def.opaque = Some("a field with a mangled name (__x)".into());
        }
        // Assigned once, reading no name the class body binds (in a class
        // body those would shadow the module's).
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for stmt in &c.body {
            if let Stmt::Assign(a) = stmt {
                for t in &a.targets {
                    if let Expr::Name(n) = t {
                        *seen.entry(n.id.as_str()).or_default() += 1;
                    }
                }
            }
            if let Stmt::AnnAssign(a) = stmt
                && let Expr::Name(n) = a.target.as_ref()
            {
                *seen.entry(n.id.as_str()).or_default() += 1;
            }
        }
        let mut known: std::collections::BTreeSet<String> = Default::default();
        for (name, range, value) in expr_candidates {
            let names = expr_names(value);
            let own = |x: &String| def.body_names.contains(x) || def.methods.contains_key(x);
            if seen.get(name.as_str()).copied() == Some(1)
                && !def.class_attrs.contains_key(&name)
                && !def.methods.contains_key(&name)
                && !names.iter().any(|x| {
                    matches!(
                        x.as_str(),
                        "super" | "__class__" | "__name__" | "__qualname__"
                    ) || (own(x)
                        // Bound once, before it, to a value known here (or
                        // a function): `SPEC = {"line": LINE}`.
                        && !(known.contains(x)
                            || (def.class_attrs.contains_key(x)
                                && seen.get(x.as_str()).copied() == Some(1)
                                && bound_before(c, x, range[0]))
                            || (def.methods.get(x).is_some_and(String::is_empty)
                                && !seen.contains_key(x.as_str())
                                && def_count.get(x) == Some(&1)
                                && bound_before(c, x, range[0]))))
                })
                && (!names.iter().any(own) || !has_own_scope(value))
            {
                known.insert(name.clone());
                def.class_exprs.insert(name, range);
            }
        }
        def
    }

    /// Whether `entry` is the `__init__` of plain class `class` and is given
    /// an object without attributes when it runs, as a call of the class
    /// gives it: no `__new__` of the analyzed code comes before.
    pub fn starts_blank(&self, class: &str, entry: &str) -> bool {
        entry.ends_with(".__init__")
            && self.find_method(class, "__new__").is_none()
            && self
                .record_def(class)
                .is_some_and(|d| d.opaque.is_none() && d.kind != RecordKind::NamedTuple)
    }

    /// The record definition of a class symbol, defined in a module or
    /// inside a function.
    pub fn record_def(&self, symbol: &str) -> Option<&RecordDef> {
        self.records
            .get(symbol)
            .or_else(|| self.local_records.get(symbol))
    }

    /// The record definition of a module-level class.
    pub fn module_record(&self, symbol: &str) -> Option<&RecordDef> {
        self.records.get(symbol)
    }

    /// The class-level expression `name` of `class` or the nearest base that
    /// binds it: (the class that binds it, the expression's range).
    pub fn class_expr(&self, class: &str, name: &str) -> Option<(String, [u32; 2])> {
        let rec = self.record_def(class)?;
        for c in std::iter::once(class).chain(rec.bases.iter().map(String::as_str)) {
            let r = self.record_def(c)?;
            if let Some(range) = r.class_exprs.get(name) {
                return Some((c.to_owned(), *range));
            }
            if r.body_names.contains(name) || r.methods.contains_key(name) {
                return None;
            }
        }
        None
    }

    /// Whether the body of `class` or of a base binds `name` (a class
    /// attribute whose value may not be a known constant).
    pub fn class_binds(&self, class: &str, name: &str) -> bool {
        let Some(rec) = self.record_def(class) else {
            return false;
        };
        std::iter::once(class)
            .chain(rec.bases.iter().map(String::as_str))
            .filter_map(|c| self.record_def(c))
            .any(|r| r.body_names.contains(name))
    }

    /// Whether classes of the metaclass `meta` are made as others are: it
    /// and its bases define nothing that runs then (`__new__`, `__init__`)
    /// or that changes how the class itself is read or compared.
    fn follows_metaclass(&self, meta: &str, direct: &HashMap<String, Vec<String>>) -> bool {
        let (mut todo, mut seen) = (vec![meta.to_owned()], std::collections::BTreeSet::new());
        while let Some(m) = todo.pop() {
            if m == "abc.ABCMeta" || !seen.insert(m.clone()) {
                continue;
            }
            let Some(r) = self.records.get(&m) else {
                return false;
            };
            let known = r
                .opaque
                .as_deref()
                .is_none_or(|why| r.of_type && why == "base class type");
            let plain = |n: &String| {
                !(n.starts_with("__") && n.ends_with("__")) && n != "mro"
                    || matches!(n.as_str(), "__call__" | "__doc__" | "__slots__")
            };
            if !known || !r.methods.keys().all(plain) || !r.body_names.iter().all(plain) {
                return false;
            }
            todo.extend(direct.get(&m).into_iter().flatten().cloned());
        }
        true
    }

    /// Abstract methods an abstract class leaves without an implementation,
    /// sorted (instantiating it raises `TypeError`); empty for other classes.
    pub fn abstract_left(&self, class: &str) -> Vec<String> {
        let Some(rec) = self.record_def(class) else {
            return Vec::new();
        };
        let chain: Vec<&RecordDef> = std::iter::once(class)
            .chain(rec.bases.iter().map(String::as_str))
            .filter_map(|c| self.record_def(c))
            .collect();
        if !chain.iter().any(|r| r.abc) {
            return Vec::new();
        }
        let mut left = std::collections::BTreeSet::new();
        for r in chain.iter().rev() {
            left.extend(r.abstract_inherited.iter().cloned());
            for name in &r.body_names {
                if r.abstract_methods.contains(name) {
                    left.insert(name.clone());
                } else {
                    left.remove(name);
                }
            }
        }
        left.into_iter().collect()
    }

    /// The symbol of method `name` for instances of `class` (own class
    /// first, then bases), with its decorator kind.
    pub fn find_method(&self, class: &str, name: &str) -> Option<(String, &str)> {
        let rec = self.record_def(class)?;
        std::iter::once(class)
            .chain(rec.bases.iter().map(String::as_str))
            .find_map(|c| {
                let r = self.record_def(c)?;
                if let Some(kind) = r.methods.get(name) {
                    let name = r.repeated.get(name).map_or(name, String::as_str);
                    return Some(Some((format!("{c}.{name}"), kind.as_str())));
                }
                if let Some(target) = r.method_aliases.get(name) {
                    return Some(r.methods.get(target).map(|k| {
                        let own = r.repeated.get(target).unwrap_or(target);
                        (format!("{c}.{own}"), k.as_str())
                    }));
                }
                // A class attribute of a nearer class hides the bases' methods.
                r.body_names.contains(name).then_some(None)
            })
            .flatten()
    }

    /// The setter symbol of property `name` (own class first, then bases):
    /// `Some(None)` for a property without a setter, `None` for no property.
    pub fn property_setter(&self, class: &str, name: &str) -> Option<Option<String>> {
        let (getter, kind) = self.find_method(class, name)?;
        if kind != "property" {
            return None;
        }
        let owner = getter.rsplit_once('.')?.0;
        Some(
            self.record_def(owner)
                .and_then(|r| r.property_setters.get(name))
                .map(|s| format!("{owner}.{s}")),
        )
    }

    /// Whether instances use custom comparison, hashing, truthiness or length.
    pub fn is_custom(&self, class: &str) -> bool {
        CUSTOM_DUNDERS
            .iter()
            .any(|d| self.find_method(class, d).is_some())
    }

    /// A class-level constant, own class first. The nearest class that
    /// binds `name` decides: a subclass that binds it to an expression
    /// (`CLICK_OPTION = ClickOption(...)`) hides a base's constant.
    pub fn class_attr(&self, class: &str, name: &str) -> Option<Value> {
        let rec = self.record_def(class)?;
        for c in std::iter::once(class).chain(rec.bases.iter().map(String::as_str)) {
            let Some(r) = self.record_def(c) else {
                continue;
            };
            if let Some(v) = r.class_attrs.get(name) {
                return Some(v.value());
            }
            if r.body_names.contains(name) || r.methods.contains_key(name) {
                return None;
            }
        }
        None
    }

    /// The part a slice bundle needs: all classes and constants, the names
    /// of `modules`, and the names of modules that re-export one of them.
    pub fn slice(&self, modules: &std::collections::BTreeSet<&str>) -> EnumIndex {
        if self.classes.is_empty()
            && self.constants.is_empty()
            && self.records.is_empty()
            && self.module_objects.is_empty()
            && self.global_initials.is_empty()
            && self.module_exprs.is_empty()
            && self.modules.is_empty()
        {
            return EnumIndex::default();
        }
        let targets: std::collections::BTreeSet<&str> = self
            .classes
            .keys()
            .chain(self.constants.keys())
            .chain(self.records.keys())
            .chain(self.module_objects.keys())
            .chain(self.global_initials.keys())
            .chain(self.module_exprs.keys())
            .map(String::as_str)
            .collect();
        let record_modules: std::collections::BTreeSet<&str> =
            self.records.values().map(|r| r.module.as_str()).collect();
        let owners: std::collections::BTreeSet<&str> = targets
            .iter()
            .filter_map(|t| t.rsplit_once('.').map(|x| x.0))
            .collect();
        let reexports = |a: &BTreeMap<String, String>| {
            a.values()
                .any(|t| targets.contains(t.as_str()) || owners.contains(t.as_str()))
        };
        let aliases = self
            .aliases
            .iter()
            .filter(|(m, a)| {
                modules.contains(m.as_str()) || record_modules.contains(m.as_str()) || reexports(a)
            })
            .map(|(m, a)| (m.clone(), a.clone()))
            .collect();
        EnumIndex {
            classes: self.classes.clone(),
            constants: self.constants.clone(),
            records: self.records.clone(),
            local_records: self
                .local_records
                .iter()
                .filter(|(_, r)| modules.contains(r.module.as_str()))
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect(),
            hides_text: self.hides_text,
            flag_dicts: BTreeMap::new(),
            type_aliases: self.type_aliases.clone(),
            annotation_aliases: self.annotation_aliases.clone(),
            aliases,
            module_objects: self.module_objects.clone(),
            global_initials: self.global_initials.clone(),
            module_exprs: self.module_exprs.clone(),
            module_changed: self.module_changed.clone(),
            module_changed_digest: self.module_changed_digest.clone(),
            module_updates: self.module_updates.clone(),
            module_stored: self.module_stored.clone(),
            module_external: self.module_external.clone(),
            module_bound: self.module_bound.clone(),
            module_digest: self.module_digest.clone(),
            star_outside: self.star_outside.clone(),
            modules: self.modules.clone(),
        }
    }

    /// Full symbols the import names of `module` refer to.
    pub fn alias_targets(&self, module: &str) -> Vec<String> {
        self.aliases
            .get(module)
            .map(|a| a.values().cloned().collect())
            .unwrap_or_default()
    }

    /// The value of a module constant by full symbol.
    pub fn constant(&self, symbol: &str) -> Option<Value> {
        self.constants.get(symbol).map(Lit::value)
    }

    fn enum_kind(&self, module: &str, c: &ast::StmtClassDef) -> Option<(EnumKind, bool)> {
        let mut kind = None;
        let mut mixin = None;
        for base in c.bases() {
            let Some(parts) = dotted(base) else { continue };
            match parts.as_slice() {
                ["int"] => mixin = Some(EnumKind::Int),
                ["str"] => mixin = Some(EnumKind::Str),
                _ => match self.resolve(module, &parts).as_deref() {
                    Some("enum.Enum") => kind = kind.or(Some(EnumKind::Plain)),
                    Some("enum.IntEnum") => kind = Some(EnumKind::Int),
                    Some("enum.StrEnum") => kind = Some(EnumKind::Str),
                    Some(other) => {
                        if let Some(parent) = self.classes.get(other)
                            && parent.members.is_empty()
                        {
                            kind = Some(parent.kind);
                        }
                    }
                    None => {}
                },
            }
        }
        match (kind, mixin) {
            (Some(EnumKind::Plain), Some(m)) => Some((m, true)),
            (k, _) => k.map(|k| (k, false)),
        }
    }

    /// Whether the analyzed code has a module of this name.
    pub fn has_module(&self, module: &str) -> bool {
        self.aliases.contains_key(module)
    }

    /// What `name` imported (or bound) at the top of `module` stands for,
    /// before re-exports are followed.
    pub fn alias(&self, module: &str, name: &str) -> Option<&str> {
        self.aliases.get(module)?.get(name).map(String::as_str)
    }

    /// The dotted target a name chain refers to, following re-exports.
    pub fn resolve(&self, module: &str, parts: &[&str]) -> Option<String> {
        let (first, rest) = parts.split_first()?;
        let base = self.aliases.get(module)?.get(*first)?;
        let full = std::iter::once(base.as_str())
            .chain(rest.iter().copied())
            .collect::<Vec<_>>()
            .join(".");
        Some(self.resolve_dotted(full))
    }

    /// Follow re-exports of a full dotted name (`pkg.Color` imported in
    /// `pkg/__init__.py` from `pkg.models`).
    pub fn resolve_dotted(&self, mut full: String) -> String {
        // `pkg.Color` where pkg/__init__.py imports Color from a submodule.
        for _ in 0..8 {
            if self.classes.contains_key(&full)
                || self.constants.contains_key(&full)
                || self.records.contains_key(&full)
                || self.type_aliases.contains_key(&full)
                || self.split_member(&full).is_some()
            {
                return full;
            }
            let segs: Vec<&str> = full.split('.').collect();
            let mut next = None;
            for cut in (1..segs.len()).rev() {
                let module = segs[..cut].join(".");
                if let Some(target) = self.aliases.get(&module).and_then(|a| a.get(segs[cut])) {
                    let tail = &segs[cut + 1..];
                    next = Some(
                        std::iter::once(target.as_str())
                            .chain(tail.iter().copied())
                            .collect::<Vec<_>>()
                            .join("."),
                    );
                    break;
                }
            }
            match next {
                Some(n) if n != full => full = n,
                _ => break,
            }
        }
        full
    }

    fn split_member<'a>(&self, full: &'a str) -> Option<(&'a str, &'a str)> {
        let (class, name) = full.rsplit_once('.')?;
        let def = self.classes.get(class)?;
        def.members
            .iter()
            .any(|m| m.name == name)
            .then_some((class, name))
    }

    /// The member `class.name` (aliases resolve to the canonical member).
    pub fn member(&self, class: &str, name: &str) -> Option<Value> {
        let def = self.classes.get(class)?;
        let m = def.members.iter().find(|m| m.name == name)?;
        if let Some(target) = &m.alias_of {
            return self.member(class, target);
        }
        Some(Value::Enum(Rc::new(EnumMember {
            class: class.to_owned(),
            name: m.name.clone(),
            kind: def.kind,
            mixin: def.mixin,
            value: m.value.as_ref().map(Lit::value),
        })))
    }

    /// A member by its full symbol (`pkg.models.Color.RED`).
    pub fn member_by_symbol(&self, symbol: &str) -> Option<Value> {
        let (class, name) = self.split_member(symbol)?;
        self.member(class, name)
    }

    /// Canonical members of a class, in definition order.
    pub fn members(&self, class: &str) -> Vec<Value> {
        let Some(def) = self.classes.get(class) else {
            return Vec::new();
        };
        def.members
            .iter()
            .filter(|m| m.alias_of.is_none())
            .filter_map(|m| self.member(class, &m.name))
            .collect()
    }

    /// `Class(value)`: the member with that value. `Err(None)` when a value
    /// is not known, `Err(Some(msg))` for a ValueError.
    pub fn by_value(&self, class: &str, v: &Value) -> Result<Value, Option<String>> {
        if let Value::Enum(m) = v
            && m.class == class
        {
            return Ok(v.clone());
        }
        let mut unknown = false;
        for member in self.members(class) {
            let Value::Enum(m) = &member else { continue };
            match &m.value {
                Some(x) => match equals(x, v) {
                    Ok(true) => return Ok(member),
                    Ok(false) => {}
                    Err(_) => unknown = true,
                },
                None => unknown = true,
            }
        }
        if unknown {
            return Err(None);
        }
        let short = class.rsplit('.').next().unwrap_or(class);
        Err(Some(format!("{v} is not a valid {short}")))
    }
}

/// Members of an Enum class body, with `auto()` values and aliases.
fn members(kind: EnumKind, c: &ast::StmtClassDef) -> EnumDef {
    let mut out: Vec<MemberDef> = Vec::new();
    // Values that are not literals, as written: the same one twice is an
    // alias, others are taken to be different members.
    let mut written: Vec<(ComparableExpr, String)> = Vec::new();
    let mut last_int: Option<i64> = Some(0);
    for stmt in &c.body {
        let (target, value) = match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] => (n.id.to_string(), Some(a.value.as_ref())),
                _ => continue,
            },
            Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                (Expr::Name(n), Some(v)) => (n.id.to_string(), Some(v.as_ref())),
                _ => continue,
            },
            _ => continue,
        };
        if target.starts_with('_') {
            continue;
        }
        let lit = match value {
            Some(v) if is_auto(v) => match kind {
                EnumKind::Str => Some(Lit::Str(target.to_lowercase())),
                EnumKind::Plain | EnumKind::Int => {
                    last_int.and_then(|i| i.checked_add(1)).map(Lit::Int)
                }
            },
            // A tuple of literals (`EARTH = (5.97e24, 6.37e6)`) is the value
            // as written, also when the class unpacks it in `__init__`.
            Some(Expr::Tuple(t)) => t
                .elts
                .iter()
                .map(literal)
                .collect::<Option<Vec<_>>>()
                .map(Lit::Tuple),
            Some(v) => literal(v),
            None => None,
        };
        // IntEnum/StrEnum convert values with int()/str(); keep only exact types.
        let lit = match (kind, lit) {
            (EnumKind::Int, Some(Lit::Int(i))) => Some(Lit::Int(i)),
            (EnumKind::Int, _) => None,
            (EnumKind::Str, Some(Lit::Str(s))) => Some(Lit::Str(s)),
            (EnumKind::Str, _) => None,
            (EnumKind::Plain, l) => l,
        };
        last_int = match &lit {
            Some(Lit::Int(i)) => Some(*i),
            _ => None,
        };
        let expr = match (&lit, value) {
            (None, Some(v)) if !is_auto(v) && !names_in_class(c, v) => Some(v),
            _ => None,
        };
        let mut alias_of = lit.as_ref().and_then(|l| {
            out.iter()
                .filter(|m| m.alias_of.is_none())
                .find(|m| {
                    m.value
                        .as_ref()
                        .is_some_and(|x| equals(&x.value(), &l.value()) == Ok(true))
                })
                .map(|m| m.name.clone())
        });
        if let Some(v) = expr {
            let v = ComparableExpr::from(v);
            match written.iter().find(|(w, _)| *w == v) {
                Some((_, name)) => alias_of = Some(name.clone()),
                None => written.push((v, target.clone())),
            }
        }
        out.push(MemberDef {
            name: target,
            value: lit,
            expr: expr.map(|v| {
                let range = ruff_text_size::Ranged::range(v);
                (range.start().into(), range.end().into())
            }),
            alias_of,
        });
    }
    EnumDef {
        kind,
        mixin: false,
        members: out,
        methods: Vec::new(),
        total_ordering: false,
        module: String::new(),
    }
}

/// `NAME = {"kw_only": True}`: a dict whose keys are str and whose values
/// are `True` or `False`, as written.
fn flag_dict(stmt: &Stmt) -> Option<(&str, Vec<(String, bool)>)> {
    let (target, value) = match stmt {
        Stmt::Assign(a) => match a.targets.as_slice() {
            [Expr::Name(n)] => (n.id.as_str(), a.value.as_ref()),
            _ => return None,
        },
        Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
            (Expr::Name(n), Some(v)) => (n.id.as_str(), v.as_ref()),
            _ => return None,
        },
        _ => return None,
    };
    let Expr::Dict(d) = value else { return None };
    let flags = d
        .items
        .iter()
        .map(|item| match (&item.key, &item.value) {
            (Some(Expr::StringLiteral(k)), Expr::BooleanLiteral(b)) => {
                Some((k.value.to_str().to_owned(), b.value))
            }
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some((target, flags))
}

/// Whether a statement of the body of `c` that ends before `at` binds
/// `name`.
fn bound_before(c: &ast::StmtClassDef, name: &str, at: u32) -> bool {
    times_bound(c, name, at) > 0
}

/// How many statements of the body of `c` that end before `at` bind `name`.
fn times_bound(c: &ast::StmtClassDef, name: &str, at: u32) -> usize {
    use ruff_text_size::Ranged;
    let named = |t: &Expr| matches!(t, Expr::Name(n) if n.id.as_str() == name);
    let binds = |s: &&Stmt| {
        u32::from(s.range().end()) <= at
            && match s {
                Stmt::Assign(a) => a.targets.iter().any(named),
                Stmt::AnnAssign(a) => a.value.is_some() && named(&a.target),
                Stmt::FunctionDef(f) => f.name.id.as_str() == name,
                _ => false,
            }
    };
    c.body.iter().filter(binds).count()
}

/// What a name read by the expression `e` in the body of a class in `body`
/// is, for a name the body binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InBody {
    /// Not bound yet: the module's.
    Later,
    /// Bound once, before `e`.
    Once,
    /// Bound more than once, or read in a scope of its own.
    Open,
}

pub(super) fn name_in_body(body: &[Stmt], name: &str, e: &Expr) -> InBody {
    use ruff_text_size::Ranged;
    let at = e.range();
    let class = body.iter().find_map(|s| match s {
        Stmt::ClassDef(c) if c.range().contains_range(at) => Some(c),
        _ => None,
    });
    let Some(c) = class else {
        return InBody::Open;
    };
    if c.body
        .iter()
        .any(|s| matches!(s, Stmt::ClassDef(i) if i.range().contains_range(at)))
    {
        return name_in_body(&c.body, name, e);
    }
    if has_own_scope(e) {
        return InBody::Open;
    }
    let before = times_bound(c, name, at.start().into());
    match (before, times_bound(c, name, c.range().end().into())) {
        (0, _) => InBody::Later,
        (1, 1) => InBody::Once,
        _ => InBody::Open,
    }
}

/// Whether `e` has a scope of its own (a lambda, a comprehension), which
/// does not see the names of a class body around it.
fn has_own_scope(e: &Expr) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct Scopes(bool);
    impl<'a> Visitor<'a> for Scopes {
        fn visit_expr(&mut self, e: &'a Expr) {
            self.0 |= matches!(
                e,
                Expr::Lambda(_)
                    | Expr::ListComp(_)
                    | Expr::SetComp(_)
                    | Expr::DictComp(_)
                    | Expr::Generator(_)
            );
            walk_expr(self, e);
        }
    }
    let mut scopes = Scopes(false);
    scopes.visit_expr(e);
    scopes.0
}

/// Whether `v` names something the body of `c` binds: its value is not the
/// one the module gives that name.
fn names_in_class(c: &ast::StmtClassDef, v: &Expr) -> bool {
    use ruff_python_ast::visitor::{self, Visitor};
    struct Names<'a>(Vec<&'a str>);
    impl<'a> Visitor<'a> for Names<'a> {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Name(n) = e {
                self.0.push(n.id.as_str());
            }
            visitor::walk_expr(self, e);
        }
    }
    let mut names = Names(Vec::new());
    names.visit_expr(v);
    c.body.iter().any(|stmt| match stmt {
        Stmt::Assign(a) => a
            .targets
            .iter()
            .any(|t| matches!(t, Expr::Name(n) if names.0.contains(&n.id.as_str()))),
        Stmt::AnnAssign(a) => {
            matches!(a.target.as_ref(), Expr::Name(n) if names.0.contains(&n.id.as_str()))
        }
        Stmt::FunctionDef(f) => names.0.contains(&f.name.id.as_str()),
        Stmt::Pass(_) | Stmt::Expr(_) => false,
        _ => true,
    })
}

/// Source-like text of an annotation (names, attributes, subscripts and
/// literals), enough to re-parse it for exploration.
fn text_of(module: &str, expr: &Expr) -> String {
    let _ = module;
    match expr {
        Expr::Name(n) => n.id.to_string(),
        Expr::Attribute(a) => format!("{}.{}", text_of(module, &a.value), a.attr.id),
        Expr::Subscript(s) => format!(
            "{}[{}]",
            text_of(module, &s.value),
            text_of(module, &s.slice)
        ),
        Expr::Tuple(t) => t
            .elts
            .iter()
            .map(|e| text_of(module, e))
            .collect::<Vec<_>>()
            .join(", "),
        Expr::StringLiteral(s) => format!("{:?}", s.value.to_str()),
        Expr::NoneLiteral(_) => "None".into(),
        Expr::BooleanLiteral(b) => {
            if b.value {
                "True".into()
            } else {
                "False".into()
            }
        }
        Expr::NumberLiteral(n) => match &n.value {
            Number::Int(i) => i.to_string(),
            Number::Float(f) => format!("{f:?}"),
            Number::Complex { .. } => "?".into(),
        },
        Expr::EllipsisLiteral(_) => "...".into(),
        Expr::BinOp(b) if b.op == ast::Operator::BitOr => {
            format!(
                "{} | {}",
                text_of(module, &b.left),
                text_of(module, &b.right)
            )
        }
        _ => "?".into(),
    }
}

/// Constant calls: `Decimal("0.2")`, `date(2024, 1, 1)`, `datetime(...)`,
/// `timedelta(days=14)` with literal arguments.
fn const_call(c: &ast::ExprCall, aliases: &BTreeMap<String, String>) -> Option<Value> {
    let parts = dotted(&c.func)?;
    let (first, rest) = parts.split_first()?;
    let full = std::iter::once(aliases.get(*first)?.as_str())
        .chain(rest.iter().copied())
        .collect::<Vec<_>>()
        .join(".");
    let args: Vec<Lit> = c
        .arguments
        .args
        .iter()
        .map(literal)
        .collect::<Option<_>>()?;
    let kwargs: Vec<(String, Lit)> = c
        .arguments
        .keywords
        .iter()
        .map(|k| Some((k.arg.as_ref()?.id.to_string(), literal(&k.value)?)))
        .collect::<Option<_>>()?;
    let ints = |v: &[Lit]| -> Option<Vec<i64>> {
        v.iter()
            .map(|l| match l {
                Lit::Int(i) => Some(*i),
                _ => None,
            })
            .collect()
    };
    match full.as_str() {
        "decimal.Decimal" if kwargs.is_empty() => match args.as_slice() {
            [Lit::Str(s)] => super::decimal::Dec::parse(s)
                .ok()
                .map(|d| Value::Decimal(Rc::new(d))),
            [Lit::Int(i)] => Some(Value::Decimal(Rc::new(super::decimal::Dec::from_i64(*i)))),
            _ => None,
        },
        "datetime.date" if kwargs.is_empty() => match ints(&args)?.as_slice() {
            [y, m, d] => super::dates::Date::new(*y, *m, *d).ok().map(Value::Date),
            _ => None,
        },
        "datetime.datetime" if kwargs.is_empty() => {
            let v = ints(&args)?;
            if !(3..=7).contains(&v.len()) {
                return None;
            }
            let at = |i: usize| v.get(i).copied().unwrap_or(0);
            let date = super::dates::Date::new(v[0], v[1], v[2]).ok()?;
            super::dates::DateTime::new(date, at(3), at(4), at(5), at(6))
                .ok()
                .map(Value::DateTime)
        }
        "datetime.timedelta" => {
            let mut vals = [0i64; 7];
            for (i, a) in ints(&args)?.into_iter().enumerate() {
                *vals.get_mut(i)? = a;
            }
            for (k, l) in kwargs {
                let i = TIMEDELTA_ARGS.iter().position(|n| *n == k)?;
                let Lit::Int(v) = l else { return None };
                vals[i] = v;
            }
            super::dates::TimeDelta::from_us(timedelta_us(&vals)).map(Value::TimeDelta)
        }
        _ => None,
    }
}

/// `timedelta` parameters in positional order.
pub const TIMEDELTA_ARGS: [&str; 7] = [
    "days",
    "seconds",
    "microseconds",
    "milliseconds",
    "minutes",
    "hours",
    "weeks",
];

/// Total microseconds of `timedelta(*v)` with int arguments.
pub fn timedelta_us(v: &[i64; 7]) -> i128 {
    let [days, seconds, micro, milli, minutes, hours, weeks] = v.map(i128::from);
    ((weeks * 7 + days) * 86_400 + hours * 3600 + minutes * 60 + seconds) * 1_000_000
        + milli * 1000
        + micro
}

/// Names an `import` or `from ... import` statement binds (local name ->
/// absolute dotted target), for imports inside function bodies.
pub fn import_aliases(module: &str, package: bool, stmt: &Stmt) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match stmt {
        Stmt::Import(i) => {
            for a in &i.names {
                let full = a.name.id.to_string();
                match &a.asname {
                    Some(as_) => out.push((as_.id.to_string(), full)),
                    None => {
                        let first = full.split('.').next().unwrap_or(&full).to_owned();
                        out.push((first.clone(), first));
                    }
                }
            }
        }
        Stmt::ImportFrom(f) => {
            if let Some(base) = absolute(
                module,
                package,
                f.level,
                f.module.as_ref().map(|x| x.id.as_str()),
            ) {
                for a in &f.names {
                    if a.name.id.as_str() != "*" {
                        let local = a.asname.as_ref().unwrap_or(&a.name).id.to_string();
                        out.push((local, member(&base, a.name.id.as_str())));
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Every name an expression reads.
pub(super) fn expr_names(e: &Expr) -> Vec<String> {
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct Names(Vec<String>);
    impl<'a> Visitor<'a> for Names {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Name(n) = e {
                self.0.push(n.id.to_string());
            }
            walk_expr(self, e);
        }
    }
    let mut v = Names(Vec::new());
    v.visit_expr(e);
    v.0
}

/// The C3 linearization of `class` over `bases` (direct bases of each
/// record; other classes end a line). `None` when Python would refuse the
/// class (inconsistent order) or the hierarchy is too deep.
fn c3_mro(class: &str, bases: &HashMap<String, Vec<String>>, depth: usize) -> Option<Vec<String>> {
    if depth > 32 {
        return None;
    }
    let direct = bases.get(class).cloned().unwrap_or_default();
    let mut seqs: Vec<Vec<String>> = Vec::new();
    for b in &direct {
        seqs.push(if bases.contains_key(b) {
            c3_mro(b, bases, depth + 1)?
        } else {
            vec![b.clone()]
        });
    }
    seqs.push(direct);
    let mut out = vec![class.to_owned()];
    loop {
        seqs.retain(|s| !s.is_empty());
        if seqs.is_empty() {
            return Some(out);
        }
        let head = seqs
            .iter()
            .map(|s| &s[0])
            .find(|h| !seqs.iter().any(|s| s[1..].contains(h)))?
            .clone();
        for s in &mut seqs {
            if s[0] == head {
                s.remove(0);
            }
        }
        if out.contains(&head) {
            return None;
        }
        out.push(head);
    }
}
