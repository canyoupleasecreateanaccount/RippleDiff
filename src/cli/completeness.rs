//! What can make the analysis of one change incomplete, and what is only
//! information about the rest of the repository.
//!
//! An unresolved call or an unanalyzed file elsewhere in the repository
//! says nothing about a change unless it may reach it: a call that uses the
//! name of a changed function or of one of its callers may be a caller the
//! analysis does not know, a call PyCG lost track of inside a changed
//! function hides what the change calls, and a changed file that could not
//! be analyzed hides the change itself. Everything else is a note.

use crate::fast::{HashMap, HashSet};
use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::{Expr, StmtFunctionDef};

use crate::git;
use crate::languages::python::{ParsedModule, PythonSnapshot, lost_track};
use crate::model::{ChangedSymbol, Diagnostic, EdgeKind, Impact, NodeKind, UnresolvedCall};
use crate::simulation::explore::{in_tests, is_test_or_example};

/// Why the analysis of a change is partial, and notes that do not affect it.
pub(super) struct Coverage {
    pub reasons: Vec<String>,
    pub notes: Vec<String>,
}

/// Whether PyCG knows the called value and all of it comes from outside the
/// analyzed code (`client.get()` with `client = httpx.Client()`): such a
/// call does not reach a function of the repository by its name.
fn outside(cause: &str) -> bool {
    cause.starts_with("outside value")
}

/// The names a call to `symbol` uses: the last part of the symbol, and the
/// class for a constructor.
fn call_names(symbol: &str, out: &mut BTreeSet<String>) {
    let bare = symbol.split('#').next().unwrap_or(symbol);
    let mut parts = bare.rsplit('.');
    if let Some(last) = parts.next() {
        out.insert(last.to_owned());
        if matches!(last, "__init__" | "__new__")
            && let Some(owner) = parts.next()
        {
            out.insert(owner.to_owned());
        }
    }
}

/// What a call site passes, read from its source.
struct Shape {
    positional: usize,
    keywords: Vec<String>,
    /// `*args` or `**kwargs` at the call: the counts say nothing.
    unpacks: bool,
    /// `name.method(...)` on a plain name: that name.
    receiver: Option<String>,
    /// Called as an attribute (`obj.f(...)`), not by a bare name.
    attribute: bool,
}

fn shape(modules: &HashMap<&str, &ParsedModule>, u: &UnresolvedCall) -> Option<Shape> {
    let span = u.callsite.source.as_ref()?;
    let text = modules.get(span.path.as_str())?.source_at(span)?;
    let parsed = ruff_python_parser::parse_expression(&format!("({text})")).ok()?;
    let Expr::Call(call) = parsed.expr() else {
        return None;
    };
    let receiver = match call.func.as_ref() {
        Expr::Attribute(a) => match a.value.as_ref() {
            Expr::Name(n) => Some(n.id.to_string()),
            _ => None,
        },
        _ => None,
    };
    Some(Shape {
        positional: call
            .arguments
            .args
            .iter()
            .filter(|a| !matches!(a, Expr::Starred(_)))
            .count(),
        keywords: call
            .arguments
            .keywords
            .iter()
            .filter_map(|k| k.arg.as_ref().map(|a| a.id.to_string()))
            .collect(),
        unpacks: call
            .arguments
            .args
            .iter()
            .any(|a| matches!(a, Expr::Starred(_)))
            || call.arguments.keywords.iter().any(|k| k.arg.is_none()),
        receiver,
        attribute: matches!(call.func.as_ref(), Expr::Attribute(_)),
    })
}

