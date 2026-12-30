//! One version returns a value from outside the repository, the other a
//! plain one (`return x` and `return None`): whether they are the same is a
//! question about the outside value, like the ones a run asks when it
//! compares it (`?requests.get()#1.text is None`). The case answers it, or
//! Explore asks it and runs the case with both answers.

use std::collections::BTreeMap;

use std::rc::Rc;

use crate::languages::python::value::{self, Value};
use crate::languages::python::watch::Tracked;

/// How many questions one pair of results asks.
const MOST_ASKED: usize = 4;
/// The longest text of a plain value a question names.
const MOST_SHOWN: usize = 80;
/// How deep the results are looked into.
const DEEPEST: usize = 6;

pub type Answers = BTreeMap<String, serde_json::Value>;

/// What the answers say about the places of two results where one holds a
/// value from outside and the other a plain one.
pub enum Settled {
    /// The values surely differ at one of them, by the answers used.
    Different(Vec<String>),
    /// The two results with these places left out: the answers used make
    /// them equal, but for the questions nothing answers yet.
    Rest {
        before: Value,
        after: Value,
        used: Vec<String>,
        open: Vec<String>,
    },
}

/// See [`Settled`]; `None` when the results have no such place.
pub fn settle(x: &Value, y: &Value, answers: &Answers) -> Option<Settled> {
    let mut found = Found {
        answers,
        places: 0,
        differ: false,
        used: Vec::new(),
        open: Vec::new(),
        seen: Vec::new(),
    };
    let (before, after) = found.walk(x, y, 0);
    if found.places == 0 || found.open.len() > MOST_ASKED {
        return None;
    }
    Some(match found.differ {
        true => Settled::Different(found.used),
        false => Settled::Rest {
            before,
            after,
            used: found.used,
            open: found.open,
        },
    })
}

/// Whether two objects of the analyzed code are of one class and have the
/// same attributes, all known.
fn alike(a: &value::Object, b: &value::Object) -> bool {
    a.class == b.class
        && !value::is_placeholder(&a.class)
        && !a.unresolved
        && !b.unresolved
        && a.attrs.quiet().len() == b.attrs.quiet().len()
        && a.unknown.borrow().is_empty()
        && b.unknown.borrow().is_empty()
}

/// A copy of `o` with other values in its attributes.
fn with_attrs(o: &value::Object, attrs: Vec<(String, Value)>) -> Value {
    Value::Object(Rc::new(value::Object {
        class: o.class.clone(),
        kind: o.kind,
        frozen: o.frozen,
        hashed: o.hashed,
        eq: o.eq,
        order: o.order,
        fields: o.fields.clone(),
        unshown: o.unshown.clone(),
        uncompared: o.uncompared.clone(),
        attrs: Tracked::new(attrs),
        unresolved: o.unresolved,
        left: o.left.clone(),
        unknown: Default::default(),
        custom: o.custom,
    }))
}

/// Two objects, one of each version, and what they became.
type Pair = ([*const value::Object; 2], Option<(Value, Value)>);

struct Found<'a> {
    answers: &'a Answers,
    places: usize,
    differ: bool,
    used: Vec<String>,
    open: Vec<String>,
    /// The pairs of objects looked into so far, with what became of them
    /// (`None` while they are looked into).
    seen: Vec<Pair>,
}

