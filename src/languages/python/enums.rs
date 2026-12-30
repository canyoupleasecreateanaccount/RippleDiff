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

use crate::fast::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{self as ast, Expr, Number, Stmt, UnaryOp};
use serde::{Deserialize, Serialize};

mod attrs_fields;
mod effects;
pub mod models;
pub(super) use effects::objects::IN_PLACE;
mod reach;
pub use reach::bound_at_import;

use attrs_fields::AttrsField;
pub use models::{ModelDef, ModelField};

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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flag: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        custom: bool,
        member: Option<Box<Lit>>,
    },
}

impl Lit {
    /// Whether two names of it can tell that it is one object: a list, a
    /// dict or a set.
    pub fn mutable(&self) -> bool {
        matches!(self, Lit::List(_) | Lit::Dict(_) | Lit::Set(_, false))
    }

    /// How many values it holds, itself included.
    fn weight(&self) -> usize {
        match self {
            Lit::List(items) | Lit::Tuple(items) | Lit::Set(items, _) => {
                1 + items.iter().map(Lit::weight).sum::<usize>()
            }
            Lit::Dict(items) => {
                1 + (items.iter())
                    .map(|(k, v)| k.weight() + v.weight())
                    .sum::<usize>()
            }
            _ => 1,
        }
    }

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
                flag,
                custom,
                member,
            } => Value::Enum(Rc::new(EnumMember {
                class: class.clone(),
                name: name.clone(),
                kind: *kind,
                mixin: *mixin,
                flag: *flag,
                custom: *custom,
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
    /// The label a member of `TextChoices` is given (`"a", "Label"`), a
    /// literal or where it is written (`"a", _("Label")`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Label>,
}

/// The label of a member of a Django `Choices` class.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Label {
    Text(String),
    Expr(u32, u32),
}

/// The Enum classes of well-known packages that behave as those of `enum`.
fn known_enum(name: &str) -> Option<EnumKind> {
    Some(match name {
        "enum.Enum" | "enum.Flag" | "aenum.Enum" | "aenum.Flag" => EnumKind::Plain,
        "enum.IntEnum" | "enum.IntFlag" | "aenum.IntEnum" | "aenum.IntFlag" => EnumKind::Int,
        "enum.StrEnum"
        | "strenum.StrEnum"
        | "backports.strenum.StrEnum"
        | "homeassistant.backports.enum.StrEnum" => EnumKind::Str,
        _ => return choices_kind(name),
    })
}

/// Django's `Choices` classes.
fn choices_kind(name: &str) -> Option<EnumKind> {
    let name = name.strip_prefix("django.db.models.")?;
    Some(match name.strip_prefix("enums.").unwrap_or(name) {
        "Choices" => EnumKind::Plain,
        "TextChoices" => EnumKind::Str,
        "IntegerChoices" => EnumKind::Int,
        _ => return None,
    })
}

impl EnumDef {
    /// Whether the class derives from the `Choices` class `name` of Django;
    /// `None` when `name` is none.
    pub fn is_choices(&self, name: &str) -> Option<bool> {
        let kind = choices_kind(name)?;
        Some(self.choices && (kind == EnumKind::Plain || kind == self.kind))
    }
}

/// The value and the label written for a member of a `Choices` class:
/// `"a", "Label"`. A label is text, or a call that gives one
/// (`_("Label")`).
fn choice(value: &Expr) -> Option<(&Expr, &Expr)> {
    let elts = match value {
        Expr::Tuple(t) => &t.elts,
        Expr::List(l) => &l.elts,
        _ => return None,
    };
    let [first, label] = elts.as_slice() else {
        return None;
    };
    matches!(
        label,
        Expr::StringLiteral(_) | Expr::FString(_) | Expr::Call(_) | Expr::Name(_) | Expr::BinOp(_)
    )
    .then_some((first, label))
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
    /// `Flag` or `IntFlag`: members combine with `|`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flag: bool,
    /// The classes of the analyzed code it derives from, nearest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bases: Vec<String>,
    /// Its body as that of any other class, without the members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Box<RecordDef>>,
    /// What `auto()` gives its members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<AutoValue>,
    /// Its methods give the members their values (`obj._value_ = ...`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub made: bool,
    /// Members are compared or hashed by a method of the class.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom: bool,
    /// Django's `TextChoices` or `IntegerChoices`: members have labels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub choices: bool,
}

/// A class decorator with its options: a flag, or `None` when its value is
/// not one.
type ClassMaker = (String, Vec<(String, Option<bool>)>);

/// A class attribute that code of the import changes.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ClassChange {
    /// Of the modules with that code: the same in both versions means the
    /// same value.
    pub digest: String,
    pub by: ChangedBy,
    /// The statements that do it, in order, for [`ChangedBy::Stated`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statements: Vec<[u32; 2]>,
}

/// The attributes the decorators of a class set on it, with a digest of
/// their code.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct SetByDecorators {
    pub names: BTreeSet<String>,
    pub digest: String,
}

/// A module and the place of a statement in it.
pub type ImportPlace = (String, [u32; 2]);

/// What changes a name when modules are imported (see
/// [`EnumIndex::changed_at`]).
pub enum ChangedAt<'a> {
    Nowhere,
    Places(&'a [ImportPlace]),
    Unknown,
}

/// Where the code that changes a class attribute at import time is.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ChangedBy {
    /// In the statements of the class itself (see `class_updates`).
    Class,
    /// Elsewhere in the module of the class: see `module_replays`.
    Module,
    /// The attribute of a function, by `f.x = value` in its module.
    Stated,
    /// In the import of another module.
    Elsewhere,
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
    /// The same for classes a module defines in one branch of an `if` or a
    /// `try` only (`except ImportError: class Options`): whether the name
    /// holds the class is for the run to find out.
    #[serde(default)]
    pub branch_records: BTreeMap<String, RecordDef>,
    /// Whether some class of the analyzed code has `no_repr`.
    #[serde(default)]
    pub hides_text: bool,
    /// The classes the code registers with an abstract class
    /// (`Mapping.register(Table)`, `@Shape.register`), by that class: their
    /// objects are instances of it without a base that says so.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub registered: BTreeMap<String, Vec<String>>,
    /// Whether it registers one that is not known by name.
    #[serde(default)]
    pub abc_registered: bool,
    /// The modules a protobuf compiler wrote (`service_pb2`), which make
    /// their classes when they are imported, and those that hand themselves
    /// to outside code for that (see `filled_from_outside`), with the names
    /// their text binds.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub generated: BTreeMap<String, BTreeSet<String>>,
    /// The modules that statements like `import shop._native` name in a
    /// package of the analyzed code and that are none of its Python files:
    /// compiled ones, those a build makes, and directories of other files.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub submodules: BTreeSet<String>,
    /// The functions the code puts on `logging.Logger`, by the name of the
    /// method (see `loggers`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub logger_methods: BTreeMap<String, super::loggers::LoggerMethod>,
    /// The functions `functools.singledispatch` makes of several.
    #[serde(default)]
    pub dispatch: super::dispatch::Dispatchers,
    /// Names of functions the import binds more than once.
    #[serde(default)]
    pub rebound: super::rebinding::Rebound,
    /// Module-level dicts of flags (`kw_only = {"kw_only": True}`), given
    /// to a decorator with `**`; only while the index is built.
    #[serde(skip)]
    flag_dicts: BTreeMap<String, Vec<(String, bool)>>,
    /// Module-level names of class decorators given their options
    /// (`immutable = attr.s(frozen=True)`): the decorator and the options;
    /// only while the index is built.
    #[serde(skip)]
    class_makers: BTreeMap<String, ClassMaker>,
    /// Whether the code uses pydantic, and whether it may be pydantic 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pydantic: Option<bool>,
    /// What the modules call the pydantic models (`Item`, and `I` of
    /// `import Item as I`), for exploration.
    #[serde(skip)]
    pub(crate) model_words: BTreeSet<String>,
    /// Module-level type aliases (`String = Union[str, bytes]`) as
    /// annotation text, for exploration.
    #[serde(default)]
    pub type_aliases: BTreeMap<String, String>,
    /// Type aliases bound only for type checkers (`if TYPE_CHECKING: Word
    /// = Annotated[str, ...]`, a class at run time) and type variables by
    /// what they stand for: annotations mean them, for exploration.
    #[serde(default)]
    pub annotation_aliases: BTreeMap<String, String>,
    #[serde(default)]
    aliases: BTreeMap<String, BTreeMap<String, String>>,
    /// The classes of `branch_records` by symbol, with what another branch
    /// gives the name (`""`: nothing does).
    #[serde(skip)]
    in_branches: HashMap<String, String>,
    /// For modules that import `*` from outside the analyzed code, by
    /// themselves or through one another: those outside, and the names the
    /// modules bind.
    #[serde(skip)]
    star_sources: HashMap<String, (String, std::collections::BTreeSet<String>)>,
    /// Names a module-level `try` imports from outside the analyzed code,
    /// with another binding in its handler.
    #[serde(skip)]
    tried: HashMap<String, BTreeMap<String, String>>,
    /// Names of a submodule whose package binds the submodule's own name to
    /// something else (`from .logger import logger` in `pkg/__init__.py`):
    /// `pkg.logger.logger` is the name in the module, not an attribute of
    /// what the package calls `logger`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    behind_name: BTreeSet<String>,
    /// Module-level names of a list, dict or set that another module-level
    /// name holds (`OTHER = LIMITS`), with that name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    constant_links: BTreeMap<String, String>,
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
    /// Top-level statements of the module of a class that set attributes on
    /// it (`Shape.area = compute_area`), by class: their byte ranges in
    /// order.
    #[serde(default)]
    pub class_updates: BTreeMap<String, Vec<[u32; 2]>>,
    /// Class attributes (`module.Class.name`, of the class that binds them)
    /// that code of the import changes, with the digest of that code.
    #[serde(default)]
    pub class_changed: BTreeMap<String, ClassChange>,
    /// The last parts of its keys.
    #[serde(default)]
    pub class_changed_names: std::collections::BTreeSet<String>,
    /// Functions and methods to which code of the import gives attributes
    /// under names it computes, or that it gives to code outside the
    /// analyzed one. (Those with attributes of known names are in
    /// `class_changed`.)
    #[serde(default)]
    pub open_functions: std::collections::BTreeSet<String>,
    /// Names of attributes that code of the import stores on something it
    /// gets elsewhere, which may be a function; `*`: a computed name.
    #[serde(default)]
    pub loose_attributes: std::collections::BTreeSet<String>,
    /// The names with an underscore the code marks functions with
    /// (`f._rule = text`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub marks: std::collections::BTreeSet<String>,
    /// Top-level statements of a module that change its names and classes
    /// through the functions they run (`@register("csv")`), when nothing
    /// outside the module does: a run repeats them, in order.
    #[serde(default)]
    pub module_replays: BTreeMap<String, Vec<[u32; 2]>>,
    /// The module-level names they change, with their first value.
    #[serde(default)]
    pub module_replayed: BTreeMap<String, [u32; 2]>,
    /// Classes that code changes after their body when their module is
    /// imported (`class_updates`, a decorator, the `__init_subclass__` of a
    /// base), and those derived from one.
    #[serde(default)]
    pub made_by_code: std::collections::BTreeSet<String>,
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
    /// The same for the attributes of a class computed in its body, by class.
    #[serde(default)]
    pub class_digest: BTreeMap<String, String>,
    /// Modules outside the analyzed code imported with `from mod import *`,
    /// by importing module: a name found nowhere else comes from there.
    #[serde(default)]
    pub star_outside: BTreeMap<String, Vec<String>>,
    /// Dotted names of the modules whose files were skipped (a syntax error).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unread: std::collections::BTreeSet<String>,
    /// Dotted names of the analyzed modules (modules as values).
    #[serde(default)]
    pub modules: std::collections::BTreeSet<String>,
    /// The statements that change a module-level name or a class attribute
    /// when they are imported, by full name; `None` where not all are known.
    /// `None` in a report's slice, which does not hold their modules.
    #[serde(skip)]
    changed_at: Option<BTreeMap<String, Option<Vec<ImportPlace>>>>,
    /// The names the functions a statement runs change when it is imported
    /// (`@register("csv")` over a function: `REGISTRY`), by the module of
    /// the statement.
    #[serde(skip)]
    changed_by: BTreeMap<String, Vec<([u32; 2], String)>>,
    /// `records` by the last part of their names, made when first asked for.
    #[serde(skip)]
    by_last_name: std::sync::OnceLock<BTreeMap<String, Vec<String>>>,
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
    /// `n: InitVar[int]`: a parameter of `__init__` that `__post_init__`
    /// gets, not a field.
    #[serde(default)]
    pub init_only: bool,
    /// What the options of an `attrs` field add to the generated methods.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<Box<AttrsHooks>>,
}

impl FieldDef {
    /// The name `__init__` takes it by: `attrs` drops leading underscores.
    pub fn parameter(&self, attrs: bool) -> String {
        match self.hooks.as_ref().and_then(|h| h.alias.as_ref()) {
            Some(alias) => alias.clone(),
            None if attrs => self.name.trim_start_matches('_').to_owned(),
            None => self.name.clone(),
        }
    }
}

/// An expression of the code: its module and range there.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Written {
    pub module: String,
    pub start: u32,
    pub end: u32,
}

impl Written {
    fn at(module: &str, expr: &Expr) -> Written {
        let range = ruff_text_size::Ranged::range(expr);
        Written {
            module: module.to_owned(),
            start: u32::from(range.start()),
            end: u32::from(range.end()),
        }
    }
}

/// How the default of an `attrs` field is computed from the object made so
/// far.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FromSelf {
    /// `@x.default`: the symbol of the method.
    Method(String),
    /// `Factory(f, takes_self=True)`.
    Factory(Written),
}

/// What happens to a value assigned to an `attrs` field later.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnSet {
    /// `attrs.setters.NO_OP`.
    Nothing,
    /// `attrs.setters.frozen`.
    Frozen,
    Convert,
    Validate,
    Both,
}

/// The options of an `attrs` field that run code or name things: those of
/// `attr.ib(...)` and `field(...)`, and the methods decorated with them.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct AttrsHooks {
    pub alias: Option<String>,
    pub converter: Option<Written>,
    pub validator: Option<Written>,
    /// `@x.validator`: the symbols of the methods.
    pub checks: Vec<String>,
    pub from_self: Option<FromSelf>,
    pub on_set: Option<OnSet>,
}

