//! What a search went through, and what it keeps of that for the next ones.
//!
//! Many questions about one snapshot lead to the same objects: a large part
//! of the states of one search are those of the last ones too. A search that
//! comes to such a part does not go through it again, nor over all its
//! states: it asks the part whether it has a state, and what is read or
//! called there.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use super::{
    ANY, ATTR, Aliases, CALL, DEEP, HERE, Load, LoadKey, OnStates, Path, Place, Rest, SAME, State,
    Stop, Trail, Use, Waiting, Way, same_key,
};
use crate::languages::python::names::Like;

/// The states a search went through. One covers those of the same place and
/// path that go on in fewer ways: with a larger number (see `Way`), or for
/// one call of a function only.
#[derive(Default)]
pub(super) struct Seen {
    /// By place, path and direction.
    least: HashMap<u64, Least>,
    places: HashMap<u32, SeenAt>,
    pub count: u32,
    /// The path that is any (`DEEP`).
    pub deep: u32,
}

/// What a search saw of a place.
#[derive(Default)]
struct SeenAt {
    /// The number of its states: an object that holds itself, or one put
    /// into another in a loop, gives endless paths.
    states: u32,
    /// The first of them, in a part.
    first: u32,
    /// Those for any path, by direction.
    deep: Option<Box<[Least; 2]>>,
}

/// The least number of a way (`u8::MAX`: none), with the number of the state
/// in the search: for any call, and for one.
#[derive(Default, Clone)]
struct Least {
    any: Option<(u8, u32)>,
    calls: Vec<(u32, (u8, u32))>,
}

impl Least {
    fn of(&self, call: Option<u32>) -> Option<(u8, u32)> {
        match call {
            None => self.any,
            Some(c) => self.calls.iter().find(|k| k.0 == c).map(|k| k.1),
        }
    }

    /// The state that covers one of the call with the number `c`, and
    /// whether it is the same one: another one may lead to places this one
    /// does not.
    fn covered(&self, call: Option<u32>, c: u8) -> Option<(u32, bool)> {
        let of = |by| {
            let known = self.of(by).filter(|k| k.0 <= c);
            known.map(|k| (k.1, by == call && k.0 == c))
        };
        of(None).or_else(|| call.and_then(|_| of(call)))
    }

    fn set(&mut self, call: Option<u32>, least: (u8, u32)) {
        match call {
            None => self.any = Some(least),
            Some(c) => match self.calls.iter_mut().find(|k| k.0 == c) {
                Some(known) => known.1 = least,
                None => self.calls.push((c, least)),
            },
        }
    }
}

/// The direction of a way, and its number.
fn way(way: Way) -> (usize, u8) {
    match way {
        Way::Back(c) => (1, c),
        Way::On(c) => (0, c.unwrap_or(u8::MAX)),
    }
}

impl Seen {
    fn key(s: &Waiting) -> (u64, usize, u8) {
        let (back, c) = way(s.way);
        let key = u64::from(s.at) << 32 | u64::from(s.path) << 1 | back as u64;
        (key, back, c)
    }

    /// The state for any path in the place, when it covers this one, whose
    /// path has some steps; and the number of states of the place.
    pub fn at(&self, s: &Waiting, steps: usize) -> (Option<u32>, usize) {
        let Some(at) = self.places.get(&s.at) else {
            return (None, 0);
        };
        let any = at.deep.as_ref().filter(|_| s.path != self.deep);
        let any = any.and_then(|deep| {
            let (back, c) = way(s.way);
            let c = match c {
                u8::MAX => c,
                _ => c.saturating_sub(steps as u8),
            };
            deep[back].covered(s.call, c).map(|k| k.0)
        });
        (any, at.states as usize)
    }

    /// Adds a state unless another one covers it. Gives its number or that
    /// of the other one, whether these are the same, and whether it is new.
    pub fn add(&mut self, s: &Waiting) -> (u32, bool, bool) {
        let (key, back, c) = Self::key(s);
        let least = self.least.entry(key).or_default();
        if let Some((number, same)) = least.covered(s.call, c) {
            return (number, same, false);
        }
        let number = self.count;
        self.count += 1;
        least.set(s.call, (c, number));
        let at = self.places.entry(s.at).or_default();
        at.states += 1;
        if s.path == self.deep {
            at.deep.get_or_insert_default()[back].set(s.call, (c, number));
        }
        (number, true, true)
    }

