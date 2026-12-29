//! Names a function reads through `globals()`: `globals()["name"]`,
//! `globals().get(name, default)` and `name in globals()` are reads of an
//! attribute of its module, and `globals()["name"] = value` binds the name
//! as `global name; name = value` does. The same through a variable that
//! only holds it (`g = globals()`).

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Stmt};

use super::{Abort, Frame, HashSet, Interp, R, Val, as_str, shadowed};
use crate::languages::python::ParsedModule;
use crate::languages::python::value::{self, Value};

/// How a name is read there.
enum Read<'e> {
    Item,
    Get(Option<&'e Expr>),
    Has(bool),
}

fn is_namespace(f: &Frame<'_>, e: &Expr) -> bool {
    match e {
        Expr::Name(n) => f.namespaces.contains(n.id.as_str()),
        e => is_call(e) && !shadowed(f, "globals"),
    }
}

/// Whether functions of the module bind `name` (`global name`,
/// `globals()["name"] = value`) and no code that its import runs does: the
/// module has it only once one of them ran.
fn only_functions_bind(module: &ParsedModule, name: &str) -> bool {
    #[derive(Default)]
    struct Top {
        names: HashSet<String>,
        star: bool,
    }
    impl<'a> Visitor<'a> for Top {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(d) => {
                    self.names.insert(d.name.id.to_string());
                }
                Stmt::ClassDef(d) => {
                    self.names.insert(d.name.id.to_string());
                }
                Stmt::Import(i) => {
                    let names = i.names.iter().map(|a| a.asname.as_ref().unwrap_or(&a.name));
                    self.names.extend(names.map(|n| n.id.to_string()));
                }
                Stmt::ImportFrom(i) => {
                    self.star |= i.names.iter().any(|a| a.name.id.as_str() == "*");
                    let names = i.names.iter().map(|a| a.asname.as_ref().unwrap_or(&a.name));
                    self.names.extend(names.map(|n| n.id.to_string()));
                }
                _ => walk_stmt(self, stmt),
            }
        }

        fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
            let ast::ExceptHandler::ExceptHandler(e) = h;
            self.names.extend(e.name.iter().map(|n| n.id.to_string()));
            ruff_python_ast::visitor::walk_except_handler(self, h);
        }

        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                Expr::Name(n) if !n.ctx.is_load() => {
                    self.names.insert(n.id.to_string());
                }
                // Names bound in ways this does not see.
                Expr::Call(_) if is_call(e) => self.star = true,
                Expr::Call(c)
                    if matches!(&*c.func, Expr::Name(n)
                        if matches!(n.id.as_str(), "exec" | "setattr" | "vars" | "locals")) =>
                {
                    self.star = true;
                }
                _ => {}
            }
            walk_expr(self, e);
        }
    }
    let written = || {
        let d = super::dynamic::dynamic(module);
        !d.any && d.names.contains(name)
    };
    if !super::set_by_functions(module, name) && !written() {
        return false;
    }
    let mut top = Top::default();
    top.visit_body(&module.ast.body);
    !top.star && !top.names.contains(name)
}

/// `globals()`.
fn is_call(e: &Expr) -> bool {
    matches!(e, Expr::Call(c)
        if c.arguments.is_empty()
            && matches!(&*c.func, Expr::Name(n) if n.id.as_str() == "globals"))
}