impl AttrsHooks {
    /// The places of the code it holds.
    pub fn written(&mut self) -> impl Iterator<Item = &mut Written> {
        let factory = match &mut self.from_self {
            Some(FromSelf::Factory(w)) => Some(w),
            _ => None,
        };
        (self.converter.iter_mut())
            .chain(&mut self.validator)
            .chain(factory)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RecordDef {
    pub kind: RecordKind,
    /// Module that defines the class (for resolving annotations).
    pub module: String,
    /// Where the class statement starts in it.
    #[serde(default)]
    pub at: u32,
    /// Fields of dataclasses and NamedTuples, including inherited ones.
    pub fields: Vec<FieldDef>,
    /// The fields and the `InitVar`s in their order, for a class that has
    /// some of these: what its `__init__` takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given: Vec<FieldDef>,
    pub frozen: bool,
    /// `@dataclass(unsafe_hash=True)`: hashed by its fields in any case.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hashed: bool,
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
    /// Every base class written (other than `object`) is in `bases`: no
    /// `ABC`, `Generic` or builtin class was left out.
    #[serde(default)]
    pub all_bases: bool,
    /// The direct bases as written, with those of `LINE_ENDS` and builtin
    /// exceptions; `None` when another class was left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct: Option<Vec<String>>,
    /// The method resolution order after the class itself, without `object`,
    /// when one of `LINE_ENDS` or a builtin exception is in it: `bases`
    /// leaves these out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub line: Vec<String>,
    /// A builtin exception base (`class ParseError(ValueError)`), own or
    /// inherited.
    #[serde(default)]
    pub exception_base: Option<String>,
    /// Class decorators the index does not understand, by name, each with
    /// whether it is called (`@register("x")`): they may replace methods.
    #[serde(default)]
    pub class_decorators: Vec<(String, bool)>,
    /// Those are of the analyzed code: a run applies them to the class.
    #[serde(default)]
    pub runs_decorators: bool,
    /// They give the class back and set only attributes among
    /// `EnumIndex::class_changed`, so one that cannot be run leaves the rest
    /// of the class known.
    #[serde(default)]
    pub kept_by_decorators: bool,
    /// They give the class back and set these attributes on it, nothing
    /// else, so one that cannot be run leaves the methods known.
    #[serde(default)]
    pub set_by_decorators: Option<SetByDecorators>,
    /// Class-body aliases of methods (`__radd__ = __add__`).
    #[serde(default)]
    pub method_aliases: BTreeMap<String, String>,
    /// Properties with a setter: name -> the setter's name in its symbol
    /// (`celsius#2`, after the getter).
    #[serde(default)]
    pub property_setters: BTreeMap<String, String>,
    /// Those with a deleter, which `del obj.name` runs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub property_deleters: BTreeMap<String, String>,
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
    /// Its `__new__` does not hand on the name, the bases or the names of a
    /// class as they are to another `__new__` (see `keeps_names`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub names_used: bool,
    /// Its metaclass does (see `names_used`): the class is what the
    /// `__new__` of the metaclass makes of the class body.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remade: bool,
    /// The abstract methods such a class leaves, when its metaclass was
    /// tried out: it may set `__abstractmethods__` itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abstract_made: Option<Vec<String>>,
    /// The metaclass of the analyzed code this class has, own or inherited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metaclass: Option<String>,
    /// The metaclass, own or inherited, that no run follows when it makes
    /// the class: its `__call__` still says what calling the class does.
    pub called_by: Option<String>,
    /// A class derived from a dataclass, without `@dataclass` itself, whose
    /// `__init__`, its own or that of the nearest base, is one the code
    /// writes; a class of `@define` that writes its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub init_written: bool,
    /// Methods decorated with `@abstractmethod` in this class body.
    #[serde(default)]
    pub abstract_methods: std::collections::BTreeSet<String>,
    /// Attributes a decorator from outside the analyzed code makes of
    /// methods in a way of its own (`@hybrid_property`): the object runs
    /// the method, what the class gives is not known.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub outside_properties: std::collections::BTreeSet<String>,
    /// Every name the class body binds (defs, assignments, annotations
    /// with a value), which overrides an abstract method of a base.
    #[serde(default)]
    pub body_names: std::collections::BTreeSet<String>,
    /// Those of them that are a class defined in the body
    /// (`class Meta: ...`), when that is what they end up as.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub nested: std::collections::BTreeSet<String>,
    /// Abstract methods of `collections.abc` bases (`Mapping`: `__getitem__`,
    /// `__iter__`, `__len__`).
    #[serde(default)]
    pub abstract_inherited: std::collections::BTreeSet<String>,
    /// `@define`: values assigned to a field later are converted and
    /// validated too.
    #[serde(default)]
    pub on_set: bool,
    /// Generated by `attrs` (`@attr.s`, `@define`, `@frozen`) instead of
    /// `dataclasses`: `__attrs_post_init__`, its frozen error text.
    #[serde(default)]
    pub attrs: bool,
    /// Generated by `pydantic.dataclasses`, which checks the values given.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub validated: bool,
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
    /// What makes the class a pydantic model, when all of it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<Box<ModelDef>>,
}

/// The kind of a method whose name the class body gives another value after
/// its `def` (`run = traced(run)`): the name is not the method any more.
pub const REBOUND: &str = "rebound";

/// The special methods of a metaclass that run only when a class it made is
/// used as a value of its own (`len(Port)`): making the class and its
/// objects is as for any other.
pub const CLASS_DUNDERS: &[&str] = &[
    "__contains__",
    "__getitem__",
    "__iter__",
    "__len__",
    "__repr__",
    "__reversed__",
    "__str__",
];

/// Before the name of a metaclass that no run follows, one from outside the
/// analyzed code or of it: a class it makes has `<made by Meta>` for a base
/// from outside, which may give it anything its body does not.
pub const MADE_BY: &str = "<made by ";

/// In `RecordDef::body_names`: the body may bind any name
/// (`locals()[name] = ...`).
pub(super) const ANY_NAME: &str = "*";

impl RecordDef {
    /// Whether no run follows the metaclass that makes the class.
    pub fn made_by_other(&self) -> bool {
        self.bases.iter().any(|b| b.starts_with(MADE_BY))
    }

    /// The symbols of all that objects of `class`, which this describes, run:
    /// its methods, and the setters and deleters of its properties.
    pub fn symbols_run(&self, class: &str) -> impl Iterator<Item = String> {
        let accessors = (self.property_setters.values()).chain(self.property_deleters.values());
        (self.methods.keys().map(|m| self.symbol_of(class, m)))
            .chain(accessors.map(move |m| format!("{class}.{m}")))
    }

    /// The symbol of the method of this class, called `class`, that
    /// attributes have as `name`: the last one of the body.
    pub fn symbol_of(&self, class: &str, name: &str) -> String {
        let last = self.repeated.get(name).map_or(name, String::as_str);
        format!("{class}.{last}")
    }

    /// Whether `name` is a field that a generated `__init__` sets, or that
    /// of a class from outside in the class's line may set (`outside`, as a
    /// pydantic model has it): what the class gives for it is a default.
    pub fn has_field(&self, name: &str, outside: bool) -> bool {
        match self.kind {
            RecordKind::Plain => {
                self.annotations.contains_key(name)
                    && (outside || !self.class_decorators.is_empty())
            }
            _ => self.fields.iter().any(|f| f.name == name),
        }
    }

    /// Whether the class body binds `name`, or may bind it. A dataclass
    /// takes a field without a default (`n: int = field(init=False)`) out
    /// of the class again.
    pub fn binds(&self, name: &str) -> bool {
        self.binds_as(name) || (self.body_names.contains(ANY_NAME) && !name.starts_with("__"))
    }

    /// Whether the class body binds just this name.
    fn binds_as(&self, name: &str) -> bool {
        self.body_names.contains(name) && !self.no_default(name)
    }

    /// Whether `name` is a field of this dataclass that the class itself
    /// has no value for.
    fn no_default(&self, name: &str) -> bool {
        self.kind == RecordKind::Dataclass
            && self.fields.iter().any(|f| {
                f.name == name
                    && matches!(
                        f.default,
                        FieldDefault::Required
                            | FieldDefault::Factory(_)
                            | FieldDefault::Lambda { .. }
                            // What a factory makes: no default may be one.
                            | FieldDefault::Literal(
                                Lit::List(_) | Lit::Dict(_) | Lit::Set(_, false)
                            )
                    )
            })
    }

    /// What the generated `__init__` is made from: the fields, and the
    /// `InitVar`s between them.
    pub(crate) fn taken(&self) -> &[FieldDef] {
        match self.given.is_empty() {
            true => &self.fields,
            false => &self.given,
        }
    }

    /// Whether the generated `__init__`, or that of a pydantic model, takes
    /// the field `name`.
    pub(crate) fn takes(&self, name: &str) -> bool {
        match self.model.as_deref() {
            Some(model) => model.field(name).is_some(),
            None => self.taken().iter().any(|f| f.name == name),
        }
    }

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
        self.kind == RecordKind::Dataclass
            && (self.init_written || !self.attrs && self.methods.contains_key("__init__"))
    }

    /// The method a generated constructor calls once the fields are set.
    pub fn post_init(&self) -> &'static str {
        match self.attrs {
            true => "__attrs_post_init__",
            false => "__post_init__",
        }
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

/// `list` of `list[str]`: called, a class with its type arguments makes
/// what the class makes.
fn without_items(factory: &Expr) -> &Expr {
    match factory {
        Expr::Subscript(s) => &s.value,
        other => other,
    }
}

/// A fresh value of a default factory (`list`, `dict[str, int]`, ..., or a
/// lambda returning a literal).
fn factory_lit(factory: &Expr) -> Option<Lit> {
    Some(match factory {
        Expr::Lambda(l) if l.parameters.is_none() => literal(&l.body)?,
        factory => match dotted(without_items(factory))?.as_slice() {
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
/// Whether the `__new__` of a metaclass (`def __new__(mcs, name, bases, ns)`)
/// hands these on as they are to another `__new__`, and does nothing else
/// with the names of the class body: the class is what its statement says.
pub fn keeps_names(f: &ast::StmtFunctionDef) -> bool {
    use ruff_python_ast::visitor::{self, Visitor};
    struct Uses<'a> {
        given: [&'a str; 3],
        other: bool,
    }
    impl Visitor<'_> for Uses<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            match e {
                Expr::Name(n) => {
                    let [name, bases, names] = self.given;
                    let used = n.id.as_str();
                    self.other |=
                        used == names || !n.ctx.is_load() && [name, bases].contains(&used);
                }
                Expr::Call(c) if matches!(c.func.as_ref(), Expr::Attribute(a) if matches!(a.attr.id.as_str(), "__new__" | "__init__")) =>
                {
                    let own = |e: &Expr, name| matches!(e, Expr::Name(n) if n.id.as_str() == name);
                    let args = &c.arguments.args[..];
                    // `super().__init__(name, bases, names)` is given no class.
                    let first = args.len().saturating_sub(3).min(1);
                    let (class, rest) = args.split_at(first);
                    let handed = rest.len() == 3
                        && rest.iter().zip(self.given).all(|(e, name)| own(e, name));
                    self.other |= !handed;
                    (class.iter())
                        .chain(c.arguments.keywords.iter().map(|k| &k.value))
                        .for_each(|e| self.visit_expr(e));
                }
                _ => visitor::walk_expr(self, e),
            }
        }
    }
    let p = &f.parameters;
    let (None, [_, name, bases, names]) = (&p.vararg, &p.args[..]) else {
        return false;
    };
    let mut uses = Uses {
        given: [name, bases, names].map(|p| p.parameter.name.as_str()),
        other: !p.posonlyargs.is_empty(),
    };
    uses.visit_body(&f.body);
    !uses.other
}

/// See [`MADE_BY`].
fn made_by(metaclass: &str) -> String {
    let name = metaclass.rsplit('.').next().unwrap_or(metaclass);
    format!("{MADE_BY}{name}>")
}

fn writes_init(r: &RecordDef) -> bool {
    r.methods.contains_key("__init__")
}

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
pub const METACLASS: &str = "a metaclass or class keyword arguments";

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
                        let method = match e {
                            Expr::Attribute(a) => a.attr.as_str(),
                            _ => "__call__",
                        };
                        self.changed.extend(Touch::of(receiver, Some(method), None));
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
                    self.current_method = Some((super::privates::symbol_in(class, &f.name), this));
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

/// Builtin types a module constant may hold as values.
pub(crate) const BUILTIN_TYPES: &[&str] = &[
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

/// Value of a constant expression: literals, unary and binary operators,
/// and earlier constants of the same module.
fn const_eval(
    expr: &Expr,
    known: &BTreeMap<String, Lit>,
    aliases: &BTreeMap<String, String>,
) -> Option<Value> {
    const_value(expr, known, aliases, &std::cell::Cell::new(CONST_WORK))
}

/// How many values one constant may take to compute. What takes more
/// (`[f(i) for i in range(100_000)]`) is computed when a run reads it.
const CONST_WORK: usize = 200_000;

/// Takes `n` of the values left to compute; `None` when fewer are left.
fn spend(work: &std::cell::Cell<usize>, n: usize) -> Option<()> {
    work.set(work.get().checked_sub(n)?);
    Some(())
}

fn const_value(
    expr: &Expr,
    known: &BTreeMap<String, Lit>,
    aliases: &BTreeMap<String, String>,
    work: &std::cell::Cell<usize>,
) -> Option<Value> {
    use super::value::{BinOp, Flow, binop, negate};
    spend(work, 1)?;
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
        // `const(0xEC)` of MicroPython gives its argument.
        Expr::Call(c)
            if let ([number], []) = (&*c.arguments.args, &*c.arguments.keywords)
                && gives_its_argument(&c.func, aliases) =>
        {
            return const_value(number, known, aliases, work);
        }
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
                let v = const_value(arg, known, aliases, work)?;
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
                    match const_value(a, known, aliases, work)? {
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
            let items = super::value::iterate(&const_value(&g.iter, known, aliases, work)?).ok()?;
            let mut out = Vec::new();
            let mut scope = known.clone();
            for item in items {
                scope.insert(var.id.to_string(), Lit::from_value(&item)?);
                let mut keep = true;
                for cond in &g.ifs {
                    keep &= const_value(cond, &scope, aliases, work)?.truthy();
                }
                if keep {
                    out.push(const_value(&lc.elt, &scope, aliases, work)?);
                }
            }
            return (out.len() <= super::value::MAX_ITEMS).then(|| Value::list(out));
        }
        Expr::Subscript(s) => {
            let obj = const_value(&s.value, known, aliases, work)?;
            if let Expr::Slice(sl) = s.slice.as_ref() {
                let b = |e: &Option<Box<Expr>>| match e {
                    Some(e) => const_value(e, known, aliases, work),
                    None => Some(Value::None),
                };
                super::value::slice(&obj, &b(&sl.lower)?, &b(&sl.upper)?, &b(&sl.step)?)
            } else {
                super::value::index(&obj, &const_value(&s.slice, known, aliases, work)?)
            }
        }
        Expr::Name(n) => {
            let l = known.get(n.id.as_str())?;
            spend(work, l.weight())?;
            return Some(l.value());
        }
        Expr::List(l) => {
            let items = l
                .elts
                .iter()
                .map(|e| const_value(e, known, aliases, work))
                .collect::<Option<Vec<_>>>()?;
            return (items.len() <= super::value::MAX_ITEMS).then(|| Value::list(items));
        }
        Expr::Set(l) => {
            let items = l
                .elts
                .iter()
                .map(|e| const_value(e, known, aliases, work))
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
                .map(|e| const_value(e, known, aliases, work))
                .collect::<Option<Vec<_>>>()?;
            return (items.len() <= super::value::MAX_ITEMS).then(|| Value::tuple(items));
        }
        Expr::Dict(d) => {
            let out = Value::dict(Vec::new());
            let Value::Dict(cell) = &out else { return None };
            for item in &d.items {
                let k = const_value(item.key.as_ref()?, known, aliases, work)?;
                let v = const_value(&item.value, known, aliases, work)?;
                if !matches!(super::value::dict_set(cell, k, v), Flow::Value(_)) {
                    return None;
                }
            }
            return Some(out);
        }
        Expr::UnaryOp(u) => {
            let v = const_value(&u.operand, known, aliases, work)?;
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
                let v = const_value(e, known, aliases, work)?;
                let decided = v.truthy() != and;
                last = Some(v);
                if decided {
                    break;
                }
            }
            Flow::Value(last?)
        }
        Expr::If(i) => {
            let test = const_value(&i.test, known, aliases, work)?;
            let branch = if test.truthy() { &i.body } else { &i.orelse };
            return const_value(branch, known, aliases, work);
        }
        Expr::Compare(c) if c.ops.len() == 1 => {
            use super::value::{CmpOp, compare};
            let l = const_value(&c.operands[0], known, aliases, work)?;
            let r = const_value(&c.operands[1], known, aliases, work)?;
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
                &const_value(&b.left, known, aliases, work)?,
                &const_value(&b.right, known, aliases, work)?,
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
                &const_value(&b.left, known, aliases, work)?,
                &const_value(&b.right, known, aliases, work)?,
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
                flag: m.flag,
                custom: m.custom,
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

/// Top-level statements of module `m` that set attributes on a class it
/// defines before (`Shape.area = compute_area`, `setattr(Shape, "area",
/// compute_area)`, `Shape.kinds.append("a")`, a loop of only such
/// statements): by class, their byte ranges in order.
fn class_updates(m: &ParsedModule) -> BTreeMap<String, Vec<[u32; 2]>> {
    fn class_of(stmt: &Stmt) -> Option<&str> {
        // The class of `Shape.area`, `Shape.kinds["a"]`.
        fn target(t: &Expr) -> Option<&str> {
            match t {
                Expr::Subscript(s) => target(&s.value),
                Expr::Attribute(t) => match t.value.as_ref() {
                    Expr::Name(n) => Some(n.id.as_str()),
                    _ => None,
                },
                _ => None,
            }
        }
        match stmt {
            Stmt::Assign(a) => {
                let mut of = a.targets.iter().map(target);
                let first = of.next()??;
                of.all(|n| n == Some(first)).then_some(first)
            }
            Stmt::AugAssign(a) => target(&a.target),
            Stmt::Expr(e) => match e.value.as_ref() {
                // `Shape.kinds.append("a")`.
                Expr::Call(c)
                    if matches!(c.func.as_ref(), Expr::Attribute(f)
                        if matches!(f.value.as_ref(), Expr::Attribute(_) | Expr::Subscript(_))) =>
                {
                    match c.func.as_ref() {
                        Expr::Attribute(f) => target(&f.value),
                        _ => None,
                    }
                }
                Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(f) if f.id.as_str() == "setattr") => {
                    match &*c.arguments.args {
                        [Expr::Name(n), _, _] => Some(n.id.as_str()),
                        _ => None,
                    }
                }
                _ => None,
            },
            Stmt::For(f) if f.orelse.is_empty() && !f.is_async => {
                let mut of = f.body.iter().map(class_of);
                let first = of.next()??;
                of.all(|n| n == Some(first)).then_some(first)
            }
            _ => None,
        }
    }
    let mut classes = std::collections::BTreeSet::new();
    let mut out: BTreeMap<String, Vec<[u32; 2]>> = BTreeMap::new();
    for stmt in super::effective_body(&m.ast.body) {
        if let Stmt::ClassDef(c) = stmt {
            classes.insert(c.name.as_str());
        } else if let Some(name) = class_of(stmt)
            && classes.contains(name)
        {
            let r = ruff_text_size::Ranged::range(stmt);
            out.entry(name.to_owned())
                .or_default()
                .push([u32::from(r.start()), u32::from(r.end())]);
        }
    }
    out
}

/// The statement at `range` that changes attributes of a function or method
/// `owner` of the module itself: `f.x = value`, `f.x += 1`, `f.x.append(1)`
/// at the top level, or `f.x = value` in the class body `owner` names where
/// the value reads no name of that body.
pub fn states_attribute<'m>(m: &'m ParsedModule, owner: &str, range: [u32; 2]) -> Option<&'m Stmt> {
    use ruff_text_size::Ranged;
    let at = |s: &Stmt| [s.range().start().to_u32(), s.range().end().to_u32()] == range;
    let attribute = |e: &Expr| match e {
        Expr::Attribute(_) => true,
        Expr::Subscript(s) => s.value.is_attribute_expr(),
        _ => false,
    };
    let mut body = super::effective_body(&m.ast.body);
    if let Some(s) = body.iter().copied().find(|s| at(s)) {
        let states = match s {
            Stmt::Assign(a) => a.targets.iter().all(attribute),
            Stmt::AugAssign(a) => attribute(&a.target),
            Stmt::Expr(e) => matches!(&*e.value, Expr::Call(c)
                if matches!(&*c.func, Expr::Attribute(a) if a.value.is_attribute_expr())),
            _ => false,
        };
        return states.then_some(s);
    }
    let (path, _) = owner.rsplit_once('.')?;
    let mut bound = Vec::new();
    for part in path.split('.') {
        let class = body.iter().copied().find_map(|s| match s {
            Stmt::ClassDef(c) if c.name.as_str() == part => Some(c),
            _ => None,
        })?;
        bound = class.body.iter().flat_map(names_bound_by).collect();
        body = class.body.iter().collect();
    }
    let s = body.into_iter().find(|s| at(s))?;
    let Stmt::Assign(a) = s else { return None };
    struct Reads<'b>(&'b [String], bool);
    impl ruff_python_ast::visitor::Visitor<'_> for Reads<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            self.1 |= matches!(e, Expr::Name(n) if self.0.iter().any(|b| *b == n.id.as_str()));
            ruff_python_ast::visitor::walk_expr(self, e);
        }
    }
    let mut reads = Reads(&bound, false);
    ruff_python_ast::visitor::Visitor::visit_expr(&mut reads, &a.value);
    (!reads.1 && a.targets.iter().all(Expr::is_attribute_expr)).then_some(s)
}

/// Whether the top-level statement of module `m` at `range` is that of its
/// class `class`, or one of its `class_updates`.
fn of_class(m: &ParsedModule, class: &str, range: [u32; 2]) -> bool {
    let is_class = |s: &Stmt| {
        let r = ruff_text_size::Ranged::range(s);
        [r.start().to_u32(), r.end().to_u32()] == range
            && matches!(s, Stmt::ClassDef(c) if c.name.as_str() == class)
    };
    class_updates(m)
        .get(class)
        .is_some_and(|u| u.contains(&range))
        || super::effective_body(&m.ast.body).into_iter().any(is_class)
}

/// The range of what a top-level assignment of module `m` binds `name` to.
fn bound_to(m: &ParsedModule, name: &str) -> Option<[u32; 2]> {
    super::effective_body(&m.ast.body)
        .into_iter()
        .find_map(|s| {
            let value = match s {
                Stmt::Assign(a) => match a.targets.as_slice() {
                    [Expr::Name(n)] if n.id.as_str() == name => &a.value,
                    _ => return None,
                },
                Stmt::AnnAssign(a) => match a.target.as_ref() {
                    Expr::Name(n) if n.id.as_str() == name => a.value.as_ref()?,
                    _ => return None,
                },
                _ => return None,
            };
            let r = ruff_text_size::Ranged::range(value.as_ref());
            Some([r.start().to_u32(), r.end().to_u32()])
        })
}

