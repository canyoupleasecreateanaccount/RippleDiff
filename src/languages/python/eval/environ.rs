//! The environment. A run starts without variables; a stub sets one:
//! `"?os.environ['BUCKET'] is set": true` gives it a text from outside the
//! run, the same in both versions. Explore sets those the code asks for
//! when the cases without them do not come to the change, or all fail (see
//! `simulation::explore::reach`).

use std::collections::BTreeSet;
use std::rc::Rc;

use super::value::{DictObj, Value};
use super::{Interp, Val};
use crate::fast::HashMap;

/// Variables one run lists.
const LISTED: usize = 12;

const SET: &str = " is set";

/// The question whether the variable `name` is set.
pub fn question(name: &str) -> String {
    format!("?os.environ[{}]{SET}", Value::str(name))
}

/// The variable `key` asks about, as the code writes it, when it is
/// whether one is set.
pub fn asked_in(key: &str) -> Option<&str> {
    let name = key
        .strip_prefix("?os.environ[")?
        .strip_suffix(SET)?
        .strip_suffix(']')?;
    let quote = name.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    name[1..].strip_suffix(quote)
}

/// The variable `key` asks about, when it is whether its text, or what is
/// left of it without the spaces around, is empty.
pub fn text_of(key: &str) -> Option<&str> {
    let name = key.strip_prefix("?bool(os.getenv(")?;
    let quote = name.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let (name, rest) = name[1..].split_once(quote)?;
    matches!(rest, "))" | ").strip())").then_some(name)
}

/// The variable `key` asks about, when it is whether that is a given text,
/// or one of some.
pub fn compared_in(key: &str) -> Option<&str> {
    let name = key.strip_prefix("?os.getenv(")?;
    let quote = name.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let (name, rest) = name[1..].split_once(quote)?;
    let given = rest.strip_prefix(") == ")?;
    given.starts_with(['\'', '"', '*']).then_some(name)
}

#[derive(Default)]
pub(super) struct Environ {
    /// The variables the stubs set.
    given: BTreeSet<String>,
    /// `os.environ` of the run, once it is read.
    held: Option<Rc<DictObj>>,
    /// The variables that were read and are not set, in the order of the
    /// first reads.
    pub(super) missed: Vec<String>,
}

impl Environ {
    pub(super) fn new(stubs: &HashMap<String, Value>) -> Environ {
        let set = stubs.iter().filter(|(_, v)| v.truthy());
        Environ {
            given: set
                .filter_map(|(k, _)| Some(asked_in(k)?.to_owned()))
                .collect(),
            ..Environ::default()
        }
    }

    /// Notes that `key` was not found in `d`.
    pub(super) fn missing(&mut self, d: &DictObj, key: &Value) {
        if let (Some(held), Value::Str(name)) = (&self.held, key)
            && std::ptr::eq(Rc::as_ptr(held), d)
        {
            self.not_set(name);
        }
    }

    pub(super) fn not_set(&mut self, name: &str) {
        if self.missed.len() < LISTED && !self.missed.iter().any(|m| m == name) {
            self.missed.push(name.to_owned());
        }
    }
}

impl Interp<'_> {
    /// `os.environ` as the run finds it.
    pub(super) fn environment(&mut self) -> Val {
        let mut items = Vec::new();
        for name in self.environ.given.clone() {
            let name = Value::str(&name);
            let v = self.external_text("os.getenv", vec![name.clone()])?;
            items.push((name, v));
        }
        let v = Value::dict(items);
        if let Value::Dict(d) = &v {
            self.environ.held = Some(d.clone());
        }
        Some(v)
    }

    /// Whether the run changed nothing in the environment it found.
    pub(super) fn environment_as_found(&self) -> bool {
        let Some(held) = &self.environ.held else {
            return true;
        };
        let given = &self.environ.given;
        let held = held.quiet();
        held.len() == given.len()
            && held
                .iter()
                .all(|(k, _)| matches!(k, Value::Str(s) if given.contains(s.as_ref())))
    }

    /// Sets the variables the stubs give before anything is read: both
    /// versions start with them.
    pub(super) fn set_environment(&mut self) {
        if !self.environ.given.is_empty() {
            let v = self.environment();
            self.module_state.insert("os.environ".into(), v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_names_its_variable() {
        for name in ["BUCKET", "it's", "a]b"] {
            assert_eq!(asked_in(&question(name)), Some(name), "{name}");
        }
        assert_eq!(asked_in("?os.environ['X'] raises KeyError"), None);
        assert_eq!(asked_in("os.environ['X'] is set"), None);
    }
}
