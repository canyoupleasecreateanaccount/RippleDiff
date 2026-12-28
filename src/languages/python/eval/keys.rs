//! Keys that a mapping from outside the analyzed code does not have in a
//! run: `'k' in d` was answered no, or reading `d['k']` raises `KeyError`.
//! Every way to ask for the key gets that answer, so a version that asks
//! first and one that catches the error agree.

use super::*;

/// Methods that put nothing into what they are called on.
const READING: &[&str] = &[
    ".__contains__",
    ".__delitem__",
    ".__getitem__",
    ".__len__",
    ".copy",
    ".get",
    ".items",
    ".keys",
    ".values",
];

/// Most names of values kept as given to outside code.
const KEPT: usize = 256;

impl Interp<'_> {
    /// The name of the item of `o`, a value from outside, under `key`, when
    /// that is a text or a tuple: a key of a mapping.
    pub(super) fn key_item(&self, o: &value::Object, key: &Value) -> Option<String> {
        let named = matches!(key, Value::Str(_) | Value::Tuple(_)) || value::is_external_text(key);
        if !named || !value::is_external(&o.class) {
            return None;
        }
        let text = external_key_text(key).or_else(|| index_text(key).map(|(shown, _)| shown))?;
        Some(format!("[{text}]"))
    }

    /// Whether the mapping `o` from outside has the key `key` for sure: the
    /// run wrote it there (`true`), or deleted it (`false`), and called
    /// nothing since that could change that. Only for a text or a tuple: a
    /// number may be a place in a sequence.
    pub(super) fn key_known(&self, o: &value::Object, key: &Value) -> Option<bool> {
        let item = self.key_item(o, key)?;
        if self.filled.contains(value::placeholder_label(&o.class)) {
            return None;
        }
        let has = !value::item_deleted(o, &item);
        if has {
            let v = o.get(&item)?;
            if value::is_grown(o, &item, &v) {
                return None;
            }
        }
        // Another key, from outside too, could be the same one.
        let changed = value::assigned_attrs(o).iter().any(|(name, _)| {
            *name != item
                && name.starts_with('[')
                && (name.contains('<') || item.contains('<'))
                && value::item_deleted(o, name) == has
        });
        (!changed).then_some(has)
    }

    /// Whether the mapping `o` from outside has no key `key` in this run.
    pub(super) fn key_missing(&mut self, o: &value::Object, key: &Value) -> bool {
        if self.key_known(o, key) == Some(false) {
            return true;
        }
        let Value::Str(k) = key else { return false };
        let asked = format!("?{key} in {}", value::question_label(o));
        let family = format!("?* in {}", value::question_label(o));
        let known = [asked, family].into_iter().find_map(|q| {
            let answer = self.stubs.get(&q).or_else(|| self.made_answers.get(&q))?;
            Some((answer.truthy(), q))
        });
        let missing = match known {
            Some((has, q)) => (!has).then_some(q),
            None => self.raising.key_error(&value::question_label(o), k),
        };
        let Some(question) = missing else {
            return false;
        };
        let label = value::placeholder_label(&o.class);
        // Code outside may have put it there since.
        if o.get(&format!("[{key}]")).is_some()
            || o.unknown_reason(&format!("[{key}]")).is_some()
            || self.filled.contains(label)
        {
            return false;
        }
        self.answered_about(&[label.to_owned()], question);
        true
    }

    /// Notes what a call outside the analyzed code could put items into.
    pub(super) fn may_fill(&mut self, args: &[Val], kwargs: &[(String, Val)]) {
        fn walk(v: &Value, depth: usize, out: &mut Vec<String>) {
            match v {
                Value::Object(o) if value::is_placeholder(&o.class) => {
                    out.push(value::placeholder_label(&o.class).to_owned());
                }
                Value::List(l) if depth < 3 => {
                    l.quiet().iter().for_each(|x| walk(x, depth + 1, out));
                }
                Value::Tuple(t) if depth < 3 => t.iter().for_each(|x| walk(x, depth + 1, out)),
                Value::Dict(d) if depth < 3 => {
                    d.quiet().iter().for_each(|(_, x)| walk(x, depth + 1, out));
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        for v in args.iter().chain(kwargs.iter().map(|(_, v)| v)).flatten() {
            walk(v, 0, &mut found);
        }
        for name in found {
            if self.filled.len() < KEPT {
                self.filled.insert(name);
            }
        }
    }

    /// Notes a call of the method `suffix` (`.update`) of `o`, a value from
    /// outside the analyzed code.
    pub(super) fn method_may_fill(&mut self, o: &value::Object, suffix: &str) {
        if !READING.contains(&suffix) && self.filled.len() < KEPT {
            let name = value::placeholder_label(&o.class);
            if !self.filled.contains(name) {
                self.filled.insert(name.to_owned());
            }
        }
    }
}
