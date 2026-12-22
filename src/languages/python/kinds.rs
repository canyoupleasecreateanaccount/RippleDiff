//! What an annotation says about the objects a name may hold.
//!
//! The search for the references to an object (see `alias`) goes through
//! names, attributes and results. A name annotated `rows: int` holds
//! neither a container that is written into nor a function, and what
//! `names: list[str]` holds has none in it, so the search does not go on
//! there. Annotations are taken at their word; those that say nothing of
//! the kind (`Any`, a class of the analyzed code, a type variable) leave
//! everything possible.

use ruff_python_ast::{Expr, Operator};

use super::enums::{EnumIndex, dotted};

/// What is looked for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Sought {
    /// Any value: `X = v` with `global X`.
    Value,
    /// An object a value is written into.
    Written,
    /// A function, a class or an object with methods of the analyzed code.
    Code,
}

/// The objects an annotation allows, as far as a search needs to know.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Kind {
    Any,
    /// Numbers, strings, dates, paths: nothing is written into them, and
    /// they hold nothing else.
    Plain,
    /// Arrays and tables of numbers: written into, but they hold no code.
    Data,
    /// Containers of these.
    Of(Box<Kind>),
}

const PLAIN: [&str; 24] = [
    "int",
    "float",
    "complex",
    "bool",
    "str",
    "bytes",
    "LiteralString",
    "AnyStr",
    "datetime",
    "date",
    "time",
    "timedelta",
    "tzinfo",
    "Decimal",
    "Fraction",
    "UUID",
    "Path",
    "PurePath",
    "PosixPath",
    "PurePosixPath",
    "Pattern",
    "Number",
    "Integral",
    "Real",
];
const DATA: [&str; 16] = [
    "ndarray",
    "NDArray",
    "ArrayLike",
    "DataFrame",
    "Series",
    "Tensor",
    "FloatTensor",
    "LongTensor",
    "IntTensor",
    "BoolTensor",
    "ByteTensor",
    "HalfTensor",
    "csr_matrix",
    "csc_matrix",
    "spmatrix",
    "bytearray",
];
const CONTAINERS: [&str; 32] = [
    "list",
    "List",
    "tuple",
    "Tuple",
    "set",
    "Set",
    "frozenset",
    "FrozenSet",
    "deque",
    "Deque",
    "Sequence",
    "MutableSequence",
    "AbstractSet",
    "MutableSet",
    "Iterable",
    "Iterator",
    "Collection",
    "Container",
    "Reversible",
    "AsyncIterable",
    "AsyncIterator",
    "KeysView",
    "ValuesView",
    "dict",
    "Dict",
    "Mapping",
    "MutableMapping",
    "defaultdict",
    "DefaultDict",
    "OrderedDict",
    "Counter",
    "ItemsView",
];
/// `Final[int]`: about `int`.
const WRAPPERS: [&str; 7] = [
    "Optional",
    "Final",
    "ClassVar",
    "Required",
    "NotRequired",
    "ReadOnly",
    "Annotated",
];

impl Kind {
    /// What `e` allows, as written in `module`.
    pub(super) fn of(enums: &EnumIndex, module: &str, e: &Expr) -> Kind {
        Self::read(enums, module, e, 0)
    }

    fn read(enums: &EnumIndex, module: &str, e: &Expr, depth: usize) -> Kind {
        if depth > 8 {
            return Kind::Any;
        }
        let read = |e: &Expr| Self::read(enums, module, e, depth + 1);
        // The last part of a name that is not one of the analyzed code.
        let outside = |e: &Expr| -> Option<String> {
            let parts = dotted(e)?;
            let text = parts.join(".");
            let class = |c: &str| enums.records.contains_key(c) || enums.classes.contains_key(c);
            let full = enums.resolve(module, &parts).unwrap_or(text.clone());
            let analyzed = class(&full)
                || class(&format!("{module}.{text}"))
                || full
                    .rsplit_once('.')
                    .is_some_and(|(m, _)| enums.has_module(m));
            (!analyzed).then(|| parts.last().copied().unwrap_or("").to_owned())
        };
        match e {
            Expr::NoneLiteral(_) => Kind::Plain,
            Expr::StringLiteral(s) => ruff_python_parser::parse_expression(s.value.to_str())
                .map_or(Kind::Any, |p| read(p.expr())),
            Expr::Name(_) | Expr::Attribute(_) => match outside(e).as_deref() {
                Some(n) if PLAIN.contains(&n) => Kind::Plain,
                Some(n) if DATA.contains(&n) => Kind::Data,
                Some(n) if CONTAINERS.contains(&n) => Kind::Of(Box::new(Kind::Any)),
                _ => Kind::Any,
            },
            Expr::BinOp(b) if b.op == Operator::BitOr => read(&b.left).or(read(&b.right)),
            Expr::Subscript(s) => {
                let Some(base) = outside(&s.value) else {
                    return Kind::Any;
                };
                let base = base.as_str();
                let items: Vec<&Expr> = match s.slice.as_ref() {
                    Expr::Tuple(t) => t
                        .elts
                        .iter()
                        .filter(|e| !matches!(e, Expr::EllipsisLiteral(_)))
                        .collect(),
                    e => vec![e],
                };
                let all = |items: &[&Expr]| {
                    let kinds = items.iter().map(|e| read(e));
                    kinds.reduce(Kind::or).unwrap_or(Kind::Any)
                };
                match base {
                    "Literal" => Kind::Plain,
                    "Union" => all(&items),
                    b if WRAPPERS.contains(&b) => all(&items[..items.len().min(1)]),
                    "Generator" | "AsyncGenerator" => {
                        Kind::Of(Box::new(all(&items[..items.len().min(1)])))
                    }
                    b if CONTAINERS.contains(&b) => Kind::Of(Box::new(all(&items))),
                    b if DATA.contains(&b) => Kind::Data,
                    "Pattern" => Kind::Plain,
                    _ => Kind::Any,
                }
            }
            _ => Kind::Any,
        }
    }