    /// The states of a part, sorted by place.
    fn of(states: &[Waiting], deep: u32) -> Seen {
        let mut seen = Seen {
            deep,
            count: states.len() as u32,
            ..Seen::default()
        };
        seen.least.reserve(states.len());
        for (i, s) in states.iter().enumerate() {
            let (key, back, c) = Self::key(s);
            let least = (c, i as u32);
            let set = |known: &mut Least| {
                if known.of(s.call).is_none_or(|k| k.0 > c) {
                    known.set(s.call, least);
                }
            };
            set(seen.least.entry(key).or_default());
            let at = seen.places.entry(s.at).or_insert_with(|| SeenAt {
                first: i as u32,
                ..SeenAt::default()
            });
            at.states += 1;
            if s.path == deep {
                set(&mut at.deep.get_or_insert_default()[back]);
            }
        }
        seen
    }

    /// Whether another state covers this one, or is the same one.
    fn covered(&self, s: &Waiting) -> Option<bool> {
        let (key, _, c) = Self::key(s);
        Some(self.least.get(&key)?.covered(s.call, c)?.1)
    }
}

/// What a search visited past states that all lead to each other. The next
/// one that comes to a state that leads to them has that to visit too,
/// without looking for it again.
pub(super) struct Found {
    /// Sorted (see `Waiting::order`).
    states: Vec<Waiting>,
    index: OnceCell<Seen>,
    /// The number of moves then: places that got one later are looked at
    /// again. 0 when the search stopped before it had looked at them all.
    pub moves: u32,
    /// The states a search for a callee may have, when it had more, and
    /// those where the callee itself may be: such a search ends here.
    pub most: usize,
    pub near: Vec<Waiting>,
    /// It passed objects of unknown origin over.
    pub unknown: bool,
    /// See `Aliases::lost`.
    pub lost: bool,
    pub any_class: bool,
}

impl Found {
    pub fn new(mut states: Vec<Waiting>, moves: u32) -> Found {
        states.sort_unstable_by_key(Waiting::order);
        states.dedup();
        Found {
            states,
            index: OnceCell::new(),
            moves,
            most: 0,
            near: Vec::new(),
            unknown: false,
            lost: false,
            any_class: false,
        }
    }

    pub fn states(&self) -> &[Waiting] {
        &self.states
    }

    fn index(&self, deep: u32) -> &Seen {
        self.index.get_or_init(|| Seen::of(&self.states, deep))
    }

    fn seen(&self) -> Option<&Seen> {
        self.index.get()
    }

    fn at(&self, at: u32) -> &[Waiting] {
        let of = self.seen().and_then(|s| s.places.get(&at));
        of.map_or(&[], |a| {
            &self.states[a.first as usize..(a.first + a.states) as usize]
        })
    }

    /// The states by place.
    fn by_place(&self) -> impl Iterator<Item = &[Waiting]> {
        self.states.chunk_by(|a, b| a.at == b.at)
    }
}

impl Waiting {
    fn order(&self) -> (u32, u32, usize, u8, Option<u32>) {
        let (back, c) = way(self.way);
        (self.at, self.path, back, c, self.call)
    }
}

/// A part that a search took over from an earlier one.
pub(super) struct Taken {
    pub part: u32,
    pub found: Rc<Found>,
    /// The state that leads to it.
    pub number: u32,
    /// The number of moves whose places have been looked at in it.
    pub moves: u32,
    /// How many states it has that the search had not come to before.
    pub more: usize,
}

/// Where a search is.
#[derive(Default)]
pub(super) struct Progress {
    /// Without the states of the parts taken over.
    pub trail: Trail,
    pub seen: Seen,
    pub taken: Vec<Taken>,
    /// The states with their numbers and that of the moves known when each
    /// was visited. A search reads code and binds calls on its way: a place
    /// it left behind may get new moves.
    pub visited: Vec<(Waiting, u32, u32)>,
    /// The number of moves whose places have been looked at again.
    pub moves: usize,
    /// The number of `Aliases::given_log` when it started.
    pub given: usize,
    /// The state looked at last.
    pub last: u32,
    /// The part that has too many states for the search, and the state that
    /// leads to it.
    pub ended: Option<(u32, u32)>,
    /// The states at which something was not known (`true`: may be of any
    /// class).
    pub lost: Vec<(u32, bool)>,
}

