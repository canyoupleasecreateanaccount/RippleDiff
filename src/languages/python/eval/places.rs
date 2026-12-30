//! Attributes and names of modules that hold `None` until code that is no
//! part of the run sets them (`self.model = None` in a constructor,
//! `self.model = build()` in `fit()`): a scenario may say what they hold
//! when the entry is called, with a stub named like the place
//! (`pkg.models.Predictor.model`). What a constructor or the module leaves
//! there is replaced as well when the name says so (see [`SET_BEFORE`]):
//! other code had its turn since.

use super::*;

/// Most objects looked at for attributes to fill in.
const MOST_OBJECTS: usize = 2_000;

/// After the name of a place whose value replaces also one that is not
/// `None` (`pkg.models.Queue.items (set before)`).
pub const SET_BEFORE: &str = " (set before)";

/// What the stubs give the places of a run.
#[derive(Default)]
pub(super) struct Places {
    attributes: Vec<Attribute>,
    /// By the full name.
    names: Vec<(String, Value)>,
}

struct Attribute {
    class: String,
    name: String,
    given: Value,
    /// Also in place of what the object has.
    replaces: bool,
}

impl Interp<'_> {
    /// Finds the stubs that name a place.
    pub(super) fn find_places(&mut self) {
        let index = self.snap.enums();
        for (key, v) in self.stubs {
            let set_before = key.strip_suffix(SET_BEFORE);
            let full = set_before.unwrap_or(key);
            let Some((owner, name)) = full.rsplit_once('.') else {
                continue;
            };
            if full.starts_with('?') || self.snap.function(full).is_some() {
                continue;
            }
            if index.record_def(owner).is_some() {
                self.places.attributes.push(Attribute {
                    class: owner.to_owned(),
                    name: name.to_owned(),
                    given: v.clone(),
                    replaces: set_before.is_some(),
                });
            } else if self.snap.parsed_module(owner).is_some() {
                self.places.names.push((full.to_owned(), v.clone()));
            }
        }
        // In one order whatever the stubs are kept in.
        (self.places.attributes).sort_by(|a, b| (&a.class, &a.name).cmp(&(&b.class, &b.name)));
    }

    /// Gives the objects in `v` what their attributes hold by the time the
    /// entry is called.
    pub(super) fn fill_places(&mut self, v: &Val) -> R<()> {
        let Some(v) = v else { return Ok(()) };
        if self.places.attributes.is_empty() {
            return Ok(());
        }
        let objects = value::objects_in(v, MOST_OBJECTS);
        for i in 0..self.places.attributes.len() {
            let Attribute {
                class,
                name,
                replaces,
                ..
            } = &self.places.attributes[i];
            let index = self.snap.enums();
            let waits = |o: &std::rc::Rc<value::Object>| {
                (index.line_of(&o.class)).is_some_and(|line| line.contains(&class.as_str()))
                    && o.unknown_reason(name).is_none()
                    && match o.get(name) {
                        _ if *replaces => true,
                        Some(held) => matches!(held, Value::None),
                        None => (index.class_attr(&o.class, name))
                            .is_none_or(|held| matches!(held, Value::None)),
                    }
            };
            let waiting: Vec<_> = objects.iter().filter(|o| waits(o)).cloned().collect();
            if waiting.is_empty() {
                continue;
            }
            let (name, given) = (name.clone(), self.places.attributes[i].given.clone());
            let place = format!("{class}.{name}");
            let given = match self.built_place(&place, &given)? {
                Some(given) => given,
                None => continue,
            };
            self.places.attributes[i].given = given.clone();
            for o in waiting {
                let mut attrs = o.attrs.quiet_mut();
                match attrs.iter_mut().find(|(k, _)| *k == name) {
                    Some((_, held)) => *held = given.clone(),
                    None => attrs.push((name.clone(), given.clone())),
                }
            }
        }
        Ok(())
    }

    /// Gives the module's name `full` what it holds by the time the entry
    /// is called, unless the run has bound it already.
    pub(super) fn fill_name(&mut self, full: &str) -> R<()> {
        let Some(i) = (self.places.names.iter()).position(|(name, _)| name == full) else {
            return Ok(());
        };
        let (full, given) = self.places.names.swap_remove(i);
        if self.rebound.contains_key(&full) {
            return Ok(());
        }
        if let Some(given) = self.built_place(&full, &given)? {
            let given = Some(given);
            self.fill_places(&given)?;
            self.module_reasons.remove(&full);
            self.module_state.insert(full, given);
        }
        Ok(())
    }

    /// The same for a name bound to a literal, which is read without a look
    /// at what the run has bound (`managers = {}`).
    pub(super) fn fill_constant(&mut self, full: &str) -> R<()> {
        match self.places.names.is_empty() || self.importing > 0 {
            true => Ok(()),
            false => self.fill_name(full),
        }
    }

    /// The value given for a place. One its class does not make in this
    /// version is a value from outside.
    fn built_place(&mut self, place: &str, given: &Value) -> R<Val> {
        self.assumed();
        match self.built_input(given) {
            Ok(Some(v)) => Ok(Some(v)),
            Ok(None) | Err(Abort::Raise { .. }) => Ok(self.external_name(place)),
            Err(stop) => Err(stop),
        }
    }

    /// The run reads `None` from the attribute `name` of `o`.
    pub(super) fn none_in(&mut self, o: &value::Object, name: &str) {
        if self.importing == 0 && !value::is_placeholder(&o.class) {
            self.none_read = Some(format!("{}.{name}", o.class));
        }
    }

    /// Where the `None` came from that made the run fail with `result`.
    pub(super) fn none_place(&mut self, result: &R<Val>) -> Option<String> {
        let read = self.none_read.take()?;
        let failed = matches!(result, Err(Abort::Raise { msg, .. }) if msg.contains("NoneType"));
        failed.then_some(read)
    }
}
