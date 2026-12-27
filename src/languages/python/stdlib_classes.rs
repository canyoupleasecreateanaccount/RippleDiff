//! Generated from CPython 3.13: which classes of the standard library are
//! subclasses of others, also by registration and by the methods they have.

/// Classes by name, each with those `issubclass` finds it derived from
/// (without itself and `object`), sorted by name.
pub const STDLIB_CLASSES: &[(&str, &str)] = &[
    ("NoneType", "collections.abc.Hashable"),
    (
        "bool",
        "collections.abc.Hashable int numbers.Complex numbers.Integral numbers.Number numbers.Rational numbers.Real",
    ),
    (
        "bytearray",
        "collections.abc.Buffer collections.abc.ByteString collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.MutableSequence collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    (
        "bytes",
        "collections.abc.Buffer collections.abc.ByteString collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    ("classmethod", "collections.abc.Hashable"),
    (
        "collections.ChainMap",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Mapping collections.abc.MutableMapping collections.abc.Sized",
    ),
    (
        "collections.Counter",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Mapping collections.abc.MutableMapping collections.abc.Reversible collections.abc.Sized dict",
    ),
    (
        "collections.OrderedDict",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Mapping collections.abc.MutableMapping collections.abc.Reversible collections.abc.Sized dict",
    ),
    (
        "collections.UserDict",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Mapping collections.abc.MutableMapping collections.abc.Sized",
    ),
    (
        "collections.UserList",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.MutableSequence collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    (
        "collections.UserString",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    (
        "collections.abc.AsyncGenerator",
        "collections.abc.AsyncIterable collections.abc.AsyncIterator collections.abc.Hashable",
    ),
    ("collections.abc.AsyncIterable", "collections.abc.Hashable"),
    (
        "collections.abc.AsyncIterator",
        "collections.abc.AsyncIterable collections.abc.Hashable",
    ),
    ("collections.abc.Awaitable", "collections.abc.Hashable"),
    ("collections.abc.Buffer", "collections.abc.Hashable"),
    (
        "collections.abc.ByteString",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    ("collections.abc.Callable", "collections.abc.Hashable"),
    (
        "collections.abc.Collection",
        "collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Sized",
    ),
    ("collections.abc.Container", "collections.abc.Hashable"),
    (
        "collections.abc.Coroutine",
        "collections.abc.Awaitable collections.abc.Hashable",
    ),
    (
        "collections.abc.Generator",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
    ("collections.abc.Hashable", ""),
    (
        "collections.abc.ItemsView",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.MappingView collections.abc.Set collections.abc.Sized",
    ),
    ("collections.abc.Iterable", "collections.abc.Hashable"),
    (
        "collections.abc.Iterator",
        "collections.abc.Hashable collections.abc.Iterable",
    ),
    (
        "collections.abc.KeysView",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.MappingView collections.abc.Set collections.abc.Sized",
    ),
    (
        "collections.abc.Mapping",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Sized",
    ),
    (
        "collections.abc.MappingView",
        "collections.abc.Hashable collections.abc.Sized",
    ),
    (
        "collections.abc.MutableMapping",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Mapping collections.abc.Sized",
    ),
    (
        "collections.abc.MutableSequence",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    (
        "collections.abc.MutableSet",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Set collections.abc.Sized",
    ),
    (
        "collections.abc.Reversible",
        "collections.abc.Hashable collections.abc.Iterable",
    ),
    (
        "collections.abc.Sequence",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sized",
    ),
    (
        "collections.abc.Set",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Sized",
    ),
    ("collections.abc.Sized", "collections.abc.Hashable"),
    (
        "collections.abc.ValuesView",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.MappingView collections.abc.Sized",
    ),
    (
        "collections.defaultdict",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Mapping collections.abc.MutableMapping collections.abc.Reversible collections.abc.Sized dict",
    ),
    (
        "collections.deque",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.MutableSequence collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    (
        "complex",
        "collections.abc.Hashable numbers.Complex numbers.Number",
    ),
    ("datetime.date", "collections.abc.Hashable"),
    (
        "datetime.datetime",
        "collections.abc.Hashable datetime.date",
    ),
    ("datetime.time", "collections.abc.Hashable"),
    ("datetime.timedelta", "collections.abc.Hashable"),
    (
        "datetime.timezone",
        "collections.abc.Hashable datetime.tzinfo",
    ),
    ("datetime.tzinfo", "collections.abc.Hashable"),
    ("decimal.Decimal", "collections.abc.Hashable numbers.Number"),
    (
        "dict",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.Mapping collections.abc.MutableMapping collections.abc.Reversible collections.abc.Sized",
    ),
    (
        "enumerate",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
    (
        "filter",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
    (
        "float",
        "collections.abc.Hashable numbers.Complex numbers.Number numbers.Real",
    ),
    (
        "fractions.Fraction",
        "collections.abc.Hashable numbers.Complex numbers.Number numbers.Rational numbers.Real",
    ),
    (
        "frozenset",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Set collections.abc.Sized",
    ),
    (
        "functools.partial",
        "collections.abc.Callable collections.abc.Hashable",
    ),
    (
        "int",
        "collections.abc.Hashable numbers.Complex numbers.Integral numbers.Number numbers.Rational numbers.Real",
    ),
    (
        "io.BufferedIOBase",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.IOBase",
    ),
    (
        "io.BufferedRandom",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.BufferedIOBase io.IOBase",
    ),
    (
        "io.BufferedReader",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.BufferedIOBase io.IOBase",
    ),
    (
        "io.BufferedWriter",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.BufferedIOBase io.IOBase",
    ),
    (
        "io.BytesIO",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.BufferedIOBase io.IOBase",
    ),
    (
        "io.FileIO",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.IOBase io.RawIOBase",
    ),
    (
        "io.IOBase",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
    (
        "io.RawIOBase",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.IOBase",
    ),
    (
        "io.StringIO",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.IOBase io.TextIOBase",
    ),
    (
        "io.TextIOBase",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.IOBase",
    ),
    (
        "io.TextIOWrapper",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator io.IOBase io.TextIOBase",
    ),
    (
        "list",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.MutableSequence collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    (
        "map",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
    (
        "memoryview",
        "collections.abc.Buffer collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    ("numbers.Complex", "numbers.Number"),
    (
        "numbers.Integral",
        "numbers.Complex numbers.Number numbers.Rational numbers.Real",
    ),
    ("numbers.Number", ""),
    (
        "numbers.Rational",
        "numbers.Complex numbers.Number numbers.Real",
    ),
    ("numbers.Real", "numbers.Complex numbers.Number"),
    ("object", "collections.abc.Hashable"),
    ("os.PathLike", "collections.abc.Hashable"),
    (
        "pathlib.Path",
        "collections.abc.Hashable os.PathLike pathlib.PurePath",
    ),
    (
        "pathlib.PosixPath",
        "collections.abc.Hashable os.PathLike pathlib.Path pathlib.PurePath pathlib.PurePosixPath",
    ),
    ("pathlib.PurePath", "collections.abc.Hashable os.PathLike"),
    (
        "pathlib.PurePosixPath",
        "collections.abc.Hashable os.PathLike pathlib.PurePath",
    ),
    (
        "pathlib.PureWindowsPath",
        "collections.abc.Hashable os.PathLike pathlib.PurePath",
    ),
    (
        "pathlib.WindowsPath",
        "collections.abc.Hashable os.PathLike pathlib.Path pathlib.PurePath pathlib.PureWindowsPath",
    ),
    ("property", "collections.abc.Hashable"),
    (
        "range",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    ("re.Match", "collections.abc.Hashable"),
    ("re.Pattern", "collections.abc.Hashable"),
    (
        "reversed",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
    (
        "set",
        "collections.abc.Collection collections.abc.Container collections.abc.Iterable collections.abc.MutableSet collections.abc.Set collections.abc.Sized",
    ),
    ("slice", "collections.abc.Hashable"),
    (
        "staticmethod",
        "collections.abc.Callable collections.abc.Hashable",
    ),
    (
        "str",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    ("super", "collections.abc.Hashable"),
    (
        "tuple",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Reversible collections.abc.Sequence collections.abc.Sized",
    ),
    ("type", "collections.abc.Callable collections.abc.Hashable"),
    (
        "types.AsyncGeneratorType",
        "collections.abc.AsyncGenerator collections.abc.AsyncIterable collections.abc.AsyncIterator collections.abc.Hashable",
    ),
    (
        "types.BuiltinFunctionType",
        "collections.abc.Callable collections.abc.Hashable",
    ),
    ("types.CodeType", "collections.abc.Hashable"),
    (
        "types.CoroutineType",
        "collections.abc.Awaitable collections.abc.Coroutine collections.abc.Hashable",
    ),
    (
        "types.FunctionType",
        "collections.abc.Callable collections.abc.Hashable",
    ),
    (
        "types.GeneratorType",
        "collections.abc.Generator collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
    (
        "types.MappingProxyType",
        "collections.abc.Collection collections.abc.Container collections.abc.Hashable collections.abc.Iterable collections.abc.Mapping collections.abc.Reversible collections.abc.Sized",
    ),
    (
        "types.MethodType",
        "collections.abc.Callable collections.abc.Hashable",
    ),
    ("types.ModuleType", "collections.abc.Hashable"),
    ("types.SimpleNamespace", ""),
    ("types.TracebackType", "collections.abc.Hashable"),
    ("uuid.UUID", "collections.abc.Hashable"),
    (
        "zip",
        "collections.abc.Hashable collections.abc.Iterable collections.abc.Iterator",
    ),
];

/// Whether `name` is a class of the table.
pub fn is_class(name: &str) -> bool {
    STDLIB_CLASSES
        .binary_search_by_key(&name, |(n, _)| n)
        .is_ok()
}

/// Whether the class `c` is a subclass of `t`; `None` when one of them is
/// not in the table.
pub fn subclass(c: &str, t: &str) -> Option<bool> {
    let row = |name: &str| {
        let at = STDLIB_CLASSES
            .binary_search_by_key(&name, |(n, _)| n)
            .ok()?;
        Some(STDLIB_CLASSES[at].1)
    };
    let ups = row(c)?;
    row(t)?;
    Some(c == t || t == "object" || ups.split(' ').any(|u| u == t))
}