impl Progress {
    /// The number of states, with those of the parts.
    pub fn count(&self) -> usize {
        let more = self.taken.iter().map(|t| t.more);
        self.seen.count as usize + more.sum::<usize>()
    }

    /// The state that leads to a part with one for any path in the place
    /// that covers this one.
    pub fn taken_at(&self, s: &Waiting, steps: usize, states: &mut usize) -> Option<u32> {
        for t in &self.taken {
            let Some(seen) = t.found.seen() else { continue };
            let (any, many) = seen.at(s, steps);
            if any.is_some() {
                return Some(t.number);
            }
            *states = many.max(*states);
        }
        None
    }

    /// The state that leads to a part with one that covers this one.
    pub fn taken_to(&self, s: &Waiting) -> Option<u32> {
        let mut parts = self.taken.iter();
        let has = |t: &&Taken| t.found.seen().is_some_and(|x| x.covered(s).is_some());
        parts.find(has).map(|t| t.number)
    }

    /// Takes a part over, to which the state `number` leads.
    pub fn take(&mut self, part: u32, found: Rc<Found>, number: u32) {
        let index = found.index(self.seen.deep);
        let mut known = 0;
        for (i, s) in self.trail.states.iter().enumerate() {
            if index.covered(s) == Some(true) {
                known += 1;
                if i != number as usize {
                    self.trail.steps.push((number, i as u32));
                }
            }
        }
        for t in &self.taken {
            let (small, large) = match t.found.states.len() < found.states.len() {
                true => (&t.found, &found),
                false => (&found, &t.found),
            };
            if let Some(seen) = large.seen() {
                let both = small.states.iter();
                known += both.filter(|s| seen.covered(s) == Some(true)).count();
            }
        }
        self.taken.push(Taken {
            part,
            number,
            moves: found.moves,
            more: found.states.len().saturating_sub(known),
            found,
        });
    }

    /// Takes the states out whose places got moves after they were visited,
    /// with their numbers. Those of parts (`false`) have that of the state
    /// that leads there.
    pub fn moved_since(
        &mut self,
        moved: &[Vec<u32>; 2],
        moves: usize,
    ) -> Vec<(Waiting, u32, bool)> {
        let mut late = Vec::new();
        let again = |s: &Waiting, moves: u32| {
            let new = |of: usize| moved[of][s.at as usize] > moves;
            match s.way {
                Way::Back(_) => new(1),
                Way::On(None) => new(0),
                Way::On(Some(_)) => new(0) || new(1),
            }
        };
        if moves > self.moves {
            self.visited.retain(|(s, number, moves)| {
                let again = again(s, *moves);
                if again {
                    late.push((*s, *number, true));
                }
                !again
            });
            self.moves = moves;
        }
        for t in &mut self.taken {
            if moves > t.moves as usize {
                for of in t.found.by_place() {
                    let at = of[0].at as usize;
                    if moved[0][at].max(moved[1][at]) > t.moves {
                        let some = of.iter().filter(|s| again(s, t.moves));
                        late.extend(some.map(|s| (*s, t.number, false)));
                    }
                }
                t.moves = moves as u32;
            }
        }
        late
    }
}

/// What is known of a part: each is looked for once, then only in the code
/// read since.
#[derive(Default)]
pub(super) struct OfPart {
    /// The number of `Aliases::given_log` looked at.
    given: usize,
    /// Where a callee or the class of an object may be.
    asks: Option<Rc<[Waiting]>>,
    calls: Option<(usize, BTreeSet<u32>)>,
    reads: Option<Box<Reads>>,
}

/// The reads of the objects of a part.
#[derive(Default)]
struct Reads {
    /// How many reads were known then.
    upto: usize,
    /// Those of the values themselves.
    of_value: Vec<Load>,
    /// Those of what is written in the objects: whatever its key is, for a
    /// key that is an attribute and for others; and by the key.
    any: [Vec<Load>; 2],
    by_key: HashMap<u32, Vec<Load>>,
    known: HashSet<(u32, LoadKey)>,
    /// The number of functions and modules whose names are open then (see
    /// `Aliases::open`), and whether a place is in one.
    open: (usize, bool),
    /// A module is one of the objects, or the names of a function.
    names: bool,
    /// Where the objects themselves are, when they came from there.
    bare: Vec<u32>,
}

