//! Classes whose constructor is outside the analyzed code and sets the
//! fields the class body declares (pydantic models), built from a mapping:
//! `Model(**row)`, `Model.model_validate(row)`.

use super::*;

/// The base classes of pydantic models.
pub(super) const PYDANTIC: &[&str] = &["pydantic.BaseModel", "pydantic.main.BaseModel"];

impl Interp<'_> {
    /// The base class outside the analyzed code whose constructor got a
    /// mapping from outside (`Model(**row)`) for `o`, when the class body
    /// declares a field `name`: the mapping may have it, so what the body
    /// gives it is not what the object has.
    pub(super) fn spread_field(&self, o: &value::Object, name: &str) -> Option<String> {
        let base = value::outside_init_keyword(o, SPREAD)?;
        let enums = self.snap.enums();
        let bases = enums.record_def(&o.class).map(|r| &r.bases[..]);
        std::iter::once(o.class.as_str())
            .chain(bases.unwrap_or_default().iter().map(String::as_str))
            .any(|c| self.declares_field(c, name))
            .then_some(base)
    }

    /// Whether the body of the class `class` has `name: T` or `name: T = x`
    /// for a `T` other than `ClassVar`.
    fn declares_field(&self, class: &str, name: &str) -> bool {
        let find = || {
            let rec = self.snap.enums().record_def(class)?;
            let path = class.strip_prefix(&format!("{}.", rec.module))?;
            let module = self.snap.parsed_module(&rec.module)?;
            let mut body = super::super::effective_body(&module.ast.body);
            for part in path.split('.') {
                let c = body.iter().find_map(|s| match s {
                    Stmt::ClassDef(c) if c.name.id.as_str() == part => Some(c),
                    _ => None,
                })?;
                body = c.body.iter().collect();
            }
            let of_class = |ann: &Expr| {
                let named = match ann {
                    Expr::Subscript(s) => &s.value,
                    other => other,
                };
                dotted(named).is_some_and(|p| p.last() == Some(&"ClassVar"))
            };
            body.iter().find_map(|s| match s {
                Stmt::AnnAssign(a) if matches!(a.target.as_ref(), Expr::Name(n) if n.id.as_str() == name) => {
                    Some(!of_class(&a.annotation))
                }
                _ => None,
            })
        };
        !name.starts_with('_') && find().unwrap_or(false)
    }

    /// `Model.model_validate(data)` and `Model.parse_obj(data)` of a
    /// pydantic model of the analyzed code: the keywords of the call
    /// `Model(**data)` that gives the same. `None` for other data and for
    /// other classes.
    pub(super) fn validated_as(
        &self,
        class: &str,
        method: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Option<Vec<(String, Val)>> {
        if !matches!(method, "model_validate" | "parse_obj") || !kwargs.is_empty() {
            return None;
        }
        let outside = self.outside_bases(class);
        if outside.is_empty() || !outside.iter().all(|b| PYDANTIC.contains(&b.as_str())) {
            return None;
        }
        match args {
            [Some(Value::Dict(d))] => (d.borrow().iter())
                .map(|(k, v)| Some((as_str(k)?.to_owned(), Some(v.clone()))))
                .collect(),
            [Some(v)] if self.is_outside(v) => Some(vec![(SPREAD.to_owned(), Some(v.clone()))]),
            _ => None,
        }
    }
}