/// The variables of a function with this body that are bound once, to
/// `globals()`, and used only to read and to store single names.
pub(in crate::languages::python) fn held(body: &[Stmt]) -> HashSet<String> {
    #[derive(Default)]
    struct Uses {
        held: HashSet<String>,
        other: HashSet<String>,
        /// Functions and classes inside the body.
        depth: usize,
    }
    impl Uses {
        /// `e` where a namespace may stand.
        fn namespace(&mut self, e: &Expr) {
            if self.depth > 0 || !e.is_name_expr() {
                self.visit_expr(e);
            }
        }
    }
    impl<'a> Visitor<'a> for Uses {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Assign(a)
                    if self.depth == 0
                        && is_call(&a.value)
                        && let [Expr::Name(n)] = &a.targets[..] =>
                {
                    if !self.held.insert(n.id.to_string()) {
                        self.other.insert(n.id.to_string());
                    }
                }
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                    let name = match stmt {
                        Stmt::FunctionDef(d) => &d.name,
                        Stmt::ClassDef(d) => &d.name,
                        _ => return,
                    };
                    self.other.insert(name.id.to_string());
                    self.depth += 1;
                    walk_stmt(self, stmt);
                    self.depth -= 1;
                }
                Stmt::Global(g) => self.other.extend(g.names.iter().map(|n| n.id.to_string())),
                Stmt::Nonlocal(g) => self.other.extend(g.names.iter().map(|n| n.id.to_string())),
                Stmt::Import(i) => {
                    let names = i.names.iter().map(|a| a.asname.as_ref().unwrap_or(&a.name));
                    self.other.extend(names.map(|n| n.id.to_string()));
                }
                Stmt::ImportFrom(i) => {
                    let names = i.names.iter().map(|a| a.asname.as_ref().unwrap_or(&a.name));
                    self.other.extend(names.map(|n| n.id.to_string()));
                }
                _ => walk_stmt(self, stmt),
            }
        }

        fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
            let ast::ExceptHandler::ExceptHandler(e) = h;
            self.other.extend(e.name.iter().map(|n| n.id.to_string()));
            ruff_python_ast::visitor::walk_except_handler(self, h);
        }

        fn visit_pattern(&mut self, p: &'a ast::Pattern) {
            let name = match p {
                ast::Pattern::MatchAs(m) => m.name.as_ref(),
                ast::Pattern::MatchStar(m) => m.name.as_ref(),
                ast::Pattern::MatchMapping(m) => m.rest.as_ref(),
                _ => None,
            };
            self.other.extend(name.map(|n| n.id.to_string()));
            ruff_python_ast::visitor::walk_pattern(self, p);
        }

        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                Expr::Name(n) => {
                    self.other.insert(n.id.to_string());
                }
                Expr::Lambda(_) => {
                    self.depth += 1;
                    walk_expr(self, e);
                    self.depth -= 1;
                }
                Expr::Subscript(s) if !matches!(s.ctx, ast::ExprContext::Del) => {
                    self.namespace(&s.value);
                    self.visit_expr(&s.slice);
                }
                Expr::Call(c)
                    if c.arguments.keywords.is_empty()
                        && let Expr::Attribute(a) = &*c.func
                        && a.attr.as_str() == "get" =>
                {
                    self.namespace(&a.value);
                    for e in &c.arguments.args {
                        self.visit_expr(e);
                    }
                }
                Expr::Compare(c) if let [ast::CmpOp::In | ast::CmpOp::NotIn] = &c.ops[..] => {
                    self.visit_expr(&c.operands[0]);
                    self.namespace(&c.operands[1]);
                }
                _ => walk_expr(self, e),
            }
        }
    }
    let mut uses = Uses::default();
    uses.visit_body(body);
    uses.held.retain(|n| !uses.other.contains(n));
    uses.held
}

impl<'s> Interp<'s> {
    /// Whether `g = globals()` makes the variable another name of the
    /// module's names, see [`held`].
    pub(super) fn holds_namespace(&self, f: &Frame<'s>, a: &ast::StmtAssign) -> bool {
        is_call(&a.value)
            && !shadowed(f, "globals")
            && matches!(&a.targets[..], [Expr::Name(n)]
            if self.snap.function(&f.symbol).is_some_and(|(def, _, _)| {
                let given = def.parameters.iter().any(|p| p.name().id == n.id);
                !given && held(&def.body).contains(n.id.as_str())
            }))
    }