/// Lists of `Reads`, in its `known`.
const OF_VALUE: u32 = u32::MAX;
const OF_ANY: [u32; 2] = [u32::MAX - 1, u32::MAX - 2];

impl Reads {
    fn add(&mut self, list: u32, l: &Load, does: Use) {
        let l = Load { does, ..*l };
        if !self.known.insert((list, l.key())) {
            return;
        }
        match list {
            OF_VALUE => self.of_value.push(l),
            k if k == OF_ANY[0] => self.any[0].push(l),
            k if k == OF_ANY[1] => self.any[1].push(l),
            k => self.by_key.entry(k).or_default().push(l),
        }
    }

    /// What a read may read of an object at a path.
    fn join(&mut self, p: &Path, l: &Load, (value, function): (bool, bool)) {
        if value {
            let gone = matches!(p.strip(&l.path), Rest::No);
            if let Some(does) = (!gone)
                .then(|| used(l, p, p, (true, false, function)))
                .flatten()
            {
                self.add(OF_VALUE, l, does);
            }
            return;
        }
        let here = p.len();
        if l.path.len() <= here || p.is_deep() {
            let full = p.then(&Path::one(ANY));
            if matches!(full.strip(&l.path), Rest::No) {
                return;
            }
            for attribute in [false, true] {
                if let Some(does) = used(l, p, &full, (false, attribute, function)) {
                    self.add(OF_ANY[usize::from(attribute)], l, does);
                }
            }
        } else if (p.keys().iter().zip(l.path.keys())).all(|(a, b)| same_key(*a, *b)) {
            self.add(l.path.keys()[here], l, Use::Read);
        }
    }

    /// The reads of what is written at a key.
    fn at(&self, key: u32) -> impl Iterator<Item = &Load> {
        let all = matches!(key, ANY | DEEP | SAME);
        let some = [key, key ^ ATTR, ANY, SAME, DEEP];
        let some = some.into_iter().filter(move |_| !all);
        let some = some.filter_map(|k| self.by_key.get(&k));
        let all = self.by_key.values().filter(move |_| all);
        let any = &self.any[usize::from(key & ATTR != 0)];
        any.iter().chain(some.chain(all).flatten())
    }
}

/// Whether a read of an object at `full`, or of the one at `p` that holds
/// it, uses it: `value` for a search for the reads of a value, `attribute`
/// for one of what an attribute gets, `function` for a read in a function.
pub(super) fn used(
    l: &Load,
    p: &Path,
    full: &Path,
    (value, attribute, function): (bool, bool, bool),
) -> Option<Use> {
    // The flow of a function goes on from its reads of a value (see
    // `Move::flows`).
    let flows = value && p.len() == 0 && l.does == Use::Pass && l.attr != Some(CALL) && function;
    let skip = !flows
        && !l.path.is_deep()
        && match l.does {
            // Other code that uses an object does not read an attribute set
            // here by name.
            Use::Read => attribute && l.path.len() <= p.least(),
            Use::Pass => l.path.len() <= p.least(),
            Use::Look => l.path.len() < full.least(),
        };
    match skip {
        false => Some(Use::Read),
        true => (l.does == Use::Pass).then_some(Use::Pass),
    }
}

impl<'m> Aliases<'m> {
    /// The places whose states a search visits with this one among them (see
    /// `same`).
    fn visited_with(&mut self, at: u32) -> Rc<[u32]> {
        let pattern = |p: &Place| matches!(p, Place::Attr(_, n) if n.contains('*'));
        let Place::Attr(f, name) = &self.place_list[at as usize] else {
            return [at].into();
        };
        if name.contains('*') {
            let names = self.attr_places.iter();
            let names = names.filter(|(n, _)| Like::in_pattern(name, n));
            let places = names.flat_map(|(_, list)| &self.attr_lists[*list as usize]);
            let same = |p: &&u32| match self.place_list[**p as usize] {
                Place::Attr(g, _) => self.may_be(*f, g),
                _ => false,
            };
            return places.filter(same).chain([&at]).copied().collect();
        }
        let same = self.same(at);
        let mine = |p: &&u32| !pattern(&self.place_list[**p as usize]);
        same.iter().filter(mine).copied().collect()
    }

