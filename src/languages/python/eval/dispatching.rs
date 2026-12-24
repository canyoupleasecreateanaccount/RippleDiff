//! `functools.singledispatch` and `singledispatchmethod`: the object a
//! dispatcher is, with what the import registers with it.

use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{self as ast, Expr};
use ruff_text_size::{Ranged, TextRange};

use super::value::{self, FuncVal, Value};
use super::{Binding, Frame, Interp, R, Val};
use crate::languages::python::dispatch::{Registered, register_of};
use crate::languages::python::library;

impl<'s> Interp<'s> {
    /// The dispatcher `maker` (`functools.singledispatch`) makes of `func`.
    pub(super) fn dispatcher(&mut self, maker: &str, func: Value, depth: usize) -> R<Val> {
        let class = match maker {
            "functools.singledispatch" => library::SINGLEDISPATCH,
            _ => library::SINGLEDISPATCHMETHOD,
        };
        let symbol = match &func {
            Value::Func(f) => f.symbol.clone(),
            _ => String::new(),
        };
        let Some(made) = self.construct(class, vec![Some(func)], Vec::new(), depth + 1)? else {
            return Ok(None);
        };
        let snap = self.snap;
        let all = snap
            .enums()
            .dispatch
            .registered(&symbol)
            .unwrap_or_default();
        let imported = all.iter().filter(|r| r.imported);
        self.import_begins();
        let mut r = Ok(true);
        for one in imported {
            r = self.registration(class, &made, one, depth + 1);
            if !matches!(r, Ok(true)) {
                break;
            }
            if snap.module_of(&symbol) != Some(one.module.as_str()) {
                self.notes.insert(format!(
                    "what {} registers with {symbol} counts as registered: the module is imported",
                    one.module
                ));
            }
        }
        self.import_ends();
        if !r? {
            return Ok(self.unknown(format!(
                "what the import registers with {symbol} could not be followed"
            )));
        }
        Ok(Some(made))
    }

    /// Runs one registration; `false` when something in it is not known.
    fn registration(
        &mut self,
        class: &str,
        dispatcher: &Value,
        one: &Registered,
        depth: usize,
    ) -> R<bool> {
        let snap = self.snap;
        let Some(module) = snap.parsed_module(&one.module) else {
            return Ok(false);
        };
        let mut frame = self.module_frame(&one.module, module);
        let range = TextRange::new(one.at[0].into(), one.at[1].into());
        let def = one.function.as_deref().and_then(|f| snap.function(f));
        let decorated = def.and_then(|(def, ..)| {
            let at = def
                .decorator_list
                .iter()
                .position(|d| d.expression.range() == range)?;
            Some((def, at))
        });
        let (types, func) = if let Some((def, at)) = decorated {
            let types = match &def.decorator_list[at].expression {
                Expr::Call(c) => match (&*c.arguments.args, c.arguments.keywords.is_empty()) {
                    ([of], true) => self.eval(&mut frame, of, depth)?,
                    _ => None,
                },
                _ => self.annotated_type(&mut frame, def, depth)?,
            };
            let mut func = Value::Func(std::rc::Rc::new(FuncVal {
                symbol: one.function.clone().unwrap_or_default(),
                captured: Vec::new(),
                bound: None,
                raw: true,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            }));
            // What the decorators under it made of the function.
            for d in def.decorator_list[at + 1..].iter().rev() {
                if register_of(&d.expression).is_some() {
                    continue;
                }
                match self.decorate_static(&one.module, &d.expression, func, depth)? {
                    Some(made) => func = made,
                    None => return Ok(false),
                }
            }
            (types, Some(func))
        } else {
            let Some(call) = call_at(&module.ast.body, range) else {
                return Ok(false);
            };
            let first = match &*call.func {
                Expr::Call(inner) => inner.arguments.args.first(),
                _ => call.arguments.args.first(),
            };
            let (Some(first), Some(last)) = (first, call.arguments.args.last()) else {
                return Ok(false);
            };
            let types = self.eval(&mut frame, first, depth)?;
            (types, self.eval(&mut frame, last, depth)?)
        };
        let (Some(types), Some(func)) = (types, func) else {
            return Ok(false);
        };
        self.register_types(class, dispatcher, types, func, depth)
    }

    /// `@show.register` over a function defined in a call: the function,
    /// `None` when its type is not known.
    pub(super) fn register_by_annotation(
        &mut self,
        f: &mut Frame<'s>,
        dispatcher: &Value,
        class: &str,
        func: Value,
        depth: usize,
    ) -> R<Val> {
        let def = match &func {
            Value::Func(g) => self.snap.function(&g.symbol).map(|(def, _, _)| def),
            _ => None,
        };
        let types = match def {
            Some(def) => self.annotated_type(f, def, depth)?,
            None => None,
        };
        let done = match types {
            Some(types) => {
                self.register_types(class, dispatcher, types, func.clone(), depth + 1)?
            }
            None => false,
        };
        if !done {
            return Ok(self.unknown("the type a function is registered for is not known"));
        }
        Ok(Some(func))
    }

    /// Registers `func` for `types`: a class or a union of classes.
    fn register_types(
        &mut self,
        class: &str,
        dispatcher: &Value,
        types: Value,
        func: Value,
        depth: usize,
    ) -> R<bool> {
        // `int | str` registers each.
        let types = value::union_members(&types).unwrap_or_else(|| vec![types]);
        for of in types {
            let of = match of {
                Value::None => Value::Class("NoneType".into()),
                of => of,
            };
            let args = vec![Some(dispatcher.clone()), Some(of), Some(func.clone())];
            let done = self.invoke(
                &format!("{class}.register"),
                Binding::Call {
                    args,
                    kwargs: Vec::new(),
                },
                depth,
            )?;
            if done.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The type of the first annotated parameter, as `@show.register` reads
    /// it.
    fn annotated_type(
        &mut self,
        frame: &mut Frame<'s>,
        def: &ast::StmtFunctionDef,
        depth: usize,
    ) -> R<Val> {
        let p = &def.parameters;
        let mut given = p.args.iter().chain(&p.posonlyargs).chain(&p.kwonlyargs);
        let Some(of) = given.find_map(|p| p.parameter.annotation.as_deref()) else {
            return Ok(None);
        };
        if let Expr::StringLiteral(text) = of {
            let text = text.value.to_str();
            let Some(parsed) = super::super::nesting::parse_expression(text) else {
                return Ok(None);
            };
            return self.eval(frame, parsed.expr(), depth);
        }
        self.eval(frame, of, depth)
    }
}

/// The call at `range`.
fn call_at(body: &[ast::Stmt], range: TextRange) -> Option<&ast::ExprCall> {
    struct Find<'a>(TextRange, Option<&'a ast::ExprCall>);
    impl<'a> Visitor<'a> for Find<'a> {
        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                Expr::Call(c) if c.range() == self.0 => self.1 = Some(c),
                _ if self.1.is_none() && e.range().contains_range(self.0) => walk_expr(self, e),
                _ => {}
            }
        }
    }
    let mut find = Find(range, None);
    find.visit_body(body);
    find.1
}
