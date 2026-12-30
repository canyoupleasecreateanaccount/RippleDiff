//! `obj.__dict__` held as a value (`d = self.__dict__`, `obj.__dict__ = d`):
//! the dict and the attributes of the object are one thing in Python. Here
//! they are two containers, and a change to one is made to the other before
//! the run evaluates the next expression.

use super::super::value::{self, DictObj, Object, Value};
use super::{Interp, as_str};
use std::rc::Rc;

/// The most objects whose dicts the code may hold at a time: each is looked
/// at again and again.
const MAX_LINKS: usize = 256;

/// An object and the dict of its attributes, as of the changes seen last.
pub(super) struct DictLink {
    object: Rc<Object>,
    dict: Rc<DictObj>,
    /// The `__slots__` of its class: what these hold is not in the dict.
    slots: Vec<String>,
    /// The number of the last change to the object, and to the dict.
    seen: (u64, u64),
}

impl DictLink {
    fn now(&self) -> (u64, u64) {
        (self.object.attrs.version(), self.dict.version())
    }

    /// Nothing else reaches one of them.
    fn done(&self) -> bool {
        Rc::strong_count(&self.dict) == 1 || Rc::strong_count(&self.object) == 1
    }

    /// Makes the change to one of them in the other. `false`: there was
    /// none.
    fn follow(&mut self) -> bool {
        const WHY: &str = "the attributes of an object were changed through its __dict__ in a way the run does not follow";
        let now = self.now();
        if now == self.seen {
            return false;
        }
        let unknown = |why: &str| {
            self.object.attrs.poison(why);
            self.dict.poison(why);
        };
        match (now.0 != self.seen.0, now.1 != self.seen.1) {
            _ if self.object.attrs.poisoned() || self.dict.poisoned() => unknown(WHY),
            (true, true) => unknown(WHY),
            (true, false) => match self.object.unknown_list().first() {
                Some((_, why)) => self.dict.poison(why),
                None => {
                    let items = attribute_items(&self.object, &self.slots);
                    *self.dict.borrow_mut() = items;
                }
            },
            _ => {
                let items = self.dict.quiet().clone();
                let known =
                    |k: &Value| as_str(k).is_some_and(|k| !self.slots.iter().any(|s| s == k));
                match items.iter().all(|(k, _)| known(k)) {
                    true => set_attributes(&self.object, items, &self.slots),
                    false => unknown(WHY),
                }
            }
        }
        self.seen = self.now();
        true
    }
}

/// The attributes of an object as the items of its `__dict__`: without
/// those in `slots`.
pub(super) fn attribute_items(o: &Object, slots: &[String]) -> Vec<(Value, Value)> {
    let attrs = o.attrs.quiet();
    let shown = attrs
        .iter()
        .filter(|(k, _)| !value::is_hidden(k) && !slots.contains(k));
    shown.map(|(k, v)| (Value::str(k), v.clone())).collect()
}

/// Makes `items` the attributes of `o`, all of them but those in `slots`.
fn set_attributes(o: &Object, items: Vec<(Value, Value)>, slots: &[String]) {
    let mut attrs = o.attrs.borrow_mut();
    attrs.retain(|(k, _)| value::is_hidden(k) || slots.contains(k));
    let named = items.into_iter();
    attrs.extend(named.filter_map(|(k, v)| Some((as_str(&k)?.to_owned(), v))));
}

impl Interp<'_> {
    /// The dict of the attributes of `o`, the same one each time; `None`
    /// when the code holds too many of them.
    pub(super) fn linked_dict(&mut self, o: &Rc<Object>) -> Option<Value> {
        self.follow_dicts();
        let found = self.dict_links.iter().find(|l| Rc::ptr_eq(&l.object, o));
        if let Some(l) = found {
            return Some(Value::Dict(l.dict.clone()));
        }
        // Reads all of them.
        drop(o.attrs.borrow());
        let slots = self.slots_of(o);
        let Value::Dict(dict) = Value::dict(attribute_items(o, &slots)) else {
            return None;
        };
        self.link(o, &dict, slots).then_some(Value::Dict(dict))
    }

    /// `o.__dict__ = dict`: `false` when the run cannot follow that.
    pub(super) fn replace_with(&mut self, o: &Rc<Object>, dict: &Rc<DictObj>) -> bool {
        self.follow_dicts();
        let items = dict.borrow().clone();
        if dict.poisoned() || items.iter().any(|(k, _)| as_str(k).is_none()) {
            return false;
        }
        // The dict it had is one of its own from here on.
        self.dict_links.retain(|l| !Rc::ptr_eq(&l.object, o));
        for (name, _) in o.unknown_list() {
            o.remove(&name);
        }
        let slots = self.slots_of(o);
        if items
            .iter()
            .any(|(k, _)| as_str(k).is_some_and(|k| slots.iter().any(|s| s == k)))
        {
            return false;
        }
        set_attributes(o, items, &slots);
        self.link(o, dict, slots)
    }

    /// `o.__dict__ = mapping`, a mapping from outside the analyzed code.
    pub(super) fn replace_with_outside(&mut self, o: &Rc<Object>, mapping: Value) {
        self.follow_dicts();
        self.dict_links.retain(|l| !Rc::ptr_eq(&l.object, o));
        for (name, _) in o.unknown_list() {
            o.remove(&name);
        }
        let slots = self.slots_of(o);
        set_attributes(o, Vec::new(), &slots);
        o.store_mapping(mapping);
    }

    /// The names of the attributes of `o` that slots of its class hold.
    fn slots_of(&self, o: &Object) -> Vec<String> {
        if !self.has_slots(&o.class) {
            return Vec::new();
        }
        let line = self.snap.enums().line_of(&o.class).unwrap_or_default();
        let of = |c: &&str| self.own_slots(c).flatten();
        let mut all = line.iter().filter_map(of).collect::<Vec<_>>().concat();
        let attrs = o.attrs.quiet();
        let held = attrs.iter().filter(|(k, _)| self.is_slot(o, k));
        all.extend(held.map(|(k, _)| k.clone()));
        all
    }

    fn link(&mut self, o: &Rc<Object>, dict: &Rc<DictObj>, slots: Vec<String>) -> bool {
        if self.dict_links.len() >= MAX_LINKS {
            return false;
        }
        let mut link = DictLink {
            object: o.clone(),
            dict: dict.clone(),
            slots,
            seen: (0, 0),
        };
        link.seen = link.now();
        self.dict_links.push(link);
        true
    }

    /// Makes the last changes to objects whose dicts the code holds, or to
    /// those dicts, in the other one too.
    pub(super) fn follow_dicts(&mut self) {
        if self.dict_links.is_empty() {
            return;
        }
        self.dict_links.retain(|l| !l.done() || l.now() != l.seen);
        // Several objects may have one dict (`self.__dict__ = shared`).
        for _ in 0..=self.dict_links.len() {
            let mut changed = false;
            for l in &mut self.dict_links {
                changed |= l.follow();
            }
            if !changed {
                break;
            }
        }
    }
}