    /// Takes over what an earlier search found past a state.
    pub(super) fn take_over(
        &mut self,
        k: u32,
        number: u32,
        going: super::Going,
        visit: &mut dyn OnStates<'m>,
        now: &mut Progress,
    ) -> Result<(), Stop> {
        let found = self.parts[k as usize].clone();
        if found.states.len() > going.most {
            return Err(Stop::Places);
        }
        self.lost |= found.lost;
        self.any_class |= found.any_class;
        if going.most <= found.most {
            // `callees_from` looks at them itself.
            if !going.origins {
                self.steps += found.near.len() / super::KNOWN_STEPS;
                for s in &found.near {
                    self.visit_known(s, visit)?;
                }
            }
            now.ended = Some((k, number));
            return Ok(());
        }
        now.lost.extend(found.lost.then_some((number, false)));
        now.lost.extend(found.any_class.then_some((number, true)));
        self.steps += found.states.len() / super::KNOWN_STEPS;
        now.last = number;
        now.take(k, found.clone(), number);
        self.find_given_since(k, &found);
        visit.known(self, k, &found)
    }

    /// Binds the calls that got what the places of a part hold and were read
    /// since.
    fn find_given_since(&mut self, k: u32, found: &Found) {
        let from = self.of_part(k).given;
        let on = |at: u32| found.at(at).iter().any(|s| matches!(s.way, Way::On(_)));
        let new = self.given_log[from..].iter().filter(|(at, _)| on(*at));
        let new: Vec<u32> = new.map(|(_, i)| *i).collect();
        if self.inside <= super::MAX_INSIDE {
            self.of_part(k).given = self.given_log.len();
        }
        for i in new {
            self.find_callees(i);
        }
    }

    fn of_part(&mut self, k: u32) -> &mut OfPart {
        &mut self.of_parts[k as usize]
    }

    /// Keeps a part for the next searches.
    pub(super) fn add_part(&mut self, found: Found, given: usize) -> u32 {
        self.parts.push(Rc::new(found));
        self.of_parts.push(OfPart {
            given,
            ..OfPart::default()
        });
        self.parts.len() as u32 - 1
    }

    /// The states of a part where a callee may be, or the class of an
    /// object: those of the object itself or of one step into it. Of others
    /// only the place says something.
    pub(super) fn asks(&mut self, k: u32, found: &Found) -> Rc<[Waiting]> {
        if let Some(known) = &self.of_part(k).asks {
            return known.clone();
        }
        let mut asks: Vec<Waiting> = Vec::new();
        for of in found.by_place() {
            let given = matches!(self.place_list[of[0].at as usize], Place::Given(_));
            let mut any = self.is_parameter(of[0].at);
            for same in of.chunk_by(|a, b| a.path == b.path) {
                let p = &self.path_numbers.list[same[0].path as usize];
                if std::mem::take(&mut any) || given || p.least() == 0 || p.len() == 1 {
                    asks.push(same[0]);
                }
            }
        }
        let asks: Rc<[Waiting]> = asks.into();
        self.of_part(k).asks = Some(asks.clone());
        asks
    }

    /// The calls of what the places of a part hold.
    pub(super) fn calls_of(&mut self, k: u32, found: &Found) -> &BTreeSet<u32> {
        let known = self.of_part(k).calls.take();
        let (from, mut calls) = known.clone().unwrap_or_default();
        let mut join = |a: &Self, of: &[Waiting], p: &Path, new: &[u32]| {
            let called = |s: &Waiting| {
                let rest = a.path_numbers.list[s.path as usize].past(p);
                rest.is_some_and(|r| r.least() == 0)
            };
            if new.iter().any(|c| !calls.contains(c)) && of.iter().any(called) {
                calls.extend(new);
            }
        };
        match known {
            None => {
                for of in found.by_place() {
                    for q in self.same(of[0].at).iter() {
                        for (p, new) in self.called_at.get(q).into_iter().flat_map(|c| &c.calls) {
                            join(self, of, p, new);
                        }
                    }
                }
            }
            Some(_) => {
                for i in from..self.called_log.len() {
                    let (q, p, call) = self.called_log[i];
                    for at in self.visited_with(q).iter() {
                        join(self, found.at(*at), &p, &[call]);
                    }
                }
            }
        }
        let upto = self.called_log.len();
        &self.of_part(k).calls.insert((upto, calls)).1
    }