    /// Either of the two.
    pub(super) fn or(self, other: Kind) -> Kind {
        match (self, other) {
            (Kind::Plain, k) | (k, Kind::Plain) => k,
            (Kind::Of(a), Kind::Of(b)) => Kind::Of(Box::new(a.or(*b))),
            (a, b) if a == b => a,
            _ => Kind::Any,
        }
    }

    /// The container `*args` and `**kwargs` make of values of this kind.
    pub(super) fn held(self) -> Kind {
        Kind::Of(Box::new(self))
    }

    /// An object of the kind may be, or hold `steps` steps down (at least
    /// that many if `open`), what is looked for.
    pub(super) fn may_hold(&self, sought: Sought, steps: usize, open: bool) -> bool {
        if sought == Sought::Value {
            return true;
        }
        match self {
            Kind::Any => true,
            Kind::Plain => false,
            Kind::Data => sought == Sought::Written,
            Kind::Of(k) => match steps {
                0 if open => sought == Sought::Written || k.may_hold(sought, 0, true),
                0 => sought == Sought::Written,
                n => k.may_hold(sought, n - 1, open),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ParsedModule;
    use super::*;

    fn kind(text: &str) -> Kind {
        let m = "from pathlib import Path\nimport numpy as np\nclass Path2:\n    pass\n";
        let modules = [(
            "m".to_owned(),
            ParsedModule {
                path: "m.py".into(),
                text: m.into(),
                index: ruff_source_file::LineIndex::from_source_text(m),
                ast: ruff_python_parser::parse_module(m)
                    .expect("a module")
                    .into_syntax(),
            },
        )]
        .into();
        let enums = EnumIndex::build(&modules);
        let e = ruff_python_parser::parse_expression(text).expect("an expression");
        Kind::of(&enums, "m", e.expr())
    }

    #[test]
    fn annotations_say_what_a_name_may_hold() {
        let of = |k: Kind| Kind::Of(Box::new(k));
        for (text, k) in [
            ("int", Kind::Plain),
            ("str | None", Kind::Plain),
            ("Optional['Path']", Kind::Plain),
            ("Literal['a', 'b']", Kind::Plain),
            ("np.ndarray | None", Kind::Data),
            ("list[str]", of(Kind::Plain)),
            ("dict[str, list[int]]", of(of(Kind::Plain))),
            ("tuple[int, ...]", of(Kind::Plain)),
            ("dict[str, object]", of(Kind::Any)),
            ("dict", of(Kind::Any)),
            ("Path2", Kind::Any),
            ("Callable[[int], int]", Kind::Any),
            ("int | list[int]", of(Kind::Plain)),
            ("int | Path2", Kind::Any),
            ("Annotated[int, Field(gt=0)]", Kind::Plain),
        ] {
            assert_eq!(kind(text), k, "{text}");
        }
    }

    #[test]
    fn what_is_looked_for_decides() {
        let rows = kind("list[int]");
        assert!(rows.may_hold(Sought::Written, 0, false));
        assert!(!rows.may_hold(Sought::Written, 1, false));
        assert!(rows.may_hold(Sought::Written, 0, true));
        assert!(!rows.may_hold(Sought::Code, 0, true));
        assert!(rows.may_hold(Sought::Value, 1, false));
        assert!(!kind("np.ndarray").may_hold(Sought::Code, 0, false));
    }
}
