//! Classes of the standard library written in Python that classes of the
//! analyzed code derive from: `collections.UserDict`, `UserList`, the
//! abstract classes of `collections.abc` with the methods they give, and
//! `dict`, `list` and `set` with those of `collections` made of them. The
//! simulation runs their code (`library/*.py`) like analyzed code; the
//! static analysis does not see it.

use crate::fast::HashMap;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use ruff_python_ast::{AnyNodeRef, StmtFunctionDef};

use super::enums::{EnumIndex, RecordDef};
use super::{ParsedModule, Scope, Side, index_defs, index_scopes, scope_root};

/// The module of the abstract classes. `collections.abc.Mapping` as code
/// names it stays a class outside: only a class derived from it has it.
pub const ABSTRACT: &str = "_collections_abc";

/// Its classes.
const ABSTRACT_CLASSES: &[&str] = &[
    "AsyncGenerator",
    "AsyncIterable",
    "AsyncIterator",
    "Awaitable",
    "ByteString",
    "Callable",
    "Collection",
    "Container",
    "Coroutine",
    "Generator",
    "Hashable",
    "ItemsView",
    "Iterable",
    "Iterator",
    "KeysView",
    "Mapping",
    "MappingView",
    "MutableMapping",
    "MutableSequence",
    "MutableSet",
    "Reversible",
    "Sequence",
    "Set",
    "Sized",
    "ValuesView",
];

/// Its classes that can be used as they are. Code may name `collections`,
/// which stays a module outside but for them.
const CLASSES: &[&str] = &[
    "collections.ChainMap",
    "collections.UserDict",
    "collections.UserList",
    "inspect.BoundArguments",
    "inspect.Parameter",
    "inspect.Signature",
    "json.JSONEncoder",
    MODEL_ERROR,
];
const CONCRETE: &str = "_collections_user";
const INSPECT: &str = "_inspect";

/// The base class of pydantic models whose fields are all known, and what
/// it raises for values it refuses.
const PYDANTIC: &str = "_pydantic";
const PYDANTIC_ERRORS: &str = "_pydantic_errors";
pub const MODEL: &str = "_pydantic.BaseModel";
pub const MODEL_INIT: &str = "_pydantic.BaseModel.__init__";
pub const MODEL_INFO: &str = "_pydantic.ValidationInfo";
pub const MODEL_ERROR: &str = "pydantic.ValidationError";
const JSON: &str = "_json";

/// Whether an index is past the items of a sequence of unknown length.
pub const PAST_ITEMS: &str = "_collections_abc._past_items";

/// The module of functions the simulation calls itself.
const FUNCTIONS: &str = "_functions";

/// The module of the functions of `heapq` and `bisect`, and of others that
/// only work on lists.
const ALGORITHMS: &str = "_algorithms";

/// The function of the library that stands for one of the standard library
/// the analyzed code calls.
pub fn algorithm(callee: &str) -> Option<String> {
    const HEAPQ: &[&str] = &[
        "heappush",
        "heappop",
        "heapreplace",
        "heappushpop",
        "heapify",
        "nsmallest",
        "nlargest",
        "merge",
    ];
    const BISECT: &[&str] = &["bisect_left", "bisect_right", "insort_left", "insort_right"];
    let (module, name) = callee.split_once('.')?;
    let name = match (module, name) {
        ("bisect", "bisect") => "bisect_right",
        ("bisect", "insort") => "insort_right",
        ("bisect", name) if BISECT.contains(&name) => name,
        ("heapq", name) if HEAPQ.contains(&name) => name,
        ("os", "path.commonprefix") | ("posixpath", "commonprefix") => "commonprefix",
        _ => return None,
    };
    Some(format!("{ALGORITHMS}.{name}"))
}

/// The module of the builtin containers as base classes, and its classes
/// with the names code knows them by.
const BUILTINS: &str = "_builtins";
pub const CONTAINER_PREFIX: &str = "_builtins.";
const CONTAINERS: &[(&str, &str)] = &[
    ("_builtins.dict_", "dict"),
    ("_builtins.list_", "list"),
    ("_builtins.set_", "set"),
    ("_builtins.OrderedDict", "collections.OrderedDict"),
    ("_builtins.defaultdict", "collections.defaultdict"),
];

/// The attribute of an object of these classes with what the container
/// itself keeps.
pub const HELD: &str = "__held__";

/// The container a class of the analyzed code derives from when it names
/// `name` as its base.
fn container(name: &str) -> Option<&'static str> {
    let name = match name {
        "typing.Dict" => "dict",
        "typing.List" => "list",
        "typing.Set" => "set",
        "typing.OrderedDict" => "collections.OrderedDict",
        "typing.DefaultDict" => "collections.defaultdict",
        name => name,
    };
    let found = CONTAINERS.iter().find(|(_, n)| *n == name);
    found.map(|(class, _)| *class)
}

/// `iter(function, sentinel)`.
pub const ITER_UNTIL: &str = "_functions.iter_until";

/// The class of `property(...)` as a value.
pub const PROPERTY: &str = "_functions.property";