/// Whether a function with this `def` can take the call (the first
/// parameter is skipped when the call binds it).
fn takes(def: &StmtFunctionDef, skip_first: bool, call: &Shape) -> bool {
    let p = &def.parameters;
    let positional: Vec<_> = p
        .posonlyargs
        .iter()
        .chain(p.args.iter())
        .skip(usize::from(skip_first))
        .collect();
    if call.unpacks {
        return true;
    }
    if call.positional > positional.len() && p.vararg.is_none() {
        return false;
    }
    let named: Vec<&str> = p
        .args
        .iter()
        .chain(p.kwonlyargs.iter())
        .map(|a| a.parameter.name.id.as_str())
        .collect();
    if p.kwarg.is_none() && call.keywords.iter().any(|k| !named.contains(&k.as_str())) {
        return false;
    }
    // Every parameter without a default gets a value.
    let missing_positional = positional.iter().enumerate().any(|(i, a)| {
        a.default.is_none()
            && i >= call.positional
            && !call.keywords.contains(&a.parameter.name.id.to_string())
    });
    let missing_keyword = p
        .kwonlyargs
        .iter()
        .any(|a| a.default.is_none() && !call.keywords.contains(&a.parameter.name.id.to_string()));
    !(missing_positional || missing_keyword)
}

/// Decorators that leave the signature as it is.
fn plain_decorators(def: &StmtFunctionDef) -> bool {
    def.decorator_list.iter().all(|d| {
        let e = match &d.expression {
            Expr::Call(c) => c.func.as_ref(),
            e => e,
        };
        let name = match e {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.id.as_str(),
            _ => "",
        };
        matches!(
            name,
            "staticmethod" | "classmethod" | "abstractmethod" | "override" | "overload"
        )
    })
}

fn is_static(def: &StmtFunctionDef) -> bool {
    def.decorator_list
        .iter()
        .any(|d| matches!(&d.expression, Expr::Name(n) if n.id.as_str() == "staticmethod"))
}

/// Builtin types and their typing aliases: a call on a value of one goes
/// to Python itself.
const BUILTIN_TYPES: &[&str] = &[
    "str",
    "bytes",
    "bytearray",
    "int",
    "float",
    "bool",
    "complex",
    "dict",
    "list",
    "set",
    "frozenset",
    "tuple",
    "Dict",
    "List",
    "Set",
    "FrozenSet",
    "Tuple",
    "Mapping",
    "MutableMapping",
    "Sequence",
    "MutableSequence",
    "Iterable",
    "Iterator",
    "DefaultDict",
    "OrderedDict",
    "Counter",
    "Deque",
    "deque",
    "defaultdict",
];