    /// The reads of the objects of a part, or of what is written in them at
    /// a key: with `false` in other code.
    pub(super) fn reads_of(
        &mut self,
        k: u32,
        found: &Found,
        key: Option<u32>,
    ) -> Result<Vec<Load>, Stop> {
        let mut reads = match self.of_part(k).reads.take() {
            Some(reads) => reads,
            None => self.first_reads(found, key.is_none()),
        };
        self.new_reads(&mut reads, found, key.is_none());
        let attribute = key.is_some_and(|k| k & ATTR != 0);
        let hooked = |at: &u32| {
            let f = match &self.place_list[*at as usize] {
                Place::Instance(f) => Some(f),
                _ => self.instances.get(at),
            };
            f.is_some_and(|f| self.hooked.contains(f))
        };
        let done = if reads.open.1 || key.is_some() && reads.names {
            Err(Stop::Computed)
        } else if attribute && reads.bare.iter().any(hooked) {
            // Custom attribute access may store the value elsewhere.
            Err(Stop::Hooks)
        } else {
            Ok(match key {
                None => reads.of_value.clone(),
                Some(key) => reads.at(key).copied().collect(),
            })
        };
        self.of_part(k).reads = Some(reads);
        done
    }

    fn joins(&self, reads: &mut Reads, of: &[Waiting], l: &Load, value: bool) {
        let function = self.units[l.unit as usize].def.is_some();
        for same in of.chunk_by(|a, b| a.path == b.path) {
            let p = &self.path_numbers.list[same[0].path as usize];
            reads.join(p, l, (value, function));
        }
    }

    fn first_reads(&mut self, found: &Found, value: bool) -> Box<Reads> {
        let mut reads = Box::<Reads>::default();
        for of in found.by_place() {
            let at = of[0].at;
            for q in self.same(at).iter() {
                for l in self.loads.get(q).into_iter().flatten() {
                    self.joins(&mut reads, of, l, value);
                }
            }
            let here = |s: &&Waiting| self.path_numbers.list[s.path as usize] == HERE;
            let mut bare = of.iter().filter(here).peekable();
            reads.names |= bare.peek().is_some()
                && matches!(
                    self.place_list[at as usize],
                    Place::Module(_) | Place::Names(_)
                );
            if bare.any(|s| matches!(s.way, Way::Back(_))) {
                reads.bare.push(at);
            }
        }
        reads.upto = self.loaded.len();
        reads
    }

    /// Adds the reads found since.
    fn new_reads(&mut self, reads: &mut Reads, found: &Found, value: bool) {
        for i in reads.upto..self.loaded.len() {
            let (q, l) = self.loaded[i];
            let l = self.loads[&q][l as usize];
            for at in self.visited_with(q).iter() {
                self.joins(reads, found.at(*at), &l, value);
            }
        }
        reads.upto = self.loaded.len();
        let open = self.open_units.len() + self.open_modules.len();
        if open != reads.open.0 {
            let mut places = found.by_place();
            reads.open = (open, places.any(|of| self.open(of[0].at)));
        }
    }