/// The classes of `staticmethod(f)` and `classmethod(f)` as values.
pub const STATICMETHOD: &str = "_functions.staticmethod";
pub const CLASSMETHOD: &str = "_functions.classmethod";

/// The class of `functools.cached_property(f)` as a value.
pub const CACHED_PROPERTY: &str = "_functions.cached_property";

/// Those of what Python adds to the `__dict__` of a class.
pub const GETSET: &str = "_functions.getset_descriptor";
pub const ABC_DATA: &str = "_functions._abc_data";

/// What a name in `__slots__` is in the `__dict__` of its class.
pub const MEMBER: &str = "_functions.member_descriptor";

/// `object.__dict__["__init_subclass__"]`.
pub const CLASS_SLOT: &str = "_functions.classmethod_descriptor";

/// `made` of this class is what `classmethod(type.__call__)` is.
pub const TYPE_CALL: &str = "_functions.type_call";

/// What a metaclass gets under `__classcell__`.
pub const CELL: &str = "_functions.cell";

/// Whether a class of the library stands for a builtin container.
pub fn is_container(class: &str) -> bool {
    CONTAINERS.iter().any(|(own, _)| *own == class)
}

/// The builtin class whose objects `class` models.
pub fn builtin_of(class: &str) -> Option<&'static str> {
    match class {
        PROPERTY => Some("property"),
        STATICMETHOD => Some("staticmethod"),
        CLASSMETHOD => Some("classmethod"),
        CACHED_PROPERTY => Some("cached_property"),
        GETSET => Some("getset_descriptor"),
        MEMBER => Some("member_descriptor"),
        ABC_DATA => Some("_abc_data"),
        CLASS_SLOT => Some("classmethod_descriptor"),
        CELL => Some("cell"),
        SINGLEDISPATCH | DISPATCHED => Some("function"),
        SINGLEDISPATCHMETHOD => Some("singledispatchmethod"),
        class => CONTAINERS
            .iter()
            .find(|(c, _)| *c == class)
            .map(|(_, name)| *name),
    }
}

/// What `functools.singledispatch` and `singledispatchmethod` make, and a
/// method of the latter as an object has it.
pub const SINGLEDISPATCH: &str = "_functions.singledispatch";
pub const SINGLEDISPATCHMETHOD: &str = "_functions.singledispatchmethod";
const DISPATCHED: &str = "_functions.dispatched_method";

/// `functools.partial` of a class or an object.
pub const PARTIAL: &str = "_functions.partial";

struct Library {
    modules: BTreeMap<String, ParsedModule>,
    scopes: Vec<Scope>,
    index: HashMap<String, usize>,
    enums: EnumIndex,
}

static LIBRARY: LazyLock<Library> = LazyLock::new(|| {
    let mut modules = BTreeMap::new();
    let (mut scopes, mut callables) = (Vec::new(), BTreeMap::new());
    for (name, scope, text) in [
        (
            ABSTRACT,
            ABSTRACT,
            include_str!("library/_collections_abc.py"),
        ),
        (
            CONCRETE,
            "collections",
            include_str!("library/_collections_user.py"),
        ),
        (INSPECT, "inspect", include_str!("library/_inspect.py")),
        (JSON, "json", include_str!("library/_json.py")),
        (PYDANTIC, PYDANTIC, include_str!("library/_pydantic.py")),
        (
            PYDANTIC_ERRORS,
            "pydantic",
            include_str!("library/_pydantic_errors.py"),
        ),
        (FUNCTIONS, FUNCTIONS, include_str!("library/_functions.py")),
        (BUILTINS, BUILTINS, include_str!("library/_builtins.py")),
        (
            ALGORITHMS,
            ALGORITHMS,
            include_str!("library/_algorithms.py"),
        ),
    ] {
        let parsed = ruff_python_parser::parse_module(text).expect("the library is valid Python");
        let module = ParsedModule::new(format!("<{name}>"), text.to_owned(), parsed);
        index_defs(
            &module.ast.body,
            scope,
            &module,
            name,
            &mut Vec::new(),
            &mut HashMap::default(),
            &mut callables,
            &mut scopes,
            Side::After,
        );
        modules.insert(name.to_owned(), module);
    }
    let mut enums = EnumIndex::build_library(&modules);
    for public in CLASSES {
        let (of, class) = public.rsplit_once('.').unwrap_or(("", public));
        let module = match of {
            "inspect" => INSPECT,
            "json" => JSON,
            "pydantic" => PYDANTIC_ERRORS,
            _ => CONCRETE,
        };
        let own = enums.records.remove(&format!("{module}.{class}"));
        enums.records.extend(own.map(|r| ((*public).to_owned(), r)));
    }
    Library {
        enums,
        index: index_scopes(&scopes),
        modules,
        scopes,
    }
});

/// The class of the library a base class of the analyzed code names.
pub fn base(full: &str) -> Option<String> {
    if let Some(class) = container(full) {
        return Some(class.to_owned());
    }
    if full == "json.encoder.JSONEncoder" {
        return Some("json.JSONEncoder".to_owned());
    }
    let short = full
        .strip_prefix("collections.abc.")
        .or_else(|| full.strip_prefix("typing."))?;
    let short = if short == "AbstractSet" { "Set" } else { short };
    let known = full != "typing.Set" && ABSTRACT_CLASSES.contains(&short);
    known.then(|| format!("{ABSTRACT}.{short}"))
}