/// What all modules change at import time (see `changed_names`), with
/// names re-exported by a module (`from .config import settings` in a
/// package) followed to where they are bound.
/// Modules of tests, examples and stand-alone scripts are not imported by
/// the code they exercise: what they change in other modules at import time
/// is left out.
fn changed_everywhere(
    modules: &BTreeMap<String, ParsedModule>,
    aliases: &BTreeMap<&String, BTreeMap<String, String>>,
    names: &std::collections::BTreeSet<String>,
) -> (Changed, Contributors, Places) {
    let mut out: Changed = BTreeMap::new();
    let mut places: Places = BTreeMap::new();
    let mut contributors: Contributors = BTreeMap::new();
    for (name, m) in modules {
        let apart = not_imported_by_product(name);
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
        for (mut full, method, place) in changed_names(name, m, &aliases[name], &stars, names) {
            for _ in 0..8 {
                if apart && module_of(&full, names).as_ref() != Some(name) {
                    break;
                }
                contributors
                    .entry(full.clone())
                    .or_default()
                    .insert(name.clone());
                match place {
                    Place::At(at) => {
                        let at = Some((name.clone(), at));
                        places.entry(full.clone()).or_default().insert(at);
                    }
                    Place::Indirect => {
                        places.entry(full.clone()).or_default().insert(None);
                    }
                    Place::Bound => {}
                }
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
    (out, contributors, places)
}

/// The module, among `modules`, of the symbol `full`.
fn module_of(full: &str, modules: &std::collections::BTreeSet<String>) -> Option<String> {
    let mut at = full;
    while let Some((parent, _)) = at.rsplit_once('.') {
        if modules.contains(parent) {
            return Some(parent.to_owned());
        }
        at = parent;
    }
    None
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
) -> Vec<(String, Option<String>, Place)> {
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
    let mut at: Vec<Place> = Vec::new();
    for stmt in super::effective_body(&m.ast.body) {
        let r = ruff_text_size::Ranged::range(stmt);
        let range = [u32::from(r.start()), u32::from(r.end())];
        at.resize(stores.changed.len(), Place::Indirect);
        if updates.contains(&range) {
            visit_update(&mut stores, stmt);
            updated.extend(updated_name(stmt).map(str::to_owned));
        } else {
            stores.visit_stmt(stmt);
        }
        at.resize(stores.changed.len(), Place::At(range));
    }
    let mut touches = std::mem::take(&mut stores.changed);
    touches.extend(stores.globals.iter().map(|g| Touch::name(g)));
    at.resize(touches.len(), Place::Bound);
    // What a function called then changes is found by `effects`.
    for f in &stores.import_calls {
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
    at.resize(touches.len(), Place::Indirect);
    for (t, at) in touches.into_iter().zip(at) {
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
                    out.push((format!("{base}.{n}"), direct(t.parts.len() - i - 1), at));
                } else if let Some(n) = &t.stored {
                    out.push((format!("{base}.{n}"), None, at));
                }
            }
            alias => {
                let m = direct(t.parts.len() - 1);
                if let Some(target) = alias {
                    out.push((target.clone(), m.clone(), at));
                }
                out.push((format!("{name}.{head}"), m.clone(), at));
                if alias.is_none() {
                    for s in stars {
                        out.push((format!("{s}.{head}"), m.clone(), at));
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
        Expr::BoolOp(b) => b.values.iter().all(again),
        Expr::If(i) => again(&i.body) && again(&i.orelse),
        Expr::UnaryOp(u) => u.op == UnaryOp::Not || again(&u.operand),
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
                    let text = |f: &str| {
                        f.strip_prefix("os.path.").is_some_and(|n| {
                            !matches!(n, "split" | "splitext" | "splitdrive" | "splitroot")
                        })
                    };
                    let default = || c.arguments.args.iter().skip(1).all(again);
                    text(&f)
                        || matches!(f.as_str(), "os.environ.get" | "os.getenv") && default()
                        || matches!(
                            f.as_str(),
                            "re.compile"
                                | "os.getcwd"
                                | "pathlib.Path.home"
                                | "pathlib.Path.cwd"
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
            !is_ours(modules, target)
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

/// What annotations that name a type variable (`T = TypeVar("T", ...)`)
/// mean: its bound, one of the types it lists, or anything.
fn type_variable(value: &Expr, text_of: impl Fn(&Expr) -> String) -> Option<String> {
    let Expr::Call(c) = value else { return None };
    if dotted(&c.func)?.last() != Some(&"TypeVar") {
        return None;
    }
    let bound = c.arguments.keywords.iter();
    let mut bound = bound.filter(|k| k.arg.as_ref().is_some_and(|a| a.id.as_str() == "bound"));
    Some(match (bound.next(), c.arguments.args.get(1..)) {
        (Some(k), _) => text_of(&k.value),
        (None, Some(of)) if !of.is_empty() => {
            let of: Vec<String> = of.iter().map(text_of).collect();
            format!("Union[{}]", of.join(", "))
        }
        _ => "Any".to_owned(),
    })
}

/// The names a class defined inside functions may read from them.
#[derive(Clone, Default)]
struct LocalScope {
    names: std::collections::BTreeSet<String>,
    /// Classes defined once in a function, by name, with their symbols.
    classes: BTreeMap<String, String>,
    /// For a class in a branch of its module: what the branch imports and
    /// the classes it defines, by name.
    imports: BTreeMap<String, String>,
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

/// The statement (its module and range) that makes each change of
/// [`Changed`] at the top level of a module; `None` for a change its
/// functions and methods may make.
type Places = BTreeMap<String, std::collections::BTreeSet<Option<(String, [u32; 2])>>>;

/// Where [`changed_names`] found a change.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// The top-level statement that makes it.
    At([u32; 2]),
    /// A function that assigns the name (`global`): it binds the name.
    Bound,
    /// Some method that may run.
    Indirect,
}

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
            || p.starts_with("example_")
            || ["_test", "_tests", "_example", "_examples"]
                .iter()
                .any(|end| p.ends_with(end))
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

/// The names a module assigns once, with their expressions.
fn bound_once<'a>(m: &'a ParsedModule, stores: &Stores) -> BTreeMap<&'a str, &'a Expr> {
    super::effective_body(&m.ast.body)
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
        .collect()
}

/// The names a module assigns once, to a value that nothing changes in
/// place (see [`immutable_value`]).
fn immutable_names<'a>(m: &'a ParsedModule, aliases: &BTreeMap<String, String>) -> Vec<&'a str> {
    use ruff_python_ast::visitor::Visitor;
    let mut stores = Stores::default();
    for stmt in super::effective_body(&m.ast.body) {
        stores.visit_stmt(stmt);
    }
    let bound = bound_once(m, &stores);
    let lasting = |(n, value): (&&'a str, &&Expr)| {
        (!stores.globals.contains(*n) && immutable_value(value, aliases, &bound, 0)).then_some(*n)
    };
    bound.iter().filter_map(lasting).collect()
}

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
    objects_kept: &BTreeMap<String, Rc<effects::objects::Kept>>,
    replayed: &dyn Fn(&str) -> bool,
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
    let bound = bound_once(m, &stores);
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
                let mut stored: Vec<String> = stored
                    .iter()
                    .map(|m| m[STORED.len_utf8()..].to_owned())
                    .collect();
                let mut changed =
                    !calls.is_empty() && !harmless_calls(value, &calls, aliases, &bound);
                // Methods of the analyzed code that change nothing of the
                // object, or only some attributes.
                let full = format!("{module}.{name}");
                if changed && let Some(kept) = objects_kept.get(&full) {
                    let by_calls: Option<std::collections::BTreeSet<String>> = calls
                        .iter()
                        .map(|m| kept.get(m)?.clone())
                        .try_fold(std::collections::BTreeSet::new(), |mut all, m| {
                            all.extend(m?);
                            Some(all)
                        });
                    if let Some(by_calls) = by_calls
                        && (by_calls.is_empty() || !replayed(&full))
                    {
                        changed = false;
                        stored.extend(by_calls);
                    }
                }
                (changed, stored)
            }
        };
        if !is_changed && !stored.is_empty() {
            stored_attrs.insert(name.to_owned(), stored);
        }
        let expr_ok = !is_changed;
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

/// Whether the class decorator `name`, a function of a module or a method of
/// a class there, gives back the class it stands on as it was (see
/// `eval::class_keepers`).
fn gives_class_back(modules: &BTreeMap<String, ParsedModule>, name: &str, called: bool) -> bool {
    let Some((owner, func)) = name.rsplit_once('.') else {
        return false;
    };
    let defined = |body: &[Stmt], method: bool| {
        super::effective_body(body).into_iter().any(|s| {
            matches!(s, Stmt::FunctionDef(f) if f.name.as_str() == func
                && super::eval::class_keepers::gives_class_back(f, method, called))
        })
    };
    if let Some(m) = modules.get(owner) {
        return defined(&m.ast.body, false);
    }
    let Some((module, class)) = owner.rsplit_once('.') else {
        return false;
    };
    modules.get(module).is_some_and(|m| {
        super::effective_body(&m.ast.body).into_iter().any(|s| {
            matches!(s, Stmt::ClassDef(c) if c.name.as_str() == class && defined(&c.body, true))
        })
    })
}

/// The function the class decorator `name` runs, whether it is a method, and
/// its text:
/// `pkg.register`, `pkg.Registry.register`, or `pkg.MODELS.register` of an
/// object `MODELS = Registry("models")`.
fn decorator_def<'m>(
    modules: &'m BTreeMap<String, ParsedModule>,
    aliases: &BTreeMap<String, BTreeMap<String, String>>,
    name: &str,
) -> Option<(&'m ast::StmtFunctionDef, bool, &'m str)> {
    // The statement that binds a name of a module, in which one.
    let bound = |full: &str| -> Option<(&'m Stmt, String)> {
        let mut full = full.to_owned();
        for _ in 0..8 {
            let (module, short) = full.rsplit_once('.')?;
            let body = &modules.get(module)?.ast.body;
            let mut binds = super::effective_body(body).into_iter().filter(|s| match s {
                Stmt::FunctionDef(f) => f.name.as_str() == short,
                Stmt::ClassDef(c) => c.name.as_str() == short,
                Stmt::Assign(a) => {
                    (a.targets.iter()).any(|t| matches!(t, Expr::Name(n) if n.id.as_str() == short))
                }
                Stmt::AnnAssign(a) => {
                    matches!(&*a.target, Expr::Name(n) if n.id.as_str() == short)
                }
                _ => false,
            });
            if let Some(s) = binds.next() {
                return binds.next().is_none().then(|| (s, module.to_owned()));
            }
            full = aliases.get(module)?.get(short)?.clone();
        }
        None
    };
    let method = |(s, module): (&'m Stmt, String), func: &str| {
        let Stmt::ClassDef(c) = s else { return None };
        super::effective_body(&c.body)
            .into_iter()
            .find_map(|s| match s {
                Stmt::FunctionDef(f) if f.name.as_str() == func => {
                    Some((f, true, &modules.get(&module)?.text[f.range]))
                }
                _ => None,
            })
    };
    if let Some((Stmt::FunctionDef(f), module)) = bound(name) {
        return Some((f, false, &modules.get(&module)?.text[f.range]));
    }
    let (owner, func) = name.rsplit_once('.')?;
    let (s, module) = bound(owner)?;
    let value = match s {
        Stmt::Assign(a) => &a.value,
        Stmt::AnnAssign(a) => a.value.as_ref()?,
        s => return method((s, module), func),
    };
    let Expr::Call(c) = &**value else { return None };
    let parts = dotted(&c.func)?;
    let first = match aliases.get(&module).and_then(|a| a.get(parts[0])) {
        Some(path) => path.clone(),
        None => format!("{module}.{}", parts[0]),
    };
    let class = std::iter::once(first.as_str())
        .chain(parts[1..].iter().copied())
        .collect::<Vec<_>>()
        .join(".");
    method(bound(&class)?, func)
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
    if class == "micropython.const" {
        return None;
    }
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

/// Whether `func` is `micropython.const`.
fn gives_its_argument(func: &Expr, aliases: &BTreeMap<String, String>) -> bool {
    dotted(func).is_some_and(|parts| {
        parts.last() == Some(&"const")
            && aliases.get(parts[0]).is_some_and(|base| {
                let rest = parts[1..].iter().copied();
                std::iter::once(base.as_str())
                    .chain(rest)
                    .eq(["micropython", "const"])
                    || parts.len() == 1 && base == "micropython.const"
            })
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

pub(crate) fn is_package(m: &ParsedModule) -> bool {
    m.path.ends_with("__init__.py")
}

/// Absolute module of `from <level dots><module> import ...` in `current`.
pub(crate) fn absolute(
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

/// The statements of `stmts` and of the blocks of their `if` and `try`
/// statements, in order.
fn in_blocks<'a>(stmts: Vec<&'a Stmt>, out: &mut Vec<&'a Stmt>) {
    for s in stmts {
        match s {
            Stmt::If(i) => {
                in_blocks(i.body.iter().collect(), out);
                for c in &i.elif_else_clauses {
                    in_blocks(c.body.iter().collect(), out);
                }
            }
            Stmt::Try(t) => {
                for b in [&t.body, &t.orelse, &t.finalbody] {
                    in_blocks(b.iter().collect(), out);
                }
                for h in &t.handlers {
                    let ast::ExceptHandler::ExceptHandler(h) = h;
                    in_blocks(h.body.iter().collect(), out);
                }
            }
            _ => out.push(s),
        }
    }
}

/// The class `class` in `stmts` or in the blocks of their `if` and `try`
/// statements, with what the blocks around it bind before it. `module`: its
/// name, and whether it is a package.
fn class_in_blocks<'a>(
    stmts: Vec<&'a Stmt>,
    class: &str,
    module: (&str, bool),
    mut around: LocalScope,
) -> Option<(&'a ast::StmtClassDef, LocalScope)> {
    for s in stmts {
        let blocks: Vec<&[Stmt]> = match s {
            Stmt::ClassDef(c) if c.name.id.as_str() == class => return Some((c, around)),
            Stmt::ClassDef(c) => {
                let symbol = format!("{}.{}", module.0, c.name.id);
                around.imports.insert(c.name.id.to_string(), symbol);
                continue;
            }
            Stmt::If(i) => std::iter::once(&i.body[..])
                .chain(i.elif_else_clauses.iter().map(|c| &c.body[..]))
                .collect(),
            Stmt::Try(t) => [&t.body[..], &t.orelse, &t.finalbody]
                .into_iter()
                .chain(t.handlers.iter().map(|h| {
                    let ast::ExceptHandler::ExceptHandler(h) = h;
                    &h.body[..]
                }))
                .collect(),
            _ => {
                around.imports.extend(import_aliases(module.0, module.1, s));
                continue;
            }
        };
        for b in blocks {
            let found = class_in_blocks(b.iter().collect(), class, module, around.clone());
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

/// The classes the module `name` defines inside an `if` or a `try`, with a
/// name no other class of the module has: by symbol, with what another
/// branch gives the name (see `EnumIndex::in_branches`).
fn branch_defined(
    name: &str,
    m: &ParsedModule,
    aliases: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let body = super::effective_body(&m.ast.body);
    let blocks = |s: &&Stmt| matches!(s, Stmt::If(_) | Stmt::Try(_));
    if !body.iter().any(blocks) {
        return Vec::new();
    }
    let mut all = Vec::new();
    in_blocks(body.iter().copied().filter(blocks).collect(), &mut all);
    let mut classes: BTreeMap<&str, usize> = BTreeMap::new();
    for s in all.iter().chain(body.iter().filter(|s| !blocks(s))) {
        if let Stmt::ClassDef(c) = s {
            *classes.entry(c.name.id.as_str()).or_default() += 1;
        }
    }
    let imported: BTreeMap<String, String> = (all.iter())
        .flat_map(|s| import_aliases(name, is_package(m), s))
        .collect();
    let mut found = Vec::new();
    for s in &all {
        let Stmt::ClassDef(c) = s else { continue };
        let class = c.name.id.as_str();
        if classes[class] != 1 || aliases.contains_key(class) {
            continue;
        }
        let assigned = all.iter().find_map(|s| match s {
            Stmt::Assign(a) if a.targets.iter().any(|t| names_bound_by_target(t, class)) => {
                Some(a.value.as_ref())
            }
            _ => None,
        });
        let other = match (imported.get(class), assigned) {
            (Some(full), _) => full.clone(),
            (None, Some(value)) => match dotted(value) {
                Some(parts) if parts == ["object"] => String::new(),
                Some(parts) => {
                    let first = (aliases.get(parts[0])).or_else(|| imported.get(parts[0]));
                    std::iter::once(first.map_or(parts[0], String::as_str))
                        .chain(parts[1..].iter().copied())
                        .collect::<Vec<_>>()
                        .join(".")
                }
                None => format!("{name}.{class} of another branch"),
            },
            (None, None) => String::new(),
        };
        found.push((format!("{name}.{class}"), other));
    }
    found
}

/// Whether an assignment to `target` binds `name`.
fn names_bound_by_target(target: &Expr, name: &str) -> bool {
    match target {
        Expr::Name(n) => n.id.as_str() == name,
        Expr::Tuple(t) => t.elts.iter().any(|e| names_bound_by_target(e, name)),
        Expr::List(t) => t.elts.iter().any(|e| names_bound_by_target(e, name)),
        _ => false,
    }
}

/// The names a module-level `try` imports that nothing outside it binds
/// (`aliases`), with their origins outside the analyzed code.
fn names_tried(
    m: &ParsedModule,
    aliases: &BTreeMap<String, String>,
    modules: &std::collections::BTreeSet<String>,
) -> BTreeMap<String, String> {
    let outside = |full: &str| {
        let root = full.split('.').next().unwrap_or(full);
        !super::stdlib_names::STDLIB_MODULES.contains(&root)
            && !modules
                .iter()
                .any(|m| m.split('.').next().unwrap_or(m) == root)
    };
    let mut out = BTreeMap::new();
    for stmt in &m.ast.body {
        let Stmt::Try(t) = stmt else { continue };
        for (name, _) in t.body.iter().flat_map(|s| import_aliases("", false, s)) {
            if !aliases.contains_key(&name)
                && let Some(full) = super::eval::imported_in_try(&m.ast.body, &name)
                && outside(&full)
            {
                out.insert(name, full);
            }
        }
    }
    out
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

/// `field(default=<literal>)` or `field(default_factory=list)` (also
/// `dict`, `tuple`, `str`, `int`, `float`, `bool` or a lambda returning a
/// literal): a fresh literal value per instance. Options that change the
/// generated `__init__` (`init`, `kw_only`) stay opaque.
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

/// Whether an annotation is `name` or `name[...]`, also read from a module
/// (`dataclasses.InitVar[int]`) or written as a text, as `dataclasses` looks
/// for it.
fn annotated_as(ann: &str, name: &str) -> bool {
    let ann = ann.trim_matches(['"', '\'', ' ']);
    let end = ann
        .find(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
        .unwrap_or(ann.len());
    ann[..end].rsplit('.').next() == Some(name)
}

/// Adds a field to those of the bases: one of the same name keeps its
/// place, but for `attrs`, which puts it where the class has it.
fn put_field(fields: &mut Vec<FieldDef>, f: FieldDef, attrs: bool) {
    match fields.iter().position(|x| x.name == f.name) {
        Some(i) if !attrs => fields[i] = f,
        held => {
            if let Some(i) = held {
                fields.remove(i);
            }
            fields.push(f);
        }
    }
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

pub(crate) fn literal(expr: &Expr) -> Option<Lit> {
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

/// Whether the package `name` has modules in it.
fn has_inside(modules: &std::collections::BTreeSet<String>, name: &str) -> bool {
    let inside = format!("{name}.");
    (modules.range(inside.clone()..).next()).is_some_and(|m| m.starts_with(&inside))
}

/// What `EnumIndex::submodules` holds.
fn outside_submodules(
    modules: &BTreeMap<String, ParsedModule>,
    known: &BTreeSet<String>,
) -> BTreeSet<String> {
    use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
    struct Imported<'a> {
        known: &'a BTreeSet<String>,
        found: BTreeSet<String>,
    }
    impl<'a> StatementVisitor<'a> for Imported<'_> {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            let Stmt::Import(i) = s else {
                return walk_stmt(self, s);
            };
            for name in i.names.iter().map(|a| a.name.id.as_str()) {
                let ends = name.match_indices('.').map(|(i, _)| i).chain([name.len()]);
                let mut inside = false;
                for part in ends.map(|end| &name[..end]) {
                    let known = self.known.contains(part) || has_inside(self.known, part);
                    if !known {
                        if inside {
                            self.found.insert(part.to_owned());
                        }
                        break;
                    }
                    inside = true;
                }
            }
        }
    }
    let mut all = Imported {
        known,
        found: BTreeSet::new(),
    };
    for m in modules.values().filter(|m| m.text.contains("import ")) {
        all.visit_body(&m.ast.body);
    }
    all.found
}

/// What `EnumIndex::star_sources` holds; `stars`: the modules with an
/// `import *`, and what they import it from.
fn star_sources(
    modules: &BTreeMap<String, ParsedModule>,
    stars: &[(String, String)],
    ours: &std::collections::BTreeSet<String>,
) -> HashMap<String, (String, std::collections::BTreeSet<String>)> {
    let mut out = HashMap::default();
    for (name, _) in stars {
        if out.contains_key(name) {
            continue;
        }
        let mut outside: Vec<&str> = Vec::new();
        let mut through = vec![name];
        let mut at = 0;
        while let Some(m) = through.get(at).copied() {
            at += 1;
            for (_, base) in stars.iter().filter(|(n, _)| n == m) {
                if modules.contains_key(base) {
                    if !through.contains(&base) {
                        through.push(base);
                    }
                } else if !is_ours(ours, base) && !outside.contains(&base.as_str()) {
                    outside.push(base);
                }
            }
        }
        if outside.is_empty() {
            continue;
        }
        let bound = (through.iter().filter_map(|m| modules.get(*m)))
            .flat_map(|m| m.ast.body.iter().flat_map(names_bound_in))
            .filter(|n| n != ANY_NAME)
            .collect();
        out.insert(name.clone(), (outside.join("|"), bound));
    }
    out
}

/// Whether `full` is a module, a package with modules in it, or a name in a
/// module.
fn is_ours(modules: &std::collections::BTreeSet<String>, full: &str) -> bool {
    let ends = full.match_indices('.').map(|(at, _)| at);
    ends.chain([full.len()])
        .any(|end| modules.contains(&full[..end]))
        || has_inside(modules, full)
}

impl EnumIndex {
    /// The digest of the code that gives the module-level name or class
    /// attribute `full` its value at import.
    pub fn import_digest(&self, full: &str) -> Option<&String> {
        self.module_changed_digest
            .get(full)
            .or_else(|| self.module_digest.get(full))
            .or_else(|| self.module_bound.get(full))
            .or_else(|| self.class_changed.get(full).map(|c| &c.digest))
            .or_else(|| self.class_digest.get(full.rsplit_once('.')?.0))
    }

    /// Find Enum classes in all modules of a snapshot.
    pub fn build(modules: &BTreeMap<String, ParsedModule>) -> EnumIndex {
        Self::build_on(modules, true)
    }

    /// The index of the library (see `library`), whose classes have no
    /// bases elsewhere.
    pub(super) fn build_library(modules: &BTreeMap<String, ParsedModule>) -> EnumIndex {
        Self::build_on(modules, false)
    }

    fn build_on(modules: &BTreeMap<String, ParsedModule>, library: bool) -> EnumIndex {
        let mut index = EnumIndex {
            modules: modules.keys().cloned().collect(),
            ..EnumIndex::default()
        };
        let all_aliases: BTreeMap<&String, BTreeMap<String, String>> = modules
            .iter()
            .map(|(name, m)| (name, module_aliases(name, m)))
            .collect();
        for (name, m) in modules {
            let names = names_tried(m, &all_aliases[name], &index.modules);
            if !names.is_empty() {
                index.tried.insert(name.clone(), names);
            }
            let classes = branch_defined(name, m, &all_aliases[name]);
            index.in_branches.extend(classes);
        }
        let (mut changed, mut contributors, mut touched) =
            changed_everywhere(modules, &all_aliases, &index.modules);
        for (name, m) in modules {
            let covered = name.rsplit_once('.').is_some_and(|(package, sub)| {
                all_aliases
                    .get(&package.to_owned())
                    .and_then(|a| a.get(sub))
                    .is_some_and(|target| target != name)
            });
            if covered {
                let bound = super::effective_body(&m.ast.body)
                    .into_iter()
                    .flat_map(names_bound_by);
                index
                    .behind_name
                    .extend(bound.map(|n| format!("{name}.{n}")));
            }
        }
        let mut effects = effects::effects(modules, &all_aliases, &index.modules);
        // Neither a method nor code that is given such a value changes it.
        for (name, m) in modules {
            for k in immutable_names(m, &all_aliases[name]) {
                let full = format!("{name}.{k}");
                let calls = |methods: &Option<std::collections::BTreeSet<String>>| {
                    let mut methods = methods.iter().flatten();
                    methods.all(|m| !m.starts_with(STORED))
                };
                let only_read = !effects.direct.contains_key(&full)
                    && !effects.rebound.contains(&full)
                    && changed.get(&full).is_none_or(|m| m.is_some() && calls(m))
                    && (effects.names.get(&full))
                        .is_none_or(|c| c.methods.is_some() && calls(&c.methods));
                if only_read {
                    changed.remove(&full);
                    contributors.remove(&full);
                    touched.remove(&full);
                    effects.names.remove(&full);
                    effects.given_out.remove(&full);
                }
            }
        }
        let analyzed = index.modules.clone();
        let mut reach = reach::Reach::new(modules, &all_aliases, &analyzed);
        // Changed names whose changing statements are all known; `placed`:
        // but for what code outside the analyzed one does with them.
        let mut covered: std::collections::BTreeSet<String> = Default::default();
        let mut placed: std::collections::BTreeSet<String> = Default::default();
        for full in changed.keys().chain(effects.names.keys()) {
            let by = [effects.names.get(full), effects.direct.get(full)];
            let places: Vec<&(String, [u32; 2])> =
                by.iter().flatten().flat_map(|c| &c.places).collect();
            // What the methods of an object may change, `effects` follows.
            let touched: Vec<_> = touched.get(full).into_iter().flatten().collect();
            let known = |m: &String| places.iter().any(|(p, _)| p == m);
            let followed = touched.iter().all(|t| t.is_some())
                || contributors.get(full).into_iter().flatten().all(known);
            let all = reach.changed(full, places.iter().copied())
                && reach.changed(full, touched.into_iter().flatten());
            if all && followed {
                placed.insert(full.clone());
                if !effects.given_out.contains_key(full) {
                    covered.insert(full.clone());
                }
            }
        }
        for (full, change) in &effects.class_attrs {
            if reach.changed(full, &change.places) {
                covered.insert(full.clone());
            }
        }
        let known_places = |full: &String| {
            let by = [&effects.names, &effects.direct, &effects.class_attrs];
            let by = by
                .iter()
                .filter_map(|c| c.get(full))
                .flat_map(|c| &c.places);
            let of_objects = touched.get(full).into_iter().flatten().flatten();
            let given = effects.given_out.get(full).into_iter().flatten();
            let all: BTreeSet<&ImportPlace> = by.chain(of_objects).chain(given).collect();
            let changed = changed.contains_key(full) || effects.names.contains_key(full);
            (placed.contains(full) || covered.contains(full) || !changed)
                .then(|| all.into_iter().cloned().collect())
        };
        index.changed_at = Some(
            changed
                .keys()
                .chain(effects.names.keys())
                .chain(effects.direct.keys())
                .chain(effects.class_attrs.keys())
                .chain(&effects.rebound)
                .chain(effects.given_out.keys())
                .map(|full| (full.clone(), known_places(full)))
                .collect(),
        );
        let run = effects.names.iter().chain(&effects.class_attrs);
        let run = run.flat_map(|(full, c)| c.places.iter().map(move |at| (full, at)));
        let of_objects = touched.iter().flat_map(|(full, places)| {
            let places = places.iter().flatten();
            places.map(move |at| (full, at))
        });
        let given = effects.given_out.iter();
        let given = given.flat_map(|(full, places)| places.iter().map(move |at| (full, at)));
        for (full, (module, at)) in run.chain(of_objects).chain(given) {
            let of_module = index.changed_by.entry(module.clone()).or_default();
            of_module.push((*at, full.clone()));
        }
        let mut replays: BTreeMap<String, std::collections::BTreeSet<[u32; 2]>> = BTreeMap::new();
        // The names only their own module changes, with the statements.
        let mut own: BTreeMap<String, std::collections::BTreeSet<[u32; 2]>> = BTreeMap::new();
        for (full, change) in effects.names.iter().chain(&effects.direct) {
            let module = full.rsplit_once('.').map_or("", |(m, _)| m);
            let all = [effects.names.get(full), effects.direct.get(full)];
            if !effects.given_out.contains_key(full)
                && all.iter().flatten().all(|c| c.only_in(module))
            {
                own.entry(full.clone())
                    .or_default()
                    .extend(change.statements.iter().copied());
            }
        }
        for (full, change) in effects.names {
            match changed.entry(full.clone()) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert(change.methods);
                }
                std::collections::btree_map::Entry::Occupied(mut e) => {
                    match (e.get_mut(), change.methods) {
                        (Some(had), Some(more)) => had.extend(more),
                        (had, _) => *had = None,
                    }
                }
            }
            let by = contributors.entry(full).or_default();
            by.extend(change.importers);
            by.extend(change.code);
        }
        let functions = effects.functions;
        index.open_functions = effects.open_functions;
        index.loose_attributes = effects.loose;
        index.marks = effects.marks;
        for (full, change) in effects.class_attrs {
            let module = (1..full.split('.').count())
                .rev()
                .map(|n| full.split('.').take(n).collect::<Vec<_>>().join("."))
                .find(|m| modules.contains_key(m))
                .unwrap_or_default();
            let class = full.rsplit_once('.').map_or("", |(c, _)| c);
            let by = if functions.contains(class) {
                let stated = change.only_in(&module)
                    && modules.get(&module).is_some_and(|m| {
                        let owner = &class[module.len() + 1..];
                        let stated = |at: &[u32; 2]| states_attribute(m, owner, *at).is_some();
                        change.statements.iter().all(stated)
                    });
                if stated {
                    ChangedBy::Stated
                } else {
                    ChangedBy::Elsewhere
                }
            } else if !change.only_in(&module) {
                ChangedBy::Elsewhere
            } else if modules.get(&module).is_some_and(|m| {
                change
                    .statements
                    .iter()
                    .all(|at| of_class(m, &class[module.len() + 1..], *at))
            }) {
                ChangedBy::Class
            } else {
                replays
                    .entry(module.clone())
                    .or_default()
                    .extend(change.statements.iter().copied());
                ChangedBy::Module
            };
            let exact = covered
                .contains(&full)
                .then(|| reach.digest(&full, &module))
                .flatten();
            let mut sources = change.importers;
            sources.extend(change.code);
            sources.insert(module);
            let digest = exact.unwrap_or_else(|| {
                text_digest(
                    sources
                        .iter()
                        .flat_map(|m| [m.as_str(), modules.get(m).map_or("", |m| m.text.as_str())]),
                )
            });
            let last = full.rsplit('.').next().unwrap_or(&full).to_owned();
            index.class_changed_names.insert(last);
            // Those of a class are for one that turns out to be an enum.
            let statements = match by {
                ChangedBy::Stated | ChangedBy::Class => change.statements.into_iter().collect(),
                _ => Vec::new(),
            };
            index.class_changed.insert(
                full,
                ClassChange {
                    digest,
                    by,
                    statements,
                },
            );
        }
        for (name, m) in modules {
            let aliases = all_aliases[name].clone();
            let mut constants = module_constants(m, &aliases);
            // A container the import changes is none.
            constants.retain(|k, v| {
                !matches!(v, Lit::List(_) | Lit::Dict(_) | Lit::Set(_, false))
                    || match changed.get(&format!("{name}.{k}")) {
                        None => true,
                        Some(None) => false,
                        Some(Some(ms)) => ms.iter().all(|m| READING_METHODS.contains(&m.as_str())),
                    }
            });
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
                } else if let Some(text) = type_variable(value, |e| text_of(name, e)) {
                    index
                        .annotation_aliases
                        .insert(format!("{name}.{target}"), text);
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
            let (objects, mut initials, exprs, mut skipped, stored) = module_state(
                name,
                m,
                &aliases,
                &constants,
                &changed,
                &effects.objects,
                &|full| own.contains_key(full),
            );
            // Names a function run by the import assigns.
            initials.retain(|k, _| {
                let first = !effects.rebound.contains(&format!("{name}.{k}"));
                if !first {
                    skipped.insert(k.clone(), String::new());
                }
                first
            });
            let digest_of = |full: &str, class: &str| {
                // The module of the object's class, when it is analyzed.
                let class_module = (1..class.split('.').count())
                    .rev()
                    .map(|n| class.split('.').take(n).collect::<Vec<_>>().join("."))
                    .find(|m| modules.contains_key(m));
                let mut sources: std::collections::BTreeSet<&String> =
                    contributors.get(full).into_iter().flatten().collect();
                sources.insert(name);
                if let Some(c) = &class_module
                    && let Some((key, _)) = modules.get_key_value(c)
                {
                    sources.insert(key);
                }
                let exact = covered
                    .contains(full)
                    .then(|| reach.digest(full, name))
                    .flatten();
                exact.unwrap_or_else(|| {
                    text_digest(
                        sources
                            .iter()
                            .flat_map(|m| [m.as_str(), modules[*m].text.as_str()]),
                    )
                })
            };
            for (k, class) in skipped {
                let full = format!("{name}.{k}");
                if let Some(at) = own.remove(&full)
                    && let Some(range) = bound_to(m, &k)
                {
                    replays.entry(name.clone()).or_default().extend(at);
                    index.module_replayed.insert(full.clone(), range);
                }
                let digest = digest_of(&full, &class);
                index.module_changed_digest.insert(full.clone(), digest);
                index.module_changed.insert(full);
            }
            for (k, attrs) in stored {
                let full = format!("{name}.{k}");
                // Some by the calls of its methods.
                if effects.objects.contains_key(&full) {
                    let class = objects.get(&k).map_or("", |o| o.class.as_str());
                    let digest = digest_of(&full, class);
                    index.module_changed_digest.insert(full.clone(), digest);
                }
                index.module_stored.insert(full, attrs);
            }
            for (k, ranges) in import_updates(m, &aliases, &index.modules) {
                index.module_updates.insert(format!("{name}.{k}"), ranges);
            }
            for (k, ranges) in class_updates(m) {
                index.class_updates.insert(format!("{name}.{k}"), ranges);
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
        // `OTHER = LIMITS`: a second name of one list.
        for (name, m) in modules {
            for stmt in super::effective_body(&m.ast.body) {
                if let Stmt::Assign(a) = stmt
                    && let [Expr::Name(n)] = a.targets.as_slice()
                    && let full = format!("{name}.{}", n.id)
                    && index.constants.get(&full).is_some_and(Lit::mutable)
                    && let Some(parts) = dotted(&a.value)
                    && let Some(of) = Some(format!("{name}.{}", parts.join(".")))
                        .filter(|f| index.constants.contains_key(f))
                        .or_else(|| index.resolve(name, &parts))
                    && index.constants.contains_key(&of)
                    && of != full
                {
                    index.constant_links.insert(full, of);
                }
            }
        }
        for (name, at) in replays {
            let at = index.replay_together(&name, &modules[&name], at, &reach);
            index.module_replays.insert(name.clone(), at);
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
            if !is_ours(&index.modules, base) {
                index
                    .star_outside
                    .entry(name.clone())
                    .or_default()
                    .push(base.clone());
            }
        }
        index.star_sources = star_sources(modules, &stars, &index.modules);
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
            index.module_objects.contains_key(full)
                || index.module_exprs.contains_key(full)
                || index.module_replayed.contains_key(full)
        };
        let bound = reach.bound(&|full| known(full) && !computed(full));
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
                for (symbol, c, around) in classes_of(name, &m.ast.body) {
                    let outer = |e: &Expr| {
                        let names = expr_names(e);
                        around
                            .as_ref()
                            .is_some_and(|l| names.iter().any(|n| l.names.contains(n)))
                    };
                    if !c.bases().iter().any(outer)
                        && !index.classes.contains_key(&symbol)
                        && let Some((kind, mixin)) = index.enum_kind(name, c)
                    {
                        let mut def = index.enum_def(name, &m.ast.body, kind, c);
                        def.mixin = mixin;
                        index.classes.insert(symbol, def);
                    }
                }
            }
            if index.classes.len() == before {
                break;
            }
        }
        if !index.classes.is_empty() {
            index.enum_bodies(modules);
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
        // `Gate.I = Gate(0)` after an enum: its statement alone is run.
        for (full, change) in &mut index.class_changed {
            let Some((class, _)) = full.rsplit_once('.') else {
                continue;
            };
            let module = match index.classes.get(class) {
                Some(d) if change.by == ChangedBy::Class => &d.module,
                _ => continue,
            };
            let stated = modules.get(module).is_some_and(|m| {
                let owner = &class[module.len() + 1..];
                let mut all = change.statements.iter();
                all.all(|at| states_attribute(m, owner, *at).is_some())
            });
            change.by = match stated {
                true => ChangedBy::Stated,
                false => ChangedBy::Elsewhere,
            };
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
            index.note_class_makers(name, m);
        }
        index.note_pydantic(modules);
        for (name, m) in modules {
            for (symbol, c, around) in classes_of(name, &m.ast.body) {
                // The last one of a name at the top of the module, as
                // before; the names of classes in classes are unique.
                if !index.classes.contains_key(&symbol) {
                    let mut def = index.record(name, &m.ast.body, c, around.as_ref());
                    if index.pydantic.is_some() && !def.bases.is_empty() {
                        let body = super::class_statements(c, &m.ast.body);
                        def.model = index.model_body(name, &symbol, c, &body, &def);
                    }
                    index.records.insert(symbol, def);
                }
            }
            for stmt in super::effective_body(&m.ast.body) {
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
        if !index.classes.is_empty() {
            index.enum_mixins();
        }
        // Classes defined inside functions, among the others until their
        // bases are known.
        let locals = index.local_classes(modules);
        let local_names: Vec<String> = locals.iter().map(|(s, _)| s.clone()).collect();
        index.records.extend(locals);
        // Those defined in one branch, too.
        let in_branches = index.branch_classes(modules);
        let branch_names: Vec<String> = in_branches.iter().map(|(s, _)| s.clone()).collect();
        index.records.extend(in_branches);
        // A class decorator of the analyzed code that gives the class back
        // and only reads, stores or registers it leaves the class as written
        // (`@unicode_compatible` returning `cls` under Python 3).
        // `@Shape.register`: the class registers with an abstract class,
        // which gives it back.
        let mut registered: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (symbol, rec) in &index.records {
            for (name, called) in &rec.class_decorators {
                if !called
                    && let Some(to) = name.strip_suffix(".register")
                    && let Some(to) = index.registers(to)
                {
                    registered.entry(to).or_default().push(symbol.clone());
                }
            }
        }
        let mut decorators: HashMap<(String, bool), bool> = HashMap::default();
        for (symbol, rec) in &mut index.records {
            let with = |name: &str| {
                name.strip_suffix(".register").is_some_and(|to| {
                    let to = super::library::base(to).unwrap_or_else(|| to.to_owned());
                    registered.get(&to).is_some_and(|c| c.contains(symbol))
                })
            };
            rec.class_decorators
                .retain(|(name, called)| *called || !with(name));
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
            let done = effects.decorated.get(symbol);
            let changed = |c: &str| {
                index
                    .class_changed
                    .range(format!("{c}.")..)
                    .next()
                    .is_some_and(|(k, _)| k.starts_with(&format!("{c}.")))
            };
            if let Some(effects::Decorated::Outside(names)) = done {
                rec.opaque = None;
                rec.class_decorators.clear();
                rec.bases.extend(names.iter().cloned());
                rec.multiple_bases = rec.bases.len() > 1;
            } else if (rest.is_empty() || done == Some(&effects::Decorated::Kept))
                && !changed(symbol)
            {
                rec.opaque = None;
                rec.class_decorators.clear();
            } else if rest.iter().all(|(name, _)| !name.starts_with('?'))
                && rest.iter().any(|(name, _)| own(name))
                && (!makes_init || rest.iter().all(|(name, _)| own(name)))
            {
                rec.opaque = None;
                rec.runs_decorators = true;
                rec.kept_by_decorators = done == Some(&effects::Decorated::Kept)
                    || rest.iter().all(|(name, called)| {
                        let found = decorators.entry((name.clone(), *called));
                        *found.or_insert_with(|| gives_class_back(modules, name, *called))
                    });
                let mut set = SetByDecorators::default();
                let known = rest.iter().all(|(name, called)| {
                    let Some((def, method, text)) = decorator_def(modules, &index.aliases, name)
                    else {
                        return false;
                    };
                    let names = super::eval::class_keepers::sets_on_class(def, method, *called);
                    set.digest = text_digest([set.digest.as_str(), text]);
                    names.map(|n| set.names.extend(n)).is_some()
                });
                rec.set_by_decorators = known.then_some(set);
            } else if rest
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
        index.find_models();
        // Inherit fields, methods and opacity from record bases (nearest first).
        let symbols: Vec<String> = index.records.keys().cloned().collect();
        let mut direct: HashMap<String, Vec<String>> = index
            .records
            .iter()
            .map(|(k, r)| (k.clone(), r.bases.clone()))
            .collect();
        if library {
            let mut todo: Vec<String> = direct.values().flatten().cloned().collect();
            while let Some(b) = todo.pop() {
                if !direct.contains_key(&b)
                    && let Some(r) = super::library::record(&b)
                {
                    todo.extend(r.bases.iter().cloned());
                    direct.insert(b, r.bases.clone());
                }
            }
        }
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
            // A hook of the analyzed code alone is run with them.
            index.records.get_mut(s).expect("record").opaque =
                (outside == taken).then(|| METACLASS.to_owned());
        }
        // A metaclass of the analyzed code that only says what calling the
        // class does (`__call__` of a singleton), adds methods of the class
        // or does something to it once it is made (`registry[name] = cls`):
        // the run follows it.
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
        for (s, m) in &followed {
            // One made from `ABCMeta` keeps abstract classes from being
            // instantiated, too.
            let (mut todo, mut seen) = (vec![m.clone()], BTreeSet::new());
            while let Some(b) = todo.pop() {
                if seen.insert(b.clone()) {
                    todo.extend(direct.get(&b).into_iter().flatten().cloned());
                }
            }
            let remade = seen
                .iter()
                .any(|m| index.records.get(m).is_some_and(|r| r.names_used));
            let rec = index.records.get_mut(s).expect("record");
            rec.remade = remade;
            rec.abc |= seen.contains("abc.ABCMeta");
            if rec.opaque.as_deref() == Some(METACLASS) {
                rec.opaque = None;
            }
        }
        for (s, r) in &mut index.records {
            if r.opaque.as_deref() == Some(METACLASS)
                && let Some(m) = r.metaclass.take()
            {
                r.opaque = None;
                direct.entry(s.clone()).or_default().push(made_by(&m));
                r.called_by = Some(m);
                r.direct = None;
            }
            if r.opaque.is_some() {
                r.metaclass = None;
            }
        }
        let own_metaclass: HashMap<String, String> = followed.into_iter().collect();
        let mut written: HashMap<String, Vec<String>> = HashMap::default();
        written.insert("typing.Protocol".into(), vec!["typing.Generic".into()]);
        for (s, r) in &index.records {
            let Some(w) = &r.direct else { continue };
            written.insert(s.clone(), w.clone());
            let mut parents: Vec<&str> = r.exception_base.as_deref().into_iter().collect();
            while let Some(e) = parents.pop() {
                let up = super::eval::exception_parents(e);
                parents.extend(up);
                written.insert(e.to_owned(), up.iter().map(|p| (*p).to_owned()).collect());
            }
        }
        // The classes a generated constructor is made for.
        let generated: std::collections::BTreeSet<String> = (index.records.iter())
            .filter(|(_, r)| r.kind != RecordKind::Plain && !r.own_init())
            .map(|(s, _)| s.clone())
            .collect();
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
                    .map(|r| {
                        (
                            r.kind,
                            r.frozen,
                            r.eq,
                            r.order,
                            (r.attrs, r.on_set, r.hashed),
                        )
                    })
            });
            // Its fields, too: not those of another base after it.
            let line = (index.records[s].kind == RecordKind::Plain)
                .then(|| {
                    let made = |b: &&String| {
                        (index.records.get(*b)).is_some_and(|r| r.kind != RecordKind::Plain)
                    };
                    c3_mro(chain.iter().find(made)?, &written, 0)
                })
                .flatten();
            for b in chain.iter().rev() {
                if let Some(r) = index.records.get(b) {
                    let other = line.as_ref().is_some_and(|line| !line.contains(b));
                    for f in r.taken().iter().filter(|_| !other) {
                        put_field(&mut fields, f.clone(), r.attrs);
                    }
                    if opaque.is_none() {
                        opaque = r.opaque.clone();
                    }
                }
            }
            let by_remade = (chain.iter())
                .find(|b| own_metaclass.contains_key(*b))
                .is_some_and(|b| index.records[b].remade);
            let called_by =
                (chain.iter()).find_map(|b| index.records.get(b).and_then(|r| r.called_by.clone()));
            let rec = index.records.get_mut(s).expect("record");
            let own = match rec.given.is_empty() {
                true => std::mem::take(&mut rec.fields),
                false => std::mem::take(&mut rec.given),
            };
            for f in own {
                put_field(&mut fields, f, rec.attrs);
            }
            if fields.iter().any(|f| f.init_only) {
                rec.given = fields.clone();
                fields.retain(|f| !f.init_only);
            }
            rec.fields = fields;
            if rec.metaclass.is_none() {
                rec.metaclass = chain.iter().find_map(|b| own_metaclass.get(b).cloned());
                rec.remade = rec.metaclass.is_some() && by_remade;
            }
            if rec.metaclass.is_none() && rec.called_by.is_none() {
                rec.called_by = called_by;
            }
            let end = |c: &String| LINE_ENDS.contains(&c.as_str());
            if let Some(line) = c3_mro(s, &written, 0)
                && line[1..] != chain[..]
                && line.iter().all(|c| written.contains_key(c) || end(c))
            {
                rec.line = line[1..].to_vec();
            }
            rec.bases = chain;
            rec.mro = mro;
            rec.opaque = opaque;
            if rec.exception_base.is_none() {
                rec.exception_base = inherited_exception;
            }
            if rec.kind == RecordKind::Plain
                && let Some((kind, frozen, eq, order, (attrs, on_set, hashed))) = inherited
            {
                if rec.methods.contains_key("__init__") && kind != RecordKind::Dataclass {
                    rec.opaque = Some("a custom __init__ in a NamedTuple subclass".into());
                }
                rec.kind = kind;
                rec.frozen = frozen;
                rec.eq = eq;
                rec.order = order;
                // A plain subclass of a slotted attrs class has a `__dict__`.
                rec.attrs = attrs;
                rec.on_set = on_set;
                rec.hashed = hashed;
            }
            let hooks = |r: &RecordDef| {
                OBJECT_HOOKS
                    .iter()
                    .find(|h| r.methods.contains_key(**h))
                    .copied()
            };
            if index.records[s].kind == RecordKind::Dataclass && !generated.contains(s) {
                let mut line = std::iter::once(s).chain(&index.records[s].bases);
                let nearest = line.find(|b| {
                    generated.contains(*b) || index.records.get(*b).is_some_and(writes_init)
                });
                index.records.get_mut(s).expect("record").init_written =
                    nearest.is_some_and(|b| !generated.contains(b));
            }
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
        index.inherit_models();
        index.model_words = index.words_for_models();
        index.made_by_code = symbols
            .iter()
            .filter(|s| {
                let changed = |c: &String| {
                    index.class_updates.contains_key(c)
                        || index.records.get(c).is_some_and(|r| r.runs_decorators)
                };
                changed(s)
                    || index.records[*s].bases.iter().any(changed)
                    || index.subclass_hook(s).is_some()
                    || !index.metaclass_hooks(s).is_empty()
            })
            .cloned()
            .collect();
        index.class_digest = index
            .records
            .iter()
            .filter(|(_, r)| {
                let computed = |n: &String| !r.class_attrs.contains_key(n);
                !r.class_exprs.is_empty() || r.body_names.iter().any(computed)
            })
            .filter_map(|(c, r)| Some((c.clone(), reach.digest(c, &r.module)?)))
            .collect();
        index.hides_text = index.records.values().any(|r| r.no_repr);
        for (name, m) in modules {
            if !m.text.contains(".register(") {
                continue;
            }
            for s in super::effective_body(&m.ast.body) {
                let Stmt::Expr(e) = s else { continue };
                let Expr::Call(c) = e.value.as_ref() else {
                    continue;
                };
                let full = |e: &Expr| {
                    let parts = dotted(e)?;
                    let plain = || {
                        let builtin = super::eval::is_builtin_class(parts[0]);
                        (parts.len() == 1 && builtin).then(|| parts[0].to_owned())
                    };
                    index.resolve(name, &parts).or_else(plain)
                };
                let Expr::Attribute(a) = c.func.as_ref() else {
                    continue;
                };
                if a.attr.as_str() == "register"
                    && let Some(to) = full(&a.value).and_then(|to| index.registers(&to))
                {
                    match &*c.arguments.args {
                        [of] if let Some(of) = full(of) => {
                            registered.entry(to).or_default().push(of);
                        }
                        _ => index.abc_registered = true,
                    }
                }
            }
        }
        index.registered = registered;
        for (name, m) in modules {
            let compiled = name.ends_with("_pb2") && m.text.contains("DESCRIPTOR");
            if compiled || index.filled_from_outside(name, m) {
                let mut stores = Stores::default();
                for stmt in super::effective_body(&m.ast.body) {
                    ruff_python_ast::visitor::Visitor::visit_stmt(&mut stores, stmt);
                }
                let bound = stores.counts.into_keys().collect();
                index.generated.insert(name.clone(), bound);
            }
        }
        index.submodules = outside_submodules(modules, &index.modules);
        index.flag_dicts.clear();
        index.class_makers.clear();
        for s in local_names {
            if let Some(r) = index.records.remove(&s) {
                index.local_records.insert(s, r);
            }
        }
        for s in branch_names {
            if let Some(r) = index.records.remove(&s) {
                index.branch_records.insert(s, r);
            }
        }
        index
    }

    /// The classes of `in_branches`, with what they are.
    fn branch_classes(&self, modules: &BTreeMap<String, ParsedModule>) -> Vec<(String, RecordDef)> {
        let mut found = Vec::new();
        for symbol in self.in_branches.keys() {
            let Some((name, class)) = symbol.rsplit_once('.') else {
                continue;
            };
            let Some(m) = modules.get(name) else {
                continue;
            };
            let body = super::effective_body(&m.ast.body);
            let blocks = |s: &&Stmt| matches!(s, Stmt::If(_) | Stmt::Try(_));
            let def = (body.into_iter().filter(blocks)).find_map(|s| {
                class_in_blocks(vec![s], class, (name, is_package(m)), LocalScope::default())
            });
            if let Some((c, around)) = def
                && !self.classes.contains_key(symbol)
                && self.enum_kind(name, c).is_none()
            {
                let def = self.record(name, &m.ast.body, c, Some(&around));
                found.push((symbol.clone(), def));
            }
        }
        found
    }

    /// What the base class `full` of a class is when its module defines it
    /// in one branch only: what another branch gives the name, which the
    /// program is written for.
    fn of_other_branch(&self, full: String) -> String {
        match self.in_branches.get(&full) {
            Some(other) if !other.is_empty() => other.clone(),
            _ => full,
        }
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
                        let scope = super::privates::symbol_in(&scope, &f.name);
                        let mut own = around.as_deref().cloned().unwrap_or_default();
                        let bound = super::flow::local_names(f);
                        own.classes.retain(|n, _| !bound.contains(n.as_str()));
                        own.names.extend(bound.into_iter().map(String::from));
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
                        let symbol = super::privates::symbol_in(&scope, &c.name);
                        if let Some(l) = &around
                            && l.classes.get(c.name.id.as_str()) == Some(&symbol)
                            && let Some(def) = self.local_record(name, &m.ast.body, c, l)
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
        top: &[Stmt],
        c: &ast::StmtClassDef,
        around: &LocalScope,
    ) -> Option<RecordDef> {
        if self.enum_kind(module, c).is_some() {
            return None;
        }
        let mut def = self.record(module, top, c, Some(around));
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
        self.resolve(module, &dotted(without_items(factory))?)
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
                init_only: false,
                hooks: None,
            })
            .collect();
        Some(RecordDef {
            kind: RecordKind::NamedTuple,
            module: module.to_owned(),
            at: 0,
            fields,
            given: Vec::new(),
            frozen: false,
            hashed: false,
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
            all_bases: false,
            direct: None,
            line: Vec::new(),
            method_aliases: BTreeMap::new(),
            property_setters: BTreeMap::new(),
            property_deleters: BTreeMap::new(),
            repeated: BTreeMap::new(),
            exception_base: None,
            class_decorators: Vec::new(),
            runs_decorators: false,
            kept_by_decorators: false,
            set_by_decorators: None,
            abc: false,
            of_type: false,
            names_used: false,
            remade: false,
            abstract_made: None,
            metaclass: None,
            called_by: None,
            init_written: false,
            abstract_methods: Default::default(),
            outside_properties: Default::default(),
            body_names: Default::default(),
            nested: Default::default(),
            abstract_inherited: Default::default(),
            on_set: false,
            attrs: false,
            validated: false,
            slots: false,
            no_repr: false,
            annotations: BTreeMap::new(),
            model: None,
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
        let shared = matches!(value, Expr::List(_) | Expr::Dict(_) | Expr::Set(_));
        if !shared
            && let Some(v) = self.class_const(module, &def.class_attrs, value)
            && !(v.mutable() && dotted(value).is_some())
        {
            def.class_attrs.insert(name.to_owned(), v);
        } else {
            let r = ruff_text_size::Ranged::range(value);
            candidates.push((name.to_owned(), [r.start().into(), r.end().into()], value));
        }
    }

    /// Finds `immutable = attr.s(frozen=True)` and `frozen =
    /// functools.partial(dataclass, frozen=True)` at the top of the module.
    fn note_class_makers(&mut self, module: &str, m: &ParsedModule) {
        let mut bound: HashMap<&str, u32> = HashMap::default();
        let mut found = Vec::new();
        for s in super::effective_body(&m.ast.body) {
            let Stmt::Assign(a) = s else { continue };
            let [Expr::Name(target)] = a.targets.as_slice() else {
                continue;
            };
            *bound.entry(target.id.as_str()).or_default() += 1;
            let Expr::Call(call) = a.value.as_ref() else {
                continue;
            };
            let named = |e: &Expr| dotted(e).and_then(|p| self.resolve(module, &p));
            let maker = match (named(&call.func), &*call.arguments.args) {
                (maker, []) => maker,
                (Some(f), [maker]) if f == "functools.partial" => named(maker),
                _ => None,
            };
            let Some(maker) = maker.filter(|m| {
                attrs_style(m).is_some()
                    || matches!(
                        m.as_str(),
                        "dataclasses.dataclass" | "pydantic.dataclasses.dataclass"
                    )
            }) else {
                continue;
            };
            let options = (call.arguments.keywords.iter()).map(|k| match (&k.arg, &k.value) {
                (Some(a), Expr::BooleanLiteral(b)) => (a.id.to_string(), Some(b.value)),
                (Some(a), _) => (a.id.to_string(), None),
                (None, _) => ("**".to_owned(), None),
            });
            found.push((target.id.as_str(), maker, options.collect()));
        }
        for (name, maker, options) in found {
            if bound[name] == 1 {
                let full = format!("{module}.{name}");
                self.class_makers.insert(full, (maker, options));
            }
        }
    }

    /// What the evaluator knows about a class definition.
    /// `top`: the statements of the module; `around`: the names of the
    /// functions or of the class the class is defined in.
    fn record(
        &self,
        module: &str,
        top: &[Stmt],
        c: &ast::StmtClassDef,
        around: Option<&LocalScope>,
    ) -> RecordDef {
        let resolve = |parts: &[&str]| match around {
            Some(l) if l.names.contains(parts[0]) => match parts {
                [name] => l.classes.get(*name).cloned(),
                _ => None,
            },
            Some(l) if let Some(full) = l.imports.get(parts[0]) => {
                let rest = parts[1..].iter().copied();
                let full: Vec<&str> = std::iter::once(full.as_str()).chain(rest).collect();
                Some(self.resolve_dotted(full.join(".")))
            }
            _ => self.resolve(module, parts),
        };
        let mut def = RecordDef {
            kind: RecordKind::Plain,
            module: module.to_owned(),
            at: c.range.start().to_u32(),
            fields: Vec::new(),
            given: Vec::new(),
            frozen: false,
            hashed: false,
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
            all_bases: false,
            direct: None,
            line: Vec::new(),
            method_aliases: BTreeMap::new(),
            property_setters: BTreeMap::new(),
            property_deleters: BTreeMap::new(),
            repeated: BTreeMap::new(),
            exception_base: None,
            class_decorators: Vec::new(),
            runs_decorators: false,
            kept_by_decorators: false,
            set_by_decorators: None,
            abc: false,
            of_type: false,
            names_used: false,
            remade: false,
            abstract_made: None,
            metaclass: None,
            called_by: None,
            init_written: false,
            abstract_methods: Default::default(),
            outside_properties: Default::default(),
            body_names: Default::default(),
            nested: Default::default(),
            abstract_inherited: Default::default(),
            on_set: false,
            attrs: false,
            validated: false,
            slots: false,
            no_repr: false,
            annotations: BTreeMap::new(),
            model: None,
        };
        // `auto_attribs` of an attrs class: `None` guesses from the body.
        let mut attrs_auto: Option<bool> = None;
        // `@define` leaves an `__init__` the class writes as it is.
        let mut keeps_init = false;
        // `@dataclass(kw_only=True)`, and the fields after `_: KW_ONLY`.
        let mut kw_only = false;
        for d in &c.decorator_list {
            let (func, kwargs) = match &d.expression {
                Expr::Call(call) => (call.func.as_ref(), Some(&call.arguments.keywords)),
                other => (other, None),
            };
            let mut resolved = dotted(func).and_then(|p| resolve(&p));
            // `@immutable`, with `immutable = attr.s(frozen=True)`.
            let mut preset = Vec::new();
            if !self.class_makers.is_empty() {
                let here = match func {
                    Expr::Name(n) if !around.is_some_and(|l| l.names.contains(n.id.as_str())) => {
                        Some(format!("{module}.{}", n.id))
                    }
                    _ => None,
                };
                let held = (here.iter().chain(&resolved)).find_map(|p| self.class_makers.get(p));
                if let Some((maker, options)) = held {
                    preset.clone_from(options);
                    resolved = Some(maker.clone());
                }
            }
            if let Some(maker @ ("dataclasses.dataclass" | "pydantic.dataclasses.dataclass")) =
                resolved.as_deref()
            {
                def.kind = RecordKind::Dataclass;
                def.validated = maker.starts_with("pydantic");
                let mut flags: Vec<(&str, bool)> = Vec::new();
                for (name, value) in &preset {
                    match value {
                        Some(v) => flags.push((name, *v)),
                        None if name == "slots" => {}
                        None => {
                            def.opaque = Some("dataclass options other than literal flags".into());
                        }
                    }
                }
                for k in kwargs.into_iter().flatten() {
                    match (&k.arg, &k.value) {
                        (Some(a), Expr::BooleanLiteral(b)) => flags.push((a.id.as_str(), b.value)),
                        // `slots=sys.version_info >= (3, 10)`: only what
                        // the class can hold depends on it.
                        (Some(a), _) if a.id.as_str() == "slots" => {}
                        // `config=ConfigDict(...)`: how values are checked.
                        (Some(a), _) if def.validated && a.id.as_str() == "config" => {}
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
                        ("unsafe_hash", v) => def.hashed = v,
                        ("init" | "match_args", false) => {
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
                def.on_set = style == AttrsStyle::Define;
                attrs_auto = (classic).then_some(false);
                keeps_init = !classic;
                let mut order_given = false;
                let preset = preset.iter().map(|(name, v)| v.map(|v| (name.as_str(), v)));
                let written = kwargs
                    .into_iter()
                    .flatten()
                    .map(|k| match (&k.arg, &k.value) {
                        (Some(a), Expr::BooleanLiteral(b)) => Some((a.id.as_str(), b.value)),
                        _ => None,
                    });
                for flag in preset.chain(written) {
                    let Some(flag) = flag else {
                        def.opaque = Some("attrs options other than literal flags".into());
                        continue;
                    };
                    match flag {
                        ("frozen", v) => {
                            def.frozen = v;
                            def.on_set &= !v;
                        }
                        ("order", v) => {
                            def.order = v;
                            order_given = true;
                        }
                        ("eq", v) => def.eq = v,
                        ("auto_attribs", v) => attrs_auto = Some(v),
                        ("slots", v) => def.slots = v,
                        ("kw_only", v) => kw_only = v,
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
        let mut written = Some(Vec::new());
        for (i, base) in c.bases().iter().enumerate() {
            // `Generic[T]` adds no behavior, and `Base[int]` is `Base`.
            let subscripted = matches!(base, Expr::Subscript(_));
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
                written = None;
                continue;
            };
            let full = resolve(&parts);
            let end = LINE_ENDS.iter().find(|e| Some(**e) == full.as_deref());
            // `Generic[T]` before another `Base[T]` is dropped by `typing`.
            let generic = |b: &Expr| {
                matches!(b, Expr::Subscript(s) if dotted(&s.value)
                    .and_then(|p| resolve(&p))
                    .is_none_or(|r| !r.starts_with("collections.abc.")))
            };
            let protocol = |b: &Expr| {
                dotted(b).and_then(|p| resolve(&p)).as_deref() == Some("typing.Protocol")
            };
            let dropped = end.is_some_and(|e| *e == "typing.Generic")
                && subscripted
                && (c.bases()[i + 1..].iter().any(generic) || c.bases().iter().any(protocol));
            if let Some(end) = end.filter(|_| !dropped)
                && let Some(w) = &mut written
            {
                w.push((*end).to_owned());
            }
            if matches!(*parts.last().unwrap_or(&""), "Generic" | "Protocol") {
                if end.is_none() {
                    written = None;
                }
                continue;
            }
            let had = def.bases.len();
            let exception = def.exception_base.clone();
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
            let full = resolve(&parts).map(|full| self.of_other_branch(full));
            match full.as_deref() {
                Some("typing.NamedTuple") => def.kind = RecordKind::NamedTuple,
                Some("abc.ABC") => def.abc = true,
                Some("typing.Generic" | "typing.Protocol") => {}
                // The builtin containers under their `typing` names.
                Some("typing.FrozenSet" | "typing.Tuple" | "typing.Type") => {
                    def.opaque = Some(format!("base class {}", parts.join(".")))
                }
                _ if parts == ["object"] => {}
                None if parts == ["type"] => {
                    def.of_type = true;
                    def.opaque = Some("base class type".into());
                }
                // `try: from yaml import CSafeLoader as Loader`, another
                // import in the handler: the first, as where code reads it.
                None if let Some(full) = self
                    .tried
                    .get(module)
                    .and_then(|names| names.get(parts[0]))
                    .filter(|_| around.is_none_or(|l| !l.names.contains(parts[0]))) =>
                {
                    let full = [&[full.as_str()], &parts[1..]].concat().join(".");
                    def.bases.push(full);
                }
                None if parts.len() == 1
                    && let Some(own) = super::library::base(parts[0]) =>
                {
                    def.bases.push(own);
                }
                None if around.is_some_and(|l| l.names.contains(parts[0])) => {
                    def.opaque =
                        Some("a base class that is a variable of the function around it".into());
                }
                None if parts.len() == 1
                    && let name = crate::languages::python::eval::exception_name(parts[0])
                    && crate::languages::python::eval::is_builtin_exception(name) =>
                {
                    def.exception_base = Some(name.to_owned());
                }
                None if parts.len() == 1
                    && let own = format!("{module}.{}", parts[0])
                    && self.in_branches.contains_key(&own) =>
                {
                    def.bases.push(self.of_other_branch(own));
                }
                // `from mongoengine import *`, then `class User(Document)`.
                None if !super::eval::PY_BUILTIN_NAMES.contains(&parts[0])
                    && let Some((outside, bound)) = self.star_sources.get(module)
                    && !bound.contains(parts[0]) =>
                {
                    def.bases.push(format!("{outside}.{}", parts.join(".")));
                }
                Some(other) if !self.classes.contains_key(other) => def
                    .bases
                    .push(super::library::base(other).unwrap_or_else(|| other.to_owned())),
                _ => def.opaque = Some(format!("base class {}", parts.join("."))),
            }
            match (def.bases.get(had), &mut written) {
                (Some(b), Some(w)) => w.push(b.clone()),
                (None, Some(w)) if def.exception_base != exception => {
                    w.extend(def.exception_base.clone());
                }
                (None, _) if end.is_none() && parts != ["object"] => written = None,
                _ => {}
            }
        }
        def.direct = written;
        def.multiple_bases = def.bases.len() > 1;
        let written = c.bases().iter();
        def.all_bases = def.bases.len() + usize::from(def.exception_base.is_some())
            == written
                .filter(|b| dotted(b).is_none_or(|p| p != ["object"]))
                .count();
        // `metaclass=ABCMeta` only forbids instantiating abstract classes.
        for k in c.arguments.iter().flat_map(|a| a.keywords.iter()) {
            let abc = k.arg.as_ref().is_some_and(|a| a.id.as_str() == "metaclass")
                && dotted(&k.value)
                    .and_then(|p| resolve(&p))
                    .is_some_and(|m| m == "abc.ABCMeta");
            if abc {
                def.abc = true;
            } else if k.arg.as_ref().is_none_or(|a| a.id.as_str() == "metaclass") {
                def.metaclass = k.arg.as_ref().map(|_| {
                    let known = dotted(&k.value).and_then(|p| resolve(&p));
                    known.unwrap_or_else(|| text_of(module, &k.value).replace('.', "_"))
                });
                def.opaque.get_or_insert_with(|| METACLASS.into());
            } else if def.opaque.is_none() {
                def.opaque = Some(CLASS_KEYWORDS.into());
            }
        }
        let body = super::class_statements(c, top);
        let attrs_auto = def.attrs.then(|| {
            let has_ann = body.iter().any(|s| {
                matches!(s, Stmt::AnnAssign(a) if matches!(a.target.as_ref(), Expr::Name(_))
                    && !text_of(module, a.annotation.as_ref()).contains("ClassVar"))
            });
            let unannotated_ib = body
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
        // A name the class makes its own is as written in them.
        let own_class = super::privates::written(&c.name);
        let symbol_of = |name: &str, n: u32| {
            let name = super::privates::own_name(own_class, name);
            match n {
                1 => name.to_owned(),
                n => format!("{name}#{n}"),
            }
        };
        // Properties made by a call (`x = property(get_x)`).
        let mut called: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let mut expr_candidates: Vec<(String, [u32; 2], &Expr)> = Vec::new();
        // The methods decorated with fields of an attrs class: the field,
        // whether it is a validator, and the symbol.
        let mut field_methods: Vec<(String, bool, String)> = Vec::new();
        // `@overload` signatures have no symbol of their own.
        let mut numbers: HashMap<u32, u32> = HashMap::default();
        let mut defs = Vec::new();
        super::defs_in_order(&c.body, top, &mut defs);
        for f in defs {
            let n = def_count.entry(f.name.id.to_string()).or_insert(0);
            *n += 1;
            numbers.insert(f.range.start().to_u32(), *n);
        }
        for stmt in body.iter().copied() {
            match stmt {
                Stmt::FunctionDef(f) => {
                    let name = f.name.id.to_string();
                    let n = numbers.get(&f.range.start().to_u32()).copied().unwrap_or(0);
                    if def.methods.get(&name).is_some_and(|k| k == "property")
                        || called.contains(name.as_str())
                    {
                        let marked = |mark: &str| {
                            (f.decorator_list.iter())
                                .any(|d| dotted(&d.expression).is_some_and(|p| p == [&*name, mark]))
                        };
                        if marked("setter") {
                            let symbol = symbol_of(&name, n);
                            def.property_setters.insert(name.clone(), symbol);
                        }
                        if marked("deleter") {
                            let symbol = symbol_of(&name, n);
                            def.property_deleters.insert(name.clone(), symbol);
                        }
                    }
                    if behavior_dunder(&name) {
                        def.opaque = Some(format!("a custom {name}"));
                    }
                    def.names_used |= name == "__new__" && !keeps_names(f);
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
                        ))
                    {
                        match keeps_init && name == "__init__" {
                            true => def.init_written = true,
                            false => def.opaque = Some(format!("{name} in an attrs class")),
                        }
                    }
                    // `@x.validator` and `@x.default` leave the method as
                    // it is.
                    let mark = |d: &ast::Decorator| match dotted(&d.expression).as_deref() {
                        Some([x, "validator"]) if def.attrs => Some((x.to_string(), true)),
                        Some([x, "default"]) if def.attrs => Some((x.to_string(), false)),
                        _ => None,
                    };
                    for (field, checks) in f.decorator_list.iter().filter_map(mark) {
                        field_methods.push((field, checks, symbol_of(&name, n)));
                    }
                    // Class and static methods without a decorator.
                    let mut kind = match name.as_str() {
                        "__new__" => "staticmethod".to_owned(),
                        "__init_subclass__" | "__class_getitem__" => "classmethod".to_owned(),
                        _ => String::new(),
                    };
                    def.body_names.insert(name.clone());
                    // The outermost of `@property`, `@classmethod` and the
                    // like gives the kind (`@classmethod @retry def f`).
                    let mut given = false;
                    for d in f.decorator_list.iter().filter(|d| mark(d).is_none()) {
                        let head = match &d.expression {
                            Expr::Call(c) => c.func.as_ref(),
                            other => other,
                        };
                        let full = dotted(head).and_then(|p| self.resolve(module, &p));
                        // `@abstractmethod` keeps the kind the others give.
                        if matches!(
                            full.as_deref(),
                            Some("abc.abstractmethod" | "abc.abstractproperty")
                        ) {
                            def.abstract_methods.insert(name.clone());
                        }
                        if full.as_deref() == Some("abc.abstractmethod") {
                            continue;
                        }
                        let property = full.as_deref().and_then(|f| self.outside_property(f));
                        if let Some((of, known)) = property {
                            if !known {
                                def.outside_properties.insert(name.clone());
                            }
                            if !given {
                                kind = of.into();
                                given = true;
                            }
                            continue;
                        }
                        let of = match dotted(&d.expression).as_deref() {
                            Some(["property"]) => "property",
                            Some(["staticmethod"]) => "staticmethod",
                            Some(["classmethod"]) => "classmethod",
                            Some([.., "setter" | "deleter"]) => "setter",
                            // `@full.expression` after `@hybrid_property def full`.
                            Some([own, _])
                                if *own == name && def.outside_properties.contains(*own) =>
                            {
                                "setter"
                            }
                            // pydantic makes it a class method.
                            _ if models::makes_class_method(full.as_deref(), f) => "classmethod",
                            _ => "decorated",
                        };
                        if !given {
                            kind = of.into();
                            given = of != "decorated";
                        }
                    }
                    // A setter or deleter does not replace its property.
                    if !(kind == "setter"
                        && def.methods.get(&name).is_some_and(|k| k == "property"))
                    {
                        // `__load` of a class `Row` is its `_Row__load`.
                        let symbol = symbol_of(&name, n.max(1));
                        if symbol != name && !(n > 1 && overload_stub(f)) {
                            def.repeated.insert(name.clone(), symbol);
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
                    let mut options = match a.value.as_deref() {
                        Some(v) if def.kind == RecordKind::Dataclass && !def.attrs => {
                            field_options(v)
                        }
                        _ => FieldOptions::default(),
                    };
                    let mut hooks = None;
                    let init_only = def.kind == RecordKind::Dataclass
                        && !def.attrs
                        && annotated_as(ann, "InitVar");
                    // Its default is an attribute of the class.
                    if init_only && let Some(v) = a.value.as_deref() {
                        match field_call_default(v) {
                            Some(l) => {
                                def.class_attrs.insert(n.id.to_string(), l);
                            }
                            None if options.required => {
                                def.body_names.remove(n.id.as_str());
                            }
                            None => {
                                self.class_value(module, &mut def, &n.id, v, &mut expr_candidates);
                            }
                        }
                    }
                    if annotated_as(ann, "ClassVar") {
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
                        Some(v) if def.attrs => match self.attrs_field(module, v, def.order) {
                            Ok(field) => {
                                (options, hooks) = (field.options, field.hooks);
                                field.default
                            }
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
                        init_only,
                        hooks,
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
                        if let Some(delete) = super::on_classes::deleter_given(&a.value)
                            && let Some(count) = def_count.get(delete)
                        {
                            let symbol = symbol_of(delete, *count);
                            def.property_deleters.insert(n.id.to_string(), symbol);
                        }
                    }
                    // `x = attr.ib(...)` in an attrs class: a field.
                    if def.attrs
                        && let [Expr::Name(n)] = a.targets.as_slice()
                        && self.is_attr_ib(module, &a.value)
                    {
                        let field = match self.attrs_field(module, &a.value, def.order) {
                            Ok(field) => field,
                            Err(why) => {
                                def.opaque = Some(why);
                                AttrsField::default()
                            }
                        };
                        def.fields.push(FieldDef {
                            name: n.id.to_string(),
                            default: field.default,
                            annotation: None,
                            kw_only: field.options.kw_only.unwrap_or(kw_only),
                            no_init: field.options.no_init,
                            no_repr: field.options.no_repr,
                            no_compare: field.options.no_compare,
                            init_only: false,
                            hooks: field.hooks,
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
                        // `__getattr__ = dict.get` in a class derived from
                        // `dict`: that method, whatever it is called by.
                        if let Some(parts) = dotted(&a.value)
                            && let [class, method] = parts.as_slice()
                            && n.id.starts_with("__")
                            && let Some(own) = super::library::base(class)
                            && own.starts_with(super::library::CONTAINER_PREFIX)
                            && def.bases.contains(&own)
                            && super::library::record(&own)
                                .is_some_and(|r| r.methods.contains_key(*method))
                        {
                            let target = format!("{own}.{method}");
                            def.method_aliases.insert(n.id.to_string(), target);
                        }
                        // `__create__ = classmethod(type.__call__)`: builds an
                        // object past the `__call__` of the metaclass.
                        if makes_as_type(&a.value) {
                            let target = format!("{}.made", super::library::TYPE_CALL);
                            def.method_aliases.insert(n.id.to_string(), target);
                        }
                        self.class_value(module, &mut def, &n.id, &a.value, &mut expr_candidates);
                        continue;
                    }
                    // `A = B = 1`, `A, B = 1, 2`.
                    for (n, v) in unpacked(a) {
                        if let Some(l) = literal(v).filter(|l| !l.mutable()) {
                            def.class_attrs.insert(n.to_owned(), l);
                        }
                    }
                    def.body_names.extend(names_bound_in(stmt));
                }
                Stmt::Pass(_) => {}
                _ => def.body_names.extend(names_bound_in(stmt)),
            }
        }
        // A class with an `__init__` of its own never gets a generated one.
        if def.own_init() && def.opaque.as_deref() == Some("dataclass option init") {
            def.opaque = None;
        }
        // Assigned once, reading no name the class body binds (in a class
        // body those would shadow the module's).
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for stmt in body.iter().copied() {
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
        // A class of the body read after it (`EMPTY = Marker()`).
        let class_before = |x: &str, at: u32| {
            let class = |s: &&&Stmt| matches!(s, Stmt::ClassDef(i) if i.name.id.as_str() == x);
            body.iter().filter(class).count() == 1
                && times_bound(c, top, x, at) == 1
                && times_bound(c, top, x, c.range.end().to_u32()) == 1
        };
        if attrs_fields::with_methods(&mut def.fields, field_methods).is_none() {
            def.opaque = Some("a method decorated with what is no field of the class".into());
        }
        for (name, range, value) in expr_candidates {
            let names = expr_names(value);
            // `logger = logger`: read before the body binds it, the module's.
            let own = |x: &String| {
                *x != name && (def.body_names.contains(x) || def.methods.contains_key(x))
            };
            if seen.get(name.as_str()).copied() == Some(1)
                && !def.class_attrs.contains_key(&name)
                && (!def.methods.contains_key(&name)
                    // `run = traced(run)` after `def run`.
                    || (def.methods[&name].is_empty()
                        && def_count.get(&name) == Some(&1)
                        && bound_before(c, top, &name, range[0])))
                && !names.iter().any(|x| {
                    matches!(
                        x.as_str(),
                        "super" | "__class__" | "__name__" | "__qualname__"
                    ) || (own(x)
                        // Bound once, before it, to a value known here (or
                        // a function): `SPEC = {"line": LINE}`.
                        && !(known.contains(x)
                            || class_before(x, range[0])
                            || (def.class_attrs.contains_key(x)
                                && seen.get(x.as_str()).copied() == Some(1)
                                && bound_before(c, top, x, range[0]))
                            || (def.methods.get(x).is_some_and(String::is_empty)
                                && !seen.contains_key(x.as_str())
                                && def_count.get(x) == Some(&1)
                                && bound_before(c, top, x, range[0]))))
                })
                && (!names.iter().any(own) || !has_own_scope(value))
            {
                known.insert(name.clone());
                def.class_exprs.insert(name, range);
            }
        }
        last_bindings(&mut def, &body);
        changed_in_body(&mut def, &body);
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
            .or_else(|| self.branch_records.get(symbol))
            .or_else(|| super::library::record(symbol))
    }

    /// The record definition of a module-level class.
    pub fn module_record(&self, symbol: &str) -> Option<&RecordDef> {
        self.records.get(symbol)
    }

    /// The class-level expression `name` of `class` or the nearest base that
    /// binds it: (the class that binds it, the expression's range).
    pub fn class_expr(&self, class: &str, name: &str) -> Option<(String, [u32; 2])> {
        for c in self.line_of(class)? {
            let r = self.body_of(c)?;
            if let Some(range) = r.class_exprs.get(name) {
                return Some((c.to_owned(), *range));
            }
            if r.binds_as(name) || r.methods.contains_key(name) {
                return None;
            }
        }
        None
    }

    /// The class (`class` or the nearest base) whose body binds `name` with
    /// statements that are neither one constant nor one expression: its
    /// value is known once the body has run.
    pub fn bound_by_statements(&self, class: &str, name: &str) -> Option<String> {
        for c in self.line_of(class)? {
            let r = self.body_of(c)?;
            let again = r.methods.get(name).is_some_and(|k| k == REBOUND);
            if r.binds_as(name) || again {
                let known = r.class_attrs.contains_key(name)
                    || r.class_exprs.contains_key(name)
                    || r.nested.contains(name)
                    || r.fields.iter().any(|f| f.name == name)
                    || r.method_aliases.contains_key(name);
                return (!known).then(|| c.to_owned());
            }
            if r.methods.contains_key(name) || r.binds(name) {
                return None;
            }
        }
        None
    }

    /// Whether code of the class body gives `name` a value: an expression,
    /// or statements.
    pub fn computes_attr(&self, class: &str, name: &str) -> bool {
        self.class_expr(class, name).is_some() || self.bound_by_statements(class, name).is_some()
    }

    /// Whether the body of `class` or of a base binds `name` (a class
    /// attribute whose value may not be a known constant).
    pub fn class_binds(&self, class: &str, name: &str) -> bool {
        self.line_of(class)
            .into_iter()
            .flatten()
            .filter_map(|c| self.body_of(c))
            .any(|r| r.binds(name))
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
                    || matches!(
                        n.as_str(),
                        "__call__" | "__init__" | "__doc__" | "__slots__"
                    )
                    || n == "__new__"
                    || CLASS_DUNDERS.contains(&n.as_str())
            };
            if !known || !r.methods.keys().all(plain) || !r.body_names.iter().all(plain) {
                return false;
            }
            todo.extend(direct.get(&m).into_iter().flatten().cloned());
        }
        true
    }

    /// Whether the module `name` gives itself to a call of code outside the
    /// analyzed one and leaves what that returns
    /// (`ffi.init_api("shop", __name__)`): the call is there for the names
    /// it sets in the module.
    fn filled_from_outside(&self, name: &str, m: &super::ParsedModule) -> bool {
        let named = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == "__name__");
        let itself = |e: &Expr| match e {
            // `sys.modules[__name__]`
            Expr::Subscript(s) => {
                named(&s.slice) && dotted(&s.value).is_some_and(|p| p.last() == Some(&"modules"))
            }
            Expr::Call(c) => {
                c.arguments.is_empty()
                    && matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "globals")
            }
            _ => named(e),
        };
        (m.text.contains("__name__") || m.text.contains("globals()"))
            && (super::effective_body(&m.ast.body).iter()).any(|stmt| {
                let Stmt::Expr(e) = stmt else { return false };
                let Expr::Call(c) = e.value.as_ref() else {
                    return false;
                };
                let named = c.arguments.keywords.iter().map(|k| &k.value);
                c.arguments.args.iter().chain(named).any(itself)
                    && dotted(&c.func)
                        .and_then(|parts| self.resolve(name, &parts))
                        .is_some_and(|full| {
                            let root = full.split('.').next().unwrap_or(&full);
                            !super::stdlib_names::STDLIB_MODULES.contains(&root)
                                && !self.has_module(root)
                                && !self.has_package(root)
                        })
            })
    }

    /// Whether `full` is a name a generated module gives itself when it is
    /// imported (`service_pb2.Request`), a module of the code's packages from
    /// outside (`shop._native`), or a name below them.
    pub fn fills_itself(&self, full: &str) -> bool {
        if !self.submodules.is_empty()
            && (self.submodules.contains(full)
                || (full.match_indices('.')).any(|(i, _)| self.submodules.contains(&full[..i])))
        {
            return true;
        }
        !self.generated.is_empty()
            && full.match_indices('.').any(|(i, _)| {
                let name = full[i + 1..].split('.').next().unwrap_or_default();
                self.generated
                    .get(&full[..i])
                    .is_some_and(|bound| !bound.contains(name))
            })
    }

    /// The abstract class `full` when its `register` is the one of
    /// `ABCMeta`, by the name its records have.
    fn registers(&self, full: &str) -> Option<String> {
        if let Some(own) = super::library::base(full) {
            return Some(own);
        }
        if full.starts_with("numbers.") {
            return Some(full.to_owned());
        }
        let mut todo = vec![full];
        let mut seen = std::collections::HashSet::new();
        let mut abc = false;
        while let Some(c) = todo.pop() {
            if !seen.insert(c) {
                continue;
            }
            let Some(r) = self.record_def(c) else {
                super::library::base(c)?;
                abc = true;
                continue;
            };
            if r.body_names.contains("register") || r.metaclass.is_some() {
                return None;
            }
            abc |= r.abc;
            todo.extend(r.bases.iter().map(String::as_str));
        }
        abc.then(|| full.to_owned())
    }

    /// Whether `class` or a base of the analyzed code is abstract (made by
    /// `ABCMeta`).
    pub fn by_abc_meta(&self, class: &str) -> bool {
        self.record_def(class).is_some_and(|r| {
            r.abc
                || r.line
                    .iter()
                    .any(|c| c == LINE_ENDS[0] || c == LINE_ENDS[2])
                || r.bases
                    .iter()
                    .any(|b| self.record_def(b).is_some_and(|r| r.abc))
        })
    }

    /// Abstract methods an abstract class leaves without an implementation,
    /// sorted (instantiating it raises `TypeError`); empty for other classes.
    pub fn abstract_left(&self, class: &str) -> Vec<String> {
        match self.record_def(class).map(|r| &r.abstract_made) {
            Some(Some(made)) => made.clone(),
            _ => self.abstract_in_bodies(class),
        }
    }

    /// The abstract methods the bodies of `class` and its bases leave
    /// without an implementation, sorted.
    pub fn abstract_in_bodies(&self, class: &str) -> Vec<String> {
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

    /// The classes (not Enums) whose name is `label`, whatever module
    /// defines them.
    pub fn named_classes<'a>(&'a self, label: &'a str) -> impl Iterator<Item = &'a String> {
        let by_name = self.by_last_name.get_or_init(|| {
            let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for class in self.records.keys() {
                let last = class.rsplit('.').next().unwrap_or(class);
                all.entry(last.to_owned()).or_default().push(class.clone());
            }
            all
        });
        let class = super::value::unnumbered(label);
        by_name.get(class).into_iter().flatten()
    }

    /// The method `name` of the class named `label`, with its decorator
    /// kind; `None` when several have that name and do not agree.
    pub fn method_of_named(&self, label: &str, name: &str) -> Option<(String, &str)> {
        let mut found: Option<(String, &str)> = None;
        for class in self.named_classes(label) {
            let method = self.find_method(class, name)?;
            if found.as_ref().is_some_and(|f| *f != method) {
                return None;
            }
            found = Some(method);
        }
        found
    }

    /// Whether the class named `label` compares or hashes its objects with
    /// methods of its own.
    pub fn named_compares(&self, label: &str) -> bool {
        const METHODS: [&str; 7] = [
            "__eq__", "__ne__", "__lt__", "__le__", "__gt__", "__ge__", "__hash__",
        ];
        METHODS
            .iter()
            .any(|m| self.method_of_named(label, m).is_some())
    }

    /// The class-level constant `name` of the class named `label`; `None`
    /// when several have that name and do not agree.
    pub fn attr_of_named(&self, label: &str, name: &str) -> Option<Value> {
        let mut found: Option<Value> = None;
        for class in self.named_classes(label) {
            let v = self.class_attr(class, name)?;
            if found.as_ref().is_some_and(|f| !f.same(&v)) {
                return None;
            }
            found = Some(v);
        }
        found
    }

    /// Whether the analyzed code has the top-level module or package `top`.
    pub fn has_package(&self, top: &str) -> bool {
        self.modules.contains(top) || has_inside(&self.modules, top)
    }

    /// The kind of the method of `class` with this name at the end of its
    /// symbol, by its decorator.
    pub fn kind_of_method(&self, class: &str, name: &str) -> Option<&str> {
        let methods = &self.record_def(class)?.methods;
        let kind = methods.get(&super::privates::mangled(class, name))?;
        Some(kind.as_str())
    }

    /// The symbol of method `name` for instances of `class` (own class
    /// first, then bases), with its decorator kind.
    pub fn find_method(&self, class: &str, name: &str) -> Option<(String, &str)> {
        self.line_of(class)?
            .into_iter()
            .find_map(|c| {
                let r = self.body_of(c)?;
                if let Some(kind) = r.methods.get(name) {
                    if kind == REBOUND {
                        return Some(None);
                    }
                    let name = r.repeated.get(name).map_or(name, String::as_str);
                    return Some(Some((format!("{c}.{name}"), kind.as_str())));
                }
                if let Some(target) = r.method_aliases.get(name) {
                    // `__getattr__ = dict.get`: a method of the library.
                    if let Some((class, method)) = target.rsplit_once('.') {
                        return Some(self.find_method(class, method));
                    }
                    let kind = r.methods.get(target).filter(|k| *k != REBOUND);
                    return Some(kind.map(|k| {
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
        self.accessor(class, name, |r| &r.property_setters)
    }

    /// The deleter of property `name`, as [`EnumIndex::property_setter`].
    pub fn property_deleter(&self, class: &str, name: &str) -> Option<Option<String>> {
        self.accessor(class, name, |r| &r.property_deleters)
    }

    fn accessor(
        &self,
        class: &str,
        name: &str,
        of: impl Fn(&RecordDef) -> &BTreeMap<String, String>,
    ) -> Option<Option<String>> {
        let (getter, kind) = self.find_method(class, name)?;
        if kind != "property" {
            return None;
        }
        let owner = getter.rsplit_once('.')?.0;
        let symbol = self
            .record_def(owner)
            .and_then(|r| of(r).get(name).cloned());
        Some(symbol.map(|s| format!("{owner}.{s}")))
    }

    /// What writing and deleting the property `name` of an object of
    /// `class` run.
    pub fn accessors(&self, class: &str, name: &str) -> [Option<String>; 2] {
        [
            self.property_setter(class, name).flatten(),
            self.property_deleter(class, name).flatten(),
        ]
    }

    /// Whether instances use custom comparison, hashing, truthiness or length.
    /// The statements `at` of module `name`, which a run repeats together,
    /// with those of names that share one of them. The names they bind
    /// (`FIRST = add("x")`) get their value then too.
    fn replay_together(
        &mut self,
        name: &str,
        m: &ParsedModule,
        mut at: std::collections::BTreeSet<[u32; 2]>,
        reach: &reach::Reach,
    ) -> Vec<[u32; 2]> {
        let prefix = format!("{name}.");
        loop {
            let shared: Vec<String> = self
                .module_updates
                .range(prefix.clone()..)
                .take_while(|(k, _)| k.starts_with(&prefix))
                .filter(|(k, _)| !k[prefix.len()..].contains('.'))
                .filter(|(_, ranges)| ranges.iter().any(|r| at.contains(r)))
                .map(|(k, _)| k.clone())
                .collect();
            if shared.is_empty() {
                break;
            }
            for full in shared {
                at.extend(self.module_updates.remove(&full).unwrap_or_default());
                if let Some(range) = bound_to(m, &full[prefix.len()..]) {
                    self.module_replayed.insert(full.clone(), range);
                }
                self.module_changed_digest
                    .entry(full)
                    .or_insert_with_key(|full| {
                        reach
                            .digest(full, name)
                            .unwrap_or_else(|| text_digest([name, m.text.as_str()]))
                    });
            }
        }
        for stmt in super::effective_body(&m.ast.body) {
            let r = ruff_text_size::Ranged::range(stmt);
            let target = match stmt {
                Stmt::Assign(a) => a.targets.first(),
                Stmt::AnnAssign(a) => Some(a.target.as_ref()),
                _ => None,
            };
            if let Some(Expr::Name(n)) = target
                && at.contains(&[r.start().to_u32(), r.end().to_u32()])
                && let Some(range) = bound_to(m, n.id.as_str())
            {
                self.module_replayed
                    .entry(format!("{prefix}{}", n.id))
                    .or_insert(range);
            }
        }
        at.into_iter().collect()
    }

    /// The `__init_subclass__` of the analyzed code that runs when `class`
    /// is made, and the base that defines it.
    pub fn subclass_hook(&self, class: &str) -> Option<(String, String)> {
        let rec = self.record_def(class)?;
        rec.bases
            .iter()
            .find(|b| {
                self.records
                    .get(*b)
                    .is_some_and(|r| r.methods.contains_key("__init_subclass__"))
            })
            .map(|b| (format!("{b}.__init_subclass__"), b.clone()))
    }

    /// The `__new__` and `__init__` of the metaclass of `class`, which run
    /// when `class` is made.
    pub fn metaclass_hooks(&self, class: &str) -> Vec<String> {
        let meta = self.record_def(class).and_then(|r| r.metaclass.as_deref());
        meta.into_iter()
            .flat_map(|m| {
                ["__new__", "__init__"]
                    .iter()
                    .filter_map(move |h| Some(self.find_method(m, h)?.0))
            })
            .collect()
    }

    /// The classes a metaclass makes of the names of their bodies (see
    /// [`RecordDef::remade`]), in the order they are made.
    pub fn remade(&self) -> Vec<String> {
        let mut all: Vec<(&String, u32, &String)> = self
            .records
            .iter()
            .filter(|(_, r)| r.remade && r.opaque.is_none())
            .map(|(c, r)| (&r.module, r.at, c))
            .collect();
        all.sort();
        all.into_iter().map(|(_, _, c)| c.clone()).collect()
    }

    /// The abstract methods that the metaclass of `class` leaves.
    pub fn leaves_abstract(&mut self, class: &str, names: Vec<String>) {
        if let Some(r) = self.records.get_mut(class) {
            r.abstract_made = Some(names);
        }
    }

    /// The function that says what calling `class` does: the `__call__` of
    /// its metaclass.
    pub fn called_by(&self, class: &str) -> Option<String> {
        let r = self.record_def(class)?;
        let m = r.metaclass.as_ref().or(r.called_by.as_ref())?;
        self.find_method(m, "__call__").map(|(symbol, _)| symbol)
    }

    /// Whether `class` has a metaclass of the analyzed code that a run
    /// follows, at least where the class is called.
    pub fn by_metaclass(&self, class: &str) -> bool {
        (self.record_def(class)).is_some_and(|r| r.metaclass.is_some() || r.called_by.is_some())
    }

    /// What the metaclass makes of the class `class` is not known.
    pub fn turn_away(&mut self, class: &str) {
        if let Some(r) = self.records.get_mut(class) {
            r.remade = false;
            r.called_by.clone_from(&r.metaclass);
            r.direct = None;
            r.line.clear();
            r.bases.extend(r.metaclass.take().map(|m| made_by(&m)));
        }
        self.made_by_code.remove(class);
    }

    /// The classes derived from `base`, which has an `__init_subclass__` or
    /// a metaclass that does something to each of its classes, that its
    /// module defines before `class`.
    pub fn earlier_subclasses(&self, base: &str, class: &str) -> Vec<String> {
        let at = |c: &str| self.records.get(c).map(|r| (r.module.clone(), r.at));
        let (Some(b), Some(me)) = (at(base), at(class)) else {
            return Vec::new();
        };
        if !self.records[base].methods.contains_key("__init_subclass__")
            && self.metaclass_hooks(base).is_empty()
        {
            return Vec::new();
        }
        let mut found: Vec<(u32, &String)> = self
            .records
            .iter()
            .filter(|(c, r)| {
                r.module == b.0
                    && (r.module != me.0 || r.at < me.1)
                    && c.as_str() != class
                    && r.bases.iter().any(|x| x == base)
            })
            .map(|(c, r)| (r.at, c))
            .collect();
        found.sort();
        found.into_iter().map(|(_, c)| c.clone()).collect()
    }

    /// The classes of modules derived from `class`, in the order of their
    /// names.
    pub fn derived_from(&self, class: &str) -> Vec<String> {
        let below =
            |(c, r): (&String, &RecordDef)| r.bases.iter().any(|b| b == class).then(|| c.clone());
        self.records.iter().filter_map(below).collect()
    }

    pub fn is_custom(&self, class: &str) -> bool {
        CUSTOM_DUNDERS
            .iter()
            .any(|d| self.find_method(class, d).is_some())
    }

    /// A class-level constant, own class first. The nearest class that
    /// binds `name` decides: a subclass that binds it to an expression
    /// (`CLICK_OPTION = ClickOption(...)`) hides a base's constant.
    pub fn class_attr(&self, class: &str, name: &str) -> Option<Value> {
        for c in self.line_of(class)? {
            let Some(r) = self.body_of(c) else {
                continue;
            };
            if r.nested.contains(name) {
                let own = super::privates::own_name(c, name);
                return Some(Value::Class(format!("{c}.{own}").as_str().into()));
            }
            if let Some(v) = r.class_attrs.get(name) {
                return Some(v.value());
            }
            if r.binds_as(name) || r.methods.contains_key(name) {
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
            branch_records: self
                .branch_records
                .iter()
                .filter(|(_, r)| modules.contains(r.module.as_str()))
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect(),
            hides_text: self.hides_text,
            registered: self.registered.clone(),
            abc_registered: self.abc_registered,
            generated: self.generated.clone(),
            submodules: self.submodules.clone(),
            logger_methods: self.logger_methods.clone(),
            tried: HashMap::default(),
            in_branches: HashMap::default(),
            star_sources: HashMap::default(),
            dispatch: self.dispatch.clone(),
            rebound: self.rebound.clone(),
            flag_dicts: BTreeMap::new(),
            class_makers: BTreeMap::new(),
            pydantic: self.pydantic,
            model_words: BTreeSet::new(),
            type_aliases: self.type_aliases.clone(),
            annotation_aliases: self.annotation_aliases.clone(),
            aliases,
            behind_name: self.behind_name.clone(),
            constant_links: self.constant_links.clone(),
            module_objects: self.module_objects.clone(),
            global_initials: self.global_initials.clone(),
            module_exprs: self.module_exprs.clone(),
            module_changed: self.module_changed.clone(),
            module_changed_digest: self.module_changed_digest.clone(),
            module_updates: self.module_updates.clone(),
            class_updates: self.class_updates.clone(),
            made_by_code: self.made_by_code.clone(),
            class_changed: self.class_changed.clone(),
            class_changed_names: self.class_changed_names.clone(),
            open_functions: self.open_functions.clone(),
            loose_attributes: self.loose_attributes.clone(),
            marks: self.marks.clone(),
            module_replays: self.module_replays.clone(),
            module_replayed: self.module_replayed.clone(),
            module_stored: self.module_stored.clone(),
            module_external: self.module_external.clone(),
            module_bound: self.module_bound.clone(),
            module_digest: self.module_digest.clone(),
            class_digest: self.class_digest.clone(),
            star_outside: self.star_outside.clone(),
            unread: self.unread.clone(),
            modules: self.modules.clone(),
            changed_at: None,
            changed_by: BTreeMap::new(),
            by_last_name: Default::default(),
        }
    }

    /// The statements that change `full` when they are imported, besides
    /// those that bind it.
    pub fn changed_at(&self, full: &str) -> ChangedAt<'_> {
        match self.changed_at.as_ref().map(|c| c.get(full)) {
            Some(None) => ChangedAt::Nowhere,
            Some(Some(Some(places))) => ChangedAt::Places(places),
            _ => ChangedAt::Unknown,
        }
    }

    /// The names that importing the statement at `at` of `module` changes
    /// through the functions it runs, and with `inside` those that the
    /// statements in it change.
    pub fn changed_by(&self, module: &str, at: [u32; 2], inside: bool) -> Vec<&String> {
        let of_module = self.changed_by.get(module).into_iter().flatten();
        of_module
            .filter(|(r, _)| *r == at || inside && r[0] >= at[0] && r[1] <= at[1])
            .map(|(_, full)| full)
            .collect()
    }

    /// The attributes of `class` that code outside its statement changes
    /// when it is imported, with the statements.
    pub fn changed_attributes(&self, class: &str) -> Vec<(&str, &[ImportPlace])> {
        let from = format!("{class}.");
        let Some(all) = &self.changed_at else {
            return Vec::new();
        };
        all.range(from.clone()..)
            .take_while(|(k, _)| k.starts_with(&from))
            .filter(|(k, _)| !k[from.len()..].contains('.'))
            .map(|(k, places)| (&k[from.len()..], places.as_deref().unwrap_or_default()))
            .collect()
    }

    /// Full symbols the import names of `module` refer to.
    pub fn alias_targets(&self, module: &str) -> Vec<String> {
        self.aliases
            .get(module)
            .map(|a| a.values().cloned().collect())
            .unwrap_or_default()
    }

    /// The constant that `symbol` is another name of, or itself.
    pub fn constant_origin<'a>(&'a self, symbol: &'a str) -> &'a str {
        let mut at = symbol;
        for _ in 0..8 {
            match self.constant_links.get(at) {
                Some(of) => at = of,
                None => break,
            }
        }
        at
    }

    /// The value of a module constant by full symbol.
    pub fn constant(&self, symbol: &str) -> Option<Value> {
        self.constants.get(symbol).map(Lit::value)
    }

    /// Whether the name `symbol` holds a literal that no code can change.
    pub fn plain_constant(&self, symbol: &str) -> bool {
        fn plain(lit: &Lit) -> bool {
            match lit {
                Lit::None | Lit::Bool(_) | Lit::Int(_) | Lit::Float(_) | Lit::Str(_) => true,
                Lit::Tuple(items) => items.iter().all(plain),
                _ => false,
            }
        }
        self.constants.get(symbol).is_some_and(plain)
    }

    /// An Enum class: its members and what else its body tells about them.
    fn enum_def(
        &self,
        module: &str,
        top: &[Stmt],
        kind: EnumKind,
        c: &ast::StmtClassDef,
    ) -> EnumDef {
        let bases: Vec<String> = c
            .bases()
            .iter()
            .filter_map(|b| self.resolve(module, &dotted(b)?))
            .collect();
        let above = |b: &String| self.classes.get(b);
        let flag = bases.iter().any(|b| {
            matches!(
                b.as_str(),
                "enum.Flag" | "enum.IntFlag" | "aenum.Flag" | "aenum.IntFlag"
            ) || above(b).is_some_and(|d| d.flag)
        });
        let choices = bases
            .iter()
            .any(|b| choices_kind(b).is_some() || above(b).is_some_and(|d| d.choices));
        let body = super::class_statements(c, top);
        let methods: Vec<String> = body
            .iter()
            .filter_map(|s| match s {
                Stmt::FunctionDef(f) => Some(f.name.id.to_string()),
                _ => None,
            })
            .collect();
        // What `auto()` gives.
        let own = body.iter().find_map(|s| match s {
            Stmt::FunctionDef(f) if f.name.id.as_str() == "_generate_next_value_" => {
                Some(AutoValue::of(f))
            }
            _ => None,
        });
        let auto = own
            .or_else(|| {
                let has = |d: &&EnumDef| d.methods.iter().any(|m| m == "_generate_next_value_");
                // The body of the parent is not at hand here.
                bases
                    .iter()
                    .filter_map(above)
                    .find(has)
                    .map(|d| match d.auto {
                        Some(a) => a,
                        None => AutoValue::Other,
                    })
            })
            .unwrap_or(match (flag, kind) {
                (true, _) => AutoValue::Bit,
                _ if bases.iter().any(|b| b == "strenum.StrEnum") => AutoValue::Name,
                (_, EnumKind::Str) => AutoValue::Lower,
                _ => AutoValue::Next,
            });
        // The class says itself what the value of a member is.
        let made = methods.iter().any(|m| m == "__new__")
            || bases
                .iter()
                .filter_map(above)
                .any(|d| d.methods.iter().any(|m| m == "__new__"))
            || body.iter().any(|s| {
                matches!(s, Stmt::FunctionDef(f) if f.name.id.as_str() == "__init__"
                    && sets_value(&f.body))
            });
        let total_ordering = c.decorator_list.iter().any(|d| {
            dotted(&d.expression)
                .and_then(|p| self.resolve(module, &p))
                .as_deref()
                == Some("functools.total_ordering")
        });
        EnumDef {
            kind,
            mixin: false,
            members: members(kind, auto, made, choices, c, &body),
            methods,
            total_ordering,
            module: module.to_owned(),
            flag,
            bases,
            choices,
            body: None,
            auto: Some(auto),
            made,
            custom: false,
        }
    }

    /// Gives every Enum class its body and keeps of its bases the classes
    /// of the analyzed code.
    fn enum_bodies(&mut self, modules: &BTreeMap<String, ParsedModule>) {
        for (name, m) in modules {
            for (symbol, c, around) in classes_of(name, &m.ast.body) {
                if !self.classes.contains_key(&symbol) {
                    continue;
                }
                let mut body = self.record(name, &m.ast.body, c, around.as_ref());
                let bases: Vec<String> = c
                    .bases()
                    .iter()
                    .filter_map(|b| self.resolve(name, &dotted(b)?))
                    .filter(|b| {
                        self.classes.contains_key(b)
                            || b.rsplit_once('.')
                                .is_some_and(|(m, _)| modules.contains_key(m))
                    })
                    .collect();
                if let Some(def) = self.classes.get_mut(&symbol) {
                    for m in &def.members {
                        body.class_attrs.remove(&m.name);
                        body.class_exprs.remove(&m.name);
                        body.body_names.remove(&m.name);
                    }
                    def.bases = bases;
                    def.body = Some(Box::new(body));
                }
            }
        }
    }

    /// The members of an Enum class built on a dataclass or named tuple
    /// (`class Planet(Body, Enum)`) are instances of it. Also finds the
    /// classes that say themselves which members are equal.
    fn enum_mixins(&mut self) {
        let custom: Vec<String> = self
            .classes
            .keys()
            .filter(|c| {
                ["__eq__", "__ne__", "__hash__"]
                    .iter()
                    .any(|m| self.find_method(c, m).is_some() || self.class_binds(c, m))
            })
            .cloned()
            .collect();
        for c in custom {
            if let Some(def) = self.classes.get_mut(&c) {
                def.custom = true;
            }
        }
        let of_fields = |b: &String| {
            self.records
                .get(b)
                .is_some_and(|r| r.kind != RecordKind::Plain)
        };
        let odd: Vec<String> = self
            .classes
            .iter()
            .filter(|(_, d)| d.bases.iter().any(of_fields))
            .map(|(c, _)| c.clone())
            .collect();
        for c in odd {
            if let Some(def) = self.classes.get_mut(&c) {
                def.kind = EnumKind::Other;
                for m in &mut def.members {
                    (m.value, m.expr) = (None, None);
                }
            }
        }
    }

    /// An Enum class and the classes of the analyzed code it derives from.
    pub fn enum_line<'a>(&'a self, class: &'a str) -> Vec<&'a str> {
        let mut out = vec![class];
        let mut at = 0;
        while at < out.len() && out.len() < 64 {
            let bases = match self.classes.get(out[at]) {
                Some(d) => &d.bases,
                None => match self.record_def(out[at]) {
                    Some(r) => &r.bases,
                    None => {
                        at += 1;
                        continue;
                    }
                },
            };
            let new: Vec<&str> = bases
                .iter()
                .map(String::as_str)
                .filter(|b| !out.contains(b))
                .collect();
            at += 1;
            out.splice(at..at, new);
        }
        out
    }

    /// A class and those it derives from, as names are looked up in them.
    pub fn line_of<'a>(&'a self, class: &'a str) -> Option<Vec<&'a str>> {
        match self.record_def(class) {
            Some(rec) => Some(
                std::iter::once(class)
                    .chain(rec.bases.iter().map(String::as_str))
                    .collect(),
            ),
            None => self
                .classes
                .contains_key(class)
                .then(|| self.enum_line(class)),
        }
    }

    /// Whether an Enum class has a metaclass of its own.
    pub fn enum_meta(&self, class: &str) -> bool {
        self.enum_line(class)
            .iter()
            .filter_map(|c| self.body_of(c))
            .any(|r| {
                r.metaclass.is_some() || r.made_by_other() || r.opaque.as_deref() == Some(METACLASS)
            })
    }

    /// The symbols of the methods in the body of `class`: where a name is
    /// defined again the last one, and the setters and deleters of properties.
    pub fn symbols_in(&self, class: &str) -> Vec<String> {
        let Some(body) = self.body_of(class) else {
            return Vec::new();
        };
        let last = |m: &String| body.repeated.get(m).unwrap_or(m).clone();
        let mut names: Vec<String> = body
            .methods
            .keys()
            .flat_map(|m| [m.clone(), last(m)])
            .collect();
        names.extend(body.property_setters.values().cloned());
        names.extend(body.property_deleters.values().cloned());
        names.sort_unstable();
        names.dedup();
        names.into_iter().map(|m| format!("{class}.{m}")).collect()
    }

    /// The body of a class, an Enum class too.
    pub fn body_of(&self, class: &str) -> Option<&RecordDef> {
        match self.classes.get(class) {
            Some(d) => d.body.as_deref(),
            None => self.record_def(class),
        }
    }

    fn enum_kind(&self, module: &str, c: &ast::StmtClassDef) -> Option<(EnumKind, bool)> {
        let mut kind = None;
        let mut mixin = None;
        let mut above = false;
        let mut choices = false;
        for base in c.bases() {
            let Some(parts) = dotted(base) else {
                mixin = Some(EnumKind::Other);
                continue;
            };
            match parts.as_slice() {
                ["int"] => mixin = Some(EnumKind::Int),
                ["str"] => mixin = Some(EnumKind::Str),
                ["object"] => {}
                _ => match self.resolve(module, &parts).as_deref() {
                    Some(name) if let Some(known) = known_enum(name) => {
                        choices |= choices_kind(name).is_some();
                        kind = match known {
                            EnumKind::Plain => kind.or(Some(EnumKind::Plain)),
                            known => Some(known),
                        };
                    }
                    Some(other) => {
                        if let Some(parent) = self.classes.get(other)
                            && parent.members.is_empty()
                        {
                            kind = Some(parent.kind);
                            above = parent.mixin;
                            choices |= parent.choices;
                        } else if !other
                            .rsplit_once('.')
                            .is_some_and(|(m, _)| self.aliases.contains_key(m))
                        {
                            mixin = Some(EnumKind::Other);
                        }
                    }
                    None => mixin = Some(EnumKind::Other),
                },
            }
        }
        match (kind, mixin) {
            (Some(k), None) => Some((k, above)),
            // `Choices.__str__` gives the text of the value.
            (Some(EnumKind::Plain), Some(m)) => Some((m, !choices)),
            (k, _) => k.map(|k| (k, false)),
        }
    }

    /// Whether the analyzed code has a module of this name.
    pub fn has_module(&self, module: &str) -> bool {
        self.aliases.contains_key(module)
    }

    /// The names a module imports, of the analyzed code or of the library.
    fn names_in(&self, module: &str) -> Option<&BTreeMap<String, String>> {
        self.aliases
            .get(module)
            .or_else(|| super::library::names_of(module)?.aliases.get(module))
    }

    /// The last binding of the module-level name `full`, when the way it is
    /// bound is followed (`rebinding`, `dispatch`).
    pub fn last_binding(&self, full: &str) -> Option<usize> {
        match self.rebound.bindings(full).len() {
            0 => self.dispatch.value(full).map(|_| 0),
            n => Some(n - 1),
        }
    }

    /// What `name` imported (or bound) at the top of `module` stands for,
    /// before re-exports are followed.
    pub fn alias(&self, module: &str, name: &str) -> Option<&str> {
        self.names_in(module)?.get(name).map(String::as_str)
    }

    /// The names `module` imports or binds to others, with what they stand
    /// for.
    pub fn imported(&self, module: &str) -> &BTreeMap<String, String> {
        static NONE: BTreeMap<String, String> = BTreeMap::new();
        self.names_in(module).unwrap_or(&NONE)
    }

    /// The analyzed modules that `module` imports, anywhere in its code,
    /// with the packages they are in (importing `a.b` runs `a` too).
    pub fn modules_imported(
        &self,
        parsed: &ParsedModule,
        module: &str,
    ) -> std::collections::BTreeSet<String> {
        struct Imports<'a>(&'a str, bool, Vec<String>);
        impl ruff_python_ast::visitor::Visitor<'_> for Imports<'_> {
            fn visit_stmt(&mut self, stmt: &Stmt) {
                match stmt {
                    Stmt::Import(i) => {
                        self.2.extend(i.names.iter().map(|a| a.name.id.to_string()));
                    }
                    Stmt::ImportFrom(f) => {
                        let from = f.module.as_ref().map(|m| m.id.as_str());
                        if let Some(base) = absolute(self.0, self.1, f.level, from) {
                            let names = f.names.iter().map(|a| member(&base, &a.name.id));
                            self.2.extend(names);
                            self.2.push(base);
                        }
                    }
                    _ => ruff_python_ast::visitor::walk_stmt(self, stmt),
                }
            }
            fn visit_expr(&mut self, _: &Expr) {}
        }
        let mut found = Imports(module, is_package(parsed), vec![module.to_owned()]);
        ruff_python_ast::visitor::Visitor::visit_body(&mut found, &parsed.ast.body);
        let prefixes = found.2.iter().flat_map(|full| {
            (full.match_indices('.').map(|(at, _)| &full[..at])).chain([full.as_str()])
        });
        prefixes
            .filter(|m| self.modules.contains(*m))
            .map(str::to_owned)
            .collect()
    }

    /// What a decorator from outside the analyzed code that makes an
    /// attribute of a method does: compute it at each read, or keep it on
    /// the object after the first; and whether the class gives the object
    /// the decorator made, as for `functools.cached_property`.
    fn outside_property(&self, full: &str) -> Option<(&'static str, bool)> {
        match full {
            "functools.cached_property"
            | "django.utils.functional.cached_property"
            | "werkzeug.utils.cached_property"
            | "cached_property.cached_property"
            | "cached_property.threaded_cached_property"
            | "pyramid.decorator.reify"
            | "propcache.cached_property"
            | "propcache.api.cached_property"
            | "kombu.utils.objects.cached_property"
            | "celery.utils.objects.cached_property" => return Some(("cached_property", true)),
            "abc.abstractproperty" | "pydantic.computed_field" => return Some(("property", true)),
            _ => {}
        }
        let root = full.split('.').next().unwrap_or(full);
        let last = full.rsplit('.').next().unwrap_or(full).to_ascii_lowercase();
        let own = self
            .modules
            .iter()
            .any(|m| m.split('.').next() == Some(root));
        if own || full == last || !last.ends_with("property") || last.contains("class") {
            return None;
        }
        let kept = ["cached", "lazy", "memoized"]
            .iter()
            .any(|w| last.contains(w));
        Some((if kept { "cached_property" } else { "property" }, false))
    }

    /// The dotted target a name chain refers to, following re-exports.
    pub fn resolve(&self, module: &str, parts: &[&str]) -> Option<String> {
        let (first, rest) = parts.split_first()?;
        let base = self.names_in(module)?.get(*first)?;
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
        let behind_name = |full: &str| {
            !self.behind_name.is_empty()
                && full
                    .match_indices('.')
                    .map(|(at, _)| &full[..at])
                    .chain([full])
                    .any(|prefix| self.behind_name.contains(prefix))
        };
        for _ in 0..8 {
            if let Some(class) = self.inherited_class(&full) {
                return class;
            }
            // `Row.__load` in the code of `Row` is written `Row._Row__load`.
            if let Some((class, name)) = full.rsplit_once('.')
                && super::privates::is_mangled(name)
            {
                let own = format!("{class}.{}", super::privates::own_name(class, name));
                let method = || self.records.get(class)?.methods.get(name);
                if self.records.contains_key(&own) || own != full && method().is_some() {
                    return own;
                }
            }
            if self.classes.contains_key(&full)
                || behind_name(&full)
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

    /// Whether a class is defined in the body of another one.
    pub fn is_nested(&self, class: &str) -> bool {
        let outer = class
            .rsplit_once('.')
            .and_then(|(o, _)| self.records.get(o));
        outer.is_some() && self.records.contains_key(class)
    }

    /// The symbol of the class `Sub.Meta` names when a base of `Sub` has it
    /// in its body.
    fn inherited_class(&self, full: &str) -> Option<String> {
        let (class, name) = full.rsplit_once('.')?;
        let r = self.records.get(class)?;
        if r.nested.contains(name) || r.bases.is_empty() || r.binds(name) {
            return None;
        }
        let has = |b: &&String| self.records.get(*b).is_some_and(|b| b.binds(name));
        let base = r.bases.iter().find(has)?;
        let nested = &self.records.get(base)?.nested;
        let own = super::privates::own_name(base, name);
        nested.contains(name).then(|| format!("{base}.{own}"))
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
            flag: def.flag,
            custom: def.custom,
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
        let module = self.classes.get(class).map_or("", |d| &d.module);
        let name = class
            .strip_prefix(module)
            .and_then(|c| c.strip_prefix('.'))
            .unwrap_or(class);
        Err(Some(format!("{v} is not a valid {name}")))
    }
}

/// What `auto()` gives the members of an Enum class.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AutoValue {
    /// One more than the last value.
    Next,
    /// The next power of two (`Flag`).
    Bit,
    /// The name (`def _generate_next_value_(name, ...): return name`).
    Name,
    /// The name in lower case (`StrEnum`).
    Lower,
    Upper,
    /// Computed in some other way.
    Other,
}

impl AutoValue {
    /// Of the `_generate_next_value_` a class defines.
    fn of(f: &ast::StmtFunctionDef) -> AutoValue {
        let Some(name) = f.parameters.iter().next().map(|p| p.name().as_str()) else {
            return AutoValue::Other;
        };
        let body: Vec<&Stmt> = f
            .body
            .iter()
            .filter(|s| !matches!(s, Stmt::Expr(e) if matches!(*e.value, Expr::StringLiteral(_))))
            .collect();
        let [Stmt::Return(r)] = body.as_slice() else {
            return AutoValue::Other;
        };
        let is_name = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == name);
        match r.value.as_deref() {
            Some(e) if is_name(e) => AutoValue::Name,
            Some(Expr::Call(c)) if c.arguments.is_empty() => match c.func.as_ref() {
                Expr::Attribute(a) if is_name(&a.value) => match a.attr.id.as_str() {
                    "lower" => AutoValue::Lower,
                    "upper" => AutoValue::Upper,
                    _ => AutoValue::Other,
                },
                _ => AutoValue::Other,
            },
            _ => AutoValue::Other,
        }
    }
}

/// Whether the statements set `self._value_`.
fn sets_value(body: &[Stmt]) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct Sets(bool);
    impl<'a> Visitor<'a> for Sets {
        fn visit_expr(&mut self, e: &'a Expr) {
            self.0 |= matches!(e, Expr::Attribute(a)
                if a.attr.id.as_str() == "_value_" && a.ctx.is_store());
            walk_expr(self, e);
        }
    }
    let mut sets = Sets(false);
    body.iter().for_each(|s| sets.visit_stmt(s));
    sets.0
}

/// `classmethod(type.__call__)`.
fn makes_as_type(e: &Expr) -> bool {
    let Expr::Call(call) = e else { return false };
    let named = |e: &Expr, parts: &[&str]| dotted(e).is_some_and(|p| p == parts);
    named(&call.func, &["classmethod"])
        && call.arguments.keywords.is_empty()
        && matches!(&*call.arguments.args, [f] if named(f, &["type", "__call__"]))
}

/// Whether the Enum class `class` makes no member of a name of its body:
/// `_ignore_`, `__slots__`, `__private` (`_Color__private` there).
fn no_member_name(class: &str, name: &str) -> bool {
    let dunder = name.len() > 4 && name.starts_with("__") && name.ends_with("__");
    let sunder = name.len() > 2 && name.starts_with('_') && name.ends_with('_');
    // Python looks for the name of the class as it is written: `__private`
    // of a class `_Color` is a member.
    let short = class.rsplit('.').next().unwrap_or(class);
    let private = (name.strip_prefix('_'))
        .and_then(|n| n.strip_prefix(short)?.strip_prefix("__"))
        .is_some_and(|n| !n.is_empty() && !n.ends_with("__"));
    dunder || sunder || private
}

/// Whether an Enum class makes no member of a name with this value: a
/// function, or a call that says so.
fn no_member_value(v: &Expr, methods: &[&str]) -> bool {
    match v {
        Expr::Lambda(_) => true,
        Expr::Name(n) => methods.contains(&n.id.as_str()),
        Expr::Call(c) => dotted(&c.func).is_some_and(|d| {
            matches!(
                d.as_slice(),
                ["property" | "staticmethod" | "classmethod"]
                    | [.., "nonmember" | "cached_property"]
            )
        }),
        _ => false,
    }
}

fn written_name(e: &Expr) -> Option<String> {
    match literal(e) {
        Some(Lit::Str(s)) => Some(s),
        _ => None,
    }
}

/// The value of an expression of literals and names of the class body
/// before it (`RW = R | W`, `HIGH = LOW + 1`).
fn folded(e: &Expr, known: &BTreeMap<String, Option<Lit>>) -> Option<Lit> {
    let int = |e: &Expr| match folded(e, known) {
        Some(Lit::Int(i)) => Some(i),
        _ => None,
    };
    match e {
        Expr::Name(n) => known.get(n.id.as_str())?.clone(),
        Expr::Tuple(t) => t
            .elts
            .iter()
            .map(|e| folded(e, known))
            .collect::<Option<Vec<_>>>()
            .map(Lit::Tuple),
        Expr::BinOp(b) => {
            let (l, r) = (int(&b.left)?, int(&b.right)?);
            Some(Lit::Int(match b.op {
                ast::Operator::BitOr => l | r,
                ast::Operator::BitAnd => l & r,
                ast::Operator::BitXor => l ^ r,
                ast::Operator::Add => l.checked_add(r)?,
                ast::Operator::Sub => l.checked_sub(r)?,
                ast::Operator::Mult => l.checked_mul(r)?,
                ast::Operator::LShift if l >= 0 && (0..32).contains(&r) => {
                    l.checked_mul(1i64 << r)?
                }
                _ => return None,
            }))
        }
        _ => literal(e),
    }
}

/// Members of an Enum class body, with `auto()` values and aliases. `made`:
/// the class computes the values of its members from what is written.
fn members(
    kind: EnumKind,
    auto: AutoValue,
    made: bool,
    choices: bool,
    c: &ast::StmtClassDef,
    body: &[&Stmt],
) -> Vec<MemberDef> {
    let mut out: Vec<MemberDef> = Vec::new();
    // Values that are not literals, as written: the same one twice is an
    // alias, others are taken to be different members.
    let mut written: Vec<(ComparableExpr, String)> = Vec::new();
    let mut last_int: Option<i64> = Some(0);
    let mut high: Option<i64> = Some(0);
    let mut known: BTreeMap<String, Option<Lit>> = BTreeMap::new();
    let methods: Vec<&str> = body
        .iter()
        .filter_map(|s| match s {
            Stmt::FunctionDef(f) => Some(f.name.id.as_str()),
            _ => None,
        })
        .collect();
    let named = body.iter().flat_map(|stmt| match stmt {
        Stmt::Assign(a) => unpacked(a),
        Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
            (Expr::Name(n), Some(v)) => vec![(n.id.as_str(), v.as_ref())],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    });
    let mut ignored: Vec<String> = Vec::new();
    for (target, value) in named {
        if target == "_ignore_" {
            ignored = match literal(value) {
                Some(Lit::Str(s)) => s
                    .replace(',', " ")
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
                _ => match value {
                    Expr::List(l) => l.elts.iter().filter_map(written_name).collect(),
                    Expr::Tuple(t) => t.elts.iter().filter_map(written_name).collect(),
                    _ => Vec::new(),
                },
            };
        }
        if no_member_name(super::privates::written(&c.name), target)
            || no_member_value(value, &methods)
            || ignored.iter().any(|n| n == target)
        {
            continue;
        }
        // `A = member(1)`.
        let value = match value {
            Expr::Call(c)
                if dotted(&c.func).is_some_and(|d| d.last() == Some(&"member"))
                    && c.arguments.args.len() == 1 =>
            {
                &c.arguments.args[0]
            }
            v => v,
        };
        let target = target.to_owned();
        let (value, label) = match choice(value).filter(|_| choices) {
            Some((value, label)) => (
                value,
                Some(match literal(label) {
                    Some(Lit::Str(s)) => Label::Text(s),
                    _ => {
                        let at = ruff_text_size::Ranged::range(label);
                        Label::Expr(at.start().into(), at.end().into())
                    }
                }),
            ),
            None => (value, None),
        };
        let lit = if is_auto(value) {
            match auto {
                AutoValue::Name => Some(Lit::Str(target.clone())),
                AutoValue::Lower => Some(Lit::Str(target.to_lowercase())),
                AutoValue::Upper => Some(Lit::Str(target.to_uppercase())),
                AutoValue::Next => last_int.and_then(|i| i.checked_add(1)).map(Lit::Int),
                AutoValue::Bit => high.and_then(|h| match h {
                    0 => Some(Lit::Int(1)),
                    h => (1i64 << (63 - h.leading_zeros()))
                        .checked_mul(2)
                        .map(Lit::Int),
                }),
                AutoValue::Other => None,
            }
        } else {
            folded(value, &known)
        };
        known.insert(target.clone(), lit.clone());
        // IntEnum/StrEnum convert values with int()/str(); keep only exact types.
        let lit = match (kind, lit) {
            (EnumKind::Int, Some(Lit::Int(i))) => Some(Lit::Int(i)),
            (EnumKind::Int, _) => None,
            (EnumKind::Str, Some(Lit::Str(s))) => Some(Lit::Str(s)),
            (EnumKind::Str, _) => None,
            (EnumKind::Plain | EnumKind::Other, l) => l,
        };
        last_int = match &lit {
            Some(Lit::Int(i)) => Some(*i),
            _ => None,
        };
        high = match (&lit, high) {
            (Some(Lit::Int(i)), Some(h)) if *i >= 0 => Some(h.max(*i)),
            _ => None,
        };
        let lit = lit.filter(|_| !made);
        let expr = (lit.is_none() && !is_auto(value) && !names_in_class(c, value)).then_some(value);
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
            label,
        });
    }
    out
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

/// The classes at the top of a module and those in their bodies, by symbol,
/// with the names the body around one binds before it.
fn classes_of<'a>(
    module: &str,
    body: &'a [Stmt],
) -> Vec<(String, &'a ast::StmtClassDef, Option<LocalScope>)> {
    fn inner<'a>(
        symbol: &str,
        top: &'a [Stmt],
        c: &'a ast::StmtClassDef,
        out: &mut Vec<(String, &'a ast::StmtClassDef, Option<LocalScope>)>,
    ) {
        let body = super::class_statements(c, top);
        let mut around = LocalScope::default();
        for s in &body {
            if let Stmt::ClassDef(i) = s {
                let name = i.name.id.as_str();
                let same =
                    |s: &&&Stmt| matches!(s, Stmt::ClassDef(o) if o.name.id.as_str() == name);
                if body.iter().filter(same).count() == 1 {
                    let own = super::privates::symbol_in(symbol, &i.name);
                    out.push((own.clone(), i, Some(around.clone())));
                    inner(&own, top, i, out);
                    around.classes.insert(name.to_owned(), own);
                }
            }
            around.names.extend(names_bound_in(s));
        }
    }
    let mut out = Vec::new();
    for s in super::effective_body(body) {
        if let Stmt::ClassDef(c) = s {
            let symbol = format!("{module}.{}", c.name.id);
            out.push((symbol.clone(), c, None));
            inner(&symbol, body, c, &mut out);
        }
    }
    out
}

/// The names a statement binds in the scope it is in, those of its blocks
/// too; with `ANY_NAME` when it may bind others.
pub(super) fn names_bound_in(stmt: &Stmt) -> std::collections::BTreeSet<String> {
    use ruff_python_ast::visitor::{
        Visitor, walk_except_handler, walk_expr, walk_pattern, walk_stmt,
    };
    #[derive(Default)]
    struct Bound(std::collections::BTreeSet<String>);
    impl<'a> Visitor<'a> for Bound {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            match s {
                Stmt::FunctionDef(f) => {
                    self.0.insert(f.name.id.to_string());
                }
                Stmt::ClassDef(c) => {
                    self.0.insert(c.name.id.to_string());
                }
                Stmt::Import(i) => self.0.extend(i.names.iter().map(|a| match &a.asname {
                    Some(n) => n.id.to_string(),
                    None => a.name.id.split('.').next().unwrap_or_default().to_owned(),
                })),
                Stmt::ImportFrom(f) => {
                    let names = f.names.iter();
                    self.0
                        .extend(names.map(|a| a.asname.as_ref().unwrap_or(&a.name).id.to_string()));
                }
                Stmt::AnnAssign(a) if a.value.is_none() => {}
                Stmt::AnnAssign(a) => self.visit_expr(&a.target),
                Stmt::Assign(a) => a.targets.iter().for_each(|t| self.visit_expr(t)),
                _ => walk_stmt(self, s),
            }
        }
        fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
            let ast::ExceptHandler::ExceptHandler(e) = h;
            self.0.extend(e.name.iter().map(|n| n.id.to_string()));
            walk_except_handler(self, h);
        }
        fn visit_pattern(&mut self, p: &'a ast::Pattern) {
            let name = match p {
                ast::Pattern::MatchAs(m) => m.name.as_ref(),
                ast::Pattern::MatchStar(m) => m.name.as_ref(),
                ast::Pattern::MatchMapping(m) => m.rest.as_ref(),
                _ => None,
            };
            self.0.extend(name.map(|n| n.id.to_string()));
            walk_pattern(self, p);
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                Expr::Name(n) if n.ctx == ast::ExprContext::Store => {
                    self.0.insert(n.id.to_string());
                }
                Expr::Lambda(_)
                | Expr::ListComp(_)
                | Expr::SetComp(_)
                | Expr::DictComp(_)
                | Expr::Generator(_) => {}
                Expr::Call(c)
                    if matches!(&*c.func, Expr::Name(f)
                        if matches!(f.id.as_str(), "locals" | "vars" | "exec")) =>
                {
                    self.0.insert(ANY_NAME.to_owned());
                    walk_expr(self, e);
                }
                _ => walk_expr(self, e),
            }
        }
    }
    let mut b = Bound::default();
    b.visit_stmt(stmt);
    b.0
}

/// Whether a statement binds `name` in the scope it is in.
fn binds_name(s: &Stmt, name: &str) -> bool {
    match s {
        Stmt::FunctionDef(f) => f.name.id.as_str() == name,
        Stmt::ClassDef(c) => c.name.id.as_str() == name,
        Stmt::Pass(_) => false,
        Stmt::Expr(e) if e.value.is_string_literal_expr() => false,
        _ => names_bound_in(s).contains(name),
    }
}

/// What the names of an assignment with several targets, or with a tuple of
/// them, get: `A = B = 1`, `A, B = 1, 2`.
fn unpacked(a: &ast::StmtAssign) -> Vec<(&str, &Expr)> {
    let mut out = Vec::new();
    for t in &a.targets {
        match (t, a.value.as_ref()) {
            (Expr::Name(n), v) => out.push((n.id.as_str(), v)),
            (
                Expr::Tuple(ast::ExprTuple { elts: to, .. })
                | Expr::List(ast::ExprList { elts: to, .. }),
                Expr::Tuple(ast::ExprTuple { elts: from, .. })
                | Expr::List(ast::ExprList { elts: from, .. }),
            ) if to.len() == from.len()
                && !from.iter().chain(to).any(|e| matches!(e, Expr::Starred(_))) =>
            {
                out.extend(to.iter().zip(from).filter_map(|(t, v)| match t {
                    Expr::Name(n) => Some((n.id.as_str(), v)),
                    _ => None,
                }));
            }
            _ => {}
        }
    }
    out
}

/// Leaves out of the values read from one expression those that statements
/// of the class body change after it (`codes = {}`, then `codes[k] = v` in a
/// loop), and those computed from them: the body has to run for them.
fn changed_in_body(def: &mut RecordDef, body: &[&Stmt]) {
    if def.class_exprs.is_empty() {
        return;
    }
    let mut changed: std::collections::BTreeSet<String> = body
        .iter()
        .flat_map(|s| super::eval::class_spaces::names_changed_by(s))
        .filter(|n| def.class_exprs.contains_key(n))
        .collect();
    while !changed.is_empty() {
        def.class_exprs.retain(|n, _| !changed.contains(n));
        let from = |s: &&&Stmt| match s {
            Stmt::Assign(a) => expr_names(&a.value).iter().any(|n| changed.contains(n)),
            Stmt::AnnAssign(a) => {
                let value = a.value.iter();
                value
                    .flat_map(|e| expr_names(e))
                    .any(|n| changed.contains(&n))
            }
            _ => false,
        };
        let next = body.iter().filter(from).flat_map(|s| names_bound_in(s));
        changed = next.filter(|n| def.class_exprs.contains_key(n)).collect();
    }
}

/// Keeps of what the statements of a class body bind each name to only the
/// last: `run = staticmethod(run)` after the `def`, a method after a value
/// of its name, a name bound again in a block that may not run.
fn last_bindings(def: &mut RecordDef, body: &[&Stmt]) {
    let mut last: BTreeMap<String, &Stmt> = BTreeMap::new();
    for s in body {
        for n in names_bound_in(s) {
            last.insert(n, s);
        }
    }
    for (name, s) in last {
        // `run = staticmethod(run)`: the kind it gives the method.
        let wrapped = |a: &ast::StmtAssign| {
            let Expr::Call(c) = a.value.as_ref() else {
                return None;
            };
            let ([Expr::Name(x)], true) = (&*c.arguments.args, c.arguments.keywords.is_empty())
            else {
                return None;
            };
            let kind = dotted(&c.func)?;
            (x.id.as_str() == name && a.targets.len() == 1)
                .then(|| match kind.as_slice() {
                    [k @ ("staticmethod" | "classmethod" | "property")] => Some((*k).to_owned()),
                    _ => None,
                })
                .flatten()
        };
        let simple = match s {
            Stmt::Assign(a) => {
                a.targets.iter().any(|t| matches!(t, Expr::Name(_))) || !unpacked(a).is_empty()
            }
            Stmt::AnnAssign(_) => true,
            _ => false,
        };
        match s {
            Stmt::FunctionDef(_) => {
                def.class_attrs.remove(&name);
                def.class_exprs.remove(&name);
                def.method_aliases.remove(&name);
            }
            Stmt::ClassDef(_) => {
                def.class_attrs.remove(&name);
                def.class_exprs.remove(&name);
                def.method_aliases.remove(&name);
                if let Some(kind) = def.methods.get_mut(&name) {
                    *kind = REBOUND.into();
                }
                def.nested.insert(name);
            }
            _ => {
                if !simple {
                    def.class_attrs.remove(&name);
                    def.class_exprs.remove(&name);
                    def.method_aliases.remove(&name);
                }
                if let Some(kind) = def.methods.get_mut(&name) {
                    let once = match s {
                        Stmt::Assign(a) if kind.is_empty() => wrapped(a),
                        _ => None,
                    };
                    *kind = once.unwrap_or_else(|| REBOUND.into());
                    if kind == REBOUND && name.starts_with("__") && name.ends_with("__") {
                        def.opaque.get_or_insert_with(|| {
                            format!("{name} given another value after its def")
                        });
                    }
                }
            }
        }
    }
}

/// Whether a statement of the body of `c` that ends before `at` binds
/// `name`.
fn bound_before(c: &ast::StmtClassDef, top: &[Stmt], name: &str, at: u32) -> bool {
    times_bound(c, top, name, at) > 0
}

/// How many statements of the body of `c` that end before `at` bind `name`.
fn times_bound(c: &ast::StmtClassDef, top: &[Stmt], name: &str, at: u32) -> usize {
    use ruff_text_size::Ranged;
    let times = |s: &Stmt| {
        if u32::from(s.range().end()) > at || !binds_name(s, name) {
            return 0;
        }
        match s {
            Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::FunctionDef(_) | Stmt::ClassDef(_) => 1,
            // One that may not run, or not once.
            _ => 2,
        }
    };
    super::class_statements(c, top).into_iter().map(times).sum()
}

/// What a name read by the expression `e` in the body of a class in `body`
/// is, for a name the body binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InBody {
    /// Not bound yet: the module's.
    Later,
    /// Bound once, before `e`.
    Once,
    /// A class of the body, whatever the name is bound to after `e`
    /// (`Missing = Missing()`).
    Class,
    /// A method of the body, whatever the name is bound to after `e`
    /// (`run = traced(run)`).
    Def,
    /// Bound more than once, or in a statement that may not run.
    Again,
    /// Read in a scope of its own, or not in a class.
    Open,
}

/// Whether `e`, an expression of the body of the class `rec`, reads a name
/// the body binds more than once or in an `if`.
pub(super) fn reads_rebound(rec: &RecordDef, module: &[Stmt], e: &Expr) -> bool {
    expr_names(e)
        .iter()
        .any(|n| rec.body_names.contains(n) && name_in_body(module, n, e) == InBody::Again)
}

pub(super) fn name_in_body(module: &[Stmt], name: &str, e: &Expr) -> InBody {
    name_in_class(super::effective_body(module), module, name, e)
}

fn name_in_class(body: Vec<&Stmt>, top: &[Stmt], name: &str, e: &Expr) -> InBody {
    use ruff_text_size::Ranged;
    let at = e.range();
    let class = body.into_iter().find_map(|s| match s {
        Stmt::ClassDef(c) if c.range().contains_range(at) => Some(c),
        _ => None,
    });
    let Some(c) = class else {
        return InBody::Open;
    };
    let body = super::class_statements(c, top);
    if body
        .iter()
        .any(|s| matches!(s, Stmt::ClassDef(i) if i.range().contains_range(at)))
    {
        return name_in_class(body, top, name, e);
    }
    if has_own_scope(e) {
        return InBody::Open;
    }
    let before = times_bound(c, top, name, at.start().into());
    let first = body
        .iter()
        .find(|s| s.range().end() <= at.start() && binds_name(s, name));
    match (before, times_bound(c, top, name, c.range().end().into())) {
        (0, _) => InBody::Later,
        (1, _) if matches!(first, Some(Stmt::ClassDef(_))) => InBody::Class,
        (1, _) if matches!(first, Some(Stmt::FunctionDef(f)) if f.decorator_list.is_empty()) => {
            InBody::Def
        }
        (1, 1) => InBody::Once,
        _ => InBody::Again,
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

/// The names a statement at the top of a module gives a value of its own.
fn names_bound_by(stmt: &Stmt) -> Vec<String> {
    let name = |e: &Expr| match e {
        Expr::Name(n) => Some(n.id.to_string()),
        _ => None,
    };
    match stmt {
        Stmt::Assign(a) => a.targets.iter().filter_map(name).collect(),
        Stmt::AnnAssign(a) if a.value.is_some() => name(&a.target).into_iter().collect(),
        Stmt::FunctionDef(d) => vec![d.name.id.to_string()],
        Stmt::ClassDef(d) => vec![d.name.id.to_string()],
        _ => Vec::new(),
    }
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
/// The names the imports inside a function bind, with what they stand for.
pub fn local_aliases(
    parsed: &ParsedModule,
    module: &str,
    def: &ast::StmtFunctionDef,
) -> BTreeMap<String, String> {
    struct Imports<'a>(&'a str, bool, BTreeMap<String, String>);
    impl ruff_python_ast::visitor::Visitor<'_> for Imports<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    self.2.extend(import_aliases(self.0, self.1, stmt));
                }
                _ => ruff_python_ast::visitor::walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, _: &Expr) {}
    }
    let mut found = Imports(module, is_package(parsed), BTreeMap::new());
    ruff_python_ast::visitor::Visitor::visit_body(&mut found, &def.body);
    found.2
}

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

/// Classes of `abc` and `typing` that add no behavior to the classes they are
/// bases of.
pub(super) const LINE_ENDS: [&str; 3] = ["abc.ABC", "typing.Generic", "typing.Protocol"];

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotations_of_dataclasses_are_read_as_dataclasses_reads_them() {
        for ann in [
            "InitVar",
            "InitVar[int]",
            "dataclasses.InitVar[int]",
            "\"InitVar[int]\"",
            "'dc.InitVar'",
        ] {
            assert!(annotated_as(ann, "InitVar"), "{ann}");
        }
        for ann in ["int", "list[InitVar]", "MyInitVar", "InitVars[int]", ""] {
            assert!(!annotated_as(ann, "InitVar"), "{ann}");
        }
    }
}