/// The class a parameter is annotated with, without `Optional[...]`,
/// `X | None` or quotes: its dotted parts.
fn annotated_class(annotation: &Expr) -> Option<Vec<String>> {
    match annotation {
        Expr::Name(n) => Some(vec![n.id.to_string()]),
        Expr::Attribute(_) => {
            let mut parts = Vec::new();
            let mut cur = annotation;
            loop {
                match cur {
                    Expr::Attribute(a) => {
                        parts.push(a.attr.id.to_string());
                        cur = &a.value;
                    }
                    Expr::Name(n) => {
                        parts.push(n.id.to_string());
                        break;
                    }
                    _ => return None,
                }
            }
            parts.reverse();
            Some(parts)
        }
        Expr::StringLiteral(s) => {
            let parsed = ruff_python_parser::parse_expression(s.value.to_str()).ok()?;
            annotated_class(parsed.expr())
        }
        Expr::Subscript(sub) => {
            let outer = annotated_class(&sub.value)?;
            let last = outer.last()?.as_str();
            if last == "Optional" {
                return annotated_class(&sub.slice);
            }
            if last == "Annotated"
                && let Expr::Tuple(t) = sub.slice.as_ref()
            {
                return annotated_class(t.elts.first()?);
            }
            // A generic class (`List[int]`, `Repo[T]`): the class itself.
            if last != "Union" {
                return Some(outer);
            }
            let Expr::Tuple(t) = sub.slice.as_ref() else {
                return annotated_class(&sub.slice);
            };
            let non_none: Vec<&Expr> = t
                .elts
                .iter()
                .filter(|e| !e.is_none_literal_expr())
                .collect();
            match non_none.as_slice() {
                [one] => annotated_class(one),
                _ => None,
            }
        }
        Expr::BinOp(b) if b.op == ruff_python_ast::Operator::BitOr => {
            match (
                b.left.is_none_literal_expr(),
                b.right.is_none_literal_expr(),
            ) {
                (true, false) => annotated_class(&b.right),
                (false, true) => annotated_class(&b.left),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The class of a call's receiver, when it is a parameter of the calling
/// function annotated with one.
enum Receiver {
    /// A builtin type (`str`, `dict`, `List[...]`).
    Builtin,
    /// A class of the analyzed code, by full symbol.
    Analyzed(String),
    /// A class from outside (`fastapi.Request`): its last name.
    Outside(String),
}

fn receiver_class(snap: &PythonSnapshot, caller: &str, call: &Shape) -> Option<Receiver> {
    let receiver = call.receiver.as_ref()?;
    let (caller_def, _, _) = snap.function(caller)?;
    let p = &caller_def.parameters;
    let annotation = p
        .posonlyargs
        .iter()
        .chain(&p.args)
        .chain(&p.kwonlyargs)
        .find(|a| a.parameter.name.id.as_str() == receiver)?
        .parameter
        .annotation
        .as_deref()?;
    let parts = annotated_class(annotation)?;
    let module = crate::languages::python::eval::SimEnv::module_of(snap, caller)?;
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    let is_class = |s: &str| {
        snap.callables
            .get(s)
            .is_some_and(|c| c.kind == NodeKind::Class)
    };
    let full = match snap.enums.resolve(module, &refs) {
        Some(full) => full,
        None if parts.len() == 1 && BUILTIN_TYPES.contains(&parts[0].as_str()) => {
            return Some(Receiver::Builtin);
        }
        // A class of the same module, or a name not known.
        None => {
            let local = format!("{module}.{}", parts.join("."));
            return is_class(&local).then_some(Receiver::Analyzed(local));
        }
    };
    if is_class(&full) {
        return Some(Receiver::Analyzed(full));
    }
    // Something else of the analyzed code (a function, an alias): unknown.
    if snap.callables.contains_key(&full) || snap.enums.has_module(&full) {
        return None;
    }
    Some(Receiver::Outside(
        full.rsplit('.').next().unwrap_or(&full).to_owned(),
    ))
}

/// The classes whose methods a call through the first parameter of a
/// method of `class` may run (`self.save()`): `self` is an instance of the
/// class or of a subclass, so the class, its bases, its subclasses and
/// their bases. `None` when a class of them has a decorator that may
/// replace methods, or bases the index does not order.
fn self_classes(snap: &PythonSnapshot, class: &str) -> Option<HashSet<String>> {
    let records = &snap.enums.records;
    let plain = |r: &crate::languages::python::enums::RecordDef| {
        r.class_decorators.is_empty() && (r.mro || !r.multiple_bases)
    };
    let r = records.get(class).filter(|r| plain(r))?;
    let mut out: HashSet<String> = HashSet::from_iter([class.to_owned()]);
    out.extend(r.bases.iter().cloned());
    for (sub, sr) in records {
        if sr.bases.iter().any(|b| b == class) {
            if !plain(sr) {
                return None;
            }
            out.insert(sub.clone());
            out.extend(sr.bases.iter().cloned());
        }
    }
    Some(out)
}

/// Attribute names the analyzed code stores on objects or in class bodies
/// (`x.save = ...`, `setattr(x, "save", ...)`, `save = other.save` in a
/// class): an object may hold a function by that name. `None` when it
/// stores attributes by computed name.
fn stored_attributes(snap: &PythonSnapshot) -> Option<HashSet<String>> {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    use ruff_python_ast::{ExprContext, Stmt};
    #[derive(Default)]
    struct Stores {
        names: HashSet<String>,
        computed: bool,
    }
    impl<'a> Visitor<'a> for Stores {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if let Stmt::ClassDef(c) = stmt {
                for b in &c.body {
                    let targets: Vec<&Expr> = match b {
                        Stmt::Assign(a) => a.targets.iter().collect(),
                        Stmt::AnnAssign(a) => vec![a.target.as_ref()],
                        _ => continue,
                    };
                    for t in targets {
                        if let Expr::Name(n) = t {
                            self.names.insert(n.id.to_string());
                        }
                    }
                }
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Attribute(a) if a.ctx == ExprContext::Store => {
                    self.names.insert(a.attr.to_string());
                }
                Expr::Call(c) => {
                    let setattr = match c.func.as_ref() {
                        Expr::Name(n) => n.id.as_str() == "setattr",
                        Expr::Attribute(a) => a.attr.as_str() == "__setattr__",
                        _ => false,
                    };
                    if setattr {
                        match c.arguments.args.get(1) {
                            Some(Expr::StringLiteral(s)) => {
                                self.names.insert(s.value.to_str().to_owned());
                            }
                            _ => self.computed = true,
                        }
                    }
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut stores = Stores::default();
    for m in snap.modules.values() {
        for stmt in &m.ast.body {
            stores.visit_stmt(stmt);
        }
    }
    (!stores.computed).then_some(stores.names)
}

/// Whether a call that uses the name of `candidate` (a changed function or
/// class, or a caller of one) may be a call of it in `snap`: the call fits
/// its parameters, and its receiver can be an object with that method.
/// `self_reach`: the classes a call through `self`, or through a parameter
/// annotated with a class of the analyzed code, may reach (see
/// `self_classes`), with the attribute names objects may hold functions by.
fn may_call(
    snap: &PythonSnapshot,
    call: &Shape,
    receiver: Option<&Receiver>,
    self_reach: Option<(&HashSet<String>, &HashSet<String>)>,
    candidate: &str,
) -> bool {
    let bare = candidate.split('#').next().unwrap_or(candidate);
    let (def, skip_first, is_method, owner) = match snap.function(bare) {
        Some((def, _, _)) => {
            let is_method = snap.is_method(bare);
            let owner = bare.rsplit_once('.').map(|(o, _)| o.to_owned());
            (Some(def), is_method && !is_static(def), is_method, owner)
        }
        None => match snap.function(&format!("{bare}.__init__")) {
            // A class: its constructor binds `self`.
            Some((def, _, _)) => (Some(def), true, false, None),
            None => (None, false, false, None),
        },
    };
    if let Some(def) = def
        && plain_decorators(def)
        && !takes(def, skip_first && (call.attribute || !is_method), call)
    {
        return false;
    }
    // `self.save()` runs a method of the class family, unless an object
    // holds a function by that name.
    if let (Some((classes, stored)), true, Some(owner)) = (self_reach, is_method, owner.as_ref())
        && !classes.contains(owner)
        && !bare
            .rsplit('.')
            .next()
            .is_some_and(|name| stored.contains(name))
    {
        return false;
    }
    match receiver {
        None => true,
        // A function or a class is not a method of an object.
        Some(_) if !is_method => false,
        Some(Receiver::Builtin) => false,
        Some(Receiver::Analyzed(_)) => true,
        // A class from outside: only a subclass of it in the analyzed code
        // has the method.
        Some(Receiver::Outside(last)) => {
            owner
                .and_then(|o| snap.class(&o))
                .is_some_and(|(class, module)| {
                    class.arguments.as_ref().is_some_and(|args| {
                        args.args.iter().any(|b| {
                            module
                                .text
                                .get(std::ops::Range::<usize>::from(
                                    ruff_text_size::Ranged::range(b),
                                ))
                                .is_some_and(|t| t.rsplit('.').next() == Some(last.as_str()))
                        })
                    })
                })
        }
    }
}

/// Whether an unresolved call may be one of `candidate` by what it passes
/// and by the annotation of its receiver.
pub(super) fn fits(snap: &PythonSnapshot, u: &UnresolvedCall, candidate: &str) -> bool {
    let modules = snap.modules_by_path();
    let Some(call) = shape(&modules, u) else {
        return true;
    };
    let receiver = snap
        .graph
        .nodes
        .iter()
        .find(|n| n.id == u.caller)
        .and_then(|n| receiver_class(snap, &n.symbol, &call));
    may_call(snap, &call, receiver.as_ref(), None, candidate)
}

/// Which unresolved calls may be calls of functions of the analyzed code by
/// the name they use: generic names (`get`, `run`) match many calls on values
/// a framework fills.
#[derive(Default)]
pub(super) struct OpenCalls {
    stored: std::cell::OnceCell<Option<HashSet<String>>>,
    families: std::cell::RefCell<HashMap<String, Option<HashSet<String>>>>,
}

impl OpenCalls {
    /// The call, one in `caller`, counts in the report if nothing else is
    /// known about it.
    pub(super) fn counts(
        &self,
        snap: &PythonSnapshot,
        caller: &str,
        u: &UnresolvedCall,
        targets: &[&str],
    ) -> bool {
        !outside(&u.cause) && {
            let modules = snap.modules_by_path();
            let mut targets = targets.iter().copied();
            self.may_call(snap, (Some(caller), u), &modules, &mut targets)
        }
    }

    fn may_call(
        &self,
        snap: &PythonSnapshot,
        (caller, u): (Option<&str>, &UnresolvedCall),
        modules: &HashMap<&str, &ParsedModule>,
        targets: &mut dyn Iterator<Item = &str>,
    ) -> bool {
        let Some(call) = shape(modules, u) else {
            return true;
        };
        let receiver = caller.and_then(|caller| receiver_class(snap, caller, &call));
        // A call through the first parameter of a method, or through a
        // parameter annotated with a class of the analyzed code.
        let class = caller
            .filter(|c| snap.is_method(c))
            .and_then(|caller| {
                let (def, _, _) = snap.function(caller)?;
                let p = &def.parameters;
                let first = p.posonlyargs.iter().chain(&p.args).next()?;
                let first = first.parameter.name.id.as_str();
                (!is_static(def) && call.receiver.as_deref() == Some(first))
                    .then(|| caller.rsplit_once('.').map(|(c, _)| c.to_owned()))
                    .flatten()
            })
            .or_else(|| match &receiver {
                Some(Receiver::Analyzed(c)) => Some(c.clone()),
                _ => None,
            });
        let classes = class.and_then(|c| {
            let mut families = self.families.borrow_mut();
            let known = families.entry(c);
            known.or_insert_with_key(|c| self_classes(snap, c)).clone()
        });
        let stored = self.stored.get_or_init(|| stored_attributes(snap));
        let self_reach = classes.as_ref().zip(stored.as_ref());
        targets
            .filter(|c| !in_tests([&snap.modules], c))
            .any(|c| may_call(snap, &call, receiver.as_ref(), self_reach, c))
    }
}

/// Up to five names in backticks.
pub(super) fn listed(names: &BTreeSet<impl std::fmt::Display>) -> String {
    let mut text: Vec<String> = names.iter().take(5).map(|n| format!("`{n}`")).collect();
    if names.len() > 5 {
        text.push(format!("{} more", names.len() - 5));
    }
    text.join(", ")
}

/// Identifiers in `text` that are in `names`.
fn mentioned(text: &str, names: &BTreeSet<String>) -> BTreeSet<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| names.contains(*w))
        .map(str::to_owned)
        .collect()
}

impl Coverage {
    pub(super) fn new(
        changed: &[ChangedSymbol],
        impacts: &[Impact],
        before: (&PythonSnapshot, &git::Snapshot),
        after: (&PythonSnapshot, &git::Snapshot),
        diagnostics: &[Diagnostic],
    ) -> Coverage {
        let mut reasons = Vec::new();
        let mut notes = Vec::new();

        // Names a call to a changed function or class, or to one of their
        // callers, would use, with the symbols a call by that name may be.
        // By snapshot: a call the old version has can only be one of what
        // changes or calls it there. Module bodies are not called.
        type Candidates = BTreeMap<String, BTreeSet<String>>;
        let mut candidates: [Candidates; 2] = Default::default();
        let mut add = |symbol: &str, side: usize| {
            let mut found = BTreeSet::new();
            call_names(symbol, &mut found);
            for n in found {
                let target = if n == symbol.rsplit('.').next().unwrap_or(symbol) {
                    symbol.to_owned()
                } else {
                    // `Owner` for `Owner.__init__`: the class.
                    symbol
                        .rsplit_once('.')
                        .map_or(symbol, |(o, _)| o)
                        .to_owned()
                };
                candidates[side].entry(n).or_default().insert(target);
            }
        };
        for c in changed.iter().filter(|c| c.kind != NodeKind::Module) {
            for (side, id) in [&c.before_id, &c.after_id].into_iter().enumerate() {
                if id.is_some() {
                    add(&c.symbol, side);
                }
            }
        }
        for c in impacts.iter().flat_map(|i| &i.callers) {
            let bare = c.symbol.split('#').next().unwrap_or(&c.symbol);
            let sides = [("before", before.0), ("after", after.0)];
            for (side, (name, snap)) in sides.into_iter().enumerate() {
                let kind = snap.callables.get(bare).map(|c| c.kind);
                if c.snapshots.contains(&name) && kind != Some(NodeKind::Module) {
                    add(&c.symbol, side);
                }
            }
        }
        let names: BTreeSet<String> = candidates.iter().flat_map(|c| c.keys().cloned()).collect();
        let changed_ids: BTreeSet<&str> = changed
            .iter()
            .flat_map(|c| [c.before_id.as_deref(), c.after_id.as_deref()])
            .flatten()
            .collect();

        // Unresolved calls, once per call site (ids without the snapshot
        // prefix, so a site of both snapshots counts once).
        let site = |id: &str| id.get(2..).unwrap_or(id).to_owned();
        let mut named: BTreeSet<String> = BTreeSet::new();
        let mut named_as: BTreeSet<String> = BTreeSet::new();
        let mut in_changed: BTreeSet<String> = BTreeSet::new();
        let mut in_changed_tests: BTreeSet<String> = BTreeSet::new();
        let mut outside_in_changed: BTreeSet<String> = BTreeSet::new();
        let mut other: BTreeSet<String> = BTreeSet::new();
        let mut named_out_of_scope: BTreeSet<String> = BTreeSet::new();
        let mut from_outside: BTreeSet<String> = BTreeSet::new();
        let mut outside_as: BTreeSet<String> = BTreeSet::new();
        let mut resolved: HashSet<&str> = HashSet::default();
        for ((snap, _), candidates) in [before, after].into_iter().zip(&candidates) {
            let modules = snap.modules_by_path();
            let open = OpenCalls::default();
            let symbol_of: HashMap<&str, &str> = snap
                .callables
                .iter()
                .map(|(s, c)| (c.id.as_str(), s.as_str()))
                .collect();
            for u in &snap.graph.unresolved_calls {
                let id = site(&u.callsite.id);
                // Where the called object comes from is known.
                let traced = snap.traced_calls.get(u.callsite.id.as_str());
                if traced == Some(&false) {
                    from_outside.insert(id);
                    outside_as.extend(u.name.as_ref().map(ToString::to_string));
                    continue;
                }
                let caller = symbol_of.get(u.caller.as_str()).copied();
                let name = u
                    .name
                    .as_ref()
                    .filter(|n| candidates.contains_key(n.as_str()) && !outside(&u.cause));
                // A call in tests, examples, docs or benchmarks, or one that
                // can only be a call of a function of them, reaches product
                // code only as tests pass it there: outside the scope.
                let out_of_scope = name.is_some_and(|n| {
                    caller.is_some_and(|c| in_tests([&snap.modules], c))
                        || candidates
                            .get(n.as_str())
                            .is_none_or(|all| all.iter().all(|c| in_tests([&snap.modules], c)))
                });
                let name = name
                    .filter(|_| !out_of_scope && traced.is_none())
                    .filter(|n| {
                        let Some(all) = candidates.get(n.as_str()) else {
                            return true;
                        };
                        // In a snapshot without the function nothing calls
                        // it.
                        let mut here = all.iter().map(String::as_str).filter(|c| {
                            let bare = c.split('#').next().unwrap_or(c);
                            snap.callables.contains_key(bare)
                        });
                        open.may_call(snap, (caller, u), &modules, &mut here)
                    });
                if let Some(n) = name {
                    named_as.insert(n.to_string());
                    named.insert(id);
                } else if out_of_scope && !changed_ids.contains(u.caller.as_str()) {
                    named_out_of_scope.insert(id);
                } else if changed_ids.contains(u.caller.as_str()) {
                    if lost_track(&u.cause) && caller.is_some_and(|c| in_tests([&snap.modules], c))
                    {
                        in_changed_tests.insert(id);
                    } else if lost_track(&u.cause) {
                        in_changed.insert(id);
                    } else {
                        outside_in_changed.insert(id);
                    }
                } else {
                    other.insert(id);
                }
            }
            for e in snap
                .graph
                .edges
                .iter()
                .filter(|e| e.kind == EdgeKind::Calls)
            {
                if let Some(c) = &e.callsite {
                    resolved.insert(c.id.get(2..).unwrap_or(&c.id));
                }
            }
        }
        for set in [
            &mut named_out_of_scope,
            &mut from_outside,
            &mut in_changed,
            &mut in_changed_tests,
            &mut outside_in_changed,
            &mut other,
        ] {
            set.retain(|id| !named.contains(id));
        }
        named_out_of_scope
            .retain(|id| !in_changed.contains(id) && !outside_in_changed.contains(id));
        other.retain(|id| !named_out_of_scope.contains(id));
        outside_in_changed.retain(|id| !in_changed.contains(id) && !in_changed_tests.contains(id));
        for set in [&in_changed, &in_changed_tests, &outside_in_changed] {
            other.retain(|id| !set.contains(id));
        }
        if !named.is_empty() {
            reasons.push(format!(
                "{} call site(s) with unresolved targets use the name of a changed function or of one of its callers ({}): they may be callers the analysis does not know",
                named.len(),
                listed(&named_as)
            ));
        }
        if !in_changed.is_empty() {
            reasons.push(format!(
                "{} call site(s) in changed functions have targets PyCG could not narrow down: what they call is not known",
                in_changed.len()
            ));
        }
        if !from_outside.is_empty() {
            notes.push(format!(
                "{} call site(s) use the name of a changed function or of one of its callers ({}) on an object that comes from code outside the analyzed code; as far as the analysis sees, none of the analyzed code's functions by that name gets there",
                from_outside.len(),
                listed(&outside_as)
            ));
        }
        if !named_out_of_scope.is_empty() {
            notes.push(format!(
                "{} call site(s) with unresolved targets use the name of a changed function or of one of its callers in tests, examples, docs or benchmarks, or can only call functions of them; these are outside the analysis scope",
                named_out_of_scope.len()
            ));
        }
        if !in_changed_tests.is_empty() {
            notes.push(format!(
                "{} call site(s) in changed tests, examples, docs or benchmarks have targets PyCG could not narrow down; these are outside the analysis scope",
                in_changed_tests.len()
            ));
        }
        if !outside_in_changed.is_empty() {
            notes.push(format!(
                "{} call site(s) in changed functions call values from outside the analyzed code or with no known value (such as parameters a framework fills); they are not followed",
                outside_in_changed.len()
            ));
        }
        if !other.is_empty() {
            let unresolved: HashSet<String> = before
                .0
                .graph
                .unresolved_calls
                .iter()
                .chain(&after.0.graph.unresolved_calls)
                .map(|u| site(&u.callsite.id))
                .collect();
            let total = resolved.len() + unresolved.len();
            let share = if total == 0 {
                100.0
            } else {
                100.0 * resolved.len() as f64 / total as f64
            };
            notes.push(format!(
                "{} other call site(s) have unresolved targets ({share:.0}% of call sites are resolved); none of them is in a changed function or uses the name of a changed function or of its callers",
                other.len()
            ));
        }

        // Files that could not be analyzed: changed ones hide the change,
        // unchanged ones may hold callers when they use one of the names.
        let mut unanalyzed: BTreeMap<String, Option<&'static str>> = BTreeMap::new();
        for d in diagnostics
            .iter()
            .filter(|d| matches!(d.code, "RD101" | "RD102" | "RD103"))
        {
            if let Some(path) = &d.path {
                unanalyzed.entry(path.clone()).or_insert(d.snapshot);
            }
        }
        for (side, (_, snap)) in [("before", before), ("after", after)] {
            for (path, _) in &snap.stats.skipped {
                unanalyzed.entry(path.clone()).or_insert(Some(side));
            }
        }
        let (mut changed_files, mut mentioning, mut unrelated) = (0usize, 0usize, 0usize);
        let mut mentioning_out_of_scope = 0usize;
        let mut mentioned_names: BTreeSet<String> = BTreeSet::new();
        for (path, side) in &unanalyzed {
            if before.1.stats.objects.get(path) != after.1.stats.objects.get(path) {
                changed_files += 1;
                continue;
            }
            let snap = if *side == Some("before") {
                before.1
            } else {
                after.1
            };
            let found = std::fs::read(snap.dir.path().join(path))
                .map(|b| mentioned(&String::from_utf8_lossy(&b), &names))
                .unwrap_or_default();
            let module = path.trim_end_matches(".py").replace(['/', '\\'], ".");
            if found.is_empty() {
                unrelated += 1;
            } else if is_test_or_example(&module) {
                mentioning_out_of_scope += 1;
            } else {
                mentioning += 1;
                mentioned_names.extend(found);
            }
        }
        if changed_files > 0 {
            reasons.push(format!(
                "{changed_files} Python file(s) changed by this comparison could not be analyzed (syntax error, encoding, nesting, link, submodule or size): changes in them are not known"
            ));
        }
        if mentioning > 0 {
            reasons.push(format!(
                "{mentioning} Python file(s) that could not be analyzed use the name of a changed function or of one of its callers ({}): callers in them are not known",
                listed(&mentioned_names)
            ));
        }
        if mentioning_out_of_scope > 0 {
            notes.push(format!(
                "{mentioning_out_of_scope} Python file(s) in tests, examples, docs or benchmarks could not be analyzed and use the name of a changed function or of one of its callers; these are outside the analysis scope"
            ));
        }
        if unrelated > 0 {
            notes.push(format!(
                "{unrelated} unchanged Python file(s) could not be analyzed; none of them uses the name of a changed function or of its callers"
            ));
        }
        let sides = [&before.1.stats.installed, &after.1.stats.installed];
        let dirs: BTreeSet<String> = sides.iter().flat_map(|s| s.keys().cloned()).collect();
        if !dirs.is_empty() {
            match git::installed::changed(sides[0], sides[1]) {
                0 => notes.push(format!(
                    "installed packages in the repository are not analyzed: {}",
                    listed(&dirs)
                )),
                n => reasons.push(format!(
                    "{n} Python file(s) of installed packages in the repository changed ({}): what is installed is not analyzed",
                    listed(&dirs)
                )),
            }
        }
        // Imports written from above the source root resolve to nothing:
        // callers through them are missing (see diagnostic RD105).
        if let Some(d) = diagnostics
            .iter()
            .filter(|d| d.code == "RD105")
            .max_by_key(|d| d.snapshot == Some("after"))
        {
            reasons.push(format!(
                "the source root does not match the imports: {}",
                d.message
            ));
        }
        Coverage { reasons, notes }
    }
}