    /// Visits one of the states an earlier search found.
    fn visit_known(&mut self, s: &Waiting, visit: &mut dyn OnStates<'m>) -> Result<(), Stop> {
        let s: State = self.state(s);
        match &self.place_list[s.at as usize] {
            Place::Attr(..) => {
                let places = self.same(s.at);
                visit.visit(self, &s, &places)
            }
            _ => visit.visit(self, &s, &[s.at]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::paths;
    use super::*;

    fn at(path: u32, way: Way, call: Option<u32>) -> Waiting {
        Waiting {
            at: 7,
            path,
            way,
            call,
        }
    }

    #[test]
    fn a_state_covers_those_that_go_on_in_fewer_ways() {
        let (deep, short) = (0, 1);
        let seen = |s: Waiting| {
            let mut own = Seen::default();
            assert_eq!(own.add(&s), (0, true, true));
            let part = Seen::of(&[s], deep);
            move |s: &Waiting| {
                let known = part.covered(s);
                let (number, same, new) = own.add(s);
                assert_eq!(known, (!new).then_some(same));
                assert_eq!(number, u32::from(new));
                known
            }
        };
        // Itself, and with less to follow back or for one call only.
        let first = at(short, Way::Back(1), None);
        assert_eq!(seen(first)(&first), Some(true));
        assert_eq!(seen(first)(&at(short, Way::Back(2), None)), Some(false));
        assert_eq!(seen(first)(&at(short, Way::Back(1), Some(3))), Some(false));
        assert_eq!(seen(first)(&at(short, Way::Back(0), None)), None);
        assert_eq!(seen(first)(&at(short, Way::On(None), None)), None);
        assert_eq!(seen(first)(&at(2, Way::Back(1), None)), None);
        let first = at(short, Way::On(Some(0)), Some(3));
        assert_eq!(seen(first)(&at(short, Way::On(None), Some(3))), Some(false));
        assert_eq!(seen(first)(&at(short, Way::On(None), None)), None);
        assert_eq!(seen(first)(&at(short, Way::On(None), Some(4))), None);

        // "Anywhere inside" covers a path of three steps when it follows
        // the containers above it that the path has: the number counts from
        // the end of the known steps.
        let seen = Seen::of(&[at(deep, Way::Back(1), None)], deep);
        assert_eq!(seen.at(&at(short, Way::Back(3), None), 3), (None, 1));
        assert_eq!(seen.at(&at(short, Way::Back(4), None), 3), (Some(0), 1));
        assert_eq!(seen.at(&at(deep, Way::Back(4), None), 3), (None, 1));
    }

    #[test]
    fn a_search_goes_past_the_states_of_a_part_it_took_over() {
        let (new, old) = (at(1, Way::On(None), None), at(2, Way::On(None), None));
        let mut now = Progress::default();
        for s in [old, new] {
            now.seen.add(&s);
            now.trail.states.push(s);
        }
        let part = |paths: std::ops::Range<u32>| {
            let states = paths.map(|p| at(p, Way::On(None), None));
            Rc::new(Found::new(states.collect(), 5))
        };
        now.take(0, part(2..10), 1);
        assert_eq!(now.count(), 9);
        // It leads to a state the search had come to.
        assert_eq!(now.trail.steps, [(1, 0)]);
        now.take(1, part(8..20), 0);
        assert_eq!(now.count(), 19);
        assert_eq!(now.taken_to(&at(5, Way::On(None), Some(1))), Some(1));
        assert_eq!(now.taken_to(&at(15, Way::On(None), None)), Some(0));
        assert_eq!(now.taken_to(&at(15, Way::Back(0), None)), None);

        // The place got a move since: the states of the parts too are looked
        // at again, once.
        let mut moved = [vec![0; 8], vec![0; 8]];
        moved[0][7] = 6;
        assert_eq!(now.moved_since(&moved, 6).len(), 20);
        assert!(now.moved_since(&moved, 6).is_empty());
    }

    #[test]
    fn reads_kept_by_key_are_those_a_look_at_all_finds() {
        let uses = [Use::Read, Use::Pass, Use::Look];
        for p in paths() {
            for path in paths() {
                for does in uses {
                    let l = Load {
                        unit: 0,
                        offset: 0,
                        attr: None,
                        path,
                        does,
                    };
                    let mut kept = Reads::default();
                    kept.join(&p, &l, (false, true));
                    for key in [1, 2, 9, 1 | ATTR, 9 | ATTR, ANY] {
                        let full = p.then(&Path::one(key));
                        let about = (false, key & ATTR != 0, true);
                        let fits = !matches!(full.strip(&path), Rest::No);
                        let want = fits.then(|| used(&l, &p, &full, about)).flatten();
                        let found: Vec<Use> = kept.at(key).map(|l| l.does).collect();
                        assert_eq!(found, Vec::from_iter(want), "{p:?} {path:?} {key}");
                    }
                    let mut kept = Reads::default();
                    kept.join(&p, &l, (true, true));
                    let fits = !matches!(p.strip(&path), Rest::No);
                    let want = fits
                        .then(|| used(&l, &p, &p, (true, false, true)))
                        .flatten();
                    let found: Vec<Use> = kept.of_value.iter().map(|l| l.does).collect();
                    assert_eq!(found, Vec::from_iter(want), "{p:?} {path:?}");
                }
            }
        }
    }
}
