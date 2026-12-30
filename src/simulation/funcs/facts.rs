//! What the comparison of code takes from the source of a function: which
//! names it reads and what they stand for, which functions it calls. The
//! same functions are compared for every case, so this is computed once for
//! the two versions and kept.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::hash::Hash;
use std::rc::Rc;

use ruff_python_ast::visitor::Visitor;

use super::code::{self, Code, Member, Read, Reads};
use super::{Cx, SelfAttrs};
use crate::fast::HashMap;
use crate::languages::python::enums;
use crate::languages::python::eval::{self, SimEnv};
use crate::languages::python::privates::symbol_in;
use crate::model::NodeKind;

/// Entries of one kind kept at a time.
const MAX_KEPT: usize = 8192;

/// What binds a name of a module, in each version.
type BothBindings = [Vec<Option<String>>; 2];

/// Names, each with the module it belongs to.
type ModuleNames = Vec<(String, String)>;

/// What is kept for two versions.
#[derive(Default)]
pub(super) struct Facts {
    functions: Table<String, Rc<Function>>,
    /// See [`super::unchanged`] and [`Cx::code_unchanged_once`].
    pub(super) code: Table<String, Rc<super::Whole>>,
    /// See [`Cx::later_def`]: by function and variable.
    pub(super) later: Table<(String, String), Option<Rc<BTreeSet<String>>>>,
    /// See [`Cx::later_import`]: by function and variable.
    pub(super) imports: Table<(String, String), Option<(String, String)>>,
    /// Whether a function binds a variable once in both versions, or only
    /// before the function named third.
    pub(super) bound_once: Table<(String, String, Option<String>), bool>,
    /// See [`super::function_reads`]: by symbol.
    pub(super) reads: Table<String, Option<Rc<BTreeSet<String>>>>,
    /// See [`super::builtin_alias`]: the one both versions have.
    pub(super) aliases: Table<String, bool>,
    /// See [`Cx::bound_from`].
    pub(super) bindings: Table<String, Option<Rc<BothBindings>>>,
    /// See [`super::same_definition`]: by class.
    pub(super) defined: Table<String, bool>,
    /// The names a lambda reads in each version, by its container and text.
    pub(super) lambdas: Table<(String, String), Option<Rc<ModuleNames>>>,
    /// Functions whose code, or that of what they call or read, is not the
    /// same (see [`Cx::quick`]).
    pub(super) changed: RefCell<BTreeSet<String>>,
}

pub(super) struct Table<K, V>(RefCell<HashMap<K, V>>);

impl<K, V> Default for Table<K, V> {
    fn default() -> Self {
        Table(RefCell::default())
    }
}

impl<K: Hash + Eq, V: Clone> Table<K, V> {
    pub(super) fn get(&self, key: K, make: impl FnOnce(&K) -> V) -> V {
        if let Some(v) = self.0.borrow().get(&key) {
            return v.clone();
        }
        let v = make(&key);
        let mut kept = self.0.borrow_mut();
        if kept.len() >= MAX_KEPT {
            kept.clear();
        }
        kept.insert(key, v.clone());
        v
    }
}

impl Facts {
    /// Those of two versions, kept for the next comparison of them.
    pub(super) fn of(before: &dyn SimEnv, after: &dyn SimEnv) -> Rc<Facts> {
        type Kept = Option<((u64, u64), Rc<Facts>)>;
        thread_local! {
            static KEPT: RefCell<Kept> = const { RefCell::new(None) };
        }
        let key = (before.flow().serial(), after.flow().serial());
        KEPT.with(|k| {
            let mut k = k.borrow_mut();
            match &*k {
                Some((of, facts)) if *of == key => facts.clone(),
                _ => {
                    let facts = Rc::new(Facts::default());
                    *k = Some((key, facts.clone()));
                    facts
                }
            }
        })
    }
}

/// A function in both versions.
pub(super) struct Function {
    pub(super) code: Code,
    /// Before and after the change (`None`: the version has none).
    sides: OnceCell<[Option<Side>; 2]>,
}

/// A function in one version.
pub(super) struct Side {
    /// It may read docstrings, annotations or the source of functions.
    pub(super) introspects: bool,
    /// It may reach any name of a module.
    pub(super) dynamic: bool,
    /// The attributes it reads of objects.
    pub(super) members: Vec<Member>,
    /// The names of all variables and attributes it reads, its decorators
    /// too, also as an import calls them.
    pub(super) names: BTreeSet<String>,
    /// It may read an attribute whose name it computes.
    pub(super) open: bool,
    /// The name of its first parameter, and the attributes read of it.
    pub(super) this: Option<(String, BTreeSet<String>)>,
    pub(super) calls: Vec<Call>,
    /// The functions defined in it.
    pub(super) inside: Vec<String>,
    /// What the names it reads stand for, and those of its decorators.
    pub(super) reads: Vec<Read>,
    pub(super) decorators: Vec<Read>,
}

/// A call whose callee is no variable of the function.
pub(super) struct Call {
    pub(super) label: String,
    /// A method the code puts on loggers by a name that is not known.
    pub(super) unnamed: bool,
    pub(super) targets: Vec<Target>,
}

pub(super) enum Target {
    Function(String),
    /// A class of the analyzed code that is built.
    Class(String),
}