impl Found<'_> {
    fn walk(&mut self, x: &Value, y: &Value, depth: usize) -> (Value, Value) {
        let kept = || (x.clone(), y.clone());
        if depth > DEEPEST {
            return kept();
        }
        let outside = |v: &Value| match v {
            Value::Object(o) if value::is_external(&o.class) => Some(o.clone()),
            _ => None,
        };
        match (outside(x), outside(y)) {
            (Some(_), Some(_)) => return kept(),
            (Some(o), None) => return self.place(&o, value::is_external_text(x), y, kept()),
            (None, Some(o)) => return self.place(&o, value::is_external_text(y), x, kept()),
            (None, None) => {}
        }
        // Objects of the analyzed code, attribute by attribute; one held in
        // several places is the same one in all of them.
        if let (Value::Object(a), Value::Object(b)) = (x, y) {
            let ids = [Rc::as_ptr(a), Rc::as_ptr(b)];
            let met = |(pair, _): &&([_; 2], _)| ids.iter().any(|p| pair.contains(p));
            match self.seen.iter().find(met) {
                Some((pair, Some(made))) if *pair == ids => return made.clone(),
                Some(_) => return kept(),
                None if !alike(a, b) => return kept(),
                None => {}
            }
            let at = self.seen.len();
            self.seen.push((ids, None));
            let (p, q) = (a.attrs.quiet().clone(), b.attrs.quiet().clone());
            let (mut xs, mut ys) = (Vec::new(), Vec::new());
            for (name, v) in p {
                let Some((_, w)) = q.iter().find(|(n, _)| *n == name) else {
                    return kept();
                };
                let (v, w) = self.walk(&v, w, depth + 1);
                xs.push((name.clone(), v));
                ys.push((name, w));
            }
            let made = (with_attrs(a, xs), with_attrs(b, ys));
            self.seen[at].1 = Some(made.clone());
            return made;
        }
        let mut each = |xs: &[Value], ys: &[Value]| -> (Vec<Value>, Vec<Value>) {
            xs.iter()
                .zip(ys)
                .map(|(x, y)| self.walk(x, y, depth + 1))
                .unzip()
        };
        match (x, y) {
            (Value::Tuple(a), Value::Tuple(b)) if a.len() == b.len() => {
                let (a, b) = each(a, b);
                (Value::tuple(a), Value::tuple(b))
            }
            (Value::List(a), Value::List(b))
                if a.kind == b.kind && a.quiet().len() == b.quiet().len() =>
            {
                let (xs, ys) = each(&a.quiet(), &b.quiet());
                (Value::list_of(a.kind, xs), Value::list_of(b.kind, ys))
            }
            (Value::Dict(a), Value::Dict(b)) => {
                let plain = |k: &Value| matches!(k, Value::Str(_) | Value::Int(_));
                let (p, q) = (a.quiet().clone(), b.quiet().clone());
                if p.len() != q.len()
                    || !p.iter().zip(&q).all(|((k, _), (l, _))| {
                        plain(k) && plain(l) && k.to_string() == l.to_string()
                    })
                {
                    return kept();
                }
                let values = |d: &[(Value, Value)]| -> Vec<Value> {
                    d.iter().map(|(_, v)| v.clone()).collect()
                };
                let (xs, ys) = each(&values(&p), &values(&q));
                let with = |d: &[(Value, Value)], vs: Vec<Value>| -> Vec<(Value, Value)> {
                    d.iter().map(|(k, _)| k.clone()).zip(vs).collect()
                };
                (
                    Value::dict_of(a.kind.clone(), with(&p, xs)),
                    Value::dict_of(b.kind.clone(), with(&q, ys)),
                )
            }
            _ => kept(),
        }
    }

    /// One place: the outside value `o` (`text`: made as a str) against
    /// `plain`.
    fn place(
        &mut self,
        o: &value::Object,
        text: bool,
        plain: &Value,
        kept: (Value, Value),
    ) -> (Value, Value) {
        let data = match plain {
            Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Str(_) => true,
            Value::List(l) => l.kind == value::ListKind::Plain,
            Value::Dict(d) => matches!(d.kind, value::DictKind::Plain),
            Value::Tuple(_) => true,
            _ => false,
        };
        if !data || value::holds_outside(plain) || !value::described_by_text(plain) {
            return kept;
        }
        let shown = plain.to_string();
        if shown.len() > MOST_SHOWN {
            return kept;
        }
        self.places += 1;
        let name = &value::question_label(o);
        let gone = (Value::None, Value::None);
        if text && !matches!(plain, Value::Str(_)) {
            self.differ = true;
            return gone;
        }
        let none = matches!(plain, Value::None);
        let question = match none {
            true => format!("?{name} is None"),
            false => format!("?{name} == {shown}"),
        };
        let answer = |key: &str| self.answers.get(key).and_then(serde_json::Value::as_bool);
        // Another answer that decides this one, or its own.
        let equal = format!("?{name} == ");
        let decided = [
            (format!("?{name} is None"), Some(true)),
            (format!("?bool({name})"), Some(!plain.truthy())),
        ]
        .into_iter()
        .find(|(key, given)| *key != question && answer(key) == *given)
        .map(|(key, _)| key)
        .or_else(|| {
            let other =
                |k: &String| k.strip_prefix(&equal).is_some_and(|lit| lit != "*") && *k != question;
            let mut given = self.answers.iter();
            given
                .find(|(k, v)| v.as_bool() == Some(true) && other(k))
                .map(|(k, _)| k.clone())
        });
        match (decided, answer(&question)) {
            (Some(key), _) => {
                self.differ = true;
                self.used.push(key);
            }
            (None, Some(same)) => {
                self.differ |= !same;
                self.used.push(question);
            }
            (None, None) if self.open.contains(&question) => {}
            (None, None) => self.open.push(question),
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outside(name: &str) -> Value {
        value::external_named(&format!("{name}(5)#1"), &format!("{name}()#1"))
    }

    fn result(x: &Value, y: &Value, answers: &[(&str, bool)]) -> Option<Result<Vec<String>, ()>> {
        let answers: Answers = answers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), serde_json::Value::Bool(*v)))
            .collect();
        settle(x, y, &answers).map(|s| match s {
            Settled::Different(_) => Err(()),
            Settled::Rest { open, .. } => Ok(open),
        })
    }

    #[test]
    fn an_outside_value_and_a_plain_one_ask_whether_they_are_equal() {
        let x = outside("load");
        assert_eq!(
            result(&x, &Value::None, &[]),
            Some(Ok(vec!["?load()#1 is None".into()]))
        );
        assert_eq!(
            result(
                &Value::tuple(vec![Value::Int(1), Value::str("a")]),
                &Value::tuple(vec![Value::Int(1), x.clone()]),
                &[]
            ),
            Some(Ok(vec!["?load()#1 == 'a'".into()]))
        );
        assert_eq!(
            result(&x, &Value::list(Vec::new()), &[]),
            Some(Ok(vec!["?load()#1 == []".into()]))
        );
        assert_eq!(result(&x, &x, &[]), None);
        assert_eq!(result(&x, &Value::list(vec![x.clone()]), &[]), None);
    }

    #[test]
    fn answers_of_the_case_decide() {
        let x = outside("load");
        let none = "?load()#1 is None";
        assert_eq!(result(&x, &Value::None, &[(none, true)]), Some(Ok(vec![])));
        assert_eq!(result(&x, &Value::None, &[(none, false)]), Some(Err(())));
        assert_eq!(result(&x, &Value::Int(3), &[(none, true)]), Some(Err(())));
        let falsy = ("?bool(load()#1)", false);
        assert_eq!(result(&x, &Value::Int(3), &[falsy]), Some(Err(())));
        assert_eq!(
            result(&x, &Value::Int(0), &[falsy]),
            Some(Ok(vec!["?load()#1 == 0".into()]))
        );
        assert_eq!(
            result(&x, &Value::Int(3), &[("?load()#1 == 4", true)]),
            Some(Err(()))
        );
    }
}
