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

use std::collections::BTreeMap;
use std::rc::Rc;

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
}

impl Lit {
    /// A fresh value (containers are new objects on every read).
    fn value(&self) -> Value {
        match self {
            Lit::None => Value::None,
            Lit::Bool(b) => Value::Bool(*b),
            Lit::Int(i) => Value::Int(*i),
            Lit::Float(f) => Value::Float(*f),
            Lit::Str(s) => Value::str(s),
            Lit::List(items) => Value::list(items.iter().map(Lit::value).collect()),
            Lit::Tuple(items) => Value::tuple(items.iter().map(Lit::value).collect()),
            Lit::Dict(items) => {
                Value::dict(items.iter().map(|(k, v)| (k.value(), v.value())).collect())
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MemberDef {
    pub name: String,
    /// `None` when the value is not a literal.
    pub value: Option<Lit>,
    /// The canonical member when this name is an alias.
    pub alias_of: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EnumDef {
    pub kind: EnumKind,
    #[serde(default)]
    pub mixin: bool,
    pub members: Vec<MemberDef>,
}

/// Enum classes (by canonical symbol) and, per module, what its top-level
/// names refer to (local name -> dotted target).
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
pub struct EnumIndex {
    pub classes: BTreeMap<String, EnumDef>,
    /// Module constants by full symbol (`pkg.config.MAX_TOTAL`).
    #[serde(default)]
    pub constants: BTreeMap<String, Lit>,
    #[serde(default)]
    aliases: BTreeMap<String, BTreeMap<String, String>>,
}

/// Names stored at module scope (not inside defs or classes) with their
/// store count, and names declared `global` or deleted anywhere.
#[derive(Default)]
struct Stores {
    counts: BTreeMap<String, u32>,
    unsafe_names: std::collections::BTreeSet<String>,
    depth: u32,
}

impl<'a> ruff_python_ast::visitor::Visitor<'a> for Stores {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Global(g) => {
                self.unsafe_names
                    .extend(g.names.iter().map(|n| n.id.to_string()));
            }
            Stmt::Delete(d) => {
                for t in &d.targets {
                    if let Expr::Name(n) = t {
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
                if self.depth == 0 {
                    let name = match stmt {
                        Stmt::FunctionDef(f) => f.name.id.to_string(),
                        Stmt::ClassDef(c) => c.name.id.to_string(),
                        _ => unreachable!(),
                    };
                    *self.counts.entry(name).or_default() += 1;
                }
                self.depth += 1;
                ruff_python_ast::visitor::walk_stmt(self, stmt);
                self.depth -= 1;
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
        // A container changed in place anywhere is not a constant.
        match expr {
            Expr::Subscript(s) if s.ctx != ast::ExprContext::Load => {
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
        ruff_python_ast::visitor::walk_expr(self, expr);
    }
}

/// Value of a constant expression: literals, unary and binary operators,
/// and earlier constants of the same module.
fn const_eval(expr: &Expr, known: &BTreeMap<String, Lit>) -> Option<Value> {
    use super::value::{BinOp, Flow, binop, negate};
    if let Some(l) = literal(expr) {
        return Some(l.value());
    }
    let flow = match expr {
        Expr::Name(n) => return known.get(n.id.as_str()).map(Lit::value),
        Expr::List(l) => {
            let items = l
                .elts
                .iter()
                .map(|e| const_eval(e, known))
                .collect::<Option<Vec<_>>>()?;
            return (items.len() <= super::value::MAX_ITEMS).then(|| Value::list(items));
        }
        Expr::Tuple(l) => {
            let items = l
                .elts
                .iter()
                .map(|e| const_eval(e, known))
                .collect::<Option<Vec<_>>>()?;
            return (items.len() <= super::value::MAX_ITEMS).then(|| Value::tuple(items));
        }
        Expr::Dict(d) => {
            let out = Value::dict(Vec::new());
            let Value::Dict(cell) = &out else { return None };
            for item in &d.items {
                let k = const_eval(item.key.as_ref()?, known)?;
                let v = const_eval(&item.value, known)?;
                if !matches!(super::value::dict_set(cell, k, v), Flow::Value(_)) {
                    return None;
                }
            }
            return Some(out);
        }
        Expr::UnaryOp(u) => {
            let v = const_eval(&u.operand, known)?;
            match u.op {
                UnaryOp::USub => negate(&v),
                UnaryOp::Not => Flow::Value(Value::Bool(!v.truthy())),
                _ => return None,
            }
        }
        Expr::BinOp(b) => {
            let op = match b.op {
                ast::Operator::Add => BinOp::Add,
                ast::Operator::Sub => BinOp::Sub,
                ast::Operator::Mult => BinOp::Mul,
                ast::Operator::Div => BinOp::Div,
                ast::Operator::FloorDiv => BinOp::FloorDiv,
                ast::Operator::Mod => BinOp::Mod,
                _ => return None,
            };
            binop(
                op,
                &const_eval(&b.left, known)?,
                &const_eval(&b.right, known)?,
            )
        }
        _ => return None,
    };
    match flow {
        Flow::Value(v) => Some(v),
        _ => None,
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
            Value::Dict(d) => Lit::Dict(
                d.borrow()
                    .iter()
                    .map(|(k, v)| Some((Lit::from_value(k)?, Lit::from_value(v)?)))
                    .collect::<Option<_>>()?,
            ),
            Value::Enum(_) | Value::Range(..) | Value::View(..) => return None,
        })
    }
}

fn module_constants(m: &ParsedModule) -> BTreeMap<String, Lit> {
    use ruff_python_ast::visitor::Visitor;
    let mut stores = Stores::default();
    stores.visit_body(&m.ast.body);
    let mut out = BTreeMap::new();
    for stmt in &m.ast.body {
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
        if let Some(lit) = const_eval(value, &out).as_ref().and_then(Lit::from_value) {
            out.insert(name.to_owned(), lit);
        }
    }
    out
}

fn is_package(m: &ParsedModule) -> bool {
    m.path.ends_with("__init__.py")
}

/// Absolute module of `from <level dots><module> import ...` in `current`.
fn absolute(current: &str, package: bool, level: u32, module: Option<&str>) -> Option<String> {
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
    for stmt in &m.ast.body {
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
                    out.insert(local, format!("{base}.{}", a.name.id));
                }
            }
            Stmt::ClassDef(c) => {
                out.insert(c.name.id.to_string(), format!("{name}.{}", c.name.id));
            }
            Stmt::Assign(a) => {
                if let [Expr::Name(n)] = a.targets.as_slice() {
                    out.insert(n.id.to_string(), format!("{name}.{}", n.id));
                }
            }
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
        let mut index = EnumIndex::default();
        for (name, m) in modules {
            index.aliases.insert(name.clone(), module_aliases(name, m));
            for (k, v) in module_constants(m) {
                index.constants.insert(format!("{name}.{k}"), v);
            }
        }
        // Classes whose bases include an Enum class found so far; repeat so
        // that a subclass of an Enum defined later is found too.
        for _ in 0..4 {
            let before = index.classes.len();
            for (name, m) in modules {
                for stmt in &m.ast.body {
                    if let Stmt::ClassDef(c) = stmt {
                        let symbol = format!("{name}.{}", c.name.id);
                        if !index.classes.contains_key(&symbol)
                            && let Some((kind, mixin)) = index.enum_kind(name, c)
                        {
                            let mut def = members(kind, c);
                            def.mixin = mixin;
                            index.classes.insert(symbol, def);
                        }
                    }
                }
            }
            if index.classes.len() == before {
                break;
            }
        }
        index
    }

    /// The part a slice bundle needs: all classes and constants, the names
    /// of `modules`, and the names of modules that re-export one of them.
    pub fn slice(&self, modules: &std::collections::BTreeSet<&str>) -> EnumIndex {
        if self.classes.is_empty() && self.constants.is_empty() {
            return EnumIndex::default();
        }
        let targets: std::collections::BTreeSet<&str> = self
            .classes
            .keys()
            .chain(self.constants.keys())
            .map(String::as_str)
            .collect();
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
            .filter(|(m, a)| modules.contains(m.as_str()) || reexports(a))
            .map(|(m, a)| (m.clone(), a.clone()))
            .collect();
        EnumIndex {
            classes: self.classes.clone(),
            constants: self.constants.clone(),
            aliases,
        }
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

    /// The dotted target a name chain refers to, following re-exports.
    pub fn resolve(&self, module: &str, parts: &[&str]) -> Option<String> {
        let (first, rest) = parts.split_first()?;
        let base = self.aliases.get(module)?.get(*first)?;
        let mut full = std::iter::once(base.as_str())
            .chain(rest.iter().copied())
            .collect::<Vec<_>>()
            .join(".");
        // `pkg.Color` where pkg/__init__.py imports Color from a submodule.
        for _ in 0..8 {
            if self.classes.contains_key(&full)
                || self.constants.contains_key(&full)
                || self.split_member(&full).is_some()
            {
                return Some(full);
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
        Some(full)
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
        let alias_of = lit.as_ref().and_then(|l| {
            out.iter()
                .filter(|m| m.alias_of.is_none())
                .find(|m| {
                    m.value
                        .as_ref()
                        .is_some_and(|x| equals(&x.value(), &l.value()) == Ok(true))
                })
                .map(|m| m.name.clone())
        });
        out.push(MemberDef {
            name: target,
            value: lit,
            alias_of,
        });
    }
    EnumDef {
        kind,
        mixin: false,
        members: out,
    }
}