/// The abstract class of the library a symbol is, without its module.
pub fn abstract_class(symbol: &str) -> Option<&str> {
    let short = symbol.strip_prefix(ABSTRACT)?.strip_prefix('.')?;
    ABSTRACT_CLASSES.contains(&short).then_some(short)
}

/// Whether a symbol may be one of the library.
fn holds(symbol: &str) -> bool {
    [
        "_collections_abc.",
        "collections.ChainMap",
        "collections.User",
        "inspect.BoundArguments",
        "inspect.Parameter",
        "inspect.Signature",
        "json.JSONEncoder",
        "_functions.",
        "_builtins.",
        "_algorithms.",
        "_pydantic.",
        "_pydantic_errors.",
        MODEL_ERROR,
    ]
    .iter()
    .any(|start| symbol.starts_with(start))
}

pub fn record(symbol: &str) -> Option<&'static RecordDef> {
    let class = CLASSES.contains(&symbol)
        || builtin_of(symbol).is_some()
        || matches!(symbol, PARTIAL | MODEL | MODEL_INFO | TYPE_CALL)
        || abstract_class(symbol).is_some();
    class.then(|| LIBRARY.enums.module_record(symbol)).flatten()
}

/// The index of the names in a module of the library.
pub fn names_of(module: &str) -> Option<&'static EnumIndex> {
    is_module(module).then(|| &LIBRARY.enums)
}

pub fn function(
    symbol: &str,
) -> Option<(
    &'static StmtFunctionDef,
    AnyNodeRef<'static>,
    &'static ParsedModule,
)> {
    let library = holds(symbol).then(|| &*LIBRARY)?;
    let scope = &library.scopes[*library.index.get(symbol)?];
    let module = library.modules.get(&scope.module)?;
    match scope_root(&module.ast, scope)? {
        root @ AnyNodeRef::StmtFunctionDef(def) => Some((def, root, module)),
        _ => None,
    }
}

pub fn is_method(symbol: &str) -> bool {
    let of_module = [
        "_functions.",
        "_builtins.",
        "_algorithms.",
        "_pydantic.",
        "_pydantic_errors.",
    ]
    .iter()
    .any(|m| symbol.starts_with(m))
        && symbol.matches('.').count() == 1;
    !of_module && symbol != PAST_ITEMS && function(symbol).is_some()
}

pub fn module_of(symbol: &str) -> Option<&'static str> {
    let library = holds(symbol).then(|| &*LIBRARY)?;
    let scope = &library.scopes[*library.index.get(symbol)?];
    Some(&scope.module)
}

pub fn module(name: &str) -> Option<&'static ParsedModule> {
    is_module(name).then(|| LIBRARY.modules.get(name))?
}

fn is_module(name: &str) -> bool {
    matches!(
        name,
        ABSTRACT
            | CONCRETE
            | FUNCTIONS
            | BUILTINS
            | ALGORITHMS
            | INSPECT
            | JSON
            | PYDANTIC
            | PYDANTIC_ERRORS
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_has_its_classes() {
        for c in ABSTRACT_CLASSES {
            let symbol = format!("{ABSTRACT}.{c}");
            let r = record(&symbol).unwrap_or_else(|| panic!("{symbol}"));
            assert!(r.opaque.is_none() && r.mro, "{symbol}: {:?}", r.opaque);
            assert_eq!(base(&format!("collections.abc.{c}")), Some(symbol));
        }
        for c in CLASSES {
            let r = record(c).unwrap_or_else(|| panic!("{c}"));
            assert!(r.opaque.is_none() && r.mro, "{c}: {:?}", r.opaque);
            assert!(is_method(&format!("{c}.__init__")));
        }
        assert_eq!(
            LIBRARY.enums.records.len(),
            ABSTRACT_CLASSES.len() + CLASSES.len() + CONTAINERS.len() + 16
        );
        for (class, name) in CONTAINERS {
            let r = record(class).unwrap_or_else(|| panic!("{class}"));
            assert!(r.opaque.is_none() && r.mro, "{class}: {:?}", r.opaque);
            assert_eq!(
                (base(name).as_deref(), builtin_of(class)),
                (Some(*class), Some(*name))
            );
        }
        assert!(record(PROPERTY).is_some_and(|r| r.opaque.is_none()));
        assert!(record("collections.abc.Mapping").is_none());
        assert_eq!(base("typing.Set").as_deref(), Some("_builtins.set_"));
        assert_eq!(base("collections.abc.Buffer"), None);
        assert!(function(ITER_UNTIL).is_some() && !is_method(ITER_UNTIL));
        for f in [
            "heapq.heappush",
            "heapq.merge",
            "bisect.insort",
            "os.path.commonprefix",
        ] {
            assert!(algorithm(f).is_some_and(|f| function(&f).is_some() && !is_method(&f)));
        }
        assert_eq!(algorithm("heapq.nothing"), None);
    }
}