    /// `globals()[key] = v`: gives why it is not modeled, if so. `None` when
    /// `target` is no such item.
    pub(super) fn global_store(
        &mut self,
        f: &mut Frame<'s>,
        target: &ast::ExprSubscript,
        v: &Val,
        depth: usize,
    ) -> R<Option<Option<String>>> {
        if !is_namespace(f, &target.value) {
            return Ok(None);
        }
        let key = self.eval(f, &target.slice, depth)?;
        let named = key.as_ref().and_then(as_str);
        let Some(name) = named.filter(|n| !n.starts_with("__")) else {
            return Ok(Some(Some(match &key {
                Some(key) => format!(
                    "globals() written with {} is outside the simulation subset",
                    value::repr_with(key, Default::default())
                ),
                None => "an item of globals() whose name is not known".into(),
            })));
        };
        let module = f.module_name.clone();
        self.set_module_attr(&module, name, v.clone());
        Ok(Some(None))
    }

    /// The value of `expr` when it is such a read; `None` for anything else.
    pub(super) fn global_read(
        &mut self,
        f: &mut Frame<'s>,
        expr: &Expr,
        depth: usize,
    ) -> R<Option<Val>> {
        let namespace = |e: &Expr| is_namespace(f, e);
        let (key, read) = match expr {
            Expr::Subscript(s) if namespace(&s.value) => (&*s.slice, Read::Item),
            Expr::Call(c)
                if c.arguments.keywords.is_empty()
                    && let Expr::Attribute(a) = &*c.func
                    && a.attr.as_str() == "get"
                    && namespace(&a.value) =>
            {
                match &c.arguments.args[..] {
                    [key] => (key, Read::Get(None)),
                    [key, default] => (key, Read::Get(Some(default))),
                    _ => return Ok(None),
                }
            }
            Expr::Compare(c)
                if let [op @ (ast::CmpOp::In | ast::CmpOp::NotIn)] = &c.ops[..]
                    && namespace(&c.operands[1]) =>
            {
                (&c.operands[0], Read::Has(*op == ast::CmpOp::In))
            }
            _ => return Ok(None),
        };
        let Some(key) = self.eval(f, key, depth)? else {
            return Ok(Some(None));
        };
        let default = match read {
            Read::Get(Some(e)) => {
                let Some(v) = self.eval(f, e, depth)? else {
                    return Ok(Some(None));
                };
                v
            }
            _ => Value::None,
        };
        // Whether a function that binds the name ran before is not known.
        if matches!(read, Read::Has(_) | Read::Get(_))
            && let Some(name) = as_str(&key)
            && !(self.module_state).contains_key(&format!("{}.{name}", f.module_name))
            && only_functions_bind(f.module, name)
        {
            let Some(names) = self.external_name(&format!("{}.globals()", f.module_name)) else {
                return Ok(Some(None));
            };
            let bound = self.external_compare(ast::CmpOp::In, &key, &names);
            match (self.flow(bound)?, &read) {
                (None, _) => return Ok(Some(None)),
                (Some(Value::Bool(false)), Read::Get(_)) => return Ok(Some(Some(default))),
                (Some(Value::Bool(is)), Read::Has(within)) => {
                    return Ok(Some(Some(Value::Bool(is == *within))));
                }
                _ => {}
            }
        }
        // Names a module object has without its namespace holding them.
        let found = match as_str(&key) {
            Some(name) if !name.starts_with("__") => {
                let module = Value::Module(f.module_name.as_str().into());
                let found = self.get_attribute(&module, name, depth)?;
                self.note_name(&module, name, found.is_some());
                found
            }
            _ => Some(self.unknown(format!(
                "globals() read with {} is outside the simulation subset",
                value::repr_with(&key, Default::default())
            ))),
        };
        Ok(Some(match (read, found) {
            (_, Some(None)) => None,
            (Read::Has(within), found) => Some(Value::Bool(found.is_some() == within)),
            (_, Some(v)) => v,
            (Read::Get(_), None) => Some(default),
            (Read::Item, None) => {
                return Err(Abort::Raise {
                    exc: "KeyError".into(),
                    msg: value::repr_with(&key, Default::default()),
                });
            }
        }))
    }
}
