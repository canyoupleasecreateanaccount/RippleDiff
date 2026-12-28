//! Names a function reads through `globals()`: `globals()["name"]`,
//! `globals().get(name, default)` and `name in globals()` are reads of an
//! attribute of its module, and `globals()["name"] = value` binds the name
//! as `global name; name = value` does.

use ruff_python_ast::{self as ast, Expr};

use super::{Abort, Frame, Interp, R, Val, as_str, shadowed};
use crate::languages::python::value::{self, Value};

/// How a name is read there.
enum Read<'e> {
    Item,
    Get(Option<&'e Expr>),
    Has(bool),
}

fn is_namespace(f: &Frame<'_>, e: &Expr) -> bool {
    matches!(e, Expr::Call(c)
        if c.arguments.is_empty()
            && matches!(&*c.func, Expr::Name(n) if n.id.as_str() == "globals"))
        && !shadowed(f, "globals")
}

impl<'s> Interp<'s> {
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
