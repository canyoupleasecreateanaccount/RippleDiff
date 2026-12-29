//! The fields of `attrs` classes: `attr.ib(...)` and `field(...)`, with the
//! options that change the generated methods.

use super::*;

/// What `attr.ib(...)` or `field(...)` says of a field.
pub(super) struct AttrsField {
    pub default: FieldDefault,
    pub options: FieldOptions,
    pub hooks: Option<Box<AttrsHooks>>,
}

impl Default for AttrsField {
    fn default() -> AttrsField {
        AttrsField {
            default: FieldDefault::Opaque,
            options: FieldOptions::default(),
            hooks: None,
        }
    }
}

/// The last part of a name of `attrs` (`attr.` and `attrs.` are the same
/// package).
fn of_attrs(full: &str) -> Option<&str> {
    full.strip_prefix("attrs.")
        .or_else(|| full.strip_prefix("attr."))
}

impl EnumIndex {
    /// The name in `attrs` that `expr` is, `validators.optional`.
    pub fn attrs_name(&self, module: &str, expr: &Expr) -> Option<String> {
        let full = self.resolve(module, &dotted(expr)?)?;
        of_attrs(&full).map(str::to_owned)
    }

    /// `Factory(f)` and `Factory(f, takes_self=True)`: `f`, and whether it
    /// gets the object. `Err` for other arguments.
    fn attrs_factory<'e>(
        &self,
        module: &str,
        expr: &'e Expr,
    ) -> Option<Result<(&'e Expr, bool), String>> {
        let Expr::Call(call) = expr else { return None };
        if self.attrs_name(module, &call.func)? != "Factory" {
            return None;
        }
        let other = || Err("attrs Factory() with these arguments".to_owned());
        let (mut factory, mut takes_self) = match call.arguments.args.as_ref() {
            [] => (None, false),
            [f] => (Some(f), false),
            _ => return Some(other()),
        };
        for k in &call.arguments.keywords {
            match (k.arg.as_ref().map(|a| a.as_str()), &k.value) {
                (Some("factory"), f) => factory = Some(f),
                (Some("takes_self"), Expr::BooleanLiteral(b)) => takes_self = b.value,
                _ => return Some(other()),
            }
        }
        Some(
            factory
                .map(|f| (f, takes_self))
                .ok_or(())
                .or_else(|()| other()),
        )
    }

    /// The default a factory gives.
    pub(super) fn made_by(&self, module: &str, factory: &Expr) -> FieldDefault {
        if let Some(l) = factory_lit(factory) {
            return FieldDefault::Literal(l);
        }
        if let Expr::Lambda(l) = factory {
            return match l.parameters {
                None => FieldDefault::Lambda {
                    module: module.to_owned(),
                    start: u32::from(l.range.start()),
                    end: u32::from(l.range.end()),
                },
                Some(_) => FieldDefault::Opaque,
            };
        }
        dotted(without_items(factory))
            .and_then(|p| self.resolve(module, &p))
            .map_or(FieldDefault::Opaque, FieldDefault::Factory)
    }

    /// The default `e` stands for, and how it is made from the object.
    fn attrs_value(
        &self,
        module: &str,
        e: &Expr,
    ) -> Result<(FieldDefault, Option<FromSelf>), String> {
        if let Some(l) = literal(e) {
            return Ok((FieldDefault::Literal(l), None));
        }
        if self.attrs_name(module, e).as_deref() == Some("NOTHING") {
            return Ok((FieldDefault::Required, None));
        }
        if let Some(made) = self.attrs_factory(module, e) {
            return Ok(match made? {
                (f, true) => {
                    let from_self = FromSelf::Factory(Written::at(module, f));
                    (FieldDefault::Opaque, Some(from_self))
                }
                (f, false) => (self.made_by(module, f), None),
            });
        }
        let Written { module, start, end } = Written::at(module, e);
        Ok((FieldDefault::Expr { module, start, end }, None))
    }

    /// The field `v` makes in the body of an `attrs` class whose objects
    /// are ordered or not, or why its methods differ from what the
    /// evaluator generates.
    pub(super) fn attrs_field(
        &self,
        module: &str,
        v: &Expr,
        ordered: bool,
    ) -> Result<AttrsField, String> {
        let mut out = AttrsField::default();
        let mut hooks = AttrsHooks::default();
        if !self.is_attr_ib(module, v) {
            (out.default, hooks.from_self) = self.attrs_value(module, v)?;
            out.hooks = (hooks != AttrsHooks::default()).then(|| Box::new(hooks));
            return Ok(out);
        }
        let Expr::Call(call) = v else {
            return Ok(out);
        };
        out.default = FieldDefault::Required;
        match call.arguments.args.as_ref() {
            [] => {}
            [d] => (out.default, hooks.from_self) = self.attrs_value(module, d)?,
            _ => return Err("attr.ib() with positional options".into()),
        }
        for k in call.arguments.keywords.iter() {
            let Some(arg) = k.arg.as_ref() else {
                return Err("attr.ib(**options)".into());
            };
            let flag = literal(&k.value);
            let none = flag == Some(Lit::None);
            match (arg.as_str(), &flag) {
                ("default", _) => {
                    (out.default, hooks.from_self) = self.attrs_value(module, &k.value)?;
                }
                ("factory", _) if none => {}
                ("factory", _) => out.default = self.made_by(module, &k.value),
                ("type" | "metadata" | "hash", _) => {}
                ("converter" | "validator" | "alias" | "on_setattr", _) if none => {}
                ("converter", _) => hooks.converter = Some(Written::at(module, &k.value)),
                ("validator", _) => hooks.validator = Some(Written::at(module, &k.value)),
                ("alias", Some(Lit::Str(name))) => hooks.alias = Some(name.clone()),
                ("kw_only", Some(Lit::Bool(b))) => out.options.kw_only = Some(*b),
                ("kw_only" | "eq" | "order" | "cmp", _) if none => {}
                ("init", Some(Lit::Bool(b))) => out.options.no_init = !b,
                ("repr", Some(Lit::Bool(b))) => out.options.no_repr = !b,
                // Leaves out of the order what it leaves out of `==`.
                ("eq" | "cmp", Some(Lit::Bool(b))) => out.options.no_compare = !b,
                ("order", Some(Lit::Bool(b))) if *b || !ordered => {}
                ("on_setattr", _) => {
                    hooks.on_set = Some(
                        self.setters(module, &k.value)
                            .ok_or_else(|| "attrs field option on_setattr".to_owned())?,
                    );
                }
                (other, _) => return Err(format!("attrs field option {other}")),
            }
        }
        out.hooks = (hooks != AttrsHooks::default()).then(|| Box::new(hooks));
        Ok(out)
    }

    /// `on_setattr=attrs.setters.convert`, or a list of those.
    fn setters(&self, module: &str, e: &Expr) -> Option<OnSet> {
        let one = |e: &Expr| {
            Some(
                match self.attrs_name(module, e)?.strip_prefix("setters.")? {
                    "NO_OP" => OnSet::Nothing,
                    "frozen" => OnSet::Frozen,
                    "convert" => OnSet::Convert,
                    "validate" => OnSet::Validate,
                    _ => return None,
                },
            )
        };
        let items = match e {
            Expr::List(l) => l.elts.as_slice(),
            Expr::Tuple(t) => t.elts.as_slice(),
            e => return one(e),
        };
        match items
            .iter()
            .map(one)
            .collect::<Option<Vec<_>>>()?
            .as_slice()
        {
            [a] => Some(*a),
            [OnSet::Convert, OnSet::Validate] => Some(OnSet::Both),
            _ => None,
        }
    }
}

/// Puts the methods decorated with fields (`@x.validator`, `@x.default`)
/// into them: the name of the field, whether it is a validator, and the
/// symbol of the method. `None` when one is not a field of the class.
pub(super) fn with_methods(
    fields: &mut [FieldDef],
    methods: Vec<(String, bool, String)>,
) -> Option<()> {
    for (name, checks, symbol) in methods {
        let field = fields.iter_mut().find(|f| f.name == name)?;
        let hooks = field.hooks.get_or_insert_default();
        match checks {
            true => hooks.checks.push(symbol),
            false => {
                field.default = FieldDefault::Opaque;
                hooks.from_self = Some(FromSelf::Method(symbol));
            }
        }
    }
    Some(())
}