impl<'c> Cx<'c> {
    pub(super) fn function_facts(&self, symbol: &str) -> Rc<Function> {
        (self.facts.functions).get(symbol.to_owned(), |s| {
            Rc::new(Function {
                code: code::function_code(self.before, self.after, s),
                sides: OnceCell::new(),
            })
        })
    }

    pub(super) fn sides<'f>(&self, symbol: &str, of: &'f Function) -> &'f [Option<Side>; 2] {
        of.sides
            .get_or_init(|| [self.before, self.after].map(|env| self.side(env, symbol)))
    }

    fn side(&self, env: &'c dyn SimEnv, symbol: &str) -> Option<Side> {
        let (def, _, _) = env.function(symbol)?;
        let module = env.module_of(symbol).unwrap_or_default();
        let mut reads = Reads::default();
        reads.parameters(&def.parameters);
        reads.visit_body(&def.body);
        for d in def.parameters.iter().filter_map(|p| p.default()) {
            reads.visit_expr(d);
        }
        // The variables of the functions around it: what they hold is
        // compared with the function, or made by the same code.
        let mut around = BTreeSet::new();
        let mut inner = symbol.to_owned();
        while let Some(outer) = eval::enclosing_function(env, &inner) {
            if let Some((def, _, _)) = env.function(&outer) {
                around.extend(crate::languages::python::flow::local_names(def));
            }
            inner = outer;
        }
        let read: Vec<&str> = reads.chains.iter().map(|c| c[0]).collect();
        (reads.bound).extend(read.into_iter().filter(|n| around.contains(*n)));
        let mut decorators = Reads::default();
        for d in &def.decorator_list {
            decorators.visit_expr(&d.expression);
        }
        let this = def.parameters.iter().next().map(|p| {
            let name = p.name().to_string();
            let mut attrs = SelfAttrs(name.clone(), BTreeSet::new());
            attrs.visit_body(&def.body);
            (name, attrs.1)
        });
        let stand = [
            self.stand_for(env, module, &reads, false),
            self.stand_for(env, module, &decorators, true),
        ];
        let mut names: BTreeSet<String> = BTreeSet::new();
        for r in [&reads, &decorators] {
            let parts = r.chains.iter().flatten().chain(&r.loose);
            names.extend(parts.map(|n| (*n).to_owned()));
        }
        for r in stand.iter().flatten() {
            if let Read::Name { full, .. } | Read::Module(full) = r {
                names.extend(full.rsplit('.').next().map(str::to_owned));
            }
        }
        const COMPUTED: &[&str] = &[
            "getattr",
            "hasattr",
            "setattr",
            "delattr",
            "vars",
            "dir",
            "__dict__",
            "attrgetter",
            "methodcaller",
            "getattr_static",
            "getmembers",
        ];
        let open = COMPUTED.iter().any(|n| names.contains(*n));
        let [read, decorated] = stand;
        Some(Side {
            names,
            open,
            introspects: reads.introspects,
            dynamic: reads.dynamic,
            members: code::members_read(env, symbol, module, &reads),
            this,
            calls: self.calls(env, symbol, module, &reads.bound),
            inside: (reads.functions.iter())
                .map(|f| format!("{symbol}.{f}"))
                .chain(reads.classes.iter().flat_map(|c| {
                    c.body.iter().filter_map(|m| {
                        let m = m.as_function_def_stmt()?;
                        Some(symbol_in(&symbol_in(symbol, &c.name), &m.name))
                    })
                }))
                .filter(|f| env.function(f).is_some())
                .collect(),
            reads: read,
            decorators: decorated,
        })
    }

    /// The calls of `symbol`. A call of a parameter, local or captured name
    /// runs the value it holds, compared as a value; the call graph's
    /// guesses for it are not followed.
    fn calls(
        &self,
        env: &dyn SimEnv,
        symbol: &str,
        module: &str,
        bound: &BTreeSet<&str>,
    ) -> Vec<Call> {
        let mut out = Vec::new();
        for (id, n) in env.flow().nodes_of(symbol) {
            if n.kind != NodeKind::Callsite {
                continue;
            }
            let label = n.label.as_str();
            let local = super::is_identifier(label)
                && (bound.contains(label) || env.enums().resolve(module, &[label]).is_none());
            if local {
                continue;
            }
            // `log.success(...)`: a method the code puts on loggers.
            let of_logger = label
                .rsplit_once('.')
                .and_then(|(_, m)| env.enums().logger_methods.get(m));
            let class = |t: &str| {
                let class = t.strip_suffix(".__init__")?;
                let known = |e: &enums::EnumIndex| e.records.contains_key(class);
                [env, self.before, self.after]
                    .iter()
                    .any(|e| known(e.enums()))
                    .then(|| Target::Class(class.to_owned()))
            };
            let targets = env.call_targets(id).into_iter().flatten();
            let of_methods = of_logger.iter().flat_map(|m| &m.functions);
            out.push(Call {
                label: label.to_owned(),
                unnamed: of_logger.is_some_and(|m| m.unnamed),
                targets: targets
                    .map(crate::fast::Id::as_str)
                    .chain(of_methods.map(String::as_str))
                    .filter_map(|t| match env.function(t) {
                        Some(_) => Some(Target::Function(t.to_owned())),
                        None => class(t),
                    })
                    .collect(),
            });
        }
        out
    }
}
