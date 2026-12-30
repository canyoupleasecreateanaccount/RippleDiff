//! Where a write into an object is read, through every reference the
//! analyzed code has to it.
//!
//! The flow builder follows a write into an object by rules about one name
//! or one attribute (see `flow` and `self_attributes`). A write it does not
//! follow (`FlowGraph::escapes`) is asked about here: which other names,
//! attributes, parameters and containers may hold the written object, and
//! which expressions read from it there. Only the writes the changed values
//! reach are asked about, and only the functions that mention what may hold
//! the object are read.
//!
//! A *place* is a local name, a module-level name, an attribute (by its name
//! and the family of its class) or what a function returns. A *path* says
//! where in the place's object something is: `[k][*]` is an item of the
//! item `k`. The object is looked for backward (what was assigned to the
//! place, what callers passed, what was put into the container it came
//! from) and from each place found forward (what else was assigned from
//! it). Order of statements is not taken into account, so every read found
//! is POSSIBLE.
//!
//! What code outside the analyzed code does with an object it gave or was
//! given is not known, as for any value passed to it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_comprehension, walk_expr, walk_stmt};
use ruff_python_ast::{
    AnyNodeRef, BoolOp, CmpOp, Comprehension, ExceptHandler, Expr, ExprContext, ExprLambda,
    Operator, Parameters, Pattern, Stmt, StmtFunctionDef,
};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use super::flow::CALLS_BACK;
use super::implicit::makes_attribute;
use super::implicit::{self, Gives, IMPLICIT, Implicit};
use super::kinds::{Kind, Sought};
use super::names::{self, Like};
use super::{
    BUILTIN_METHODS, ModuleBindings, NameTarget, ParsedModule, Scope, body_range, enums, flow,
    held_method, hooks, scope_root,
};
use crate::analysis::parts::{Divided, Parts};
use crate::analysis::value::{FlowGraph, FlowLink};
use crate::fast::Id;
use crate::model::{EdgeKind, NodeKind, Resolution, SnapshotGraph, Span};

mod found;
mod moves;

use found::{Found, OfPart, Progress, used};
use moves::{AllMoves, Move, MovesAt};

/// States one question (where is what a write puts there read, what may a
/// call call) may go through, with the searches it starts, and
/// those of all questions about a snapshot. A big repository would take
/// minutes otherwise.
const MAX_QUESTION_STEPS: usize = 1_000_000;
const MAX_STEPS: usize = 8_000_000;
/// The same for what a call may call: with more, the answer is hardly ever
/// all of it.
const MAX_CALLEE_STEPS: usize = 16_000;

/// Starts the text of an integer key: no name or usual string does.
const INT: char = '\u{1}';
/// Paths followed in one place before they are cut short.
const MANY_PATHS: usize = 16;
/// States a search for the calls of one function value may visit, and how
/// many of them may be inside each other.
const MAX_VALUE_STATES: usize = 10_000;
const MAX_CALLEE_STATES: usize = 4_000;
/// The same when few methods have the name of the one called.
const MAX_NAMED_STATES: usize = 1_200;
/// Most states of the search for what an unresolved call calls.
const MAX_ASKED_STATES: usize = 16_000;
const MAX_HANDED_STATES: usize = 800;
/// How many times as many states these searches may visit when what they
/// usually may was not enough for all answers, and how many more all of them
/// may visit together: most of a code base's searches need far less, and in
/// a big one more states would be of no use to those that need most.
const PATIENCE: usize = 10;
pub(super) const SPARE_STATES: usize = 250_000;
const MAX_INSIDE: usize = 200;
/// Most (place, path) states one question may visit; how many it may when
/// it is first asked: those that need more wait for the others, which are
/// most, and share what is left (see `Stop::Later`).
const MAX_STATES: usize = 75_000;
const FEW_STATES: usize = 3_000;
/// States a search has at least whose places are kept for the next ones, how
/// many such parts are kept, and how many of their states count as one step.
const MIN_FOUND: usize = 1_000;
const MAX_FOUND: usize = 1_500;
/// States a search has at least whose end is kept.
const MIN_STOPPED: usize = 100;
/// States a search for a callee still looks at when it has come to more than
/// it may have: those near to where it began.
const MORE_STATES: usize = 200;
const KNOWN_STEPS: usize = 16;
/// How many moves from one state count as a step more.
const MOVES_PER_STEP: usize = 32;
/// Most functions and modules that may mention one place.
const MAX_UNITS: usize = 3_000;
/// Those that may take a method from an object by a name several classes
/// have.
const MAX_TAKERS: usize = 75;
/// Most statements of modules a value is followed through.
const MAX_MODULE_WRITES: usize = 300;
/// Most reads one write is linked to.
const MAX_READS: usize = 8_000;
/// Most functions a method call the call graph does not resolve may call,
/// by the method's name.
const MAX_BY_NAME: usize = 8;

/// Most steps of a path.
const DEPTH: usize = 8;

/// Any item.
const ANY: u32 = 0;
/// Any number of steps, or none: the end of a path too long to keep.
const DEEP: u32 = ATTR - 1;
/// A family that is not one: the classes an object may be of (see
/// `Object`).
const OBJECT: u32 = 1 << 31;
/// In both paths of a move or a source: the same key in both, whatever it
/// is. `dict(x)` has at `k` what `x` has at `k`.
const SAME: u32 = DEEP - 1;
/// Set in the keys that are attribute names.
const ATTR: u32 = 1 << 31;

/// Where in an object something is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
struct Path {
    len: u8,
    keys: [u32; DEPTH],
}

/// What is left of a path after another one is taken off its start.
enum Rest {
    /// The path goes through the other one and on.
    Past(Path),
    /// It ends inside the other one, which goes on.
    Within(Path),
    /// They differ.
    No,
}

/// `x.a` and `x["a"]` may be the same: some objects give both.
fn same_key(a: u32, b: u32) -> bool {
    a == b || a == ANY || b == ANY || a ^ b == ATTR || a == SAME || b == SAME
}

impl Path {
    /// The first `DEPTH` steps, with `DEEP` for the rest.
    fn of(keys: &[u32]) -> Path {
        let mut p = Path::default();
        p.extend(keys);
        p
    }
    fn extend(&mut self, keys: &[u32]) {
        if self.is_deep() {
            return;
        }
        for k in keys {
            if self.len() == DEPTH {
                self.keys[DEPTH - 1] = DEEP;
                return;
            }
            self.keys[self.len()] = *k;
            self.len += 1;
            if *k == DEEP {
                return;
            }
        }
    }
    fn one(key: u32) -> Path {
        Path::of(&[key])
    }
    fn len(&self) -> usize {
        usize::from(self.len)
    }
    fn is_deep(&self) -> bool {
        self.keys().last() == Some(&DEEP)
    }
    /// The number of steps there are at least.
    fn least(&self) -> usize {
        self.len() - usize::from(self.is_deep())
    }
    fn keys(&self) -> &[u32] {
        &self.keys[..self.len()]
    }
    fn then(&self, next: &Path) -> Path {
        let mut p = *self;
        p.extend(next.keys());
        p
    }
    fn after(&self, n: usize) -> Path {
        Path::of(&self.keys()[n..])
    }
    /// The path with the key `at` has where `other` says `SAME`.
    fn same(&self, other: &Path, at: &Path) -> Path {
        let Some(i) = self.keys().iter().position(|k| *k == SAME) else {
            return *self;
        };
        let key = other.keys().iter().position(|k| *k == SAME).map(|j| {
            let known = at.keys().iter().take(j + 1).all(|k| *k != DEEP);
            at.keys().get(j).copied().filter(|_| known).unwrap_or(ANY)
        });
        let mut keys = *self;
        keys.keys[i] = key.unwrap_or(ANY);
        keys
    }
    fn strip(&self, start: &Path) -> Rest {
        for (a, b) in self.keys().iter().zip(start.keys()) {
            if *a == DEEP {
                return Rest::Past(Path::one(DEEP));
            }
            if *b == DEEP {
                return Rest::Past(Path::one(DEEP));
            }
            if !same_key(*a, *b) {
                return Rest::No;
            }
        }
        if self.len() >= start.len() {
            Rest::Past(self.after(start.len()))
        } else if start.keys()[self.len()] == DEEP {
            Rest::Past(Path::default())
        } else {
            Rest::Within(start.after(self.len()))
        }
    }
    /// The path goes through `start`: the rest of it.
    fn past(&self, start: &Path) -> Option<Path> {
        match self.strip(start) {
            Rest::Past(p) => Some(p),
            _ => None,
        }
    }
}

/// A place an object may be held in.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Place {
    /// Not known.
    Unknown,
    /// A name of a function (its unit), or one bound by the comprehension
    /// or lambda at an offset (0: the function's own).
    Name(u32, u32, String),
    /// A module-level name of the analyzed code or a name of code outside
    /// it (`os.environ`); with `()`, what calling it gives.
    Global(String),
    /// An attribute, by the family of its class (0: not known).
    Attr(u32, String),
    /// What a function returns; what it yields is in it.
    Return(u32),
    /// The instances of a family of classes.
    Instance(u32),
    /// What a call of a function held in a variable gives (see `ValueCall`).
    Called(u32),
    /// A module as an object: it holds its names (`globals()`, `vars(m)`,
    /// `getattr(m, name)`). `*`: one imported by a computed name.
    Module(String),
    /// The names of a function as an object (`locals()`).
    Names(u32),
    /// A method taken from an object (`callback = x.handle`), by its name
    /// and the family of the object (0: not known). With `*`, by the start
    /// of a computed name (`getattr(self, "visit_" + kind)`).
    Method(u32, String),
    /// What code outside the analyzed code gives when it is given a class
    /// (`session.query(User).first()`, `Entry.objects.all()`): instances of
    /// its family, or a container of them.
    Given(u32),
}

/// The object at `from` in the place `at` may be the one at `to` in the
/// value of an expression.
#[derive(Clone, Copy, Debug)]
struct Source {
    at: u32,
    from: Path,
    to: Path,
}

/// What a read of a place does with the object.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Use {
    /// Uses it.
    Read,
    /// Passes the object on to another place: a `Move` says where to.
    Pass,
    /// Looks at the object, not into it (`x is None`, `if x:`, `len(x)`).
    Look,
}

/// A read of a place.
#[derive(Clone, Copy)]
struct Load {
    unit: u32,
    offset: u32,
    /// The attribute read, when the place is one (an index into `texts`).
    attr: Option<u32>,
    /// What of the object is read.
    path: Path,
    does: Use,
}

/// Where a read is, of which attribute, and whether it only gives the object
/// away.
type LoadKey = (u32, u32, Option<u32>, bool);

impl Load {
    fn key(&self) -> LoadKey {
        (self.unit, self.offset, self.attr, self.does == Use::Pass)
    }
}

/// Reads with the parts they have in common with others.
type DividedReads = Result<Rc<(Vec<Load>, Divided)>, Stop>;

/// The code of a function (without the functions in it), or the code of a
/// module outside its functions.
struct Unit<'m> {
    symbol: String,
    module: &'m str,
    code: &'m ParsedModule,
    def: Option<&'m StmtFunctionDef>,
    scope: Option<usize>,
    /// The function it is defined in.
    parent: Option<u32>,
    nested: Vec<u32>,
    /// The family of the class it is a method of, and whether its first
    /// parameter is bound by the call (not a static method).
    family: u32,
    bound: bool,
    generator: bool,
    locals: BTreeSet<Id>,
    /// Names bound by imports in the function, with what they stand for.
    imports: HashMap<String, String>,
    /// In tests, examples, docs or benchmarks.
    outside_scope: bool,
}

/// A place in the source where a value is written into an object.
#[derive(Clone)]
struct Target {
    /// Where the written object is.
    objects: Vec<(u32, Path)>,
    /// The family of its class (0: not known).
    family: u32,
    /// Where in it the value goes; `None`: the value takes the whole place
    /// (`global X; X = v`).
    key: Option<u32>,
    /// What the attribute hooks of the class do with the value is known.
    hooks: Hooked,
}

/// Which `__setattr__` a written value was given to in the call graph, so
/// that it is followed there: of a write that is not listed, a hook may do
/// something the search does not see.
#[derive(Clone, Debug)]
enum Hooked {
    /// The write goes past the hooks (`super().__setattr__("rate", v)`).
    Past,
    /// Those of the classes of these families.
    By(Vec<u32>),
}

impl Default for Hooked {
    fn default() -> Self {
        Hooked::By(Vec::new())
    }
}

impl Hooked {
    fn covers(&self, family: u32) -> bool {
        match self {
            Hooked::Past => true,
            Hooked::By(families) => families.contains(&family),
        }
    }
}

/// What a search does with the states it comes to.
trait OnStates<'m> {
    /// Called for each of them, with the places it is about.
    fn visit(&mut self, a: &mut Aliases<'m>, s: &State, places: &[u32]) -> Result<(), Stop>;
    /// Called for all those of a part that an earlier search for the same
    /// found.
    fn known(&mut self, a: &mut Aliases<'m>, part: u32, found: &Found) -> Result<(), Stop>;
}

/// Flow nodes that read something, and the slots they read it into.
type Users = Vec<(Id, Option<Id>)>;

/// The reads and writes of one function's flow by source position.
struct UnitFlow {
    names: HashMap<u32, Users>,
    attrs: HashMap<(u32, Id), Users>,
    calls: HashMap<u32, Users>,
    written: HashMap<Id, Vec<TextRange>>,
}

/// What a name (or a dotted name) of a module stands for.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Ref {
    /// A module-level name of the analyzed code, or a name outside it.
    Name(String),
    /// A module of the analyzed code.
    Module(String),
    Builtin,
    /// Bound in more than one way, or perhaps by a `from m import *`.
    Unknown,
}

/// How a state goes on. Of a container the object was put into on the way,
/// the search follows where it came from, not again what was put there: the
/// number is that of the steps of the path below such a container (those
/// before `DEEP`, for a path that goes on).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Way {
    /// Where the object came from. What was put into a container at least
    /// this many steps above the object is followed.
    Back(u8),
    /// Where it goes; with the same number, what other places put into the
    /// container is followed back too.
    On(Option<u8>),
}

/// The number of `Way` for a path that starts with `at` and goes on with
/// `rest`; `None` when `rest` starts below the container.
fn below(at: &Path, rest: &Path, c: u8) -> Option<u8> {
    match at.is_deep() {
        // `rest` may start anywhere.
        true => Some(0),
        false => (rest.least() >= usize::from(c)).then_some(c),
    }
}

/// The same after some of the steps became part of `DEEP`.
fn shorter(c: u8, steps: usize, path: &Path) -> u8 {
    c.saturating_sub((steps - path.least()) as u8)
}

/// What a call the call graph has no target for calls, as its function sees
/// it (see `Aliases::callees`).
#[derive(Clone, Default)]
struct Asked<'m> {
    /// Functions and classes the callee names.
    units: Vec<u32>,
    families: BTreeSet<u32>,
    /// The class the callee names, when it is one of the analyzed code.
    class: Option<String>,
    /// Where the callee is held, or for a method the object.
    held: Vec<(u32, Path)>,
    method: Option<&'m str>,
    unknown: bool,
}

/// An argument that may be a function, by its slot, and whether the call
/// calls what it gets there.
type GivenTo<'m> = (Id, Asked<'m>, bool);

/// What a call the call graph has no target for may call.
#[derive(Default)]
pub(super) struct Callees {
    /// Functions and classes of the analyzed code.
    pub(super) symbols: BTreeSet<String>,
    /// All of them are found: without any, the callee comes from code
    /// outside the analyzed code.
    pub(super) known: bool,
    /// It may be of any class: all are found but it may be an argument of a
    /// function nothing in the analyzed code calls, or it came from a module
    /// by a computed name.
    pub(super) given: bool,
}

/// Where a search is: a place, a path in what it holds, and how it goes on.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct State {
    at: u32,
    path: Path,
    way: Way,
    /// The object came out of a call of this function: what the same call
    /// holds of it does not go to the function's other callers.
    call: Option<u32>,
}

/// The states a search for reads went through, with the steps between them.
/// Many questions about one snapshot lead to the same objects: what one
/// search finds past them holds for the others.
#[derive(Default)]
struct Trail {
    states: Vec<Waiting>,
    steps: Vec<(u32, u32)>,
    /// Steps to a state that covers the one they lead to, and may lead to
    /// more places than that.
    wide: Vec<(u32, u32)>,
}

/// The steps from (to) each state.
struct Along {
    start: Vec<u32>,
    next: Vec<u32>,
}

impl Along {
    fn new(states: usize, steps: &[&[(u32, u32)]], back: bool) -> Along {
        let steps = || {
            let all = steps.iter().copied().flatten();
            all.map(|&(a, b)| if back { (b, a) } else { (a, b) })
        };
        let mut start = vec![0; states + 1];
        for (a, _) in steps() {
            start[a as usize + 1] += 1;
        }
        for i in 0..states {
            start[i + 1] += start[i];
        }
        let mut free = start.clone();
        let mut next = vec![0; start[states] as usize];
        for (a, b) in steps() {
            next[free[a as usize] as usize] = b;
            free[a as usize] += 1;
        }
        Along { start, next }
    }

    fn of(&self, i: u32) -> &[u32] {
        let i = i as usize;
        &self.next[self.start[i] as usize..self.start[i + 1] as usize]
    }

    fn reached(&self, from: &[u32]) -> Vec<bool> {
        let mut seen = vec![false; self.start.len() - 1];
        let mut todo = from.to_vec();
        while let Some(i) = todo.pop() {
            if !std::mem::replace(&mut seen[i as usize], true) {
                todo.extend(self.of(i));
            }
        }
        seen
    }
}

/// The largest set of states of a search that all lead to each other, the
/// states they lead to and those that lead to them.
struct Circle {
    of: Vec<u32>,
    ahead: Vec<bool>,
    before: Vec<bool>,
}

impl Trail {
    fn circle(&self) -> Circle {
        let n = self.states.len();
        let next = Along::new(n, &[&self.steps], false);
        let last = Along::new(n, &[&self.steps], true);
        // Kosaraju: in the order their searches end, last first.
        let mut order: Vec<u32> = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        for start in 0..n as u32 {
            let mut todo = vec![(start, false)];
            while let Some((i, done)) = todo.pop() {
                if done {
                    order.push(i);
                } else if !std::mem::replace(&mut seen[i as usize], true) {
                    todo.push((i, true));
                    todo.extend(next.of(i).iter().map(|j| (*j, false)));
                }
            }
        }
        let mut taken = vec![false; n];
        let mut largest: Vec<u32> = Vec::new();
        for start in order.into_iter().rev() {
            let (mut group, mut todo) = (Vec::new(), vec![start]);
            while let Some(i) = todo.pop() {
                if !std::mem::replace(&mut taken[i as usize], true) {
                    group.push(i);
                    todo.extend(last.of(i));
                }
            }
            if group.len() > largest.len() {
                largest = group;
            }
        }
        let all = Along::new(n, &[&self.steps, &self.wide], false);
        Circle {
            ahead: all.reached(&largest),
            before: last.reached(&largest),
            of: largest,
        }
    }

    /// Those of its states.
    fn those(&self, are: &[bool]) -> impl Iterator<Item = Waiting> {
        let states = self.states.iter().zip(are);
        states.filter(|(_, b)| **b).map(|(s, _)| *s)
    }
}

/// Which searches may use what one found: those for the same, inside another
/// one or not, and for origins only or not.
type About = (Sought, bool, bool);

/// The calls of what a place holds, by the path there: a place that may be
/// any attribute has thousands of them at a few paths.
#[derive(Default)]
struct CalledAt {
    number: HashMap<Path, usize>,
    calls: Vec<(Path, Vec<u32>)>,
}

impl CalledAt {
    fn add(&mut self, path: Path, call: u32) {
        let i = *self.number.entry(path).or_insert(self.calls.len());
        if i == self.calls.len() {
            self.calls.push((path, Vec::new()));
        }
        self.calls[i].1.push(call);
    }
}

/// The calls of what the states hold, and how many of those of a place at a
/// path (by its number) are among them.
#[derive(Default)]
struct CallsAt {
    found: BTreeSet<u32>,
    taken: HashMap<(u32, usize), usize>,
}

impl<'m> OnStates<'m> for CallsAt {
    fn visit(&mut self, a: &mut Aliases<'m>, s: &State, places: &[u32]) -> Result<(), Stop> {
        for q in places {
            let of = a.called_at.get(q).map_or(&[][..], |c| &c.calls);
            for (i, (p, calls)) in of.iter().enumerate() {
                if s.path.past(p).is_some_and(|rest| rest.least() == 0) {
                    let taken = self.taken.entry((*q, i)).or_default();
                    self.found.extend(&calls[*taken..]);
                    *taken = calls.len();
                }
            }
        }
        Ok(())
    }

    fn known(&mut self, a: &mut Aliases<'m>, part: u32, found: &Found) -> Result<(), Stop> {
        self.found.extend(a.calls_of(part, found));
        Ok(())
    }
}

/// The callees that may be at the states; with a method, those by its name.
struct CalleesAt<'v>(Option<&'v str>, &'v mut CalleeSet);

impl<'m> OnStates<'m> for CalleesAt<'_> {
    fn visit(&mut self, a: &mut Aliases<'m>, s: &State, _: &[u32]) -> Result<(), Stop> {
        a.callee_at(s, self.0, self.1);
        Ok(())
    }

    fn known(&mut self, a: &mut Aliases<'m>, part: u32, found: &Found) -> Result<(), Stop> {
        for s in a.asks(part, found).iter() {
            let s = a.state(s);
            a.callee_at(&s, self.0, self.1);
        }
        Ok(())
    }
}

/// The families of the objects at the states.
struct FamiliesAt<'v>(&'v mut BTreeSet<u32>);

impl<'m> OnStates<'m> for FamiliesAt<'_> {
    fn visit(&mut self, a: &mut Aliases<'m>, s: &State, _: &[u32]) -> Result<(), Stop> {
        if s.path.len() == 0 {
            let f = match &a.place_list[s.at as usize] {
                Place::Instance(f) => *f,
                Place::Global(c) => a.families.get(c).copied().unwrap_or(0),
                _ => a.instances.get(&s.at).copied().unwrap_or(0),
            };
            if f != 0 {
                self.0.insert(f);
            }
        }
        a.given |= a.is_bare(s.at);
        Ok(())
    }

    fn known(&mut self, a: &mut Aliases<'m>, part: u32, found: &Found) -> Result<(), Stop> {
        for s in a.asks(part, found).iter() {
            let s = a.state(s);
            self.visit(a, &s, &[])?;
        }
        Ok(())
    }
}

/// The reads of the objects at the states, or of what is written in them at
/// a key.
struct ReadsAt {
    key: Option<u32>,
    found: Vec<Load>,
    /// Those that only give a result away: few of these give links.
    passed: usize,
    known: HashSet<LoadKey>,
    holders: HashSet<(u32, Path, bool)>,
}

impl ReadsAt {
    fn add(&mut self, l: Load) {
        if self.known.insert(l.key()) {
            self.passed += usize::from(l.does == Use::Pass && l.attr == Some(CALL));
            self.found.push(l);
        }
    }

    fn many(&self) -> Result<(), Stop> {
        match self.found.len() - self.passed > MAX_READS * 2 {
            true => Err(Stop::Reads),
            false => Ok(()),
        }
    }
}

impl<'m> OnStates<'m> for ReadsAt {
    fn visit(&mut self, a: &mut Aliases<'m>, s: &State, places: &[u32]) -> Result<(), Stop> {
        let (at, p) = (s.at, s.path);
        // The units that use a place are read when a search goes on from it.
        let back = matches!(s.way, Way::Back(_));
        if !self.holders.insert((at, p, back)) {
            return Ok(());
        }
        let place = &a.place_list[at as usize];
        let names = matches!(place, Place::Module(_) | Place::Names(_));
        if a.open(at) || p.len() == 0 && self.key.is_some() && names {
            return Err(Stop::Computed);
        }
        let attribute = self.key.is_some_and(|k| k & ATTR != 0);
        if p.len() == 0
            && back
            && let Some(f) = match place {
                Place::Instance(f) => Some(*f),
                _ => a.instances.get(&at).copied(),
            }
            && a.is_hooked(f)
        {
            return Err(Stop::Hooks);
        }
        let full = p.then(&self.key.map_or(HERE, Path::one));
        for q in places {
            for l in a.loads.get(q).into_iter().flatten() {
                if matches!(full.strip(&l.path), Rest::No) {
                    continue;
                }
                let function = a.units[l.unit as usize].def.is_some();
                if let Some(does) = used(l, &p, &full, (self.key.is_none(), attribute, function)) {
                    self.add(Load { does, ..*l });
                }
            }
        }
        self.many()
    }

    fn known(&mut self, a: &mut Aliases<'m>, part: u32, found: &Found) -> Result<(), Stop> {
        for l in a.reads_of(part, found, self.key)? {
            self.add(l);
        }
        self.many()
    }
}

/// The functions (with the offset of a lambda) and classes a call may call.
#[derive(Default)]
struct CalleeSet {
    functions: BTreeSet<(u32, u32)>,
    classes: BTreeSet<String>,
}

/// How a search goes on (see `Aliases::walk`).
#[derive(Clone, Copy)]
struct Going {
    most: usize,
    origins: bool,
    about: About,
}

/// The numbers of paths: a search keeps states by them.
#[derive(Default)]
struct PathNumbers {
    list: Vec<Path>,
    of: HashMap<Path, u32>,
}

impl PathNumbers {
    fn number(&mut self, p: &Path) -> u32 {
        if let Some(n) = self.of.get(p) {
            return *n;
        }
        let n = self.list.len() as u32;
        self.list.push(*p);
        self.of.insert(*p, n);
        n
    }
}

/// A state with the number of its path.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Waiting {
    at: u32,
    path: u32,
    way: Way,
    call: Option<u32>,
}

/// What a search looks at next.
enum Next {
    /// A state, and the number of the one that led to it.
    One(Waiting, u32),
    Many(Box<Ahead>),
}

/// The moves a search goes over from a state.
struct Ahead {
    of: State,
    /// The number of its path.
    own: u32,
    /// Its own number.
    number: u32,
    over: Over,
    moves: Box<[u32]>,
    next: usize,
    made: Vec<Waiting>,
}

/// How moves are gone over: back to where an object came from, on to where
/// it goes, or back from what goes into it.
#[derive(Clone, Copy)]
enum Over {
    To {
        c: u8,
        call: Option<u32>,
        any: bool,
    },
    From {
        c: Option<u8>,
        class: bool,
        module: bool,
    },
    Into {
        c: u8,
    },
}

/// Places that may be the same one, by one of them, with what they were
/// found for (see `Aliases::same`).
type SamePlaces = Vec<Option<((u32, u32), Rc<[u32]>)>>;

/// A place that is in no list.
const NO_LIST: u32 = u32::MAX;

/// A call of a function the callee expression holds as a value
/// (`HANDLERS[name](payload)`, `callback(x)`).
struct ValueCall<'m> {
    range: TextRange,
    /// A function given to code outside the analyzed code, which may call
    /// it with any of the other arguments.
    handed: bool,
    /// Handed to code that calls it with the items of the arguments too:
    /// `partial` gives them as they are.
    items: bool,
    /// A method called on an object: more methods have the name than are
    /// all taken for the callee.
    method: Option<&'m str>,
    unit: u32,
    /// Where each argument is read (its offset and attribute), when it is a
    /// name or an attribute.
    seen: Vec<(u32, Option<u32>)>,
    values: Vec<(bool, Vec<Source>)>,
    named: Vec<(Option<&'m str>, Vec<Source>)>,
    /// `x.run(...)`: the name and the object, which a function held by the
    /// class of the object gets first.
    on: Option<(&'m str, Vec<Source>)>,
    /// The place of its result.
    result: u32,
}

/// A call expression, with how it calls (see `Aliases::value_results`): what
/// the callee holds or a method by a name, and what is handed to other code.
type CallKey<'m> = (usize, Option<&'m str>, bool);

/// A call expression with the part of its result that is read, for what,
/// whether reads are counted, and what a `return` around it gives.
type AskedCall = (usize, Path, Use, bool, Option<TextRange>);

/// The arguments `partial` gives a function: how many positional ones, and
/// the names of the others (`None` of `**more`).
type Given<'m> = (usize, Vec<Option<&'m str>>);

/// Places in objects: a place and the path from the object there.
type Objects = Vec<(u32, Path)>;

/// The objects a method adds to, and its name.
type Adder = (Objects, &'static str);

/// Why the reads of a written object are not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// The object came from code the call graph does not resolve.
    Unknown,
    /// Too many places.
    Places,
    /// Too many for a question asked for the first time.
    Later,
    /// A place too many functions mention.
    Units,
    /// Too many reads.
    Reads,
    /// Read by code outside functions.
    ModuleCode,
    /// Held by a name that code may read by a computed name (`globals()`).
    Computed,
    /// Custom attribute access of the object's class.
    Hooks,
}

/// Attributes of objects of outside code that give the same data
/// (`df.loc[k] = v` writes into `df`).
const SAME_DATA: [&str; 18] = [
    "loc", "iloc", "at", "iat", "flat", "T", "values", "real", "imag", "data", "grad", "array",
    "__dict__", "mT", "H", "buffer", "_data", "queue",
];

/// Methods of outside objects that may give the same data.
const SAME_DATA_CALLS: [&str; 29] = [
    "view",
    "reshape",
    "squeeze",
    "unsqueeze",
    "transpose",
    "permute",
    "flatten",
    "ravel",
    "detach",
    "to",
    "cpu",
    "cuda",
    "numpy",
    "contiguous",
    "expand",
    "expand_as",
    "view_as",
    "float",
    "double",
    "long",
    "half",
    "int",
    "bool",
    "type",
    "swapaxes",
    "narrow",
    "select",
    "unbind",
    "__enter__",
];

/// Functions that give their first argument, or a view of it.
const SAME_ARGUMENT: [&str; 24] = [
    "DictWriter",
    "TextIOWrapper",
    "cast",
    "asarray",
    "asanyarray",
    "ascontiguousarray",
    "atleast_1d",
    "atleast_2d",
    "atleast_3d",
    "ravel",
    "reshape",
    "squeeze",
    "transpose",
    "expand_dims",
    "from_numpy",
    "as_tensor",
    "swapaxes",
    "aclosing",
    "nullcontext",
    "closing",
    "create_task",
    "ensure_future",
    "shield",
    "wait_for",
];

/// Those of `NEW_CONTAINER` that keep the keys, or the order of a sequence
/// that does not change.
const SAME_KEYS: [&str; 9] = [
    "dict",
    "tuple",
    "copy",
    "OrderedDict",
    "Counter",
    "UserDict",
    "MappingProxyType",
    "ChainMap",
    "UserList",
];

/// Those of `NEW_CONTAINER` that take pairs of keys and values.
const OF_PAIRS: [&str; 3] = ["dict", "OrderedDict", "UserDict"];

/// Functions that by their name may give an object they keep, but make a new
/// one (see `Aliases::outside_function`).
const NEW_EACH_TIME: [&str; 12] = [
    "get_object_or_404",
    "get_list_or_404",
    "aget_object_or_404",
    "aget_list_or_404",
    "get_args",
    "get_type_hints",
    "get_terminal_size",
    "getopt",
    "getmembers",
    "getfullargspec",
    "getsource",
    "getcwd",
];

/// Functions that give a new container of their argument's items.
const NEW_CONTAINER: [&str; 33] = [
    "list",
    "tuple",
    "set",
    "frozenset",
    "sorted",
    "reversed",
    "iter",
    "dict",
    "OrderedDict",
    "deque",
    "copy",
    "Counter",
    "chain",
    "islice",
    "cycle",
    "filter",
    "UserDict",
    "MappingProxyType",
    "tee",
    "from_iterable",
    "tqdm",
    "ChainMap",
    "UserList",
    "takewhile",
    "dropwhile",
    "filterfalse",
    "compress",
    "accumulate",
    "nlargest",
    "nsmallest",
    "merge",
    "sample",
    "choices",
];

/// Classes of other code whose objects hold only plain data.
const PLAIN_DATA: [&str; 7] = [
    "Path",
    "PurePath",
    "PosixPath",
    "Decimal",
    "Fraction",
    "UUID",
    "Lock",
];

/// Methods that put an argument into the container they are called on.
const PUTS: [&str; 10] = [
    "append",
    "add",
    "appendleft",
    "insert",
    "extend",
    "update",
    "setdefault",
    "put",
    "put_nowait",
    "set",
];

/// Builtins that look at their arguments without reading what they hold.
const LOOKS: [&str; 8] = [
    "isinstance",
    "len",
    "id",
    "type",
    "callable",
    "hasattr",
    "issubclass",
    "hash",
];

pub(super) struct Aliases<'m> {
    modules: &'m BTreeMap<String, ParsedModule>,
    scopes: &'m [Scope],
    enums: &'m enums::EnumIndex,
    graph: &'m SnapshotGraph,
    prefix: &'static str,
    bindings: ModuleBindings,
    units: Vec<Unit<'m>>,
    /// Function symbol -> unit.
    unit_of: HashMap<String, u32>,
    /// Module name -> the unit of its code outside functions.
    module_unit: HashMap<&'m str, u32>,
    module_at: HashMap<&'m str, &'m str>,
    /// Units that mention an attribute name.
    attr_units: HashMap<&'m str, Vec<u32>>,
    /// Units that mention a module-level or outside name.
    name_units: HashMap<String, Vec<u32>>,
    /// The functions a unit defines with defaults that may be objects: the
    /// unit reads them, the functions hold them.
    defaulted: HashMap<u32, Vec<u32>>,
    read_defaults: HashSet<u32>,
    /// Attributes some code stores or a class body binds.
    stored: HashSet<&'m str>,
    /// The same with the family of the classes; 0: any.
    stored_by: HashSet<(u32, &'m str)>,
    /// Families -> units of the bodies of classes with attributes calls give
    /// (`rate = property(lambda self: self._rate)`).
    computed_in: HashMap<u32, Vec<u32>>,
    /// Properties by name.
    properties: HashMap<&'m str, Vec<u32>>,
    /// Functions properties are made of by an assignment
    /// (`size = property(get_size)`) -> the names of those.
    gives: HashMap<u32, Vec<&'m str>>,
    /// Properties -> the functions an assignment runs.
    setters: HashMap<&'m str, Vec<u32>>,
    /// Functions that set properties -> the names of those.
    sets: HashMap<u32, Vec<&'m str>>,
    /// Functions by their own name, with the call sites nothing resolves
    /// that call something by that name.
    named: HashMap<&'m str, Vec<u32>>,
    unresolved: HashMap<String, Vec<u32>>,
    /// Attribute and function names used other than by calling them.
    values: HashSet<&'m str>,
    /// Units with a resolved call of each unit, and of each family's
    /// classes.
    callers: HashMap<u32, Vec<u32>>,
    makers: HashMap<u32, Vec<u32>>,
    /// Indexes of the call edges by the unit the call is in.
    calls: HashMap<u32, Vec<usize>>,
    /// The calls the code of modules makes when it is imported, by the
    /// symbol of the function.
    at_import: Option<HashMap<&'m str, Vec<(u32, &'m Span)>>>,
    /// The classes in classes and functions, by name.
    inner: HashMap<String, Vec<String>>,
    /// Names of functions given a container made there, or something else.
    containers: HashMap<u32, bool>,
    /// Module-level names bound in more than one way, with what their
    /// imports name.
    several: BTreeMap<String, Vec<String>>,
    /// Class -> its family (classes joined by their analyzed bases), and
    /// the methods of each.
    families: HashMap<String, u32>,
    methods: HashMap<u32, Vec<u32>>,
    /// Those by a name.
    methods_by: HashMap<(u32, &'m str), Vec<u32>>,
    /// Families with a class whose `__setattr__` does more with a value than
    /// keep it, those where it keeps attributes as the items of the object,
    /// and the calls and targets that keep one (see `hooks`).
    hooked: HashSet<u32>,
    item_hooked: HashSet<u32>,
    own_sets: HashSet<(u32, TextRange)>,
    /// Calls that give what an attribute hook gives without a change.
    own_reads: HashSet<(u32, TextRange)>,
    /// Families whose constructors may give an object made before
    /// (`__new__`, a metaclass, a class decorator).
    kept: HashSet<u32>,
    /// The families of named tuples.
    tuples: HashSet<u32>,
    /// The names of the functions of the analyzed code.
    functions_named: HashSet<&'m str>,
    /// Methods taken by a computed name, as in `Place::Method`, and the
    /// units that do it.
    taken: BTreeSet<(u32, String)>,
    takers: Vec<(u32, &'m str)>,
    /// Classes of each family.
    classes: HashMap<u32, Vec<String>>,
    /// What annotations say of the attributes of each family, of
    /// module-level names, and of places (local names, and parameters and
    /// results asked about).
    attr_kinds: HashMap<(u32, &'m str), Kind>,
    name_kinds: HashMap<String, Kind>,
    kinds: Vec<Option<Rc<Kind>>>,
    /// Units that hold a module as an object, by the module.
    held_modules: HashMap<String, Vec<u32>>,
    /// Modules and units with names `exec` may read and bind.
    open_modules: HashSet<String>,
    open_units: HashSet<u32>,
    refs: HashMap<(String, String), Ref>,

    places: HashMap<Place, u32>,
    place_list: Vec<Place>,
    /// Whether each place is a parameter of a function.
    parameters_at: Vec<bool>,
    /// See `instance_names`.
    own_names: HashMap<u32, Rc<[u32]>>,
    any_kind: Rc<Kind>,
    /// Attribute name -> its places.
    attr_places: HashMap<String, u32>,
    attr_lists: Vec<Vec<u32>>,
    /// The list a place is in, by place (`NO_LIST`: none).
    attr_list_of: Vec<u32>,
    /// The places of attributes read by a computed name (`rate_*`: one that
    /// starts so), and the units that read some.
    any_attrs: Vec<u32>,
    any_readers: Vec<(u32, Option<Like>)>,
    /// Objects of no known class whose attributes are read, and their
    /// numbers in `Place::Attr` (see `OBJECT`).
    objects: Vec<Object>,
    object_of: HashMap<(Vec<(u32, Path)>, bool), u32>,
    texts: HashMap<String, u32>,
    text_list: Vec<String>,
    moves: AllMoves,
    /// See `Move::flows`.
    flows: bool,
    from: MovesAt,
    to: MovesAt,
    path_numbers: PathNumbers,
    loads: HashMap<u32, Vec<Load>>,
    /// Places that are the instance a method is called on, or a name
    /// annotated with a class: the family.
    instances: HashMap<u32, u32>,
    selves: HashMap<u32, u32>,
    read_units: HashSet<u32>,
    /// Names of any module that are joined (see `join_any_module`).
    any_names: HashSet<u32>,
    /// Places whose units are read (see `learn`).
    learned: Vec<[bool; 2]>,
    targets: HashMap<(u32, TextRange), Target>,
    unit_flows: HashMap<u32, Rc<UnitFlow>>,
    /// The reads of what the code of modules writes, by the target.
    module_reads: HashMap<(u32, TextRange), DividedReads>,
    read_parts: Parts<LoadKey>,
    /// Lambdas by their unit and offset.
    lambdas: HashMap<(u32, u32), &'m ExprLambda>,
    value_calls: Vec<Rc<ValueCall<'m>>>,
    /// Those of a function a class holds by the name `methodcaller` gets:
    /// what it gives is called there.
    by_name: HashSet<u32>,
    /// The calls that get what a place holds, not looked at yet.
    given_at: HashMap<u32, VecDeque<u32>>,
    /// All of these in the order they were found; and the calls of what places
    /// hold (see `called_at`), and the reads by their number at the place.
    given_log: Vec<(u32, u32)>,
    called_log: Vec<(u32, Path, u32)>,
    loaded: Vec<(u32, u32)>,
    same_places: SamePlaces,
    /// How often the places that may be the same one changed for all names.
    same_changes: u32,
    /// Where the callee of each is held.
    callee_at: Vec<Vec<(u32, Path)>>,
    /// The calls of what a place holds at a path.
    called_at: HashMap<u32, CalledAt>,
    /// Functions and lambdas (with their offset) whose calls through
    /// variables are bound.
    /// (`Some`: why not).
    by_value: HashMap<(u32, u32), Option<Stop>>,
    /// Searches for such calls inside another search.
    inside: usize,
    /// Calls whose callee was looked for.
    callees: HashSet<u32>,
    /// Calls of methods with a common name (see `ValueCall::method`).
    method_calls: HashMap<&'m str, Vec<u32>>,
    /// Those with callees that may not all be found.
    callees_lost: HashSet<u32>,
    /// Set by a search that comes to any name of any module
    /// (`getattr(import_module(name), attr)`), and the calls of such values.
    any_class: bool,
    callees_any: HashSet<u32>,
    /// Fields that constructors made for a class set, with its family.
    made_fields: HashMap<&'m str, Vec<u32>>,
    /// The families of these.
    with_fields: HashSet<u32>,
    /// Keywords given to classes of other code: their objects may have
    /// attributes by these names.
    kept_names: HashSet<&'m str>,
    /// Attributes some code sets through the dict of the object
    /// (`vars(x)["rate"] = v`).
    dict_names: HashSet<&'m str>,
    /// Attributes set on classes, whose functions get the object.
    on_classes: super::on_classes::OnClasses<'m>,
    /// Classes with a base of other code whose constructor may keep what it
    /// is given.
    from_outside: HashSet<String>,
    /// The families of the objects some code sets attributes of by computed
    /// name (`setattr(self, k, v)`), with 0 for any object.
    set_any: HashSet<u32>,
    /// The code has a text that names a private attribute of a class
    /// (`"_Node__rate"`): only then a computed name may be one.
    private_names: bool,
    /// The analyzed code makes weak references.
    weak: bool,
    /// Functions and classes held in variables whose calls may not all be
    /// found, though a question needed them.
    pub(super) callers_lost: BTreeSet<String>,
    /// States the searches went through.
    steps: usize,
    /// How far they may count in the search under way.
    until: usize,
    /// States a search for reads may go through now.
    most: usize,
    /// The search under way did not find everything.
    lost: bool,
    /// It goes on past objects that came from other code.
    skip_unknown: bool,
    /// How many states more than they usually may the searches for callers
    /// and callees may visit, all together (see `Aliases::patient`).
    spare: usize,
    /// The question is about an attribute set in an object of a family (0:
    /// not known), with the hooks that get the value.
    set: Option<(Hooked, u32)>,
    /// States from which a search for reads goes through too many.
    /// The number of moves when each place last got one from (to) it.
    moved: [Vec<u32>; 2],
    /// States that lead to where a search ends, that of at most so many
    /// states when it is `Stop::Places`.
    stops: HashMap<(About, Waiting), (Stop, usize)>,
    /// What searches found, and the states that lead to it.
    parts: Vec<Rc<Found>>,
    of_parts: Vec<OfPart>,
    leads_to: HashMap<(About, Waiting), u32>,
    /// The part that ended the last search, and the callees in each such
    /// part (by a method's name).
    ended: Option<u32>,
    near: HashMap<(u32, Option<String>), Rc<CalleeSet>>,
    /// It came to a parameter nothing in the analyzed code fills.
    given: bool,
    /// Calls without a target in the call graph, by unit and position, and
    /// what their functions say of the callee.
    open_calls: HashSet<(u32, [u64; 4])>,
    /// The implicit calls of each unit: the call edge, the unit it goes to
    /// and its symbol.
    implicit: HashMap<u32, Vec<(usize, u32, &'m str)>>,
    asked: HashMap<(u32, [u64; 4]), Asked<'m>>,
    /// The arguments of calls of code outside the analyzed code that may be
    /// functions, by their slots (see `handed`).
    given_to: HashMap<(u32, [u64; 4]), Vec<GivenTo<'m>>>,
    /// `attrgetter("rate")` as a value, by unit and offset: what it reads.
    getters: HashMap<(u32, u32), Vec<Path>>,
    /// Units with such values, until their calls are found.
    getter_units: Vec<u32>,
    /// Methods that add to an object, taken as values (`add = rows.append`),
    /// by unit and offset: the objects and the name of the method.
    adders: HashMap<(u32, u32), Adder>,
    /// Units to read for `adders`.
    adder_units: Vec<u32>,
    adds: bool,
    /// The objects the calls of `adders` add to, by the unit and place of
    /// the call.
    added_to: HashMap<(u32, [u64; 4]), Objects>,
    /// What expressions of the unit being read give (see `found_at`).
    found: HashMap<usize, Vec<Source>>,
    /// The results of its calls in `value_calls`, and what its calls give,
    /// by what was asked: a call is asked for each part of what it gives,
    /// and those of `x.a().b().c()` as often as all after it together.
    value_results: HashMap<CallKey<'m>, u32>,
    call_gives: HashMap<AskedCall, Vec<Source>>,
    /// How many arguments `partial(f, x)` gives, by the last part of the
    /// name of the function.
    partials: HashMap<&'m str, BTreeSet<Given<'m>>>,
    /// See `Aliases::given_before`: by the name of the function, when
    /// `partial` is given one of the name.
    given_by: std::cell::RefCell<HashMap<Option<&'m str>, Rc<[Given<'m>]>>>,
    /// Parameters that got an argument from no place.
    given_values: HashSet<u32>,
    /// Reads are not counted while this is not 0 (see `found_at`).
    quiet: usize,
}

/// An object an attribute is read from.
struct Object {
    /// Where it is.
    at: Vec<(u32, Path)>,
    /// It is of the classes that are found, also when some may not be.
    found: bool,
    /// Whether its classes were looked for, and those, if all are found.
    asked: bool,
    /// These are all.
    sure: bool,
    /// Those found, whether these are all or not.
    some: BTreeSet<u32>,
    families: Option<BTreeSet<u32>>,
}

/// A class in a class or a function.
struct InnerClass<'m> {
    symbol: String,
    module: &'m str,
    bases: &'m [Expr],
}

/// The classes in the classes and functions of `body`; with `inner`, also
/// those of `body` itself.
fn inner_classes<'m>(
    body: &'m [Stmt],
    scope: &str,
    module: &'m str,
    inner: bool,
    out: &mut Vec<InnerClass<'m>>,
) {
    use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
    struct Classes<'o, 'm> {
        scope: &'o str,
        module: &'m str,
        inner: bool,
        out: &'o mut Vec<InnerClass<'m>>,
    }
    impl<'m> StatementVisitor<'m> for Classes<'_, 'm> {
        fn visit_stmt(&mut self, s: &'m Stmt) {
            let (name, body) = match s {
                Stmt::FunctionDef(f) => (&f.name, &f.body),
                Stmt::ClassDef(c) => (&c.name, &c.body),
                _ => return walk_stmt(self, s),
            };
            let symbol = format!("{}.{}", self.scope, name.id);
            inner_classes(body, &symbol, self.module, true, self.out);
            if let (Stmt::ClassDef(c), true) = (s, self.inner) {
                let bases = c.arguments.as_ref().map_or(&[][..], |a| &a.args);
                self.out.push(InnerClass {
                    symbol,
                    module: self.module,
                    bases,
                });
            }
        }
    }
    let mut found = Classes {
        scope,
        module,
        inner,
        out,
    };
    found.visit_body(body);
}

/// The unit being read, with the names comprehensions and lambdas bind.
struct Reader<'m> {
    unit: u32,
    /// The class whose body is read.
    class: Option<String>,
    frames: Vec<HashMap<&'m str, u32>>,
    /// Call sites of the unit by position, with the callables called.
    calls: Rc<HashMap<[u64; 4], Vec<&'m str>>>,
    /// The methods the implicit calls of the unit call, by their sources.
    implicit: Rc<ImplicitCalls<'m>>,
    /// The value a `return` or `yield` that is read gives.
    gives: Option<TextRange>,
}

type ImplicitCalls<'m> = HashMap<TextRange, Vec<(u32, Implicit<'m>)>>;

/// Names of the places of a lambda (besides its parameters): what it gives.
/// The lambda itself has the empty name.
const RESULT: &str = "return";
/// Methods of operators both sides of which often are of the same class.
const TAKES_OTHER: &[&str] = &[
    "__add__",
    "__and__",
    "__eq__",
    "__ge__",
    "__gt__",
    "__iadd__",
    "__iand__",
    "__ior__",
    "__isub__",
    "__le__",
    "__lt__",
    "__mul__",
    "__ne__",
    "__or__",
    "__radd__",
    "__sub__",
    "__truediv__",
    "__xor__",
];

/// `Load::attr` of a call that gives an object holding names (`globals()`).
const CALL: u32 = u32::MAX;

/// The same of an expression the flow has no place for.
const NOWHERE: u32 = u32::MAX - 1;

const HERE: Path = Path {
    len: 0,
    keys: [ANY; DEPTH],
};

/// The text of a dotted name.
fn dotted_text(e: &Expr) -> Option<String> {
    match e {
        Expr::Name(n) => Some(n.id.to_string()),
        Expr::Attribute(a) => Some(format!("{}.{}", dotted_text(&a.value)?, a.attr)),
        _ => None,
    }
}

/// The module `import_module(e)` gives: `*` when the name is computed.
fn module_named(e: Option<&Expr>) -> &str {
    match e {
        Some(Expr::StringLiteral(s)) if !s.value.to_str().starts_with('.') => s.value.to_str(),
        _ => "*",
    }
}

/// How a computed name starts (`"visit_" + kind`, `f"on_{event}"`).
fn literal_start(e: &Expr) -> &str {
    match e {
        Expr::StringLiteral(s) => s.value.to_str(),
        Expr::BinOp(b) if matches!(b.op, Operator::Add | Operator::Mod) => {
            let start = literal_start(&b.left);
            start.split('%').next().unwrap_or(start)
        }
        Expr::FString(f) => f
            .value
            .elements()
            .next()
            .and_then(|e| match e {
                ruff_python_ast::InterpolatedStringElement::Literal(l) => Some(&*l.value),
                _ => None,
            })
            .unwrap_or(""),
        _ => "",
    }
}

/// Whether an operator gives a new container with the items of `side`:
/// `rows + others`, `[row] * n`, `set(rows) - done`.
fn joins(op: Operator, side: &Expr, other: &Expr) -> bool {
    let sequence = |e: &Expr| matches!(e, Expr::List(_) | Expr::Tuple(_));
    let set = |e: &Expr| match e {
        Expr::Set(_) | Expr::SetComp(_) => true,
        Expr::Call(c) => {
            matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "set" | "frozenset"))
        }
        _ => false,
    };
    match op {
        Operator::Add => true,
        Operator::Mult => sequence(side) || other.is_number_literal_expr(),
        Operator::Sub | Operator::BitAnd | Operator::BitXor => set(side) || set(other),
        _ => false,
    }
}

/// `@rate.setter`
fn is_setter(def: &StmtFunctionDef) -> bool {
    let of = |e: &Expr| matches!(e, Expr::Name(n) if n.id == def.name.id);
    def.decorator_list.iter().any(|d| {
        matches!(&d.expression, Expr::Attribute(a)
            if a.attr.as_str() == "setter" && of(&a.value))
    })
}

/// Whether reading the method as an attribute runs it.
fn is_property(def: &StmtFunctionDef) -> bool {
    def.decorator_list.iter().any(|d| {
        let head = match &d.expression {
            Expr::Call(c) => c.func.as_ref(),
            other => other,
        };
        match head {
            Expr::Name(n) => makes_attribute(&n.id),
            Expr::Attribute(a) => a.attr.as_str() == "getter" || makes_attribute(&a.attr),
            _ => false,
        }
    })
}

fn has_decorator(def: &StmtFunctionDef, name: &str) -> bool {
    def.decorator_list
        .iter()
        .any(|d| matches!(&d.expression, Expr::Name(n) if n.id.as_str() == name))
}

/// The first parameter's name.
fn first_param(def: &StmtFunctionDef) -> Option<&str> {
    def.parameters
        .posonlyargs
        .iter()
        .chain(&def.parameters.args)
        .next()
        .map(|p| p.parameter.name.id.as_str())
}

fn is_param(def: &StmtFunctionDef, name: &str) -> bool {
    let p = &def.parameters;
    p.posonlyargs
        .iter()
        .chain(&p.args)
        .chain(&p.kwonlyargs)
        .any(|x| x.parameter.name.id.as_str() == name)
        || p.vararg
            .iter()
            .chain(&p.kwarg)
            .any(|x| x.name.id.as_str() == name)
}

impl<'m> Aliases<'m> {
    pub(super) fn new(
        modules: &'m BTreeMap<String, ParsedModule>,
        scopes: &'m [Scope],
        enums: &'m enums::EnumIndex,
        graph: &'m SnapshotGraph,
        prefix: &'static str,
        spare: usize,
    ) -> Self {
        let mut a = Aliases {
            modules,
            scopes,
            enums,
            graph,
            prefix,
            bindings: ModuleBindings::of(modules),
            units: Vec::new(),
            unit_of: HashMap::default(),
            module_unit: HashMap::default(),
            module_at: HashMap::default(),
            attr_units: HashMap::default(),
            name_units: HashMap::default(),
            defaulted: HashMap::default(),
            read_defaults: HashSet::default(),
            stored: HashSet::default(),
            stored_by: HashSet::default(),
            computed_in: HashMap::default(),
            properties: HashMap::default(),
            gives: HashMap::default(),
            setters: HashMap::default(),
            sets: HashMap::default(),
            named: HashMap::default(),
            unresolved: HashMap::default(),
            values: HashSet::default(),
            callers: HashMap::default(),
            makers: HashMap::default(),
            calls: HashMap::default(),
            at_import: None,
            inner: HashMap::default(),
            containers: HashMap::default(),
            several: BTreeMap::new(),
            families: HashMap::default(),
            methods: HashMap::default(),
            methods_by: HashMap::default(),
            hooked: HashSet::default(),
            item_hooked: HashSet::default(),
            own_sets: HashSet::default(),
            own_reads: HashSet::default(),
            kept: HashSet::default(),
            tuples: HashSet::default(),
            functions_named: HashSet::default(),
            taken: BTreeSet::new(),
            takers: Vec::new(),
            classes: HashMap::default(),
            attr_kinds: HashMap::default(),
            name_kinds: HashMap::default(),
            kinds: Vec::new(),
            held_modules: HashMap::default(),
            open_modules: HashSet::default(),
            open_units: HashSet::default(),
            refs: HashMap::default(),
            places: HashMap::default(),
            place_list: Vec::new(),
            parameters_at: Vec::new(),
            own_names: HashMap::default(),
            any_kind: Rc::new(Kind::Any),
            attr_places: HashMap::default(),
            attr_lists: Vec::new(),
            attr_list_of: Vec::new(),
            any_attrs: Vec::new(),
            any_readers: Vec::new(),
            objects: Vec::new(),
            object_of: HashMap::default(),
            texts: HashMap::default(),
            text_list: Vec::new(),
            moves: AllMoves::default(),
            flows: false,
            from: MovesAt::default(),
            to: MovesAt::default(),
            path_numbers: PathNumbers::default(),
            loads: HashMap::default(),
            instances: HashMap::default(),
            selves: HashMap::default(),
            read_units: HashSet::default(),
            learned: Vec::new(),
            any_names: HashSet::default(),
            targets: HashMap::default(),
            unit_flows: HashMap::default(),
            module_reads: HashMap::default(),
            read_parts: Parts::default(),
            lambdas: HashMap::default(),
            value_calls: Vec::new(),
            by_name: HashSet::default(),
            callee_at: Vec::new(),
            given_at: HashMap::default(),
            given_log: Vec::new(),
            called_log: Vec::new(),
            loaded: Vec::new(),
            same_places: Vec::new(),
            same_changes: 0,
            called_at: HashMap::default(),
            by_value: HashMap::default(),
            inside: 0,
            callees: HashSet::default(),
            method_calls: HashMap::default(),
            callees_lost: HashSet::default(),
            any_class: false,
            callees_any: HashSet::default(),
            made_fields: HashMap::default(),
            with_fields: HashSet::default(),
            kept_names: HashSet::default(),
            dict_names: HashSet::default(),
            on_classes: super::on_classes::OnClasses::of(modules),
            from_outside: HashSet::default(),
            set_any: HashSet::default(),
            private_names: false,
            weak: false,
            callers_lost: BTreeSet::new(),
            steps: 0,
            until: 0,
            most: MAX_STATES,
            lost: false,
            moved: Default::default(),
            stops: HashMap::default(),
            parts: Vec::new(),
            of_parts: Vec::new(),
            leads_to: HashMap::default(),
            ended: None,
            near: HashMap::default(),
            given: false,
            open_calls: HashSet::default(),
            implicit: HashMap::default(),
            asked: HashMap::default(),
            given_to: HashMap::default(),
            getters: HashMap::default(),
            skip_unknown: false,
            spare,
            set: None,
            partials: HashMap::default(),
            given_by: Default::default(),
            given_values: HashSet::default(),
            getter_units: Vec::new(),
            adders: HashMap::default(),
            adder_units: Vec::new(),
            adds: false,
            added_to: HashMap::default(),
            found: HashMap::default(),
            value_results: HashMap::default(),
            call_gives: HashMap::default(),
            quiet: 0,
        };
        a.place(Place::Unknown);
        a.text("");
        a.find_several();
        a.find_families();
        a.join_tuple_fields();
        a.find_units();
        a.find_kinds();
        a.find_mentions();
        a.find_calls();
        a
    }

    fn place(&mut self, p: Place) -> u32 {
        if let Some(i) = self.places.get(&p) {
            return *i;
        }
        let i = self.place_list.len() as u32;
        let mut list = NO_LIST;
        if let Place::Attr(_, name) = &p {
            if name.contains('*') {
                self.any_attrs.push(i);
                self.same_changes += 1;
            } else {
                let next = self.attr_lists.len() as u32;
                list = *self.attr_places.entry(name.clone()).or_insert(next);
                if list == next {
                    self.attr_lists.push(Vec::new());
                }
                self.attr_lists[list as usize].push(i);
            }
        }
        self.attr_list_of.push(list);
        let parameter = matches!(&p, Place::Name(u, 0, n)
            if self.units[*u as usize].def.is_some_and(|d| is_param(d, n)));
        self.parameters_at.push(parameter);
        self.kinds.push(None);
        self.learned.push([false; 2]);
        self.same_places.push(None);
        self.moved.iter_mut().for_each(|m| m.push(0));
        self.places.insert(p.clone(), i);
        self.place_list.push(p);
        i
    }

    fn text(&mut self, t: &str) -> u32 {
        if let Some(i) = self.texts.get(t) {
            return *i;
        }
        let i = self.text_list.len() as u32;
        self.texts.insert(t.to_owned(), i);
        self.text_list.push(t.to_owned());
        i
    }

    fn attr_key(&mut self, name: &str) -> u32 {
        self.text(name) | ATTR
    }

    /// The key a subscript reads or writes: a literal, or any.
    fn key(&mut self, e: &Expr) -> u32 {
        match e {
            Expr::StringLiteral(s) => self.text(s.value.to_str()),
            Expr::NumberLiteral(n) => match &n.value {
                ruff_python_ast::Number::Int(i) => {
                    let t = format!("{INT}{i}");
                    self.text(&t)
                }
                _ => ANY,
            },
            _ => ANY,
        }
    }

    fn index_key(&mut self, i: usize) -> u32 {
        self.text(&format!("{INT}{i}"))
    }

    /// Module-level names imported from more than one place.
    fn find_several(&mut self) {
        for ((module, name), found) in &self.bindings.bindings {
            if found.len() < 2 {
                continue;
            }
            let own = format!("{module}.{name}");
            let mut targets: Vec<String> = Vec::new();
            for b in found {
                if let super::Binding::Import(t) = b
                    && let NameTarget::Symbol(s) = self.bindings.follow(t, self.modules, 0)
                    && s != own
                    && !targets.contains(&s)
                {
                    targets.push(s);
                }
            }
            if !targets.is_empty() {
                self.several.insert(own, targets);
            }
        }
    }

    /// An item of a named tuple is what the field at its place holds.
    fn join_tuple_fields(&mut self) {
        let records = &self.enums.records;
        for (name, r) in records {
            if !matches!(r.kind, enums::RecordKind::NamedTuple) {
                continue;
            }
            let family = self.families[name];
            let object = self.place(Place::Instance(family));
            for (i, field) in r.fields.iter().enumerate() {
                let key = Path::one(self.index_key(i));
                let at = self.place(Place::Attr(family, field.name.clone()));
                self.assign(&Self::at(at, HERE), object, &key, false);
                self.assign(&Self::at(object, key), at, &HERE, false);
            }
        }
    }

    /// Classes joined through their bases of the analyzed code.
    fn find_families(&mut self) {
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        let records = &self.enums.records;
        let index: HashMap<&str, usize> = records
            .keys()
            .enumerate()
            .map(|(i, k)| (k.as_str(), i))
            .collect();
        // Classes in functions have no records, and those of a class body name
        // their bases as that body sees them.
        let mut inner: Vec<InnerClass<'m>> = Vec::new();
        for (name, m) in self.modules {
            inner_classes(&m.ast.body, name, name, false, &mut inner);
        }
        let mut taken: HashSet<&str> = HashSet::default();
        let inner: Vec<&InnerClass<'m>> =
            inner.iter().filter(|c| taken.insert(&c.symbol)).collect();
        let mut index = index;
        for c in &inner {
            let next = index.len();
            index.entry(&c.symbol).or_insert(next);
        }
        let mut parent: Vec<usize> = (0..index.len()).collect();
        for c in &inner {
            for b in c.bases {
                let Some(text) = flow::annotated_class(b) else {
                    continue;
                };
                let around = c.symbol.rsplit_once('.').map(|(s, _)| s);
                let mut around = std::iter::successors(around, |s| Some(s.rsplit_once('.')?.0));
                let near = around.find_map(|s| index.get(format!("{s}.{text}").as_str()));
                let known = |t: &str| super::instance_class(self.enums, c.module, t);
                let base = near.or_else(|| match known(&text) {
                    Some(b) => index.get(b),
                    None => {
                        let (outer, own) = text.rsplit_once('.')?;
                        index.get(format!("{}.{own}", known(outer)?).as_str())
                    }
                });
                if let Some(j) = base {
                    let (x, y) = (
                        root(&mut parent, index[c.symbol.as_str()]),
                        root(&mut parent, *j),
                    );
                    parent[x] = y;
                }
            }
        }
        for c in &inner {
            if c.symbol.contains('.') {
                self.inner
                    .entry(super::privates::attribute_of(&c.symbol))
                    .or_default()
                    .push(c.symbol.clone());
            }
        }
        for (i, r) in records.values().enumerate() {
            for b in &r.bases {
                if let Some(j) = index.get(b.as_str()) {
                    let (x, y) = (root(&mut parent, i), root(&mut parent, *j));
                    parent[x] = y;
                }
            }
        }
        for (i, k) in records.keys().enumerate() {
            // The second definition of a class by one name.
            if let Some((first, _)) = k.split_once('#')
                && let Some(j) = index.get(first)
            {
                let (x, y) = (root(&mut parent, i), root(&mut parent, *j));
                parent[x] = y;
            }
        }
        // Classes imported by one name (`if WINDOWS: from .a import A as X`
        // with `else: from .b import B as X`): the name stands for any.
        let mut also: Vec<(&String, usize)> = Vec::new();
        for (own, targets) in &self.several {
            let mut all = targets
                .iter()
                .chain([own])
                .filter_map(|t| index.get(t.as_str()).copied());
            if let Some(first) = all.next() {
                for j in all {
                    let (x, y) = (root(&mut parent, first), root(&mut parent, j));
                    parent[x] = y;
                }
                also.push((own, first));
            }
        }
        for c in inner.iter().filter(|c| !records.contains_key(&c.symbol)) {
            let f = root(&mut parent, index[c.symbol.as_str()]) as u32 + 1;
            self.families.insert(c.symbol.clone(), f);
            self.classes.entry(f).or_default().push(c.symbol.clone());
        }
        for (own, i) in also {
            let f = root(&mut parent, i) as u32 + 1;
            self.families.insert(own.clone(), f);
            self.classes.entry(f).or_default().push(own.clone());
        }
        for (i, (k, r)) in records.iter().enumerate() {
            let f = root(&mut parent, i) as u32 + 1;
            if !matches!(r.kind, enums::RecordKind::Plain) && !r.methods.contains_key("__init__") {
                for field in &r.fields {
                    let families = self.made_fields.entry(field.name.as_str()).or_default();
                    if !families.contains(&f) {
                        families.push(f);
                    }
                    self.stored.insert(field.name.as_str());
                    self.stored_by.insert((f, field.name.as_str()));
                }
            }
            self.families.insert(k.clone(), f);
            self.classes.entry(f).or_default().push(k.clone());
            if matches!(r.kind, enums::RecordKind::NamedTuple) {
                self.kept.insert(f);
                self.tuples.insert(f);
            }
            if r.methods.contains_key("__new__")
                || !r.class_decorators.is_empty()
                || r.remade
                || r.made_by_other()
                || r.opaque.as_deref().is_some_and(|o| o.contains("metaclass"))
            {
                self.kept.insert(f);
            }
        }
    }

    fn find_units(&mut self) {
        for (name, m) in self.modules {
            self.module_at.insert(m.path.as_str(), name.as_str());
            let id = self.units.len() as u32;
            self.module_unit.insert(name.as_str(), id);
            self.units.push(Unit {
                symbol: name.clone(),
                module: name.as_str(),
                code: m,
                def: None,
                scope: None,
                parent: None,
                nested: Vec::new(),
                family: 0,
                bound: false,
                generator: false,
                locals: BTreeSet::new(),
                imports: HashMap::default(),
                outside_scope: crate::simulation::explore::is_test_or_example(name),
            });
        }
        for (i, s) in self.scopes.iter().enumerate() {
            let Some((module, code)) = self.modules.get_key_value(&s.module) else {
                continue;
            };
            let Some(AnyNodeRef::StmtFunctionDef(def)) = scope_root(&code.ast, s) else {
                continue;
            };
            let base = s.symbol.split('#').next().unwrap_or(&s.symbol);
            let class = base.rsplit_once('.').map_or("", |(c, _)| c);
            let family = self.families.get(class).copied().unwrap_or(0);
            let in_class = family != 0;
            let id = self.units.len() as u32;
            let mut imports = HashMap::default();
            collect_imports(
                &def.body,
                module,
                code.path.ends_with("__init__.py"),
                &mut imports,
            );
            self.units.push(Unit {
                symbol: s.symbol.clone(),
                module: module.as_str(),
                code,
                def: Some(def),
                scope: Some(i),
                parent: None,
                nested: Vec::new(),
                family,
                bound: in_class && !has_decorator(def, "staticmethod"),
                generator: super::eval::is_generator(&def.body),
                locals: flow::local_names(def),
                imports,
                outside_scope: crate::simulation::explore::is_test_or_example(module),
            });
            self.functions_named.insert(def.name.id.as_str());
            self.unit_of.insert(s.symbol.clone(), id);
            self.named.entry(def.name.id.as_str()).or_default().push(id);
            if in_class {
                self.methods.entry(family).or_default().push(id);
                self.find_hook(id, def, family);
                self.methods_by
                    .entry((family, def.name.id.as_str()))
                    .or_default()
                    .push(id);
                let name = def.name.id.as_str();
                if is_property(def) {
                    self.properties.entry(name).or_default().push(id);
                }
                if is_setter(def) {
                    self.setters.entry(name).or_default().push(id);
                    self.sets.entry(id).or_default().push(name);
                }
            }
        }
    }

    /// What a method that handles the attributes of its class does.
    fn find_hook(&mut self, unit: u32, def: &StmtFunctionDef, family: u32) {
        if let Some(reads) = hooks::own_reads(def) {
            self.own_reads.extend(reads.into_iter().map(|r| (unit, r)));
        }
        if def.name.id.as_str() != "__setattr__" || self.units[unit as usize].outside_scope {
            return;
        }
        let setter = hooks::Setter::of(def);
        if !setter
            .as_ref()
            .is_some_and(|s| !s.own.is_empty() && !s.more)
        {
            self.hooked.insert(family);
        }
        if let Some(s) = setter {
            if !s.items.is_empty() {
                self.item_hooked.insert(family);
            }
            self.own_sets.extend(s.own.into_iter().map(|r| (unit, r)));
        }
    }

    /// A hook of the family may do something with the attribute asked about
    /// that is not followed.
    fn is_hooked(&self, family: u32) -> bool {
        self.set.as_ref().is_some_and(|(hooks, of)| {
            !hooks.covers(family)
                && (self.hooked.contains(&family)
                    || *of != family && self.item_hooked.contains(&family))
        })
    }

    /// The hooks the call graph has for the attribute set at `at`.
    fn hooks_at(&self, r: &Reader<'m>, at: TextRange) -> Hooked {
        let called = r.implicit.get(&at).into_iter().flatten();
        let units = called.map(|(u, _)| &self.units[*u as usize]);
        let hooks = units.filter(|u| u.def.is_some_and(|d| d.name.id.as_str() == "__setattr__"));
        Hooked::By(hooks.map(|u| u.family).collect())
    }

    /// The annotations of attributes and module-level names.
    fn find_kinds(&mut self) {
        /// `x: int` in the body of `class` or at the top of a module, and
        /// `self.x: int = 0` in its methods; `None`: something else is bound
        /// there.
        struct Found<'m> {
            attrs: Vec<(String, &'m str, Option<&'m Expr>)>,
            names: Vec<(String, Option<&'m Expr>)>,
        }
        fn body<'m>(
            found: &mut Found<'m>,
            at: &str,
            class: bool,
            own: Option<(&str, &'m str)>,
            stmts: &'m [Stmt],
        ) {
            for s in stmts {
                match s {
                    Stmt::ClassDef(c) => {
                        let class = super::privates::symbol_in(at, &c.name);
                        body(found, &class, true, None, &c.body);
                    }
                    Stmt::FunctionDef(f) => {
                        let own = class.then(|| first_param(f)).flatten();
                        let inner = super::privates::symbol_in(at, &f.name);
                        body(found, &inner, false, own.map(|o| (at, o)), &f.body);
                        if class {
                            found.attrs.push((at.to_owned(), f.name.id.as_str(), None));
                        }
                    }
                    Stmt::AnnAssign(a) => match a.target.as_ref() {
                        Expr::Name(n) if class => {
                            let name = n.id.as_str();
                            found.attrs.push((at.to_owned(), name, Some(&a.annotation)));
                        }
                        Expr::Name(n) if own.is_none() => {
                            let name = format!("{at}.{}", n.id);
                            found.names.push((name, Some(&a.annotation)));
                        }
                        Expr::Attribute(t) => {
                            if let (Some((class, own)), Expr::Name(n)) = (own, t.value.as_ref())
                                && n.id.as_str() == own
                            {
                                let name = t.attr.as_str();
                                found
                                    .attrs
                                    .push((class.to_owned(), name, Some(&a.annotation)));
                            }
                        }
                        _ => {}
                    },
                    Stmt::If(i) => {
                        body(found, at, class, own, &i.body);
                        for c in &i.elif_else_clauses {
                            body(found, at, class, own, &c.body);
                        }
                    }
                    Stmt::Try(t) => {
                        for b in [&t.body, &t.orelse, &t.finalbody] {
                            body(found, at, class, own, b);
                        }
                        for ExceptHandler::ExceptHandler(h) in &t.handlers {
                            body(found, at, class, own, &h.body);
                        }
                    }
                    Stmt::With(w) => body(found, at, class, own, &w.body),
                    Stmt::For(f) => body(found, at, class, own, &f.body),
                    Stmt::While(w) => body(found, at, class, own, &w.body),
                    _ => {}
                }
            }
        }
        for (module, m) in self.modules {
            let mut found = Found {
                attrs: Vec::new(),
                names: Vec::new(),
            };
            body(&mut found, module, false, None, &m.ast.body);
            let kind = |e: Option<&Expr>| e.map_or(Kind::Any, |e| Kind::of(self.enums, module, e));
            for (class, name, e) in found.attrs {
                let Some(f) = self.families.get(&class) else {
                    continue;
                };
                let k = kind(e);
                let known = self.attr_kinds.entry((*f, name)).or_insert(Kind::Plain);
                *known = std::mem::replace(known, Kind::Any).or(k);
            }
            for (name, e) in found.names {
                let k = kind(e);
                let known = self.name_kinds.entry(name).or_insert(Kind::Plain);
                *known = std::mem::replace(known, Kind::Any).or(k);
            }
        }
    }

    /// What the annotation of a place says of what it holds.
    fn kind(&mut self, at: u32) -> Rc<Kind> {
        if let Some(k) = &self.kinds[at as usize] {
            return k.clone();
        }
        // A local name: known once the function is read.
        if matches!(self.place_list[at as usize], Place::Name(..)) && !self.is_parameter(at) {
            return self.any_kind.clone();
        }
        let of = |a: &Self, u: u32, e: Option<&Expr>| {
            e.map_or(Kind::Any, |e| {
                Kind::of(a.enums, a.units[u as usize].module, e)
            })
        };
        let kind = match &self.place_list[at as usize] {
            Place::Name(u, 0, n) => {
                let Some(def) = self.units[*u as usize].def else {
                    return Rc::new(Kind::Any);
                };
                let ps = &def.parameters;
                let named = |p: &&ruff_python_ast::Parameter| p.name.id.as_str() == n;
                if let Some(p) = ps.iter_non_variadic_params().find(|p| named(&&p.parameter)) {
                    of(self, *u, p.parameter.annotation.as_deref())
                } else if let Some(p) = ps
                    .vararg
                    .as_deref()
                    .filter(named)
                    .or(ps.kwarg.as_deref().filter(named))
                {
                    of(self, *u, p.annotation.as_deref()).held()
                } else {
                    return self.any_kind.clone();
                }
            }
            Place::Return(u) => {
                let returns = self.units[*u as usize]
                    .def
                    .and_then(|d| d.returns.as_deref());
                of(self, *u, returns)
            }
            Place::Attr(f, n) if *f != 0 => self
                .attr_kinds
                .get(&(*f, n.as_str()))
                .cloned()
                .unwrap_or(Kind::Any),
            Place::Global(s) => self.name_kinds.get(s).cloned().unwrap_or(Kind::Any),
            _ => Kind::Any,
        };
        let kind = Rc::new(kind);
        self.kinds[at as usize] = Some(kind.clone());
        kind
    }

    /// Which units mention which attributes and names.
    fn find_mentions(&mut self) {
        let by_body: HashMap<(&str, TextRange), u32> = self
            .units
            .iter()
            .enumerate()
            .filter_map(|(i, u)| {
                Some(((u.module, body_range(&u.def?.body, u.def?.range)), i as u32))
            })
            .collect();
        struct Scan<'m, 's> {
            module: &'m str,
            by_body: &'s HashMap<(&'m str, TextRange), u32>,
            at: Vec<u32>,
            class: bool,
            attrs: Vec<(&'m str, u32)>,
            names: Vec<(&'m str, u32)>,
            /// `m.a` on a name, by the name, for names of modules.
            dotted: Vec<(&'m Expr, u32)>,
            stored: HashSet<&'m str>,
            /// The same with the name it is set on and the unit.
            stored_on: Vec<(&'m str, u32, &'m str)>,
            /// The same with the class whose body sets it; none: any.
            stored_in: Vec<(&'m str, Option<String>)>,
            /// Classes with attributes calls in their bodies give, and the
            /// unit of the body.
            computed: Vec<(String, u32)>,
            /// Properties and the symbols of the functions that set them.
            setters: Vec<(&'m str, String)>,
            /// The same of the functions that give what it holds.
            made_of: Vec<(&'m str, String)>,
            /// The class or module the statement is in; none: a function.
            around: Option<String>,
            kept_names: Vec<(&'m str, &'m Expr)>,
            /// Classes with their bases.
            based: Vec<(String, &'m ruff_python_ast::Arguments)>,
            dict_names: HashSet<&'m str>,
            /// The units that do it, with the object if it is a name.
            set_any: Vec<(u32, Option<&'m str>)>,
            private_names: bool,
            dicts: flow::DictUses,
            code: (&'m ParsedModule, &'m BTreeMap<String, ParsedModule>),
            bound: Option<super::ModuleNames<'m>>,
            weak: bool,
            values: HashSet<&'m str>,
            parents: Vec<(u32, u32)>,
            /// Functions with defaults that are no literals, by the unit
            /// around them.
            defaulted: Vec<(u32, u32)>,
            /// The expression an attribute being visited is taken from.
            base: Option<TextRange>,
            /// Units that run computed code in their names (`exec`).
            open: Vec<u32>,
            /// Names and attributes used other than for one of their
            /// attributes: modules among them are objects.
            whole: Vec<(&'m Expr, u32)>,
            /// Units that hold a module, by its name (`*`: any; empty: the
            /// module they are in).
            modules: Vec<(&'m str, u32)>,
            getters: Vec<u32>,
            adders: Vec<u32>,
            takers: Vec<(u32, &'m str)>,
            any_readers: Vec<(u32, Option<Like>)>,
            partials: Vec<(&'m str, Given<'m>)>,
            /// Units that call a method by a function of `operator`.
            operators: Vec<(&'static str, u32)>,
        }
        impl<'m> Scan<'m, '_> {
            fn here(&self) -> u32 {
                self.at.last().copied().unwrap_or(0)
            }
            fn mention(&mut self, attr: &'m str) {
                let u = self.here();
                if self.attrs.last() != Some(&(attr, u)) {
                    self.attrs.push((attr, u));
                }
            }
            fn class_name(&mut self, t: &'m Expr) {
                match t {
                    Expr::Name(n) => {
                        self.stored.insert(n.id.as_str());
                        self.stored_in.push((n.id.as_str(), self.around.clone()));
                        self.mention(n.id.as_str());
                    }
                    Expr::Tuple(t) => t.elts.iter().for_each(|e| self.class_name(e)),
                    _ => {}
                }
            }
        }
        impl<'m> Visitor<'m> for Scan<'m, '_> {
            fn visit_stmt(&mut self, stmt: &'m Stmt) {
                match stmt {
                    Stmt::FunctionDef(f) => {
                        for d in &f.decorator_list {
                            self.visit_expr(&d.expression);
                        }
                        self.visit_parameters(&f.parameters);
                        let id = self
                            .by_body
                            .get(&(self.module, body_range(&f.body, f.range)))
                            .copied();
                        let outer = std::mem::replace(&mut self.class, false);
                        let around = self.around.take();
                        if let Some(id) = id {
                            self.parents.push((id, self.here()));
                            let mut ps = f.parameters.iter_non_variadic_params();
                            if ps.any(|p| p.default().is_some_and(|d| !d.is_literal_expr())) {
                                self.defaulted.push((self.here(), id));
                            }
                            self.at.push(id);
                        }
                        self.visit_body(&f.body);
                        if id.is_some() {
                            self.at.pop();
                        }
                        self.around = around;
                        self.class = outer;
                    }
                    Stmt::ClassDef(c) => {
                        for d in &c.decorator_list {
                            self.visit_expr(&d.expression);
                        }
                        if let Some(a) = &c.arguments {
                            self.visit_arguments(a);
                        }
                        let outer = std::mem::replace(&mut self.class, true);
                        let own =
                            (self.around.as_ref()).map(|a| super::privates::symbol_in(a, &c.name));
                        if let (Some(own), Some(a)) = (&own, &c.arguments) {
                            self.based.push((own.clone(), a));
                        }
                        let around = std::mem::replace(&mut self.around, own);
                        self.visit_body(&c.body);
                        self.around = around;
                        self.class = outer;
                    }
                    _ => {
                        if let Stmt::For(f) = stmt {
                            self.dicts.reads(&f.iter);
                        }
                        if self.class {
                            match stmt {
                                Stmt::Assign(a) => {
                                    if a.value.is_call_expr()
                                        && let Some(class) = &self.around
                                    {
                                        self.computed.push((class.clone(), self.here()));
                                        if let [Expr::Name(n)] = a.targets.as_slice() {
                                            use super::on_classes::{getter_given, setter_given};
                                            let name = n.id.as_str();
                                            if let Some(f) = setter_given(&a.value) {
                                                self.setters.push((name, format!("{class}.{f}")));
                                            }
                                            if let Some(f) = getter_given(&a.value) {
                                                self.made_of.push((name, format!("{class}.{f}")));
                                            }
                                        }
                                    }
                                    a.targets.iter().for_each(|t| self.class_name(t))
                                }
                                Stmt::AnnAssign(a) => self.class_name(&a.target),
                                _ => {}
                            }
                        }
                        walk_stmt(self, stmt);
                    }
                }
            }
            fn visit_comprehension(&mut self, c: &'m ruff_python_ast::Comprehension) {
                self.dicts.reads(&c.iter);
                walk_comprehension(self, c);
            }
            fn visit_expr(&mut self, e: &'m Expr) {
                let (own, all) = self.code;
                let module = self.module;
                let bound = &mut self.bound;
                let sets = self.dicts.expr(e, |f| {
                    let names =
                        bound.get_or_insert_with(|| super::ModuleNames::of(module, own, all));
                    names.outside(f)
                });
                let whole = |e: &Expr| {
                    e.as_call_expr()
                        .is_some_and(|c| flow::whole_object(c).is_some())
                };
                if flow::attributes_of(e).is_some() || whole(e) {
                    self.any_readers.push((self.here(), None));
                }
                if let Expr::Call(c) = e {
                    if let Some(m) = operated(&c.func) {
                        self.operators.push((m.unwrap_or("__call__"), self.here()));
                    }
                    if let Some(name) = held_method(c) {
                        self.mention(name);
                    }
                }
                for set in &sets {
                    match set.name {
                        Some(name) => {
                            self.mention(name);
                            // `setattr(x, "rate", v)` is followed by the name.
                            if !matches!(e, Expr::Call(c) if flow::set_call(c).is_some()) {
                                self.dict_names.insert(name);
                            }
                        }
                        None => {
                            let object = match set.object {
                                Expr::Name(n) => Some(n.id.as_str()),
                                _ => None,
                            };
                            self.set_any.push((self.here(), object));
                        }
                    }
                }
                match e {
                    Expr::StringLiteral(s) => {
                        self.private_names |= names_private(s.value.to_str());
                    }
                    Expr::FString(f) => {
                        let texts = f.value.elements().filter_map(|x| x.as_literal());
                        self.private_names |= texts.into_iter().any(|t| names_private(t));
                    }
                    _ => {}
                }
                match e {
                    Expr::Name(n) => {
                        let u = self.here();
                        self.names.push((n.id.as_str(), u));
                        self.values.insert(n.id.as_str());
                        if self.base != Some(n.range()) {
                            self.whole.push((e, u));
                        }
                    }
                    Expr::Attribute(a) => {
                        self.mention(a.attr.as_str());
                        if a.ctx == ExprContext::Store {
                            self.stored.insert(a.attr.as_str());
                            let base = match a.value.as_ref() {
                                Expr::Name(n) => n.id.as_str(),
                                _ => "",
                            };
                            self.stored_on.push((a.attr.as_str(), self.here(), base));
                        } else {
                            self.values.insert(a.attr.as_str());
                            let name = a.attr.as_str();
                            if flow::changer(name).or_else(|| flow::giver(name)).is_some() {
                                self.adders.push(self.here());
                            }
                        }
                        if flow_dotted(&a.value) {
                            let u = self.here();
                            self.dotted.push((e, u));
                        }
                        match (a.attr.as_str(), a.value.as_ref()) {
                            ("__dict__", v) => {
                                let u = self.here();
                                self.whole.push((v, u));
                            }
                            // `sys.modules[...]`.
                            ("modules", Expr::Name(n)) if n.id.as_str() == "sys" => {
                                let u = self.here();
                                self.modules.push(("*", u));
                                self.modules.push(("", u));
                            }
                            (_, v) => {
                                if self.base != Some(a.range()) && flow_dotted(&a.value) {
                                    let u = self.here();
                                    self.whole.push((e, u));
                                }
                                self.base = Some(v.range());
                            }
                        }
                    }
                    Expr::Call(c) => {
                        match c.func.as_ref() {
                            Expr::Attribute(a) => {
                                self.mention(a.attr.as_str());
                                if flow_dotted(&a.value) {
                                    let u = self.here();
                                    self.dotted.push((c.func.as_ref(), u));
                                }
                                let u = self.here();
                                match a.attr.as_str() {
                                    "import_module" => self
                                        .modules
                                        .push((module_named(c.arguments.args.first()), u)),
                                    "attrgetter" | "itemgetter" => self.getters.push(u),
                                    _ => {}
                                }
                                self.base = Some(a.value.range());
                                self.visit_expr(&a.value);
                            }
                            Expr::Name(n) => {
                                let u = self.here();
                                self.names.push((n.id.as_str(), u));
                                let args = &c.arguments.args;
                                match (n.id.as_str(), args.len()) {
                                    ("globals", 0) => self.modules.push(("", u)),
                                    ("eval", _) if super::own_names(c) => {
                                        self.modules.push(("", u));
                                    }
                                    ("vars", 0) => self.modules.push(("", u)),
                                    // Code run in the names of the caller.
                                    ("exec", 1) => self.open.push(u),
                                    ("import_module" | "__import__", _) => {
                                        self.modules.push((module_named(args.first()), u));
                                    }
                                    ("attrgetter" | "itemgetter", _) => self.getters.push(u),
                                    _ => {}
                                }
                            }
                            f => self.visit_expr(f),
                        }
                        match flow::get_call(c) {
                            Some((_, Expr::StringLiteral(s), _)) => {
                                self.mention(s.value.to_str());
                                if flow::changer(s.value.to_str()).is_some() {
                                    self.adders.push(self.here());
                                }
                            }
                            Some((_, name, _)) => {
                                self.takers.push((self.here(), literal_start(name)));
                                let like = names::like(&self.code.0.ast.body, name);
                                self.any_readers.push((self.here(), like));
                            }
                            None => {}
                        }
                        if let Some([_, Expr::StringLiteral(s), _]) = flow::set_call(c) {
                            self.stored.insert(s.value.to_str());
                            self.stored_in.push((s.value.to_str(), None));
                        }
                        if let Some(name) = held_method(c) {
                            self.mention(name);
                        }
                        // `partial(f, x)`.
                        let last = |e: &'m Expr| match e {
                            Expr::Name(n) => n.id.as_str(),
                            Expr::Attribute(a) => a.attr.as_str(),
                            _ => "",
                        };
                        self.weak |= matches!(last(&c.func), "ref" | "WeakMethod");
                        if let Expr::Attribute(a) = c.func.as_ref()
                            && a.attr.as_str() == "__get__"
                        {
                            self.partials.push((last(&a.value), (1, Vec::new())));
                        }
                        if makes_partial(last(&c.func))
                            && let [f, given @ ..] = &*c.arguments.args
                        {
                            let named = c.arguments.keywords.iter();
                            let named = named.map(|k| k.arg.as_ref().map(|n| n.id.as_str()));
                            let given = (given.len(), named.collect::<Vec<_>>());
                            self.partials.push((last(f), given));
                            self.adders.push(self.here());
                        }
                        // `Config(rate=v)` may set the attribute `rate`.
                        let class = last(&c.func).starts_with(char::is_uppercase);
                        for k in &c.arguments.keywords {
                            if let Some(n) = &k.arg {
                                self.mention(n.id.as_str());
                                if class {
                                    self.kept_names.push((n.id.as_str(), &c.func));
                                }
                            }
                        }
                        self.visit_arguments(&c.arguments);
                    }
                    _ => walk_expr(self, e),
                }
                if let Expr::Attribute(a) = e {
                    self.visit_expr(&a.value);
                }
            }
        }
        let modules = self.modules;
        let mut parents = Vec::new();
        let mut kept = Vec::new();
        for (name, m) in modules {
            let mut scan = Scan {
                module: name.as_str(),
                by_body: &by_body,
                at: vec![self.module_unit[name.as_str()]],
                class: false,
                attrs: Vec::new(),
                names: Vec::new(),
                dotted: Vec::new(),
                stored: HashSet::default(),
                stored_on: Vec::new(),
                stored_in: Vec::new(),
                computed: Vec::new(),
                setters: Vec::new(),
                made_of: Vec::new(),
                around: Some(name.clone()),
                values: HashSet::default(),
                parents: Vec::new(),
                defaulted: Vec::new(),
                open: Vec::new(),
                whole: Vec::new(),
                modules: Vec::new(),
                getters: Vec::new(),
                adders: Vec::new(),
                takers: Vec::new(),
                any_readers: Vec::new(),
                partials: Vec::new(),
                operators: Vec::new(),
                kept_names: Vec::new(),
                based: Vec::new(),
                dict_names: HashSet::default(),
                set_any: Vec::new(),
                private_names: false,
                dicts: flow::DictUses::default(),
                code: (m, modules),
                bound: None,
                weak: false,
                base: None,
            };
            scan.visit_body(&m.ast.body);
            let Scan {
                attrs,
                names,
                dotted,
                stored,
                stored_on,
                stored_in,
                computed,
                setters,
                made_of,
                values,
                parents: found,
                defaulted,
                open,
                whole,
                modules: held,
                getters,
                adders,
                takers,
                any_readers,
                partials,
                operators,
                kept_names,
                based,
                dict_names,
                set_any,
                private_names,
                weak,
                ..
            } = scan;
            parents.extend(found);
            // Parents first: whether a name is one of a function around it.
            for (u, p) in parents.drain(..) {
                if self.units[p as usize].def.is_some() {
                    self.units[u as usize].parent = Some(p);
                    self.units[p as usize].nested.push(u);
                }
            }
            // What tests and examples do is not followed.
            if self.units[self.module_unit[name.as_str()] as usize].outside_scope {
                continue;
            }
            for (class, a) in based {
                if self.has_outside_base(name, a) {
                    self.from_outside.insert(class);
                }
            }
            kept.extend(kept_names.into_iter().map(|(n, class)| (name, n, class)));
            self.dict_names.extend(dict_names);
            for (m, u) in operators {
                self.unresolved.entry(m.to_owned()).or_default().push(u);
            }
            for (unit, object) in set_any {
                let u = &self.units[unit as usize];
                let own = u.bound && object.is_some() && u.def.and_then(first_param) == object;
                self.set_any.insert(if own { u.family } else { 0 });
            }
            self.private_names |= private_names;
            self.weak |= weak;
            let some = |g: &Given| g.0 > 0 || !g.1.is_empty();
            for (name, given) in partials.into_iter().filter(|p| some(&p.1)) {
                self.partials.entry(name).or_default().insert(given);
                self.given_by.borrow_mut().clear();
            }
            self.stored.extend(stored);
            for (attr, unit, base) in stored_on {
                let u = &self.units[unit as usize];
                let own = u.bound && u.def.and_then(first_param) == Some(base);
                self.stored_by
                    .insert((if own { u.family } else { 0 }, attr));
            }
            for (name, f) in setters {
                if let Some(u) = self.unit_of.get(&f) {
                    self.setters.entry(name).or_default().push(*u);
                    self.sets.entry(*u).or_default().push(name);
                }
            }
            for (name, f) in made_of {
                if let Some(u) = self.unit_of.get(&f) {
                    self.properties.entry(name).or_default().push(*u);
                    self.gives.entry(*u).or_default().push(name);
                }
            }
            for (class, unit) in computed {
                let Some(f) = self.families.get(&class) else {
                    continue;
                };
                let units = self.computed_in.entry(*f).or_default();
                if units.last() != Some(&unit) {
                    units.push(unit);
                }
            }
            for (attr, class) in stored_in {
                let family = class.and_then(|c| self.families.get(&c).copied());
                self.stored_by.insert((family.unwrap_or(0), attr));
            }
            self.values.extend(values);
            for (outer, u) in defaulted {
                self.defaulted.entry(outer).or_default().push(u);
            }
            for u in open {
                self.open_modules.insert(name.clone());
                self.open_units.insert(u);
            }
            for (m, u) in held {
                let m = if m.is_empty() { name.as_str() } else { m };
                self.held_modules.entry(m.to_owned()).or_default().push(u);
            }
            self.getter_units.extend(getters);
            self.adds |= !adders.is_empty();
            self.adder_units.extend(adders);
            self.takers.extend(takers);
            self.any_readers.extend(any_readers);
            let mut known: HashMap<(String, u32), Option<String>> = HashMap::default();
            for (e, u) in whole {
                let Some(text) = dotted_text(e) else { continue };
                if let Some(m) =
                    known
                        .entry((text, u))
                        .or_insert_with(|| match self.dotted_ref(u, e) {
                            Some(Ref::Module(m)) => Some(m),
                            _ => None,
                        })
                {
                    self.held_modules.entry(m.clone()).or_default().push(u);
                }
            }
            for (attr, u) in attrs {
                let v = self.attr_units.entry(attr).or_default();
                if v.last() != Some(&u) {
                    v.push(u);
                }
            }
            let mut seen: HashSet<(&str, u32)> = HashSet::default();
            for (n, u) in names {
                if seen.insert((n, u))
                    && let Some(Ref::Name(s)) = self.name_ref(u, n)
                {
                    self.name_units.entry(s).or_default().push(u);
                }
            }
            let mut seen: HashSet<(String, u32)> = HashSet::default();
            for (e, u) in dotted {
                if let Some(Ref::Name(s)) = self.dotted_ref(u, e)
                    && seen.insert((s.clone(), u))
                {
                    self.name_units.entry(s).or_default().push(u);
                }
            }
        }
        for (module, name, class) in kept {
            if !self.kept_names.contains(name) && !self.keeps_as_written(module, class) {
                self.kept_names.insert(name);
            }
        }
        if let Some(us) = self.name_units.get("os.getenv").cloned() {
            let v = self.name_units.entry("os.environ".to_owned());
            v.or_default().extend(us);
        }
        // Read by the import of a name bound in several ways.
        for (own, targets) in &self.several {
            let m = own.rsplit_once('.').map_or("", |(m, _)| m);
            for t in targets {
                if let Some(u) = self.module_unit.get(m) {
                    self.name_units.entry(t.clone()).or_default().push(*u);
                }
            }
        }
        for v in self
            .attr_units
            .values_mut()
            .chain(self.name_units.values_mut())
            .chain(self.held_modules.values_mut())
        {
            v.sort_unstable();
            v.dedup();
        }
    }

    fn find_calls(&mut self) {
        let graph = self.graph;
        let symbol_of: HashMap<&str, (&str, NodeKind)> = graph
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), (n.symbol.as_str(), n.kind)))
            .collect();
        let unit_at = |a: &Self, caller: &str, path: Option<&str>| -> Option<u32> {
            let (symbol, _) = symbol_of.get(caller)?;
            // The body of a class runs in the function around it.
            let around = std::iter::successors(Some(*symbol), |s| Some(s.rsplit_once('.')?.0));
            around
                .filter_map(|s| a.unit_of.get(s))
                .next()
                .copied()
                .or_else(|| a.module_unit.get(a.module_at.get(path?).copied()?).copied())
        };
        for (i, e) in graph.edges.iter().enumerate() {
            let (EdgeKind::Calls, Some(cs)) = (e.kind, &e.callsite) else {
                continue;
            };
            let path = cs.source.as_ref().map(|s| s.path.as_str());
            let Some(from) = unit_at(self, &e.from, path) else {
                continue;
            };
            self.calls.entry(from).or_default().push(i);
            let Some((to, kind)) = symbol_of.get(e.to.as_str()) else {
                continue;
            };
            if calls_an_object(*kind, to)
                && let Some(s) = &cs.source
            {
                self.open_calls.insert((
                    from,
                    [s.start_line, s.start_column, s.end_line, s.end_column],
                ));
            }
            if let Some(u) = self.unit_of.get(*to) {
                self.callers.entry(*u).or_default().push(from);
                if cs.construct.starts_with(IMPLICIT) {
                    self.implicit.entry(from).or_default().push((i, *u, *to));
                }
                let unit = &self.units[*u as usize];
                if unit.family != 0
                    && unit
                        .def
                        .is_some_and(|d| matches!(d.name.id.as_str(), "__init__" | "__new__"))
                {
                    self.makers.entry(unit.family).or_default().push(from);
                }
            } else if *kind == NodeKind::Class
                && let Some(f) = self.families.get(*to)
            {
                self.makers.entry(*f).or_default().push(from);
            }
        }
        for u in &graph.unresolved_calls {
            let path = u.callsite.source.as_ref().map(|s| s.path.as_str());
            if let Some(from) = unit_at(self, &u.caller, path) {
                if let Some(name) = &u.name {
                    self.unresolved
                        .entry(name.to_string())
                        .or_default()
                        .push(from);
                }
                if let Some(s) = &u.callsite.source {
                    self.open_calls.insert((
                        from,
                        [s.start_line, s.start_column, s.end_line, s.end_column],
                    ));
                }
            }
        }
        // Classes named where the call graph has no call (a constructor it
        // does not resolve).
        let named: Vec<(u32, Vec<u32>)> = self
            .families
            .iter()
            .filter_map(|(c, f)| Some((*f, self.name_units.get(c)?.clone())))
            .collect();
        for (f, units) in named {
            self.makers.entry(f).or_default().extend(units);
        }
        for v in self
            .callers
            .values_mut()
            .chain(self.makers.values_mut())
            .chain(self.unresolved.values_mut())
        {
            v.sort_unstable();
            v.dedup();
        }
    }

    // ---- names ----

    /// What the module-level name `name` read in a module stands for.
    fn module_ref(&mut self, module: &str, name: &str) -> Ref {
        let key = (module.to_owned(), name.to_owned());
        if let Some(r) = self.refs.get(&key) {
            return r.clone();
        }
        let target = match self.bindings.bindings.get(&key) {
            Some(bs) => match bs.as_slice() {
                [super::Binding::Import(t)] => Some(t.clone()),
                _ => None,
            },
            None => None,
        };
        let r = match target {
            Some(t) => self.import_ref(&t),
            None => match self.bindings.resolve(module, name, self.modules, 0) {
                NameTarget::Symbol(s) => Ref::Name(s),
                NameTarget::Other => Ref::Builtin,
                NameTarget::Unknown => self.any_of(module, name),
            },
        };
        self.refs.insert(key, r.clone());
        r
    }

    /// A module-level name bound in more than one way: a place of its own
    /// the imports put their objects into, or the outside name when no
    /// object of the analyzed code may be there (`try: import ujson as
    /// json`, `except ImportError: np = None`).
    fn any_of(&mut self, module: &str, name: &str) -> Ref {
        let key = (module.to_owned(), name.to_owned());
        let own = format!("{module}.{name}");
        let Some(found) = self.bindings.bindings.get(&key) else {
            return Ref::Unknown;
        };
        let imported = found.iter().filter_map(|b| match b {
            super::Binding::Import(t) => Some(t),
            super::Binding::Def(_) => None,
        });
        let mut modules = imported.clone().filter(|t| self.modules.contains_key(*t));
        if let Some(module) = modules.next() {
            // `except ImportError: fast = None`, `import tomllib` instead of
            // the copy of it: the other objects have none of its names.
            let other = |b: &super::Binding| match b {
                super::Binding::Import(t) => t != module && !self.outside(t),
                super::Binding::Def(made) => *made != super::Made::Literal,
            };
            return match modules.next().is_none() && !found.iter().any(other) {
                true => Ref::Module(module.clone()),
                false => Ref::Unknown,
            };
        }
        let imports = imported.count();
        let Some(targets) = self.several.get(&own) else {
            return Ref::Unknown;
        };
        let defined = self.families.contains_key(&own) || self.unit_of.contains_key(&own);
        if !defined && imports > 0 && targets.iter().all(|t| self.outside(t)) {
            return Ref::Name(targets[0].clone());
        }
        Ref::Name(own)
    }

    /// The functions a name of a module stands for.
    fn units_of(&self, symbol: &str) -> Vec<u32> {
        self.several
            .get(symbol)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .chain([symbol])
            .filter_map(|s| self.unit_of.get(s).copied())
            .collect()
    }

    /// What an imported dotted name stands for.
    fn import_ref(&mut self, target: &str) -> Ref {
        if self.modules.contains_key(target) {
            return Ref::Module(target.to_owned());
        }
        match self.bindings.follow(target, self.modules, 0) {
            NameTarget::Symbol(s) if self.modules.contains_key(&s) => Ref::Module(s),
            NameTarget::Symbol(s) => Ref::Name(s),
            NameTarget::Other => match target.rsplit_once('.') {
                // Re-exported module.
                Some((m, n)) if self.modules.contains_key(m) => {
                    match self.bindings.bindings.get(&(m.to_owned(), n.to_owned())) {
                        Some(bs) => match bs.as_slice() {
                            [super::Binding::Import(t)] if self.modules.contains_key(t) => {
                                Ref::Module(t.clone())
                            }
                            _ => Ref::Unknown,
                        },
                        // Not there: a module made when the code is built
                        // (`from pkg import schema_pb2`).
                        None => Ref::Name(target.to_owned()),
                    }
                }
                _ => Ref::Unknown,
            },
            NameTarget::Unknown => match target.rsplit_once('.') {
                Some((m, n)) if self.modules.contains_key(m) => self.any_of(m, n),
                _ => Ref::Unknown,
            },
        }
    }

    /// What `name` read in a unit stands for, when it is not a local name
    /// of the unit or of a function around it.
    fn name_ref(&mut self, unit: u32, name: &str) -> Option<Ref> {
        let mut at = Some(unit);
        while let Some(u) = at {
            let x = &self.units[u as usize];
            if let Some(t) = x.imports.get(name) {
                let t = t.clone();
                return Some(self.import_ref(&t));
            }
            if x.locals.contains(name) {
                return None;
            }
            at = x.parent;
        }
        let module = self.units[unit as usize].module;
        Some(self.module_ref(module, name))
    }

    /// What a dotted name read in a unit stands for: a name of a module
    /// (`config.CACHE`, `os.environ`); `None` for an attribute of an object.
    fn dotted_ref(&mut self, unit: u32, e: &Expr) -> Option<Ref> {
        match e {
            Expr::Name(n) => self.name_ref(unit, n.id.as_str()),
            Expr::Attribute(a) => {
                let attr = a.attr.as_str();
                let own = super::privates::written(&a.attr);
                match self.dotted_ref(unit, &a.value)? {
                    Ref::Module(m) => {
                        let full = format!("{m}.{attr}");
                        if self
                            .bindings
                            .bindings
                            .contains_key(&(m.clone(), attr.to_owned()))
                            || !self.modules.contains_key(&full)
                        {
                            Some(self.module_ref(&m, attr))
                        } else {
                            Some(Ref::Module(full))
                        }
                    }
                    // A class in a class.
                    Ref::Name(s) if self.families.contains_key(&format!("{s}.{own}")) => {
                        Some(Ref::Name(format!("{s}.{own}")))
                    }
                    // A module outside the analyzed code.
                    Ref::Name(s) if self.outside(&s) && self.module_like(&s, attr) => {
                        let full = format!("{s}.{attr}");
                        Some(if self.modules.contains_key(&full) {
                            Ref::Module(full)
                        } else {
                            Ref::Name(full)
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A dotted name of code outside the analyzed code.
    fn outside(&self, symbol: &str) -> bool {
        match symbol.rsplit_once('.') {
            Some((m, _)) => {
                !self.modules.contains_key(m)
                    && !self.modules.contains_key(symbol)
                    && !self.families.contains_key(symbol)
            }
            None => !self.modules.contains_key(symbol),
        }
    }

    /// An outside name that is a module by its look: `os`, `torch.nn`; not
    /// `flask.g` when `attr` is one the analyzed code stores.
    fn module_like(&self, symbol: &str, attr: &str) -> bool {
        match symbol.rsplit_once('.') {
            None => true,
            Some((_, last)) => {
                let last = last.trim_start_matches('_');
                last.chars().next().is_some_and(char::is_lowercase) && !self.stored.contains(attr)
            }
        }
    }

    /// The place a name read or bound in the unit is, when it is a local
    /// name of it or of a function around it.
    fn local(&mut self, r: &Reader<'m>, name: &str) -> Option<u32> {
        for f in r.frames.iter().rev() {
            if let Some(p) = f.get(name) {
                return Some(*p);
            }
        }
        let mut at = Some(r.unit);
        while let Some(u) = at {
            let x = &self.units[u as usize];
            if x.locals.contains(name) {
                if x.imports.contains_key(name) {
                    return None;
                }
                return Some(self.place(Place::Name(u, 0, name.to_owned())));
            }
            at = x.parent;
        }
        None
    }

    fn class_family(&self, module: &str, e: &Expr) -> u32 {
        let Some(text) = flow::annotated_class(e) else {
            return 0;
        };
        super::instance_class(self.enums, module, &text)
            .and_then(|c| self.families.get(c))
            .copied()
            .unwrap_or(0)
    }

    /// Whether what a call gives a class by keywords is found in the
    /// analyzed code: all its constructors are there, or it has fields.
    fn keeps_as_written(&self, module: &str, class: &Expr) -> bool {
        let known = flow::annotated_class(class)
            .and_then(|text| super::instance_class(self.enums, module, &text));
        let known = known.and_then(|c| self.enums.records.get_key_value(c));
        known.is_some_and(|(c, r)| {
            let mut all = r.bases.iter().chain([c]);
            !all.any(|c| self.from_outside.contains(c))
        })
    }

    /// Whether a class has a base of other code whose constructor may keep
    /// what it is given.
    fn has_outside_base(&self, module: &str, a: &ruff_python_ast::Arguments) -> bool {
        const PLAIN: [&str; 4] = ["object", "ABC", "Generic", "Protocol"];
        let outside = |b: &Expr| {
            let b = match b {
                Expr::Subscript(s) => s.value.as_ref(),
                b => b,
            };
            let name = match b {
                Expr::Name(n) => n.id.as_str(),
                Expr::Attribute(a) => a.attr.as_str(),
                _ => return true,
            };
            !PLAIN.contains(&name) && self.class_family(module, b) == 0
        };
        a.args.iter().any(outside)
            || a.keywords.iter().any(|k| {
                let abc = matches!(&k.value, Expr::Name(n) if n.id.as_str() == "ABCMeta")
                    || matches!(&k.value, Expr::Attribute(a) if a.attr.as_str() == "ABCMeta");
                k.arg.as_ref().is_none_or(|n| n.id.as_str() == "metaclass") && !abc
            })
    }

    // ---- what a unit does with places ----

    fn add_move(&mut self, m: Move) {
        if m.from == m.to && m.from_path == m.to_path {
            return;
        }
        let Some(i) = self.moves.add(&m) else {
            return;
        };
        self.from.add(m.from, i, &m.from_path);
        self.to.add(m.to, i, &m.to_path);
        for (k, at) in [m.from, m.to].into_iter().enumerate() {
            match self.place_list[at as usize] {
                Place::Attr(..) => {
                    for &at in self.same(at).iter() {
                        self.moved[k][at as usize] = i + 1;
                    }
                }
                _ => self.moved[k][at as usize] = i + 1,
            }
        }
    }

    /// The same for what no single function does.
    fn hold(&mut self, sources: &[Source], to: u32, at: &Path, into: bool) {
        let around = std::mem::take(&mut self.flows);
        self.assign(sources, to, at, into);
        self.flows = around;
    }

    fn assign(&mut self, sources: &[Source], to: u32, at: &Path, into: bool) {
        for s in sources {
            let to_path = at.then(&s.to);
            self.add_move(Move {
                from: s.at,
                from_path: s.from,
                to,
                to_path,
                into,
                flows: self.flows,
            });
        }
    }

    /// Gives a parameter an argument. What comes from no place (`3`) is a
    /// value the analyzed code gives too.
    fn give(&mut self, sources: &[Source], to: u32) {
        if sources.is_empty() {
            self.given_values.insert(to);
        }
        self.assign(sources, to, &HERE, false);
    }

    /// A parameter no analyzed code gives anything.
    fn is_bare(&self, at: u32) -> bool {
        self.is_parameter(at)
            && !self.selves.contains_key(&at)
            && self.to.get(at).is_none()
            && !self.given_values.contains(&at)
    }

    /// Reads a unit once: its moves and reads.
    fn read_unit(&mut self, unit: u32) {
        if !self.read_units.insert(unit) {
            return;
        }
        let u = &self.units[unit as usize];
        if u.code.getattr_known
            && u.parent.is_none()
            && u.family == 0
            && u.def.is_some_and(|d| d.name.id.as_str() == "__getattr__")
        {
            // What it gives is bound in the module (see `lazy`).
            return;
        }
        self.found.clear();
        self.value_results.clear();
        self.call_gives.clear();
        let graph = self.graph;
        let mut calls: HashMap<[u64; 4], Vec<&'m str>> = HashMap::default();
        for i in self.calls.get(&unit).into_iter().flatten() {
            let e = &graph.edges[*i];
            if let Some(s) = e.callsite.as_ref().and_then(|c| c.source.as_ref())
                && !e
                    .callsite
                    .as_ref()
                    .is_some_and(|c| c.construct == "decorator")
            {
                calls
                    .entry([s.start_line, s.start_column, s.end_line, s.end_column])
                    .or_default()
                    .push(e.to.as_str());
            }
        }
        let mut r = Reader {
            unit,
            class: None,
            frames: Vec::new(),
            calls: Rc::new(calls),
            implicit: Rc::new(self.implicit_calls(unit)),
            gives: None,
        };
        let u = &self.units[unit as usize];
        let (def, code, module) = (u.def, u.code, u.module);
        let around = std::mem::replace(&mut self.flows, def.is_some());
        match def {
            Some(def) => {
                let (family, bound) = (u.family, u.bound);
                if bound && let Some(first) = first_param(def) {
                    let p = self.place(Place::Name(unit, 0, first.to_owned()));
                    self.selves.insert(p, family);
                    self.instances.insert(p, family);
                }
                if let Some(e) = def.returns.as_deref() {
                    let f = self.class_family(module, e);
                    if f != 0 {
                        let at = self.place(Place::Return(unit));
                        self.instances.entry(at).or_insert(f);
                    }
                }
                let ps = &def.parameters;
                for p in ps.posonlyargs.iter().chain(&ps.args).chain(&ps.kwonlyargs) {
                    let name = p.parameter.name.id.as_str();
                    let at = self.place(Place::Name(unit, 0, name.to_owned()));
                    if let Some(a) = p.parameter.annotation.as_deref() {
                        let f = self.class_family(module, a);
                        if f != 0 {
                            self.instances.entry(at).or_insert(f);
                        }
                    }
                }
                self.read_defaults(unit);
                self.block(&mut r, &def.body);
            }
            None => self.block(&mut r, &code.ast.body),
        }
        if !r.implicit.is_empty() {
            let body = def.map_or(&code.ast.body, |d| &d.body);
            self.bind_implicit(&mut r, body);
        }
        for f in self.defaulted.get(&unit).cloned().unwrap_or_default() {
            self.read_defaults(f);
        }
        self.flows = around;
    }

    /// The implicit calls of the unit (`a + b`, `rate.value`).
    fn implicit_calls(&self, unit: u32) -> ImplicitCalls<'m> {
        let graph = self.graph;
        let code = self.units[unit as usize].code;
        let mut out = ImplicitCalls::default();
        for (i, to, symbol) in self.implicit.get(&unit).into_iter().flatten() {
            let Some(c) = &graph.edges[*i].callsite else {
                continue;
            };
            if let Some(does) = Implicit::of(&c.construct, symbol)
                && let Some(at) = c.source.as_ref().and_then(|s| code.range(s))
            {
                out.entry(at).or_default().push((*to, does));
            }
        }
        out
    }

    /// Gives the parts of the sources of the implicit calls to the methods
    /// they call.
    fn bind_implicit(&mut self, r: &mut Reader<'m>, body: &'m [Stmt]) {
        let calls = r.implicit.clone();
        let sites = calls.keys().copied().collect();
        for (at, part, e) in implicit::parts_in(body, &sites) {
            for (unit, does) in &calls[&at] {
                let Some(def) = self.units[*unit as usize].def else {
                    continue;
                };
                let ps = def
                    .parameters
                    .posonlyargs
                    .iter()
                    .chain(&def.parameters.args);
                let names: Vec<&str> = ps.map(|p| p.parameter.name.id.as_str()).collect();
                for p in does.takes(part, names.len()) {
                    let from = self.found_at(r, e);
                    let to = self.place(Place::Name(*unit, 0, names[p].to_owned()));
                    self.assign(&from, to, &HERE, false);
                }
            }
        }
    }

    /// What the methods called without a call expression at `at` give.
    fn implicit_result(
        &mut self,
        r: &Reader<'m>,
        at: TextRange,
        path: Path,
        does: Use,
        gives: &[Gives],
    ) -> Vec<Source> {
        let calls = r.implicit.clone();
        let mut out = Vec::new();
        for (unit, call) in calls.get(&at).into_iter().flatten() {
            let what = call.gives();
            if !gives.contains(&what) {
                continue;
            }
            // Only a loop asks for the items.
            let path = match what {
                Gives::Items | Gives::Item if path.len() == 0 => continue,
                Gives::Item => path.after(1),
                _ => path,
            };
            let result = self.place(Place::Return(*unit));
            self.see(r, result, at.start().to_u32(), Some(CALL), path, does);
            out.extend(Self::at(result, path));
        }
        out
    }

    /// Reads the defaults of the parameters of a function, once.
    fn read_defaults(&mut self, unit: u32) {
        let u = &self.units[unit as usize];
        let Some(def) = u.def.filter(|_| self.read_defaults.insert(unit)) else {
            return;
        };
        // They run in the scope around the function.
        let around = self.module_unit.get(u.module).copied().unwrap_or(unit);
        let mut o = Reader {
            unit: u.parent.unwrap_or(around),
            class: None,
            frames: Vec::new(),
            calls: Rc::new(HashMap::default()),
            implicit: Rc::default(),
            gives: None,
        };
        for p in def.parameters.iter_non_variadic_params() {
            if let Some(d) = p.default.as_deref() {
                let name = p.parameter.name.id.to_string();
                let at = self.place(Place::Name(unit, 0, name));
                let s = self.sources(&mut o, d, HERE, Use::Pass);
                self.hold(&s, at, &HERE, false);
            }
        }
    }

    fn block(&mut self, r: &mut Reader<'m>, body: &'m [Stmt]) {
        for s in body {
            self.statement(r, s);
        }
    }

    fn read(&mut self, r: &mut Reader<'m>, e: &'m Expr) {
        self.sources(r, e, HERE, Use::Read);
    }

    fn statement(&mut self, r: &mut Reader<'m>, stmt: &'m Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => {
                for d in &f.decorator_list {
                    self.read(r, &d.expression);
                }
                if r.class.is_none() {
                    self.wrapped(r, f);
                }
            }
            Stmt::ClassDef(c) => {
                let class = self.class_body(r, c);
                if let Some(at) = self.local(r, c.name.id.as_str()) {
                    let family = self.families.get(&class).copied().unwrap_or(0);
                    if family != 0 {
                        self.instances.entry(at).or_insert(family);
                    }
                    let class = self.place(Place::Global(class));
                    self.assign(&Self::at(class, HERE), at, &HERE, false);
                }
            }
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                let u = &self.units[r.unit as usize];
                if u.def.is_some() || self.several.is_empty() {
                    return;
                }
                let package = u.code.path.ends_with("__init__.py");
                let module = u.module;
                for (local, target) in enums::import_aliases(module, package, stmt) {
                    let own = format!("{module}.{local}");
                    if self.several.contains_key(&own)
                        && let Ref::Name(t) = self.import_ref(&target)
                        && t != own
                    {
                        let from = self.place(Place::Global(t));
                        let to = self.place(Place::Global(own));
                        self.assign(&Self::at(from, HERE), to, &HERE, false);
                    }
                }
            }
            Stmt::Return(s) => {
                if let Some(v) = &s.value {
                    r.gives = Some(v.range());
                    let from = self.sources(r, v, HERE, Use::Pass);
                    r.gives = None;
                    if self.units[r.unit as usize].def.is_some() {
                        let to = self.place(Place::Return(r.unit));
                        self.assign(&from, to, &HERE, false);
                    }
                }
            }
            Stmt::Assign(a) => {
                // Unpacking reads the items of the object.
                let unpacks = a
                    .targets
                    .iter()
                    .any(|t| matches!(t, Expr::Tuple(_) | Expr::List(_)));
                let does = if unpacks && !matches!(a.value.as_ref(), Expr::Tuple(_)) {
                    Use::Read
                } else {
                    Use::Pass
                };
                let from = self.sources(r, &a.value, HERE, does);
                for t in &a.targets {
                    self.bind(r, t, &from);
                    self.note_container(r, t, &a.value);
                }
                self.note_class(r, &a.targets, &a.value);
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    let from = self.sources(r, v, HERE, Use::Pass);
                    self.bind(r, &a.target, &from);
                    self.note_container(r, &a.target, v);
                }
                if let Expr::Name(n) = a.target.as_ref()
                    && let Some(p) = self.local(r, n.id.as_str())
                {
                    let module = self.units[r.unit as usize].module;
                    let f = self.class_family(module, &a.annotation);
                    if f != 0 {
                        self.instances.entry(p).or_insert(f);
                    }
                    if matches!(self.place_list[p as usize], Place::Name(..)) {
                        let k = Kind::of(self.enums, module, &a.annotation);
                        let known = &mut self.kinds[p as usize];
                        let k = match known {
                            Some(other) => k.or(other.as_ref().clone()),
                            None => k,
                        };
                        *known = Some(Rc::new(k));
                    }
                }
            }
            Stmt::Delete(d) => {
                for t in &d.targets {
                    let Expr::Subscript(s) = t else {
                        self.read(r, t);
                        continue;
                    };
                    self.read(r, &s.slice);
                    self.sources(r, &s.value, HERE, Use::Look);
                    let held = self.found_at(r, &s.value);
                    self.put(r, t, &held, ANY);
                }
            }
            Stmt::AugAssign(a) => {
                let items = if a.op == Operator::BitOr {
                    self.copied(r, &a.value, HERE, Use::Read)
                } else {
                    let one = Path::one(ANY);
                    self.view(r, &a.value, one, one, HERE, Use::Read)
                };
                // Reads and extends the object of the target.
                let held = self.sources(r, &a.target, HERE, Use::Read);
                for h in held.iter().filter(|h| h.to.len() == 0) {
                    self.assign(&items, h.at, &h.from, true);
                }
                // `x.__dict__ |= values`
                if let Some(object) = flow::attributes_of(&a.target) {
                    for (at, p) in self.owner(r, object).1 {
                        self.assign(&items, at, &p, true);
                    }
                }
                if let Expr::Name(n) = a.target.as_ref()
                    && self.local(r, n.id.as_str()).is_some()
                {
                    let objects = held.iter().filter(|h| h.to.len() == 0);
                    self.targets.insert(
                        (r.unit, a.target.range()),
                        Target {
                            objects: objects.map(|h| (h.at, h.from)).collect(),
                            family: 0,
                            key: Some(ANY),
                            hooks: Hooked::default(),
                        },
                    );
                }
                // `a += b` with a method of the analyzed code.
                let at = stmt.range();
                let given = self.implicit_result(r, at, HERE, Use::Pass, &[Gives::Value]);
                self.bind(r, &a.target, &given);
            }
            Stmt::For(f) => {
                let items = self.items_of(r, &f.iter);
                self.bind(r, &f.target, &items);
                self.block(r, &f.body);
                self.block(r, &f.orelse);
            }
            Stmt::While(w) => {
                self.test(r, &w.test);
                self.block(r, &w.body);
                self.block(r, &w.orelse);
            }
            Stmt::If(i) => {
                self.test(r, &i.test);
                self.block(r, &i.body);
                for c in &i.elif_else_clauses {
                    if let Some(t) = &c.test {
                        self.test(r, t);
                    }
                    self.block(r, &c.body);
                }
            }
            Stmt::With(w) => {
                for i in &w.items {
                    let mut from = self.sources(r, &i.context_expr, HERE, Use::Pass);
                    // `with manager() as x`: what the generator yields.
                    let yielded: Vec<Source> = from
                        .iter()
                        .filter(|s| {
                            matches!(self.place_list[s.at as usize], Place::Return(u)
                                if self.units[u as usize].generator)
                        })
                        .map(|s| Source {
                            from: s.from.then(&Path::one(ANY)),
                            ..*s
                        })
                        .collect();
                    from.extend(yielded);
                    // What the `__enter__` of an analyzed class gives.
                    let entered: Vec<u32> = from
                        .iter()
                        .filter_map(|s| match self.place_list[s.at as usize] {
                            Place::Instance(f) => Some(f),
                            _ => self.instances.get(&s.at).copied(),
                        })
                        .collect();
                    for f in entered {
                        for u in self.methods_named(f, &["__enter__", "__aenter__"]) {
                            let at = self.place(Place::Return(u));
                            from.push(Source {
                                at,
                                from: HERE,
                                to: HERE,
                            });
                        }
                    }
                    if let Some(v) = &i.optional_vars {
                        let at = i.context_expr.range();
                        let gives = [Gives::Entered];
                        from.extend(self.implicit_result(r, at, HERE, Use::Pass, &gives));
                        self.bind(r, v, &from);
                    }
                }
                self.block(r, &w.body);
            }
            Stmt::Match(m) => {
                let from = self.sources(r, &m.subject, HERE, Use::Read);
                let items = self.load(&from, ANY);
                let all: Vec<Source> = from.into_iter().chain(items).collect();
                for case in &m.cases {
                    self.capture(r, &case.pattern, &all);
                    if let Some(g) = &case.guard {
                        self.read(r, g);
                    }
                    self.block(r, &case.body);
                }
            }
            Stmt::Raise(s) => {
                for e in s.exc.iter().chain(&s.cause) {
                    self.read(r, e);
                }
            }
            Stmt::Try(t) => {
                self.block(r, &t.body);
                for h in &t.handlers {
                    let ExceptHandler::ExceptHandler(h) = h;
                    self.block(r, &h.body);
                }
                self.block(r, &t.orelse);
                self.block(r, &t.finalbody);
            }
            Stmt::Assert(a) => {
                self.test(r, &a.test);
                if let Some(m) = &a.msg {
                    self.read(r, m);
                }
            }
            Stmt::Expr(e) => {
                self.read(r, &e.value);
            }
            _ => {}
        }
    }

    /// Some code may set the attribute on an object of a family of classes.
    fn may_store(&self, family: u32, attr: &str) -> bool {
        self.stored_by.contains(&(0, attr)) || self.stored_by.contains(&(family, attr))
    }

    fn methods_named(&self, family: u32, names: &[&str]) -> Vec<u32> {
        names
            .iter()
            .filter_map(|n| self.methods_by.get(&(family, *n)))
            .flatten()
            .copied()
            .collect()
    }

    /// What `super().name` may be in a function: not a method of its own
    /// class or a subclass, but one of any other class of the family (a
    /// class may have both as bases).
    fn base_methods(&self, unit: u32, name: &str) -> Vec<u32> {
        let mut at = Some(unit);
        while let Some(u) = at {
            let x = &self.units[u as usize];
            if x.family == 0 {
                at = x.parent;
                continue;
            }
            let class = |u: &Unit| {
                let of = u.symbol.rsplit_once('.');
                of.map_or(String::new(), |(c, _)| c.to_owned())
            };
            let own = class(x);
            let below = |c: &str| {
                let bases = self.enums.records.get(c).map(|r| &r.bases);
                c == own || bases.is_some_and(|b| b.contains(&own))
            };
            let mut found = self.methods_named(x.family, &[name]);
            found.retain(|m| !below(&class(&self.units[*m as usize])));
            return found;
        }
        Vec::new()
    }

    /// The methods of a family whose names start with a text, besides the
    /// special ones.
    fn methods_from(&self, family: u32, start: &str) -> Vec<u32> {
        let named = |u: &u32| {
            self.units[*u as usize].def.is_some_and(|d| {
                let name = d.name.id.as_str();
                name.starts_with(start) && !(name.starts_with("__") && name.ends_with("__"))
            })
        };
        let all = self.methods.get(&family).filter(|_| family != 0);
        all.into_iter().flatten().copied().filter(named).collect()
    }

    /// `x = Totals()`: the name holds an instance of the class.
    fn note_class(&mut self, r: &Reader<'m>, targets: &'m [Expr], value: &'m Expr) {
        if let ([Expr::Name(n)], Expr::Call(c)) = (targets, value)
            && let Some(p) = self.local(r, n.id.as_str())
            && let Some(Ref::Name(s)) = self.dotted_ref(r.unit, &c.func)
            && let Some(f) = self.families.get(&s).copied()
        {
            self.instances.entry(p).or_insert(f);
        }
    }

    /// Reads the body of a class; gives its symbol.
    fn class_body(&mut self, r: &mut Reader<'m>, c: &'m ruff_python_ast::StmtClassDef) -> String {
        for d in &c.decorator_list {
            self.read(r, &d.expression);
        }
        if let Some(a) = &c.arguments {
            for e in &a.args {
                self.read(r, e);
            }
        }
        let around = r.class.clone();
        self.enter_class(r, c);
        let flows = std::mem::take(&mut self.flows);
        self.block(r, &c.body);
        self.flows = flows;
        r.frames.pop();
        std::mem::replace(&mut r.class, around).unwrap_or_default()
    }

    /// Reads on in the body of a class: the names it binds are attributes of
    /// the class.
    fn enter_class(&mut self, r: &mut Reader<'m>, c: &'m ruff_python_ast::StmtClassDef) {
        // The class by the unit it is defined in.
        let class = match &r.class {
            Some(around) => super::privates::symbol_in(around, &c.name),
            None => {
                let base = &self.units[r.unit as usize].symbol;
                let base = base.split('#').next().unwrap_or(base);
                super::privates::symbol_in(base, &c.name)
            }
        };
        let family = self.families.get(&class).copied().unwrap_or(0);
        let mut bound = Used::default();
        bound.bound_in(&c.body);
        let mut names: HashMap<&'m str, u32> = HashMap::default();
        for t in bound.targets {
            if let Expr::Name(n) = t {
                let name = n.id.as_str();
                names.insert(name, self.place(Place::Attr(family, name.to_owned())));
            }
        }
        r.frames.push(names);
        r.class = Some(class);
    }

    fn capture(&mut self, r: &mut Reader<'m>, p: &'m Pattern, from: &[Source]) {
        let mut names: Vec<&'m str> = Vec::new();
        fn walk<'m>(p: &'m Pattern, names: &mut Vec<&'m str>) {
            match p {
                Pattern::MatchSequence(s) => s.patterns.iter().for_each(|p| walk(p, names)),
                Pattern::MatchMapping(m) => {
                    m.patterns.iter().for_each(|p| walk(p, names));
                    names.extend(m.rest.iter().map(|n| n.id.as_str()));
                }
                Pattern::MatchClass(c) => {
                    c.arguments.patterns.iter().for_each(|p| walk(p, names));
                    c.arguments
                        .keywords
                        .iter()
                        .for_each(|k| walk(&k.pattern, names));
                }
                Pattern::MatchStar(s) => names.extend(s.name.iter().map(|n| n.id.as_str())),
                Pattern::MatchAs(a) => {
                    if let Some(p) = &a.pattern {
                        walk(p, names);
                    }
                    names.extend(a.name.iter().map(|n| n.id.as_str()));
                }
                Pattern::MatchOr(o) => o.patterns.iter().for_each(|p| walk(p, names)),
                Pattern::MatchValue(_) | Pattern::MatchSingleton(_) => {}
            }
        }
        walk(p, &mut names);
        for n in names {
            if let Some(at) = self.name_place(r, n) {
                self.assign(from, at, &HERE, false);
            }
        }
    }

    /// A test for truth looks at the object, not into it.
    fn test(&mut self, r: &mut Reader<'m>, e: &'m Expr) {
        match e {
            Expr::BoolOp(b) => b.values.iter().for_each(|v| self.test(r, v)),
            Expr::UnaryOp(u) if u.op == ruff_python_ast::UnaryOp::Not => {
                self.test(r, &u.operand);
            }
            e => {
                self.sources(r, e, HERE, Use::Look);
            }
        }
    }

    /// The place a name bound here is.
    fn name_place(&mut self, r: &Reader<'m>, name: &str) -> Option<u32> {
        if let Some(p) = self.local(r, name) {
            return Some(p);
        }
        match self.name_ref(r.unit, name)? {
            Ref::Name(s) => Some(self.place(Place::Global(s))),
            _ => None,
        }
    }

    /// What is at `key` in a value.
    fn load(&self, from: &[Source], key: u32) -> Vec<Source> {
        let k = Path::one(key);
        from.iter()
            .filter_map(|s| {
                if s.to.len() == 0 {
                    return Some(Source {
                        from: s.from.then(&k),
                        ..*s
                    });
                }
                match s.to.strip(&k) {
                    Rest::Past(to) => Some(Source {
                        from: match s.to.keys()[0] {
                            SAME => s.from.same(&s.to, &k),
                            _ => s.from,
                        },
                        to,
                        ..*s
                    }),
                    Rest::Within(_) | Rest::No => None,
                }
            })
            .collect()
    }

    /// Assigns a value to a target.
    fn bind(&mut self, r: &mut Reader<'m>, target: &'m Expr, from: &[Source]) {
        match target {
            Expr::Name(n) => {
                if let Some(at) = self.name_place(r, n.id.as_str()) {
                    self.assign(from, at, &HERE, false);
                    let written = match (&self.place_list[at as usize], &r.class) {
                        (Place::Name(u, _, _), _) if *u == r.unit => None,
                        // `class A: rate = v` is `A.rate = v`.
                        (Place::Attr(family, _), Some(class)) => {
                            let family = *family;
                            let class = self.place(Place::Global(class.clone()));
                            let mut objects = vec![(class, HERE)];
                            if family != 0 {
                                // Its instances give it too.
                                objects.push((self.place(Place::Instance(family)), HERE));
                            }
                            Some(Target {
                                objects,
                                family,
                                key: Some(self.attr_key(n.id.as_str())),
                                hooks: Hooked::Past,
                            })
                        }
                        // `global X; X = v` and `nonlocal x; x = v`.
                        _ => Some(Target {
                            objects: vec![(at, HERE)],
                            family: 0,
                            key: None,
                            hooks: Hooked::default(),
                        }),
                    };
                    if let Some(written) = written {
                        self.targets.insert((r.unit, target.range()), written);
                    }
                }
            }
            Expr::Starred(s) => {
                let items: Vec<Source> = self
                    .load(from, ANY)
                    .into_iter()
                    .map(|s| Source {
                        to: Path::one(ANY).then(&s.to),
                        ..s
                    })
                    .collect();
                self.bind(r, &s.value, &items);
            }
            Expr::Tuple(_) | Expr::List(_) => {
                let elts = match target {
                    Expr::Tuple(t) => &t.elts,
                    Expr::List(l) => &l.elts,
                    _ => return,
                };
                let starred = elts.iter().any(|e| matches!(e, Expr::Starred(_)));
                // `a, b = rows` with `__iter__` of the analyzed code.
                let (at, one) = (target.range(), Path::one(ANY));
                let gives = [Gives::Items, Gives::Item];
                let through = self.implicit_result(r, at, one, Use::Pass, &gives);
                for (i, e) in elts.iter().enumerate() {
                    if let Expr::Starred(_) = e {
                        self.bind(r, e, from);
                        continue;
                    }
                    let key = if starred { ANY } else { self.index_key(i) };
                    let mut item = self.load(from, key);
                    item.extend(&through);
                    self.bind(r, e, &item);
                }
            }
            Expr::Attribute(a) => {
                let attr = a.attr.as_str();
                if let Some(Ref::Name(s)) = self.dotted_ref(r.unit, target) {
                    let at = self.place(Place::Global(s));
                    self.assign(from, at, &HERE, false);
                    self.targets.insert(
                        (r.unit, target.range()),
                        Target {
                            objects: vec![(at, HERE)],
                            family: 0,
                            key: None,
                            hooks: Hooked::default(),
                        },
                    );
                    return;
                }
                let (family, objects) = self.owner(r, &a.value);
                let key = if attr == "__dict__" {
                    // Every attribute at once.
                    let items = Self::same_items(from);
                    for (at, p) in &objects {
                        self.assign(&items, *at, p, true);
                    }
                    ANY
                } else {
                    let at = self.place(Place::Attr(family, attr.to_owned()));
                    self.assign(from, at, &HERE, false);
                    self.set_property(from, attr, family, &objects);
                    self.attr_key(attr)
                };
                let hooks = self.hooks_at(r, target.range());
                self.targets.insert(
                    (r.unit, target.range()),
                    Target {
                        objects,
                        family,
                        key: Some(key),
                        hooks,
                    },
                );
            }
            Expr::Subscript(s) => {
                self.read(r, &s.slice);
                let held = self.found_at(r, &s.value);
                let key = self.key(&s.slice);
                let slice = matches!(s.slice.as_ref(), Expr::Slice(_));
                // `self.__dict__[name] = value` in a hook: the attribute has
                // it where it is set.
                let own = self.own_sets.contains(&(r.unit, target.range()))
                    && flow::attributes_of(&s.value).is_some();
                let mut objects = Vec::new();
                for h in held.iter().filter(|h| h.to.len() == 0) {
                    objects.push((h.at, h.from));
                    if slice {
                        // `d[:] = items`
                        let items: Vec<Source> = self
                            .load(from, ANY)
                            .into_iter()
                            .map(|s| Source {
                                to: Path::one(ANY).then(&s.to),
                                ..s
                            })
                            .collect();
                        self.assign(&items, h.at, &h.from, true);
                    } else if !own {
                        let at = h.from.then(&Path::one(key));
                        self.assign(from, h.at, &at, true);
                    }
                }
                self.targets.insert(
                    (r.unit, target.range()),
                    Target {
                        objects,
                        family: 0,
                        key: Some(key),
                        hooks: Hooked::default(),
                    },
                );
            }
            _ => {}
        }
    }

    /// What an expression gives, without counting its reads.
    fn found_at(&mut self, r: &mut Reader<'m>, e: &'m Expr) -> Vec<Source> {
        let key = std::ptr::from_ref(e) as usize;
        if let Some(found) = self.found.get(&key) {
            return found.clone();
        }
        self.quiet += 1;
        let found = self.sources(r, e, HERE, Use::Pass);
        self.quiet -= 1;
        self.found.insert(key, found.clone());
        found
    }

    /// The family of the object an attribute is taken from, and where the
    /// object is.
    fn owner(&mut self, r: &mut Reader<'m>, object: &'m Expr) -> (u32, Vec<(u32, Path)>) {
        let held = self.found_at(r, object);
        let family = self.family_of(r, object, &held);
        (
            family,
            held.into_iter()
                .filter(|h| h.to.len() == 0)
                .map(|h| (h.at, h.from))
                .collect(),
        )
    }

    fn family_of(&mut self, r: &mut Reader<'m>, object: &'m Expr, held: &[Source]) -> u32 {
        match object {
            // `x.__class__` and `type(x)`: the class of `x`.
            Expr::Attribute(a) if a.attr.as_str() == "__class__" => {
                let own = self.found_at(r, &a.value);
                return self.family_of(r, &a.value, &own);
            }
            Expr::Name(_) | Expr::Attribute(_) => {
                if let Some(Ref::Name(s)) = self.dotted_ref(r.unit, object)
                    && let Some(f) = self.families.get(&s)
                {
                    return *f;
                }
            }
            Expr::Call(c) => {
                if let Expr::Name(n) = c.func.as_ref() {
                    match (n.id.as_str(), c.arguments.args.first()) {
                        ("super", _) => {
                            let mut at = Some(r.unit);
                            while let Some(u) = at {
                                if self.units[u as usize].family != 0 {
                                    return self.units[u as usize].family;
                                }
                                at = self.units[u as usize].parent;
                            }
                        }
                        ("type", Some(e)) if c.arguments.len() == 1 => {
                            let own = self.found_at(r, e);
                            return self.family_of(r, e, &own);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        let mut found = 0;
        for h in held {
            let f = match &self.place_list[h.at as usize] {
                Place::Instance(f) if h.from.len() == 0 && h.to.len() == 0 => *f,
                Place::Global(c) if h.from.len() == 0 && h.to.len() == 0 => {
                    self.families.get(c).copied().unwrap_or(0)
                }
                _ if h.from.len() == 0 && h.to.len() == 0 => {
                    self.instances.get(&h.at).copied().unwrap_or(0)
                }
                _ => 0,
            };
            if f == 0 || (found != 0 && found != f) {
                return 0;
            }
            found = f;
        }
        found
    }

    fn see(
        &mut self,
        r: &Reader<'m>,
        at: u32,
        offset: u32,
        attr: Option<u32>,
        path: Path,
        does: Use,
    ) {
        if self.quiet > 0 {
            return;
        }
        self.add_load(
            at,
            Load {
                unit: r.unit,
                offset,
                attr,
                path,
                does,
            },
        );
    }

    fn add_load(&mut self, at: u32, l: Load) {
        let of = self.loads.entry(at).or_default();
        self.loaded.push((at, of.len() as u32));
        of.push(l);
    }

    /// A call that may give what a function handed to it gives, or a
    /// container of that.
    fn see_result(
        &mut self,
        r: &Reader<'m>,
        c: &ruff_python_ast::ExprCall,
        at: u32,
        path: Path,
        does: Use,
    ) {
        let offset = c.range().start().to_u32();
        self.see(r, at, offset, Some(CALL), path, does);
        if path.len() > 0 {
            self.see(r, at, offset, Some(CALL), path.after(1), does);
        }
    }

    fn unknown() -> Vec<Source> {
        vec![Source {
            at: 0,
            from: HERE,
            to: HERE,
        }]
    }

    fn at(at: u32, path: Path) -> Vec<Source> {
        vec![Source {
            at,
            from: path,
            to: HERE,
        }]
    }

    /// `e<path>` where the items of the value of the expression are what is
    /// at the place (`map(f, rows)`).
    fn item_of(at: u32, path: Path) -> Source {
        let (from, to) = match path.len() {
            0 => (HERE, Path::one(ANY)),
            _ => (path.after(1), HERE),
        };
        Source { at, from, to }
    }

    /// `e<path>` where the value of the expression made of `base` has at
    /// `outer` what `base` has at `inner`.
    fn view(
        &mut self,
        r: &mut Reader<'m>,
        base: &'m Expr,
        inner: Path,
        outer: Path,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        match path.strip(&outer) {
            Rest::Past(rest) => self.sources(r, base, inner.then(&rest), does),
            Rest::Within(left) => self
                .sources(r, base, inner, does)
                .into_iter()
                .map(|s| Source {
                    to: left.then(&s.to),
                    ..s
                })
                .collect(),
            Rest::No => {
                self.read(r, base);
                Vec::new()
            }
        }
    }

    /// `dict(e)`, `{**e}`: what the copy has at `path`. Each item has the
    /// key it has in `e`.
    fn copied(&mut self, r: &mut Reader<'m>, e: &'m Expr, path: Path, does: Use) -> Vec<Source> {
        let one = Path::one(ANY);
        self.view(r, e, one, one, path, does);
        let held = self.found_at(r, e);
        let items = Self::same_items(&held);
        path.keys().iter().fold(items, |x, k| self.load(&x, *k))
    }

    /// The items of an object, each at its key.
    fn same_items(held: &[Source]) -> Vec<Source> {
        let same = Path::one(SAME);
        let item = |s: &Source| match s.to.len() {
            0 => Source {
                from: s.from.then(&same),
                to: same,
                ..*s
            },
            _ => *s,
        };
        held.iter().map(item).collect()
    }

    /// The items of an iterated expression.
    fn items_of(&mut self, r: &mut Reader<'m>, e: &'m Expr) -> Vec<Source> {
        self.sources(r, e, Path::one(ANY), Use::Pass)
    }

    fn all(&mut self, r: &mut Reader<'m>, exprs: impl IntoIterator<Item = &'m Expr>) {
        for e in exprs {
            self.read(r, e);
        }
    }

    /// Where the object at `path` in the value of `e` may come from.
    fn sources(&mut self, r: &mut Reader<'m>, e: &'m Expr, path: Path, does: Use) -> Vec<Source> {
        let mut out = self.plain_sources(r, e, path, does);
        if !r.implicit.is_empty() {
            let gives = [Gives::Value, Gives::Items, Gives::Item];
            out.extend(self.implicit_result(r, e.range(), path, does, &gives));
        }
        out
    }

    /// See `sources`; without what the methods give that are called without
    /// a call expression.
    fn plain_sources(
        &mut self,
        r: &mut Reader<'m>,
        e: &'m Expr,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        match e {
            Expr::Name(n) => {
                let name = n.id.as_str();
                let offset = n.range().start().to_u32();
                if let Some(at) = self.local(r, name) {
                    self.see(r, at, offset, None, path, does);
                    return Self::at(at, path);
                }
                match self.name_ref(r.unit, name) {
                    Some(Ref::Name(s)) => {
                        let at = self.place(Place::Global(s));
                        self.see(r, at, offset, None, path, does);
                        Self::at(at, path)
                    }
                    Some(Ref::Unknown) => Self::unknown(),
                    Some(Ref::Module(m)) => self.whole_module(r, &m, offset, None, path, does),
                    _ => Vec::new(),
                }
            }
            Expr::Attribute(a) => self.attribute(r, a, path, does),
            Expr::Subscript(s) => {
                self.read(r, &s.slice);
                if matches!(s.slice.as_ref(), Expr::Slice(_)) {
                    return self.view(r, &s.value, Path::one(ANY), Path::one(ANY), path, does);
                }
                if let Some(Ref::Name(n)) = self.dotted_ref(r.unit, &s.value)
                    && n == "sys.modules"
                {
                    let own = self.units[r.unit as usize].module;
                    let m = match s.slice.as_ref() {
                        Expr::Name(n) if n.id.as_str() == "__name__" => own,
                        e => module_named(Some(e)),
                    };
                    let offset = s.range().start().to_u32();
                    let attr = Some(self.text("modules"));
                    return self.whole_module(r, m, offset, attr, path, does);
                }
                let key = self.key(&s.slice);
                self.sources(r, &s.value, Path::one(key).then(&path), does)
            }
            Expr::Call(c) => {
                let at = std::ptr::from_ref(c) as usize;
                let key = (at, path, does, self.quiet > 0, r.gives);
                if let Some(out) = self.call_gives.get(&key) {
                    return out.clone();
                }
                let out = self.call(r, e, c, path, does);
                self.call_gives.insert(key, out.clone());
                out
            }
            Expr::Await(a) => self.sources(r, &a.value, path, does),
            Expr::Named(n) => {
                let from = self.sources(r, &n.value, HERE, Use::Pass);
                self.bind(r, &n.target, &from);
                let mut out = from;
                for k in path.keys() {
                    out = self.load(&out, *k);
                }
                out
            }
            Expr::If(i) => {
                self.test(r, &i.test);
                let mut out = self.sources(r, &i.body, path, does);
                out.extend(self.sources(r, &i.orelse, path, does));
                out
            }
            Expr::BoolOp(b) => {
                let mut out = Vec::new();
                let last = b.values.len().saturating_sub(1);
                for (i, v) in b.values.iter().enumerate() {
                    // `x and x.y`: every value but the last is a test, and
                    // with `and` gives only what is false.
                    if b.op == BoolOp::And && i < last {
                        self.test(r, v);
                    } else {
                        out.extend(self.sources(r, v, path, does));
                    }
                }
                out
            }
            Expr::BinOp(b) => {
                let mut out = Vec::new();
                for (side, other) in [(&b.left, &b.right), (&b.right, &b.left)] {
                    if b.op == Operator::BitOr {
                        out.extend(self.copied(r, side, path, Use::Read));
                    } else if joins(b.op, side, other) {
                        out.extend(self.view(
                            r,
                            side,
                            Path::one(ANY),
                            Path::one(ANY),
                            path,
                            Use::Read,
                        ));
                    } else {
                        self.read(r, side);
                    }
                }
                out
            }
            Expr::UnaryOp(u) => {
                if u.op == ruff_python_ast::UnaryOp::Not {
                    self.test(r, &u.operand);
                } else {
                    self.read(r, &u.operand);
                }
                Vec::new()
            }
            Expr::Compare(c) => {
                let looks = c.ops.iter().all(|o| matches!(o, CmpOp::Is | CmpOp::IsNot));
                let does = if looks { Use::Look } else { Use::Read };
                for x in &c.operands {
                    self.sources(r, x, HERE, does);
                }
                Vec::new()
            }
            Expr::Tuple(t) => self.display(r, &t.elts, true, path, does),
            Expr::List(l) => self.display(r, &l.elts, false, path, does),
            Expr::Set(l) => self.display(r, &l.elts, false, path, does),
            Expr::Dict(d) => {
                let mut out = Vec::new();
                for i in &d.items {
                    match &i.key {
                        Some(k) => {
                            self.read(r, k);
                            let key = self.key(k);
                            out.extend(self.view(r, &i.value, HERE, Path::one(key), path, does));
                        }
                        // `**x`
                        None => out.extend(self.copied(r, &i.value, path, does)),
                    }
                }
                out
            }
            Expr::ListComp(c) => {
                self.generators(r, &c.generators);
                let out = self.view(r, &c.elt, HERE, Path::one(ANY), path, does);
                r.frames.pop();
                out
            }
            Expr::SetComp(c) => {
                self.generators(r, &c.generators);
                let out = self.view(r, &c.elt, HERE, Path::one(ANY), path, does);
                r.frames.pop();
                out
            }
            Expr::Generator(c) => {
                self.generators(r, &c.generators);
                let out = self.view(r, &c.elt, HERE, Path::one(ANY), path, does);
                r.frames.pop();
                out
            }
            Expr::DictComp(c) => {
                self.generators(r, &c.generators);
                if let Some(k) = c.key.as_deref() {
                    self.read(r, k);
                }
                let out = self.view(r, &c.value, HERE, Path::one(ANY), path, does);
                r.frames.pop();
                out
            }
            Expr::Lambda(l) => {
                let at = l.range().start().to_u32().max(1);
                let mut frame = HashMap::default();
                if let Some(p) = &l.parameters {
                    for x in p
                        .posonlyargs
                        .iter()
                        .chain(&p.args)
                        .chain(&p.kwonlyargs)
                        .map(|x| &x.parameter)
                        .chain(p.vararg.as_deref())
                        .chain(p.kwarg.as_deref())
                    {
                        let name = x.name.id.as_str();
                        let place = self.place(Place::Name(r.unit, at, name.to_owned()));
                        frame.insert(name, place);
                    }
                }
                // A default holds what the code around the lambda gives it.
                let ps = l
                    .parameters
                    .iter()
                    .flat_map(|p| p.iter_non_variadic_params());
                for x in ps {
                    if let Some(d) = x.default.as_deref() {
                        let held = self.sources(r, d, HERE, Use::Pass);
                        self.assign(&held, frame[x.parameter.name.id.as_str()], &HERE, false);
                    }
                }
                r.frames.push(frame);
                let from = self.sources(r, &l.body, HERE, Use::Pass);
                r.frames.pop();
                self.lambdas.insert((r.unit, at), l);
                let out = self.place(Place::Name(r.unit, at, RESULT.to_owned()));
                self.assign(&from, out, &HERE, false);
                let own = self.place(Place::Name(r.unit, at, String::new()));
                Self::at(own, path)
            }
            Expr::Yield(y) => {
                if let Some(v) = &y.value {
                    let outer = r.gives.replace(v.range());
                    let from = self.sources(r, v, HERE, Use::Pass);
                    r.gives = outer;
                    let to = self.place(Place::Return(r.unit));
                    self.assign(&from, to, &Path::one(ANY), false);
                }
                Vec::new()
            }
            Expr::YieldFrom(y) => {
                let outer = r.gives.replace(y.value.range());
                let from = self.items_of(r, &y.value);
                r.gives = outer;
                let to = self.place(Place::Return(r.unit));
                self.assign(&from, to, &Path::one(ANY), false);
                Vec::new()
            }
            Expr::Starred(s) => self.sources(r, &s.value, path, does),
            Expr::FString(_) | Expr::TString(_) | Expr::Slice(_) => {
                for c in flow::child_exprs(e) {
                    self.read(r, c);
                }
                Vec::new()
            }
            Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::NumberLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::NoneLiteral(_)
            | Expr::EllipsisLiteral(_)
            | Expr::IpyEscapeCommand(_) => Vec::new(),
        }
    }

    fn generators(&mut self, r: &mut Reader<'m>, gens: &'m [Comprehension]) {
        r.frames.push(HashMap::default());
        for g in gens {
            let items = self.items_of(r, &g.iter);
            let mut names = Vec::new();
            flow::target_names(&g.target, &mut names);
            let at = g.target.range().start().to_u32().max(1);
            for n in names {
                let p = self.place(Place::Name(r.unit, at, n.to_owned()));
                if let Some(f) = r.frames.last_mut() {
                    f.insert(n, p);
                }
            }
            self.bind(r, &g.target, &items);
            for i in &g.ifs {
                self.test(r, i);
            }
        }
    }

    fn display(
        &mut self,
        r: &mut Reader<'m>,
        elts: &'m [Expr],
        tuple: bool,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let starred = elts.iter().any(|e| matches!(e, Expr::Starred(_)));
        let mut out = Vec::new();
        for (i, e) in elts.iter().enumerate() {
            match e {
                Expr::Starred(s) => {
                    out.extend(self.view(r, &s.value, Path::one(ANY), Path::one(ANY), path, does))
                }
                e => {
                    let key = if tuple && !starred {
                        self.index_key(i)
                    } else {
                        ANY
                    };
                    out.extend(self.view(r, e, HERE, Path::one(key), path, does));
                }
            }
        }
        out
    }

    fn attribute(
        &mut self,
        r: &mut Reader<'m>,
        a: &'m ruff_python_ast::ExprAttribute,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let attr = a.attr.as_str();
        let offset = a.range().start().to_u32();
        let text = self.text(attr);
        if flow_dotted(&a.value) {
            // A name of a module.
            let mut found = None;
            if let Some(base) = self.dotted_ref(r.unit, &a.value) {
                found = match base {
                    Ref::Module(m) => Some(self.module_ref(&m, attr)),
                    Ref::Name(s) if self.outside(&s) && self.module_like(&s, attr) => {
                        Some(Ref::Name(format!("{s}.{attr}")))
                    }
                    _ => None,
                };
            }
            match found {
                Some(Ref::Name(s)) => {
                    let at = self.place(Place::Global(s));
                    self.see(r, at, offset, Some(text), path, does);
                    return Self::at(at, path);
                }
                Some(Ref::Unknown) => return Self::unknown(),
                Some(Ref::Module(m)) => {
                    return self.whole_module(r, &m, offset, Some(text), path, does);
                }
                Some(_) => return Vec::new(),
                None => {}
            }
        }
        self.attribute_of(r, &a.value, attr, (offset, text), path, does)
    }

    /// The attribute of an object, read at an offset (`a.rate`,
    /// `getattr(a, "rate")`).
    fn attribute_of(
        &mut self,
        r: &mut Reader<'m>,
        value: &'m Expr,
        attr: &str,
        (offset, seen): (u32, u32),
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        // `self.Item`: a class in the class.
        let mut inner = Vec::new();
        for class in self.inner_class(r, value, attr) {
            let at = self.place(Place::Global(class));
            inner.extend(Self::at(at, path));
        }
        if !inner.is_empty() && !self.stored.contains(attr) {
            return inner;
        }
        let mut out = self.held_attribute(r, value, attr, (offset, seen), path, does);
        out.extend(inner);
        let gives = flow::giver(attr);
        if path.len() == 0
            && let Some(name) = flow::changer(attr).or(gives)
        {
            // A function: its calls add to the object, or give what is in it
            // (see `bind_adders`).
            let held = self.found_at(r, value);
            let family = self.family_of(r, value, &held);
            // An attribute or a method of the analyzed code by such a name
            // (`self.sort`).
            let own = self.stored.contains(attr) || self.properties.contains_key(attr);
            if family != 0 && (own || !self.methods_named(family, &[attr]).is_empty()) {
                return out;
            }
            let objects = self.one_object(r.unit, offset, &held);
            if !objects.is_empty() {
                if gives.is_some() {
                    self.sources(r, value, Path::one(ANY), Use::Read);
                }
                self.adders.insert((r.unit, offset), (objects, name));
                let own = self.place(Place::Name(r.unit, offset, String::new()));
                out.extend(Self::at(own, HERE));
            }
        }
        out
    }

    /// The places an object at an offset may be in, one of its own for an
    /// object made there (`[rows].copy`).
    fn one_object(&mut self, unit: u32, offset: u32, held: &[Source]) -> Vec<(u32, Path)> {
        let known = held.iter().filter(|h| h.at != 0);
        let (there, made): (Vec<Source>, Vec<Source>) = known.partition(|h| h.to.len() == 0);
        let mut out: Vec<(u32, Path)> = there.iter().map(|h| (h.at, h.from)).collect();
        if !made.is_empty() {
            let at = self.place(Place::Name(unit, offset, ".".to_owned()));
            self.hold(&made, at, &HERE, false);
            out.push((at, HERE));
        }
        out
    }

    /// See `attribute_of`.
    fn held_attribute(
        &mut self,
        r: &mut Reader<'m>,
        value: &'m Expr,
        attr: &str,
        (offset, seen): (u32, u32),
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let known = self.stored.contains(attr) || self.properties.contains_key(attr);
        if !known {
            // An attribute only code outside the analyzed code sets.
            if attr == "__dict__" && (self.quiet == 0 || path.len() > 0) {
                return self.as_dict(r, (value, (offset, seen)), path);
            }
            if attr == "maps" {
                // The mappings of a `ChainMap`, which reads and writes them.
                return self.view(r, value, HERE, Path::one(ANY), path, does);
            }
            if SAME_DATA.contains(&attr) {
                return self.sources(r, value, path, does);
            }
            let key = self.attr_key(attr);
            let mut out = self.sources(r, value, Path::one(key).then(&path), does);
            if self.functions_named.contains(attr) {
                let held = self.found_at(r, value);
                let family = self.family_of(r, value, &held);
                let at = self.place(Place::Method(family, attr.to_owned()));
                out.extend(Self::at(at, path));
            }
            return out;
        }
        let key = self.attr_key(attr);
        // Reads `attr` of the object; what it gives is below.
        let p = Path::one(key).then(&path);
        let mut held = self.sources(r, value, p, does);
        // What the constructor of a class of other code kept.
        let private = super::privates::is_mangled(attr);
        let set_any = !self.set_any.is_empty() && (!private || self.private_names);
        let by_name = self.dict_names.contains(attr);
        let kept: Vec<Source> = match set_any || by_name || self.kept_names.contains(attr) {
            true => held.clone(),
            false => Vec::new(),
        };
        for h in &mut held {
            // Where the object itself is.
            if h.to.len() == 0 && h.from.len() >= p.len() {
                h.from = Path::of(&h.from.keys()[..h.from.len() - p.len()]);
            } else {
                h.to = Path::one(ANY);
            }
        }
        let family = self.family_of(r, value, &held);
        let at = self.place(Place::Attr(family, attr.to_owned()));
        self.see(r, at, offset, Some(seen), path, does);
        let mut out = Self::at(at, path);
        let set_any = set_any && [0, family].iter().any(|f| self.set_any.contains(f));
        if set_any || by_name || family == 0 {
            out.extend(kept);
        }
        // Or the method by that name.
        if self.functions_named.contains(attr) && !self.properties.contains_key(attr) {
            let at = self.place(Place::Method(family, attr.to_owned()));
            out.extend(Self::at(at, path));
        }
        // What a property gives.
        let props: Vec<u32> = self
            .properties
            .get(attr)
            .into_iter()
            .flatten()
            .copied()
            .filter(|u| family == 0 || self.units[*u as usize].family == family)
            .collect();
        for u in props {
            let at = self.place(Place::Return(u));
            self.see(r, at, offset, Some(seen), path, does);
            out.extend(Self::at(at, path));
            if let Some(first) = self.units[u as usize].def.and_then(first_param) {
                let to = self.place(Place::Name(u, 0, first.to_owned()));
                let object: Vec<Source> =
                    held.iter().filter(|h| h.to.len() == 0).copied().collect();
                self.assign(&object, to, &HERE, false);
            }
        }
        out
    }

    /// A module as an object.
    fn whole_module(
        &mut self,
        r: &Reader<'m>,
        module: &str,
        offset: u32,
        attr: Option<u32>,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        if module != "*" && !self.modules.contains_key(module) {
            return Vec::new();
        }
        let at = self.place(Place::Module(module.to_owned()));
        self.see(r, at, offset, attr, path, does);
        Self::at(at, path)
    }

    /// The functions of the analyzed code an expression names.
    fn functions(&mut self, r: &Reader<'m>, e: &Expr) -> Vec<u32> {
        match e {
            Expr::Name(n) => {
                let name = n.id.as_str();
                let mut at = Some(r.unit);
                while let Some(u) = at {
                    let x = &self.units[u as usize];
                    if let Some(f) = x.nested.iter().find(|f| {
                        self.units[**f as usize]
                            .def
                            .is_some_and(|d| d.name.id.as_str() == name)
                    }) {
                        return vec![*f];
                    }
                    if x.locals.contains(name) && !x.imports.contains_key(name) {
                        return Vec::new();
                    }
                    at = x.parent;
                }
                match self.name_ref(r.unit, name) {
                    Some(Ref::Name(s)) => self.units_of(&s),
                    _ => Vec::new(),
                }
            }
            Expr::Attribute(a) => {
                if let Some(Ref::Name(s)) = self.dotted_ref(r.unit, e) {
                    return self.units_of(&s);
                }
                let family = match a.value.as_ref() {
                    Expr::Name(n) => match self.local(r, n.id.as_str()) {
                        Some(p) => self.instances.get(&p).copied().unwrap_or(0),
                        None => match self.name_ref(r.unit, n.id.as_str()) {
                            Some(Ref::Name(s)) => self.families.get(&s).copied().unwrap_or(0),
                            _ => 0,
                        },
                    },
                    _ => 0,
                };
                if family == 0 {
                    return Vec::new();
                }
                self.methods_named(family, &[a.attr.as_str()])
            }
            _ => Vec::new(),
        }
    }

    fn call(
        &mut self,
        r: &mut Reader<'m>,
        e: &'m Expr,
        c: &'m ruff_python_ast::ExprCall,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let args = &c.arguments.args;
        let keywords = &c.arguments.keywords;
        let span = self.units[r.unit as usize].code.span(e.range());
        let at = [
            span.start_line,
            span.start_column,
            span.end_line,
            span.end_column,
        ];
        // `methodcaller("run", x)` gives a function that calls the method.
        if let Some(name) = held_method(c) {
            // One set on a class: `Shape.area = compute_area`.
            let on_class =
                (self.on_classes.has(name)).then(|| self.place(Place::Attr(0, name.to_owned())));
            if self.open_calls.contains(&(r.unit, at)) {
                let asked = Asked {
                    units: self.held_by_name(name),
                    held: on_class.iter().map(|at| (*at, HERE)).collect(),
                    ..Asked::default()
                };
                self.asked.entry((r.unit, at)).or_insert(asked);
            }
            let given = args.iter().skip(1);
            let given = given.chain(keywords.iter().map(|k| &k.value));
            let values: Vec<Vec<Source>> = given.map(|e| self.found_at(r, e)).collect();
            let mut out = Vec::new();
            for u in self.held_by_name(name) {
                self.hand(u, 0, &values, true);
                let at = self.result_of(u, 0);
                self.see_result(r, c, at, path, does);
                out.extend(Self::at(at, path));
            }
            if let Some(at) = on_class {
                let seen = args.iter().skip(1).map(|a| self.seen_at(a)).collect();
                let values = values.into_iter().map(|v| (false, v)).collect();
                let held = (Self::at(at, HERE), None);
                let result = self.call_held(r, c, held, values, seen, true);
                if let Place::Called(i) = self.place_list[result as usize] {
                    self.by_name.insert(i);
                }
                self.see_result(r, c, result, path, does);
                out.extend(Self::at(result, path));
            }
            self.all(r, args);
            self.all(r, keywords.iter().map(|k| &k.value));
            return out;
        }
        // What the call graph says is called.
        let mut called: Vec<u32> = Vec::new();
        let mut made: BTreeSet<u32> = BTreeSet::new();
        for id in r.calls.clone().get(&at).into_iter().flatten() {
            let symbol = id.splitn(3, ':').nth(2).unwrap_or(id);
            if let Some(u) = self.unit_of.get(symbol) {
                called.push(*u);
            } else if let Some(f) = self.families.get(symbol) {
                made.insert(*f);
            }
        }
        let method = match c.func.as_ref() {
            Expr::Attribute(a) => Some((a.value.as_ref(), a.attr.as_str())),
            _ => None,
        };
        let dotted = self.dotted_ref(r.unit, &c.func);
        let local_name = matches!(c.func.as_ref(), Expr::Name(n)
            if self.local(r, n.id.as_str()).is_some());
        // `for row in Rows(data)`: the loop calls `__iter__`, not the call.
        if let Some(Ref::Name(s)) = &dotted
            && !local_name
            && self.families.contains_key(s)
            && let Some(implicit) = r.implicit.get(&e.range())
        {
            called.retain(|u| implicit.iter().all(|i| i.0 != *u));
        }
        let builtin = match c.func.as_ref() {
            Expr::Name(n) if dotted == Some(Ref::Builtin) && !local_name => Some(n.id.as_str()),
            _ => None,
        };
        // `methodcaller("run")(x)`.
        if let Expr::Call(m) = c.func.as_ref()
            && let Some(name) = held_method(m)
        {
            called.extend(self.held_by_name(name));
            if self.on_classes.has(name) {
                let at = self.place(Place::Attr(0, name.to_owned()));
                let values = args.iter().map(|a| (false, self.found_at(r, a))).collect();
                let seen = args.iter().map(|a| self.seen_at(a)).collect();
                self.call_held(r, c, (Self::at(at, HERE), None), values, seen, true);
            }
        }
        // `type(x)(...)`.
        if called.is_empty()
            && made.is_empty()
            && let Expr::Call(t) = c.func.as_ref()
            && let (Expr::Name(n), [x]) = (t.func.as_ref(), &*t.arguments.args)
            && n.id.as_str() == "type"
        {
            let held = self.found_at(r, x);
            let family = self.family_of(r, x, &held);
            if family != 0 {
                made.insert(family);
            }
        }
        // `self.Item(...)`: a class in the class.
        if called.is_empty()
            && made.is_empty()
            && let Some((o, name)) = method
        {
            for class in self.inner_class(r, o, name) {
                made.extend(self.families.get(&class));
            }
        }
        // The call graph also names the functions a call is handed
        // (`map(f, rows)`), or that run when it goes through what it gets
        // (`list(map(f, rows))`): their results are not its own.
        let mut calls_back: Vec<u32> = Vec::new();
        if !called.is_empty() {
            let mut named: Vec<u32> = Vec::new();
            for a in args.iter().chain(keywords.iter().map(|k| &k.value)) {
                named.extend(self.functions(r, a));
            }
            let other = builtin.is_some()
                || matches!(&dotted, Some(Ref::Name(s)) if !local_name && self.outside(s));
            if other || !named.is_empty() {
                let own = self.functions(r, &c.func);
                let units = &self.units;
                // It calls the method of its argument.
                let operator = flow::operator_method(&c.func).is_some();
                let special = |u: &u32| {
                    units[*u as usize]
                        .def
                        .map(|d| d.name.id.as_str())
                        .is_some_and(|n| match n {
                            "__init__" | "__new__" => true,
                            "__call__" => false,
                            n => !operator && n.starts_with("__"),
                        })
                };
                let (back, direct) = called
                    .into_iter()
                    .partition(|u| !own.contains(u) && !special(u) && (other || named.contains(u)));
                calls_back = back;
                called = direct;
            }
        }
        if let Some(Ref::Name(s)) = &dotted
            && !local_name
        {
            if let Some(f) = self.families.get(s) {
                made.insert(*f);
            } else if called.is_empty() {
                called.extend(self.units_of(s));
            }
        }
        // `super().run()`.
        let base = method.filter(|(o, _)| {
            matches!(o, Expr::Call(s)
                if matches!(s.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super"))
        });
        if called.is_empty() && made.is_empty() {
            called = match base {
                Some((_, name)) => self.base_methods(r.unit, name),
                None => self.functions(r, &c.func),
            };
        }
        let init = |d: &StmtFunctionDef| matches!(d.name.id.as_str(), "__init__" | "__new__");
        let explicit = method.is_some_and(|(_, m)| matches!(m, "__init__" | "__new__"));
        for u in &called {
            let unit = &self.units[*u as usize];
            if unit.def.is_some_and(init) && !explicit {
                made.insert(unit.family);
            }
        }
        made.remove(&0);
        if self.open_calls.contains(&(r.unit, at)) && !self.asked.contains_key(&(r.unit, at)) {
            let asked = self.ask(r, &c.func, method, dotted.as_ref(), &called, &made);
            self.asked.insert((r.unit, at), asked);
        }
        if !called.is_empty() || !made.is_empty() {
            // `setattr(x, name, v)` and `Base.__setattr__(x, name, v)` of an
            // object with a hook set the attribute, too.
            if let Some(set) = flow::set_call(c) {
                self.set_attribute(r, c, set);
            }
            let mut out = self.analyzed_call(r, c, method, &called, &made, path);
            // The same of `getattr(x, name)` and `x.__getattribute__(name)`.
            if flow::get_call(c).is_some() && !self.own_reads.contains(&(r.unit, c.range())) {
                out.extend(self.named_attribute(r, c, path, does));
            }
            self.result_read(r, c, &out, does);
            return out;
        }
        // Outside the analyzed code.
        if !self.given_to.contains_key(&(r.unit, at)) {
            let given = self.ask_given(r, c);
            if !given.is_empty() {
                self.given_to.insert((r.unit, at), given);
            }
        }
        if let Some((_, "__init__")) = method
            && self.outside_constructor(r, c, base.is_some(), dotted.as_ref())
        {
            return Vec::new();
        }
        if let Some((object, values)) = flow::added(c) {
            let held = self.found_at(r, object);
            self.put(r, c, &held, ANY);
            // `list.append(rows, v)`.
            if args.first().is_some_and(|a| std::ptr::eq(a, object))
                && let Some((Expr::Name(_), name)) = method
                && matches!(dotted, None | Some(Ref::Builtin))
            {
                self.read(r, object);
                for v in values {
                    if flow::adder(name).is_none() {
                        self.read(r, v);
                        continue;
                    }
                    let from = self.sources(r, v, HERE, Use::Read);
                    let from = match name {
                        "extend" | "update" => Self::same_items(&from),
                        _ => Self::under(&from, ANY),
                    };
                    for h in held.iter().filter(|h| h.to.len() == 0) {
                        self.assign(&from, h.at, &h.from, true);
                    }
                }
                return Vec::new();
            }
        }
        if let Some(set) = flow::set_call(c) {
            self.set_attribute(r, c, set);
            return Vec::new();
        }
        if let Some(keys) = self.getter(e) {
            // A function: its calls read what it names (see `bind_getters`).
            self.all(r, args);
            let at = e.range().start().to_u32();
            self.getters.insert((r.unit, at), keys);
            let own = self.place(Place::Name(r.unit, at, String::new()));
            return Self::at(own, path);
        }
        if let Some(keys) = self.getter(&c.func) {
            // `attrgetter("rate")(x)`.
            let mut out = Vec::new();
            let offset = c.range().start().to_u32();
            for a in args {
                for k in &keys {
                    let first = k.keys().first().copied().filter(|k| k & ATTR != 0);
                    out.extend(match first {
                        Some(name) => {
                            let attr = self.text_list[(name & !ATTR) as usize].clone();
                            let path = k.after(1).then(&path);
                            self.attribute_of(r, a, &attr, (offset, CALL), path, Use::Read)
                        }
                        None => self.sources(r, a, k.then(&path), Use::Read),
                    });
                }
            }
            self.read(r, &c.func);
            return out;
        }
        // The object a method is called on, not the module of a function.
        let object = method.map(|(o, _)| o).filter(|_| dotted.is_none());
        let given = |a: &mut Self, r: &mut Reader<'m>| -> Vec<Vec<Source>> {
            object
                .into_iter()
                .chain(args.iter())
                .chain(keywords.iter().map(|k| &k.value))
                .map(|e| a.found_at(r, e))
                .collect()
        };
        let mut out = Vec::new();
        // `partial(f, x)` gives a function the call of which calls `f`.
        let partial = match c.func.as_ref() {
            Expr::Name(n) => makes_partial(n.id.as_str()),
            Expr::Attribute(a) => makes_partial(a.attr.as_str()),
            _ => false,
        };
        // `operator.add(x, y)` calls a method of `x`, `operator.call(x, y)`
        // what `x` is.
        if let Some(m) = operated(&c.func)
            && let [x, more @ ..] = &**args
        {
            let of_class = |m: &&str| {
                let mut named = self.named.get(m).into_iter().flatten();
                named.any(|u| self.units[*u as usize].family != 0)
            };
            let method = Some(m.unwrap_or("__call__")).filter(of_class).map(Some);
            for method in method.into_iter().chain(m.is_none().then_some(None)) {
                let held = self.found_at(r, x);
                let values = more.iter().map(|a| (false, self.found_at(r, a))).collect();
                let seen = more.iter().map(|a| self.seen_at(a)).collect();
                let result = self.call_held(r, c, (held, method), values, seen, false);
                self.see_result(r, c, result, path, does);
                out.extend(Self::at(result, path));
            }
        }
        // `f.__get__(x)` is `f` with the first argument given.
        if let (Some((f, "__get__")), Some(a)) = (method, args.first()) {
            let us = self.functions(r, f);
            if !us.is_empty() {
                let object = self.sources(r, a, HERE, Use::Pass);
                for u in us {
                    if let Some((p, _)) = self.parameters(u, 0) {
                        self.bind_object(u, 0, p, &object);
                    }
                }
                return self.sources(r, f, path, does);
            }
        }
        // Functions handed to it may be called with the other arguments:
        // these with the place of their own among what `given` gives.
        let mut handed: Vec<(u32, u32, usize)> = args
            .iter()
            .chain(keywords.iter().map(|k| &k.value))
            .enumerate()
            .flat_map(|(n, a)| {
                let own = n + object.iter().count();
                match a {
                    Expr::Lambda(l) => {
                        vec![(r.unit, l.range().start().to_u32().max(1), own)]
                    }
                    a => {
                        let us = self.functions(r, a).into_iter();
                        us.map(|u| (u, 0, own)).collect()
                    }
                }
            })
            .collect();
        let last = match &dotted {
            Some(Ref::Name(s)) => s.rsplit('.').next(),
            _ => builtin,
        };
        if last.is_some_and(|n| CALLS_BACK.contains(&n)) {
            for u in calls_back {
                if !handed.iter().any(|h| (h.0, h.1) == (u, 0)) {
                    handed.push((u, 0, usize::MAX));
                }
            }
        }
        if !handed.is_empty() {
            let mut values = given(self, r);
            let count = values.len();
            if last == Some("starmap") {
                let rows: Vec<Vec<Source>> = values.iter().map(|v| self.load(v, ANY)).collect();
                values.extend(rows);
            }
            // In a class body (`rate = property(lambda self: self._rate)`)
            // the functions get its objects.
            let family = r.class.as_ref().and_then(|c| self.families.get(c));
            let object = family.copied().map(|f| {
                let at = self.place(Place::Instance(f));
                Self::at(at, HERE)
            });
            for (u, frame, own) in &handed {
                let others = values.iter().enumerate();
                let others = others.filter(|(n, _)| n % count != *own);
                let others: Vec<Vec<Source>> = others.map(|(_, v)| v.clone()).collect();
                self.hand(*u, *frame, &others, !partial);
                if let Some(object) = &object
                    && let Some((p, 0)) = self.parameters(*u, *frame)
                {
                    self.bind_object(*u, *frame, p, object);
                }
                let at = self.result_of(*u, *frame);
                self.see_result(r, c, at, path, does);
                out.extend(Self::at(at, path));
                out.push(Self::item_of(at, path));
            }
        }
        // The same through a variable: `submit(callback, row)`.
        let callee = match c.func.as_ref() {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => "",
        };
        if CALLS_BACK.contains(&callee)
            && handed.is_empty()
            && args.len() + keywords.len() + object.iter().count() > 1
        {
            let mut held: Vec<(u32, Path)> = Vec::new();
            for a in args.iter().chain(keywords.iter().map(|k| &k.value)) {
                // `map(Scaler(2), rows)`: a new object that can be called.
                let object = |x: &mut Self, c: &ruff_python_ast::ExprCall| match x
                    .dotted_ref(r.unit, &c.func)
                {
                    Some(Ref::Name(s)) => (x.families.get(&s).copied())
                        .is_some_and(|f| !x.methods_named(f, &["__call__"]).is_empty()),
                    _ => false,
                };
                let may_be_called = match a {
                    Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_) => true,
                    Expr::Call(c) => object(self, c),
                    _ => false,
                };
                if may_be_called {
                    let found = self.found_at(r, a);
                    held.extend(
                        found
                            .iter()
                            .filter(|h| h.at != 0 && h.to.len() == 0)
                            .map(|h| (h.at, h.from)),
                    );
                }
            }
            if !held.is_empty() {
                let values = given(self, r).into_iter().map(|v| (false, v)).collect();
                let seen = object
                    .into_iter()
                    .chain(args.iter())
                    .chain(keywords.iter().map(|k| &k.value))
                    .map(|e| self.seen_at(e))
                    .collect();
                let result = self.value_called(ValueCall {
                    range: c.range(),
                    handed: true,
                    items: !partial,
                    method: None,
                    unit: r.unit,
                    seen,
                    values,
                    named: Vec::new(),
                    on: None,
                    result: 0,
                });
                let i = self.value_calls.len() as u32 - 1;
                self.callee_at[i as usize].clone_from(&held);
                for (at, p) in held {
                    self.called_at.entry(at).or_default().add(p, i);
                    self.called_log.push((at, p, i));
                }
                self.see_result(r, c, result, path, does);
                out.extend(Self::at(result, path));
                out.push(Self::item_of(result, path));
            }
        }
        // `partial(max, rows)` holds what a function of other code gets.
        let of_other = |a: &mut Self, f: &Expr| {
            if a.getter(f).is_some() {
                return true;
            }
            // `dict.get` is of a builtin class.
            let root = match f {
                Expr::Attribute(x) if x.value.is_name_expr() => &x.value,
                f => f,
            };
            let local = |a: &mut Self, e: &Expr| matches!(e, Expr::Name(n) if a.local(r, n.id.as_str()).is_some());
            !local(a, root)
                && (matches!(a.dotted_ref(r.unit, f), Some(Ref::Name(s)) if a.outside(&s))
                    || matches!(a.dotted_ref(r.unit, root), Some(Ref::Builtin)))
        };
        if let Some(f) = args.first().filter(|f| partial && !of_other(self, f)) {
            for a in args[1..].iter().chain(keywords.iter().map(|k| &k.value)) {
                self.sources(r, a, HERE, Use::Pass);
            }
            return self.sources(r, f, path, does);
        }
        if partial && path.len() == 0 && args.len() + keywords.len() > 1 {
            // A function: its calls may give what it holds.
            let mut held = Vec::new();
            for a in args[1.min(args.len())..].iter() {
                held.extend(self.found_at(r, a));
            }
            for k in keywords {
                held.extend(self.found_at(r, &k.value));
            }
            let at = c.range().start().to_u32();
            let objects = self.one_object(r.unit, at, &Self::under(&held, ANY));
            if !objects.is_empty() {
                self.adders.insert((r.unit, at), (objects, "partial"));
                let own = self.place(Place::Name(r.unit, at, String::new()));
                out.extend(Self::at(own, HERE));
            }
        }
        // `lru_cache(f)`: calling what it gives may call `f`.
        if let Some(f) = args.first()
            && !handed.is_empty()
            && !last.is_some_and(|n| CALLS_BACK.contains(&n))
            && (f.is_lambda_expr() || !self.functions(r, f).is_empty())
        {
            out.extend(self.sources(r, f, path, does));
        }
        // `sorted(rows, key=attrgetter("rate"))`.
        for a in args.iter().chain(keywords.iter().map(|k| &k.value)) {
            let Some(keys) = self.getter(a) else { continue };
            let others = object
                .into_iter()
                .chain(args.iter().filter(|x| !std::ptr::eq(*x, a)));
            for o in others {
                for k in &keys {
                    self.sources(r, o, Path::one(ANY).then(k), Use::Read);
                    // An attribute of a class of the analyzed code.
                    if let Some(name) = k.keys().first().filter(|k| *k & ATTR != 0) {
                        let attr = self.text_list[(name & !ATTR) as usize].clone();
                        if self.stored.contains(attr.as_str()) {
                            let at = self.place(Place::Attr(0, attr));
                            let offset = c.range().start().to_u32();
                            self.see(r, at, offset, Some(CALL), k.after(1), Use::Read);
                        }
                    }
                }
            }
        }
        if let Some(name) = builtin {
            let given = self.builtin_call(r, c, name, path, does);
            self.passed_on(r, c, &given, does);
            out.extend(given);
            return out;
        }
        for f in self.classes_given(r, c) {
            let at = self.place(Place::Given(f));
            out.extend(Self::at(at, path));
        }
        if let Some(Ref::Name(s)) = &dotted {
            if !self.outside(s) {
                // What a name of a module holds (`add = ROWS.append`), also
                // an object of other code (`Session = sessionmaker(**OPTS)`).
                self.read(r, &c.func);
                let given = self.value_call(r, c, None, path);
                self.result_read(r, c, &given, does);
                out.extend(given);
            }
            let last = s.rsplit('.').next().unwrap_or(s).to_owned();
            let s = s.clone();
            let given = self.outside_function(r, c, &s, &last, path, does);
            self.passed_on(r, c, &given, does);
            out.extend(given);
            return out;
        }
        // An object of other code an attribute holds (`self.render(x)`).
        if method.is_some_and(|(_, m)| self.stored.contains(m)) {
            self.read(r, &c.func);
        }
        let given = self.outside_method(r, c, method, path, does, false);
        self.passed_on(r, c, &given, does);
        out.extend(given);
        if base.is_some() {
            return out;
        }
        let given = self.value_call(r, c, method, path);
        self.result_read(r, c, &given, does);
        out.extend(given);
        out
    }

    /// The methods a call by name of `methodcaller` may be of.
    fn held_by_name(&self, name: &str) -> Vec<u32> {
        let named = self.named.get(name).into_iter().flatten();
        named.take(MAX_BY_NAME).copied().collect()
    }

    /// What a call without a target in the call graph calls.
    fn ask(
        &mut self,
        r: &mut Reader<'m>,
        func: &'m Expr,
        method: Option<(&'m Expr, &'m str)>,
        dotted: Option<&Ref>,
        called: &[u32],
        made: &BTreeSet<u32>,
    ) -> Asked<'m> {
        let mut out = Asked {
            units: called.to_vec(),
            families: made.clone(),
            method: method.map(|m| m.1),
            ..Asked::default()
        };
        let local = matches!(func, Expr::Name(n) if self.local(r, n.id.as_str()).is_some());
        match dotted {
            Some(Ref::Unknown) if !local => {
                out.unknown = true;
                return out;
            }
            // A name of code outside the analyzed code, or one the analyzed
            // code defines.
            Some(Ref::Name(s)) if !local => {
                if self.outside(s) || !called.is_empty() || !made.is_empty() {
                    if called.is_empty() && self.constructors(s).is_some() {
                        out.class = Some(s.clone());
                        out.families.clear();
                    }
                    return out;
                }
            }
            Some(Ref::Builtin | Ref::Module(_)) if !local => return out,
            _ => {}
        }
        let object = method.map_or(func, |m| m.0);
        if matches!(object, Expr::Call(s)
            if matches!(s.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super"))
        {
            return out;
        }
        if let (Some((_, m)), Expr::Name(n)) = (method, object)
            && let Some(p) = self.local(r, n.id.as_str())
            && let Some(f) = self.selves.get(&p).copied()
            && !self.may_store(f, m)
        {
            // `self.run()`.
            out.units.extend(self.methods_named(f, &[m]));
            return out;
        }
        for h in self.found_at(r, object) {
            if h.at == 0 {
                out.unknown = true;
            } else if h.to.len() == 0 {
                out.held.push((h.at, h.from));
            }
        }
        out
    }

    /// The name of a function holds what the decorators of the analyzed code
    /// give for it.
    fn wrapped(&mut self, r: &Reader<'m>, f: &'m StmtFunctionDef) {
        let mut given: Vec<u32> = Vec::new();
        for d in &f.decorator_list {
            match &d.expression {
                Expr::Call(c) => {
                    for u in self.functions(r, &c.func) {
                        given.extend(self.returned_functions(u));
                    }
                }
                e => given.extend(self.functions(r, e)),
            }
        }
        if given.is_empty() {
            return;
        }
        let name = f.name.id.as_str();
        let to = self.local(r, name).unwrap_or_else(|| {
            let own = format!("{}.{name}", self.units[r.unit as usize].module);
            self.place(Place::Global(own))
        });
        for u in given {
            let from = self.place(Place::Return(u));
            self.assign(&Self::at(from, HERE), to, &HERE, false);
        }
    }

    /// The functions in a function that it returns (`return wrap`).
    fn returned_functions(&self, u: u32) -> Vec<u32> {
        let unit = &self.units[u as usize];
        let body = unit.def.map_or(&[][..], |d| &d.body);
        let returned: Vec<&str> = body
            .iter()
            .filter_map(|s| match s {
                Stmt::Return(r) => r.value.as_deref()?.as_name_expr(),
                _ => None,
            })
            .map(|n| n.id.as_str())
            .collect();
        let named = |f: &&u32| {
            let def = self.units[**f as usize].def;
            def.is_some_and(|d| returned.contains(&d.name.id.as_str()))
        };
        unit.nested.iter().filter(named).copied().collect()
    }

    /// The arguments of a call of code outside the analyzed code that may be
    /// methods of objects, or objects that are called.
    fn ask_given(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
    ) -> Vec<GivenTo<'m>> {
        let mut out = Vec::new();
        for flow::HandedArg {
            slot,
            value: a,
            method,
            called,
        } in flow::handed_args(c)
        {
            let method = match (method, a) {
                (Some(m), a) => Some((a, m)),
                (_, Expr::Attribute(a)) => Some((a.value.as_ref(), a.attr.as_str())),
                _ => None,
            };
            if !called && method.is_none_or(|(_, m)| !self.named.contains_key(m)) {
                continue;
            }
            let taken = method.is_none_or(|(o, _)| !std::ptr::eq(o, a));
            let units = match taken {
                true => self.functions(r, a),
                false => Vec::new(),
            };
            let dotted = self.dotted_ref(r.unit, a).filter(|_| taken);
            let mut asked = self.ask(r, a, method, dotted.as_ref(), &units, &BTreeSet::new());
            if asked.held.is_empty() && matches!(a, Expr::Name(_)) {
                // What a decorator has made of the function.
                let held = self.found_at(r, a);
                let held = held.iter().filter(|h| h.at != 0 && h.to.len() == 0);
                asked.held.extend(held.map(|h| (h.at, h.from)));
            }
            if !asked.units.is_empty() || !asked.held.is_empty() {
                out.push((slot, asked, called));
            }
        }
        out
    }

    /// The families of the classes a call of code outside the analyzed code
    /// is given: `session.query(User).filter(x).first()`,
    /// `Entry.objects.get(pk=1)`, `Item.parse_obj(d)`.
    fn classes_given(&mut self, r: &Reader<'m>, c: &'m ruff_python_ast::ExprCall) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        let mut at: Option<&Expr> = None;
        let mut call = Some(c);
        loop {
            if let Some(c) = call {
                let given = c
                    .arguments
                    .args
                    .iter()
                    .chain(c.arguments.keywords.iter().map(|k| &k.value));
                for a in given {
                    if flow_dotted(a)
                        && let Some(Ref::Name(s)) = self.dotted_ref(r.unit, a)
                        && let Some(f) = self.families.get(&s)
                    {
                        out.insert(*f);
                    }
                }
                at = Some(&c.func);
            }
            let Some(e) = at else { break };
            call = None;
            at = match e {
                Expr::Attribute(a) => Some(&a.value),
                Expr::Subscript(s) => Some(&s.value),
                Expr::Await(a) => Some(&a.value),
                Expr::Call(c) => {
                    call = Some(c);
                    continue;
                }
                Expr::Name(n) => {
                    let name = n.id.as_str();
                    if let Some(Ref::Name(s)) = self.dotted_ref(r.unit, e) {
                        out.extend(self.families.get(&s));
                    } else if let Some(p) = self.local(r, name)
                        && let Some(f) = self.selves.get(&p)
                        && let Place::Name(u, _, _) = &self.place_list[p as usize]
                        && self.units[*u as usize]
                            .def
                            .is_some_and(|d| has_decorator(d, "classmethod"))
                    {
                        out.insert(*f);
                    }
                    None
                }
                _ => None,
            };
        }
        out
    }

    /// `make()["v"]` reads the object the call gives.
    fn result_read(
        &mut self,
        r: &Reader<'m>,
        c: &ruff_python_ast::ExprCall,
        given: &[Source],
        does: Use,
    ) {
        for s in given.iter().filter(|s| s.to.len() == 0) {
            let at = c.range().start().to_u32();
            self.see(r, s.at, at, Some(CALL), s.from, does);
        }
    }

    /// `return copy(rows)`: code outside the analyzed code gives back what it
    /// gets or what that holds, and where the call is gives it away.
    fn passed_on(
        &mut self,
        r: &Reader<'m>,
        c: &ruff_python_ast::ExprCall,
        given: &[Source],
        does: Use,
    ) {
        if does == Use::Pass && r.gives.is_some_and(|v| v.contains_range(c.range())) {
            let at = c.range().start().to_u32();
            for s in given {
                self.see(r, s.at, at, Some(CALL), s.from, does);
            }
        }
    }

    /// What `attrgetter("rate")` or `itemgetter(0)` reads of an object.
    fn getter(&mut self, e: &Expr) -> Option<Vec<Path>> {
        let Expr::Call(c) = e else { return None };
        let name = match c.func.as_ref() {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return None,
        };
        if !matches!(name, "attrgetter" | "itemgetter") {
            return None;
        }
        let keys = c.arguments.args.iter().map(|a| match a {
            Expr::StringLiteral(s) if name == "attrgetter" => {
                let keys: Vec<u32> = s
                    .value
                    .to_str()
                    .split('.')
                    .map(|p| self.attr_key(p))
                    .collect();
                Path::of(&keys)
            }
            a if name == "itemgetter" => Path::one(self.key(a)),
            _ => Path::one(ANY),
        });
        Some(keys.collect())
    }

    /// A call of a function that a variable, an item or an attribute holds:
    /// bound to the functions found there later (see `find_value_calls`).
    fn value_call(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        method: Option<(&'m Expr, &'m str)>,
        path: Path,
    ) -> Vec<Source> {
        // A method by a name the analyzed code has: which one it is depends
        // on the object.
        let typed = method.is_some_and(|(_, m)| {
            self.named.get(m).is_some_and(|us| {
                us.iter().any(|u| {
                    let u = &self.units[*u as usize];
                    u.family != 0 && !u.outside_scope
                })
            })
        });
        let mut out = Vec::new();
        if typed {
            out = self.value_call_of(r, c, method, path);
        }
        // A function or class an attribute holds or a property gives, also
        // when another class has a method by the name.
        if method.is_none_or(|(_, m)| {
            self.stored.contains(m) || typed && self.properties.contains_key(m)
        }) {
            out.extend(self.value_call_of(r, c, None, path));
        }
        out
    }

    /// See `value_call`; with a method, what it calls depends on the object.
    fn value_call_of(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        method: Option<(&'m Expr, &'m str)>,
        path: Path,
    ) -> Vec<Source> {
        let mut out = Vec::new();
        if self.weak && method.is_none() {
            let call = self.text("()");
            let path = Path::one(call).then(&path);
            out = self.sources(r, &c.func, path, Use::Pass);
        }
        let key = (std::ptr::from_ref(c) as usize, method.map(|m| m.1), false);
        if let Some(result) = self.value_results.get(&key) {
            out.extend(Self::at(*result, path));
            return out;
        }
        let found = self.found_at(r, method.map_or(c.func.as_ref(), |m| m.0));
        let held: Vec<(u32, Path)> = found
            .iter()
            .filter(|h| h.at != 0 && h.to.len() == 0)
            .map(|h| (h.at, h.from))
            .collect();
        if held.is_empty() {
            return out;
        }
        let values = c
            .arguments
            .args
            .iter()
            .map(|a| match a {
                Expr::Starred(s) => (true, self.found_at(r, &s.value)),
                a => (false, self.found_at(r, a)),
            })
            .collect();
        let named = c
            .arguments
            .keywords
            .iter()
            .map(|k| {
                (
                    k.arg.as_ref().map(|n| n.id.as_str()),
                    self.found_at(r, &k.value),
                )
            })
            .collect();
        let seen = c.arguments.args.iter().map(|a| self.seen_at(a)).collect();
        let on = match c.func.as_ref() {
            Expr::Attribute(a)
                if self.on_classes.has(a.attr.as_str()) && !self.not_an_object(r, &a.value) =>
            {
                Some((a.attr.as_str(), self.found_at(r, &a.value)))
            }
            _ => None,
        };
        let result = self.value_called(ValueCall {
            range: c.range(),
            handed: false,
            items: false,
            method: method.map(|m| m.1),
            unit: r.unit,
            seen,
            values,
            named,
            on,
            result: 0,
        });
        self.value_results.insert(key, result);
        let i = self.value_calls.len() as u32 - 1;
        self.callee_at[i as usize].clone_from(&held);
        if let Some((_, m)) = method {
            self.method_calls.entry(m).or_default().push(i);
        } else {
            for (at, p) in held {
                self.called_at.entry(at).or_default().add(p, i);
                self.called_log.push((at, p, i));
            }
        }
        out.extend(Self::at(result, path));
        out
    }

    /// A call code outside the analyzed code makes of what an object is, or
    /// of a method of it. Gives the place of the result.
    fn call_held(
        &mut self,
        r: &Reader<'m>,
        c: &ruff_python_ast::ExprCall,
        (held, method): (Vec<Source>, Option<&'m str>),
        values: Vec<(bool, Vec<Source>)>,
        seen: Vec<(u32, Option<u32>)>,
        handed: bool,
    ) -> u32 {
        let key = (std::ptr::from_ref(c) as usize, method, handed);
        if let Some(result) = self.value_results.get(&key) {
            return *result;
        }
        let result = self.value_called(ValueCall {
            range: c.range(),
            handed,
            items: handed,
            method,
            unit: r.unit,
            seen,
            values,
            named: Vec::new(),
            on: None,
            result: 0,
        });
        self.value_results.insert(key, result);
        let i = self.value_calls.len() as u32 - 1;
        let held: Vec<(u32, Path)> = held
            .iter()
            .filter(|h| h.at != 0 && h.to.len() == 0)
            .map(|h| (h.at, h.from))
            .collect();
        self.callee_at[i as usize].clone_from(&held);
        if let Some(m) = method {
            self.method_calls.entry(m).or_default().push(i);
        } else {
            for (at, p) in held {
                self.called_at.entry(at).or_default().add(p, i);
                self.called_log.push((at, p, i));
            }
        }
        result
    }

    fn value_called(&mut self, call: ValueCall<'m>) -> u32 {
        let result = self.place(Place::Called(self.value_calls.len() as u32));
        let i = self.value_calls.len() as u32;
        for h in call
            .values
            .iter()
            .map(|v| &v.1)
            .chain(call.named.iter().map(|v| &v.1))
            .chain(call.on.iter().map(|v| &v.1))
            .flatten()
        {
            if self.given_log.last() != Some(&(h.at, i)) {
                self.given_at.entry(h.at).or_default().push_back(i);
                self.given_log.push((h.at, i));
            }
        }
        self.value_calls.push(Rc::new(ValueCall { result, ..call }));
        self.callee_at.push(Vec::new());
        result
    }

    /// Where the value of an expression is read.
    fn seen_at(&mut self, e: &Expr) -> (u32, Option<u32>) {
        let attr = match e {
            Expr::Name(_) => None,
            Expr::Attribute(a) => Some(self.text(a.attr.as_str())),
            Expr::Call(_) => Some(CALL),
            // `getattr(self.shards[0], name)`: with what holds the item.
            Expr::Subscript(s) => return self.seen_at(&s.value),
            Expr::Await(a) => return self.seen_at(&a.value),
            _ => Some(NOWHERE),
        };
        (e.range().start().to_u32(), attr)
    }

    /// Code outside the analyzed code may call the function with any of the
    /// values, or what they hold.
    fn hand(&mut self, unit: u32, frame: u32, values: &[Vec<Source>], items: bool) {
        let Some((p, skip)) = self.parameters(unit, frame) else {
            return;
        };
        let named = p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs);
        let named = named.skip(skip).map(|p| (&p.parameter, HERE));
        // `*args` and `**kwargs` hold them.
        let packs = p.vararg.iter().chain(&p.kwarg);
        let names: Vec<(&str, Path)> = named
            .chain(packs.map(|p| (&**p, Path::one(ANY))))
            .map(|(p, path)| (p.name.id.as_str(), path))
            .collect();
        for from in values {
            let items = match items {
                true => self.load(from, ANY),
                false => Vec::new(),
            };
            for (n, path) in &names {
                let to = self.place(Place::Name(unit, frame, (*n).to_owned()));
                self.hold(from, to, path, false);
                self.hold(&items, to, path, false);
            }
        }
    }

    /// How many positional arguments `partial` gives.
    fn counts(given: &[Given]) -> BTreeSet<usize> {
        given.iter().map(|g| g.0).filter(|n| *n > 0).collect()
    }

    /// The arguments `partial` may give a function before a call.
    fn given_before(&self, unit: u32, frame: u32) -> Rc<[Given<'m>]> {
        if self.partials.is_empty() {
            return Rc::default();
        }
        let def = self.units[unit as usize].def.filter(|_| frame == 0);
        let name = def.map(|d| d.name.id.as_str());
        let name = name.filter(|n| self.partials.contains_key(n));
        let known = self.given_by.borrow().get(&name).cloned();
        known.unwrap_or_else(|| {
            let of = |n: &str| Some(n) == name || !self.functions_named.contains(n);
            let found = self.partials.iter().filter(|(n, _)| of(n));
            let all: BTreeSet<Given<'m>> = found.flat_map(|(_, g)| g).cloned().collect();
            let all: Rc<[Given]> = all.into_iter().collect();
            self.given_by.borrow_mut().insert(name, all.clone());
            all
        })
    }

    /// The parameters of a function or a lambda (by its offset), with how
    /// many of the first ones the call binds itself.
    fn parameters(&self, unit: u32, frame: u32) -> Option<(&'m Parameters, usize)> {
        if frame != 0 {
            let l = *self.lambdas.get(&(unit, frame))?;
            return Some((l.parameters.as_deref()?, 0));
        }
        let u = &self.units[unit as usize];
        Some((&u.def?.parameters, usize::from(u.bound)))
    }

    /// The place of what a function or a lambda gives.
    fn result_of(&mut self, unit: u32, frame: u32) -> u32 {
        self.place(match frame {
            0 => Place::Return(unit),
            _ => Place::Name(unit, frame, RESULT.to_owned()),
        })
    }

    /// The function or class may be used other than by calling it by name.
    fn is_value(&self, name: &str, symbol: &str) -> bool {
        self.values.contains(name)
            || symbol
                .rsplit_once('.')
                .is_some_and(|(m, _)| self.held_modules.contains_key(m))
    }

    /// The functions a place holds, or an attribute of it, as the start of a
    /// search for their calls.
    fn holders(&mut self, unit: u32, frame: u32) -> Vec<State> {
        let u = &self.units[unit as usize];
        let on = |at: u32, path: Path| State {
            at,
            path,
            way: Way::On(None),
            call: None,
        };
        let mut start = Vec::new();
        if frame != 0 {
            let at = self.place(Place::Name(unit, frame, String::new()));
            return vec![on(at, HERE)];
        }
        let Some(def) = u.def else { return start };
        let name = def.name.id.as_str();
        let (family, parent) = (u.family, u.parent);
        // A constructor is called by calling the class.
        if family != 0 && matches!(name, "__init__" | "__new__") {
            for class in self.classes.get(&family).cloned().unwrap_or_default() {
                let last = class.rsplit('.').next().unwrap_or(&class);
                if self.is_value(last, &class) {
                    let at = self.place(Place::Global(class));
                    start.push(on(at, HERE));
                }
            }
            return start;
        }
        let symbol = u.symbol.clone();
        if is_property(def) {
            return start;
        }
        if family != 0 {
            // `map(Scaler(2), rows)`: the object itself is called.
            if name == "__call__" {
                let at = self.place(Place::Instance(family));
                start.push(on(at, HERE));
            }
            // Taken by name from any object, or from one of its class.
            if self.values.contains(name) {
                for f in [0, family] {
                    let at = self.place(Place::Method(f, name.to_owned()));
                    start.push(on(at, HERE));
                }
            }
            let takers: Vec<u32> = self
                .takers
                .iter()
                .filter(|(_, s)| name.starts_with(s))
                .map(|(u, _)| *u)
                .collect();
            for u in takers {
                self.read_unit(u);
            }
            let taken: Vec<(u32, String)> = self
                .taken
                .iter()
                .filter(|(f, s)| {
                    (*f == 0 || *f == family) && name.starts_with(s.trim_end_matches('*'))
                })
                .cloned()
                .collect();
            for (f, s) in taken {
                let at = self.place(Place::Method(f, s));
                start.push(on(at, HERE));
            }
            return start;
        }
        if !self.is_value(name, &symbol) {
            return start;
        }
        if let Some(p) = parent {
            let at = self.place(Place::Name(p, 0, name.to_owned()));
            start.push(on(at, HERE));
        } else {
            let at = self.place(Place::Global(symbol));
            start.push(on(at, HERE));
        }
        start
    }

    /// Binds the calls of a function through the places that hold it.
    fn find_value_calls(&mut self, unit: u32, frame: u32) -> Result<(), Stop> {
        // Being bound by an outer search: it goes on with what is found.
        match self.by_value.get(&(unit, frame)) {
            Some(None) => return Ok(()),
            Some(Some(stop)) => return Err(*stop),
            None => {}
        }
        self.by_value.insert((unit, frame), None);
        let start = self.holders(unit, frame);
        if start.is_empty() {
            return Ok(());
        }
        let (found, done) = self.calls_from(start);
        for i in found {
            if self.fits(i, unit, frame) {
                self.bind_call(i, unit, frame);
            }
        }
        self.by_value.insert((unit, frame), done.err());
        done
    }

    /// The same for a search that goes on through the calls. Those it does
    /// not find are calls with an unresolved target.
    fn value_callers(&mut self, unit: u32, frame: u32) {
        if self.find_value_calls(unit, frame).is_err() {
            self.lost = true;
            if self.inside == 0 {
                let symbol = self.units[unit as usize].symbol.clone();
                self.callers_lost.insert(symbol);
            }
        }
    }

    /// The calls of what the states hold.
    fn calls_from(&mut self, start: Vec<State>) -> (BTreeSet<u32>, Result<(), Stop>) {
        let mut calls = CallsAt::default();
        // A chain of functions each given to the next.
        if self.inside > MAX_INSIDE {
            return (calls.found, Err(Stop::Places));
        }
        self.inside += 1;
        let done = self.walk(start, MAX_VALUE_STATES, false, Sought::Code, &mut calls);
        self.inside -= 1;
        (calls.found, done)
    }

    /// The function takes the arguments of the call. One it does not take
    /// is not called there, whatever the search says.
    fn fits(&self, i: u32, unit: u32, frame: u32) -> bool {
        let call = &self.value_calls[i as usize];
        let Some((p, skip)) = self.parameters(unit, frame) else {
            return true;
        };
        // A decorator may change what a function takes.
        let plain = frame != 0
            || self.units[unit as usize].def.is_some_and(|d| {
                d.decorator_list.iter().all(|d| {
                    matches!(&d.expression, Expr::Name(n) if matches!(
                        n.id.as_str(),
                        "staticmethod" | "classmethod" | "abstractmethod" | "override"
                    ))
                })
            });
        if call.handed || !plain {
            return true;
        }
        self.fits_after(call, (unit, frame), (p, skip), 0) || self.fits_method(call, unit, frame)
    }

    /// The function takes the arguments of the call after `given` others.
    fn fits_after(
        &self,
        call: &ValueCall<'m>,
        (unit, frame): (u32, u32),
        (p, skip): (&Parameters, usize),
        given: usize,
    ) -> bool {
        let before = self.given_before(unit, frame);
        let (values, named) = (&call.values, &call.named);
        self.takes(values, named, (p, skip), &(given, Vec::new()))
            || before.iter().any(|g| match given {
                0 => self.takes(values, named, (p, skip), g),
                _ => self.takes(values, named, (p, skip), &(g.0 + given, g.1.clone())),
            })
    }

    /// The class of the object the call is on, or the one the called value
    /// was taken from (`area = shape.area`), may hold the function
    /// (`Shape.area = compute_area`), which then gets the object first.
    fn fits_method(&self, call: &ValueCall<'m>, unit: u32, frame: u32) -> bool {
        let Some((p, 0)) = self.parameters(unit, frame) else {
            return false;
        };
        let own = frame == 0 && self.units[unit as usize].family != 0;
        let u = &self.units[unit as usize];
        let held = match (&call.on, u.def) {
            (Some(_), _) => true,
            // `area = lambda self: ...` in a class.
            (None, None) => !self.fits_after(call, (unit, frame), (p, 0), 0),
            (None, Some(_)) => frame == 0 && self.on_classes.holds(&u.symbol),
        };
        !own && held && self.fits_after(call, (unit, frame), (p, 0), 1)
    }

    /// The expression names a class or a module.
    fn not_an_object(&mut self, r: &Reader<'m>, e: &Expr) -> bool {
        match self.dotted_ref(r.unit, e) {
            Some(Ref::Name(s)) => self.families.contains_key(&s),
            Some(Ref::Module(_)) => true,
            _ => false,
        }
    }

    /// A function with the parameters takes the arguments of the call after
    /// those `partial` has given.
    fn takes(
        &self,
        values: &[(bool, Vec<Source>)],
        named: &[(Option<&'m str>, Vec<Source>)],
        (p, skip): (&Parameters, usize),
        before: &Given,
    ) -> bool {
        // A method taken from its class gets the object as an argument.
        (0..=skip).any(|skip| self.takes_after(values, named, (p, skip), before))
    }

    /// The same after exactly the first `skip` parameters.
    fn takes_after(
        &self,
        values: &[(bool, Vec<Source>)],
        named: &[(Option<&'m str>, Vec<Source>)],
        (p, skip): (&Parameters, usize),
        before: &Given,
    ) -> bool {
        let positional = p.posonlyargs.len() + p.args.len();
        let given = values.iter().filter(|v| !v.0).count();
        let starred =
            given < values.len() || named.iter().any(|n| n.0.is_none()) || before.1.contains(&None);
        let given = given + before.0;
        let by_name =
            |name: &str| named.iter().any(|n| n.0 == Some(name)) || before.1.contains(&Some(name));
        let ps = p.posonlyargs.iter().chain(&p.args).skip(skip);
        let known = |n: &str| {
            let ps = p.args.iter().chain(&p.kwonlyargs);
            p.kwarg.is_some() || ps.into_iter().any(|x| x.parameter.name.id.as_str() == n)
        };
        (p.vararg.is_some() || given + skip <= positional)
            && named.iter().filter_map(|n| n.0).all(known)
            && (starred
                || ps
                    .skip(given)
                    .chain(&p.kwonlyargs)
                    .all(|x| x.default.is_some() || by_name(x.parameter.name.id.as_str())))
    }

    /// The parameters before those a call gives arguments to, for a method
    /// that may be held as its class holds it (`f(self, rows)`).
    fn skipped(
        &self,
        values: &[(bool, Vec<Source>)],
        named: &[(Option<&'m str>, Vec<Source>)],
        (p, skip): (&Parameters, usize),
    ) -> usize {
        let none = (0, Vec::new());
        let takes = |skip| self.takes_after(values, named, (p, skip), &none);
        match skip == 1 && !takes(1) && takes(0) {
            true => 0,
            false => skip,
        }
    }

    /// Binds the object a function held by its class is called on.
    fn bind_object(&mut self, unit: u32, frame: u32, p: &Parameters, object: &[Source]) {
        let first = p.posonlyargs.iter().chain(&p.args).next();
        let (name, at) = match (first, &p.vararg) {
            (Some(p), _) => (&p.parameter.name, HERE),
            (None, Some(v)) => (&v.name, Path::one(self.index_key(0))),
            (None, None) => return,
        };
        let to = self.place(Place::Name(unit, frame, name.id.to_string()));
        self.assign(object, to, &at, false);
    }

    /// Binds a call to a function its callee may be.
    fn bind_call(&mut self, i: u32, unit: u32, frame: u32) {
        let around = std::mem::take(&mut self.flows);
        let given = self.given_before(unit, frame);
        let call = self.value_calls[i as usize].clone();
        let u = &self.units[unit as usize];
        let class = (frame == 0 && u.family != 0)
            .then_some(u.def)
            .flatten()
            .filter(|d| matches!(d.name.id.as_str(), "__init__" | "__new__"))
            .map(|_| u.family);
        if call.handed {
            let values: Vec<Vec<Source>> = call.values.iter().map(|v| v.1.clone()).collect();
            self.hand(unit, frame, &values, call.items);
        } else if let Some((p, skip)) = self.parameters(unit, frame) {
            let skip = self.skipped(&call.values, &call.named, (p, skip));
            let method = self.fits_method(&call, unit, frame);
            let mut skips = Vec::new();
            if !method || self.fits_after(&call, (unit, frame), (p, skip), 0) {
                skips.push(skip);
            }
            if method {
                if let Some((_, object)) = &call.on {
                    self.bind_object(unit, frame, p, object);
                }
                skips.push(skip + 1);
            }
            for skip in skips {
                self.bind_arguments(unit, frame, p, skip, &call.values, &call.named);
                for n in Self::counts(&given) {
                    self.bind_arguments(unit, frame, p, skip + n, &call.values, &call.named);
                }
            }
        }
        if class.is_none() {
            let from = self.result_of(unit, frame);
            self.assign(&Self::at(from, HERE), call.result, &HERE, false);
        }
        self.flows = around;
    }

    /// Binds a call to a class its callee may be.
    fn bind_class(&mut self, i: u32, class: &str, family: u32) {
        let call = self.value_calls[i as usize].clone();
        let own = Place::Instance(family);
        let own = self.place(own);
        let new = Self::at(own, HERE);
        self.hold(&new, call.result, &HERE, false);
        let makers = self.methods_named(family, &["__init__", "__new__"]);
        if makers.is_empty() {
            if !call.handed {
                let around = std::mem::take(&mut self.flows);
                self.fields(&call.values, &call.named, class, family);
                self.flows = around;
            }
            return;
        }
        for u in makers {
            if let Some(first) = self.units[u as usize].def.and_then(first_param) {
                let to = self.place(Place::Name(u, 0, first.to_owned()));
                self.hold(&new, to, &HERE, false);
            }
            self.bind_call(i, u, 0);
        }
    }

    /// Binds the calls of the classes of a family through the places that
    /// hold a class.
    fn find_class_calls(&mut self, family: u32) -> Result<(), Stop> {
        let key = (u32::MAX, family);
        match self.by_value.get(&key) {
            Some(None) => return Ok(()),
            Some(Some(stop)) => return Err(*stop),
            None => {}
        }
        self.by_value.insert(key, None);
        let mut done = Ok(());
        for class in self.classes.get(&family).cloned().unwrap_or_default() {
            let last = class.rsplit('.').next().unwrap_or(&class);
            if !self.is_value(last, &class) {
                continue;
            }
            let at = self.place(Place::Global(class.clone()));
            let (found, end) = self.calls_from(vec![State {
                at,
                path: HERE,
                way: Way::On(None),
                call: None,
            }]);
            for i in found {
                self.bind_class(i, &class, family);
            }
            done = done.and(end);
        }
        self.by_value.insert(key, done.err());
        done
    }

    /// Binds a call to what its callee holds.
    fn find_callees(&mut self, i: u32) {
        if self.inside > MAX_INSIDE || !self.callees.insert(i) {
            return;
        }
        // Few arguments of code outside the analyzed code are functions, and
        // what it does with them is not known anyway.
        let handed = self.value_calls[i as usize].handed;
        let method = self.value_calls[i as usize].method;
        // Few methods have the name: all of them, when the object is not
        // known.
        let few: Vec<u32> = method
            .filter(|m| !BUILTIN_METHODS.contains(m))
            .and_then(|m| self.named.get(m))
            .into_iter()
            .flatten()
            .copied()
            .filter(|u| {
                let u = &self.units[*u as usize];
                u.family != 0 && !u.outside_scope
            })
            .collect();
        let few = Some(few).filter(|us| (1..=MAX_BY_NAME).contains(&us.len()));
        let most = if handed {
            MAX_HANDED_STATES
        } else if few.is_some() {
            MAX_NAMED_STATES
        } else {
            MAX_CALLEE_STATES
        };
        let start = self.callee_at[i as usize].clone();
        // What is not found stays a call with an unresolved target, which the
        // report counts.
        let around = std::mem::replace(&mut self.any_class, false);
        let (mut functions, classes, known) = self.callees_from(&start, method, most);
        if std::mem::replace(&mut self.any_class, around) {
            self.callees_any.insert(i);
        }
        if let (false, Some(us)) = (known, few) {
            functions.extend(us.into_iter().map(|u| (u, 0)));
        } else if !known && !handed {
            self.callees_lost.insert(i);
        }
        for (u, frame) in functions {
            if self.fits(i, u, frame) {
                self.bind_call(i, u, frame);
            }
        }
        for c in classes {
            let f = self.families[&c];
            self.bind_class(i, &c, f);
        }
    }

    /// The functions (with the offset of a lambda) and classes that may be
    /// at some paths of places, and whether all of them are found; with a
    /// method, the methods by that name of the objects there.
    fn callees_from(
        &mut self,
        start: &[(u32, Path)],
        method: Option<&str>,
        most: usize,
    ) -> (BTreeSet<(u32, u32)>, BTreeSet<String>, bool) {
        let start = start
            .iter()
            .map(|(at, path)| State {
                at: *at,
                path: *path,
                way: Way::Back(0),
                call: None,
            })
            .collect();
        let mut found = CalleeSet::default();
        self.inside += 1;
        let around = std::mem::replace(&mut self.lost, false);
        let mut callees = CalleesAt(method, &mut found);
        let done = self.walk(start, most, true, Sought::Code, &mut callees);
        if let Some(k) = self.ended.take() {
            // The search has come to more than it may have: the callees that
            // are there are the same for all that do.
            let key = (k, method.map(str::to_owned));
            let there = match self.near.get(&key) {
                Some(known) => known.clone(),
                None => {
                    let mut there = CalleeSet::default();
                    let part = self.parts[k as usize].clone();
                    for s in &part.near {
                        let s = self.state(s);
                        self.callee_at(&s, method, &mut there);
                    }
                    let there = Rc::new(there);
                    self.near.insert(key, there.clone());
                    there
                }
            };
            found.functions.extend(&there.functions);
            found.classes.extend(there.classes.iter().cloned());
        }
        self.inside -= 1;
        let lost = std::mem::replace(&mut self.lost, around);
        (found.functions, found.classes, done.is_ok() && !lost)
    }

    /// Adds what the object of a state may be a callee of.
    fn callee_at(&mut self, s: &State, method: Option<&str>, found: &mut CalleeSet) {
        let CalleeSet { functions, classes } = found;
        self.given |= self.is_bare(s.at);
        let keys = s.path.keys();
        let family = |a: &Self| match &a.place_list[s.at as usize] {
            Place::Instance(f) => *f,
            Place::Global(c) if a.families.contains_key(c) => a.families[c],
            _ => a.instances.get(&s.at).copied().unwrap_or(0),
        };
        if let Some(name) = method {
            let family = match &self.place_list[s.at as usize] {
                Place::Given(f) if keys.iter().all(|k| k & ATTR == 0) => *f,
                _ if s.path.least() == 0 => family(self),
                _ => 0,
            };
            if family != 0 {
                let us = self.methods_named(family, &[name]);
                functions.extend(us.into_iter().map(|u| (u, 0)));
            }
            return;
        }
        if let [key] = keys
            && key & ATTR != 0
            && *key != DEEP
        {
            let family = family(self);
            if family != 0 {
                let name = &self.text_list[(key & !ATTR) as usize];
                let us = self.methods_named(family, &[name.as_str()]);
                functions.extend(us.into_iter().map(|u| (u, 0)));
            }
        }
        if s.path.least() > 0 {
            return;
        }
        // An object that is called.
        if !matches!(self.place_list[s.at as usize], Place::Global(_)) {
            let family = family(self);
            if family != 0 {
                let us = self.methods_named(family, &["__call__"]);
                // Too deep in other objects to tell whether it is this one.
                match keys.is_empty() {
                    true => functions.extend(us.into_iter().map(|u| (u, 0))),
                    false => self.lost |= !us.is_empty(),
                }
            }
        }
        match &self.place_list[s.at as usize] {
            // A method taken from an object.
            Place::Method(f, m) => {
                let us: Vec<u32> = match (f, m.strip_suffix('*')) {
                    // By a computed name: any method that starts so.
                    (f, Some(start)) => self.methods_from(*f, start),
                    (0, None) => self
                        .named
                        .get(m.as_str())
                        .into_iter()
                        .flatten()
                        .copied()
                        .filter(|u| self.units[*u as usize].family != 0)
                        .collect(),
                    (f, None) => self.methods_named(*f, &[m.as_str()]),
                };
                let most = match m.ends_with('*') {
                    true => super::MAX_KNOWN_TARGETS,
                    false => MAX_BY_NAME,
                };
                if us.len() > most || us.is_empty() && m.ends_with('*') {
                    self.lost = true;
                } else {
                    functions.extend(us.into_iter().map(|u| (u, 0)));
                }
            }
            Place::Global(n) => {
                if self.families.contains_key(n) {
                    classes.insert(n.clone());
                } else {
                    functions.extend(self.units_of(n).into_iter().map(|u| (u, 0)));
                }
            }
            Place::Name(u, at, n) if n.is_empty() => {
                functions.insert((*u, *at));
            }
            Place::Name(u, 0, n) => {
                functions.extend(
                    self.units[*u as usize]
                        .nested
                        .iter()
                        .filter(|f| {
                            self.units[**f as usize]
                                .def
                                .is_some_and(|d| d.name.id.as_str() == n)
                        })
                        .map(|f| (*f, 0)),
                );
            }
            _ => {}
        }
    }

    /// What a call without a target in the call graph may call.
    pub(super) fn callees(&mut self, caller: &str, source: &Span) -> Option<Callees> {
        let at = self.call_at(caller, source)?;
        let asked = self.asked.get(&at)?.clone();
        Some(self.called_by(asked))
    }

    /// The functions a call of code outside the analyzed code may get at a
    /// slot, by their symbols, with how many of their first parameters the
    /// object they are taken from gives.
    pub(super) fn handed(
        &mut self,
        caller: &str,
        source: &Span,
        slot: &str,
    ) -> Vec<(String, usize)> {
        let Some(at) = self.call_at(caller, source) else {
            return Vec::new();
        };
        let given = self.given_to.get(&at).into_iter().flatten();
        let Some((_, asked, called)) = given.into_iter().find(|(s, ..)| s == slot) else {
            return Vec::new();
        };
        let (method, called) = (asked.method, *called);
        let found = self.called_by(asked.clone());
        let mut out = Vec::new();
        for symbol in found.symbols {
            let Some(u) = self.unit_of.get(&symbol).map(|u| &self.units[*u as usize]) else {
                continue;
            };
            let Some(def) = u.def.filter(|_| !u.outside_scope) else {
                continue;
            };
            // The method by the name, or what is called whatever it is.
            let named = u.family != 0 && method == Some(def.name.id.as_str());
            if !is_property(def) && (named || called && found.known) {
                let bound = u.family != 0 && !has_decorator(def, "staticmethod");
                // `shape.area` of `Shape.area = compute_area`.
                let on_class = u.family == 0
                    && method.is_some_and(|m| self.on_classes.has(m) && m != def.name.id.as_str())
                    && self.on_classes.holds(&symbol);
                if on_class {
                    out.push((symbol.clone(), 1));
                }
                out.push((symbol, usize::from(bound)));
            }
        }
        out
    }

    /// The function a call is in, which is read, and where the call is.
    fn call_at(&mut self, caller: &str, source: &Span) -> Option<(u32, [u64; 4])> {
        let unit = self.unit_of.get(caller).copied().or_else(|| {
            let module = *self.module_at.get(source.path.as_str())?;
            self.module_unit.get(module).copied()
        })?;
        self.read_unit(unit);
        let at = [
            source.start_line,
            source.start_column,
            source.end_line,
            source.end_column,
        ];
        Some((unit, at))
    }

    fn called_by(&mut self, asked: Asked<'m>) -> Callees {
        self.allow();
        self.bind_adders();
        self.given = false;
        self.any_class = false;
        self.until = MAX_STEPS.min(self.steps + self.patient(MAX_CALLEE_STEPS));
        let (mut functions, mut classes, mut known) =
            self.callees_from(&asked.held, asked.method, MAX_ASKED_STATES);
        if let Some(m) = asked.method
            && (self.stored.contains(m) || self.properties.contains_key(m))
        {
            // A function an object holds (`x.callback = f`).
            let key = Path::one(self.attr_key(m));
            let held: Vec<(u32, Path)> = asked
                .held
                .iter()
                .map(|(at, p)| (*at, p.then(&key)))
                .collect();
            // Set through an object of any class (`r.callback = f`).
            let families: BTreeSet<u32> = asked
                .held
                .iter()
                .map(|(at, p)| match p.len() {
                    0 => self.instances.get(at).copied().unwrap_or(0),
                    _ => 0,
                })
                .collect();
            // Given by a property.
            let given: Vec<u32> = self
                .properties
                .get(m)
                .into_iter()
                .flatten()
                .copied()
                .filter(|u| {
                    families.contains(&0) || families.contains(&self.units[*u as usize].family)
                })
                .collect();
            let mut held = held;
            for f in families {
                held.push((self.place(Place::Attr(f, m.to_owned())), HERE));
            }
            for u in given {
                held.push((self.place(Place::Return(u)), HERE));
            }
            let (f, c, all) = self.callees_from(&held, None, MAX_ASKED_STATES);
            functions.extend(f);
            classes.extend(c);
            known &= all;
        }
        let mut out = Callees {
            symbols: classes,
            known: known && !asked.unknown,
            given: self.given && known && !asked.unknown || self.any_class,
        };
        let mut units = asked.units;
        units.extend(functions.iter().filter(|(_, at)| *at == 0).map(|(u, _)| *u));
        let mut made: BTreeSet<u32> = asked.families;
        let named = std::mem::take(&mut out.symbols);
        for c in named.into_iter().chain(asked.class) {
            match self.constructors(&c) {
                Some((run, all)) => {
                    units.extend(run);
                    out.symbols.extend(all);
                }
                None => {
                    made.extend(self.families.get(&c));
                    out.symbols.insert(c);
                }
            }
        }
        for f in made {
            units.extend(self.methods_named(f, &["__init__", "__new__"]));
            out.symbols
                .extend(self.classes.get(&f).into_iter().flatten().cloned());
        }
        for u in units {
            out.symbols.insert(self.units[u as usize].symbol.clone());
        }
        out
    }

    /// What a call of a class runs: the first `__init__` and `__new__` in the
    /// order Python looks for them. And the class with its bases, whose
    /// fields it sets. None for a name that may stand for several classes.
    fn constructors(&self, class: &str) -> Option<(Vec<u32>, Vec<String>)> {
        let record = self.enums.records.get(class)?;
        let several =
            |(own, all): (&String, &Vec<String>)| own == class || all.iter().any(|t| t == class);
        if self.enums.records.contains_key(&format!("{class}#2"))
            || self.several.iter().any(several)
        {
            return None;
        }
        let bases = record.bases.iter().map(String::as_str);
        let order: Vec<&str> = std::iter::once(class).chain(bases).collect();
        let first = |name: &str| {
            let mut defs = order.iter().map(|c| format!("{c}.{name}"));
            defs.find_map(|m| self.unit_of.get(&m).copied())
        };
        let run = ["__init__", "__new__"].into_iter().filter_map(first);
        let run = run.collect();
        Some((run, order.into_iter().map(str::to_owned).collect()))
    }

    /// Where a function is called that code outside the analyzed code has
    /// wrapped in an object a module or a class holds
    /// (`run = partial(work, 1)`).
    pub(super) fn calls_of_wrapped(&mut self, symbol: &str) -> Vec<Span> {
        let Some(&unit) = self.unit_of.get(symbol) else {
            return Vec::new();
        };
        self.until = MAX_STEPS.min(self.steps + self.patient(MAX_CALLEE_STEPS));
        let start = self.holders(unit, 0);
        let (found, _) = self.calls_from(start);
        let found = found.into_iter().filter(|i| self.fits(*i, unit, 0));
        found
            .filter(|i| !self.value_calls[*i as usize].handed || self.by_name.contains(i))
            .map(|i| &self.value_calls[i as usize])
            .filter(|c| !self.units[c.unit as usize].outside_scope)
            .map(|c| self.units[c.unit as usize].code.span(c.range))
            .collect()
    }

    /// What the calls of `add = rows.append` add to `rows`, and those of
    /// `get = rows.get` give of it.
    fn bind_adders(&mut self) {
        for u in std::mem::take(&mut self.adder_units) {
            self.read_unit(u);
        }
        let mut adders: Vec<((u32, u32), Adder)> = self.adders.drain().collect();
        adders.sort_unstable_by_key(|a| a.0);
        for ((unit, offset), (objects, name)) in adders {
            let at = self.place(Place::Name(unit, offset, String::new()));
            let (found, _) = self.calls_from(vec![State {
                at,
                path: HERE,
                way: Way::On(None),
                call: None,
            }]);
            for i in found {
                let call = self.value_calls[i as usize].clone();
                let code = self.units[call.unit as usize].code;
                let s = code.span(call.range);
                let span = [s.start_line, s.start_column, s.end_line, s.end_column];
                if flow::changer(name).is_some() {
                    let to = self.added_to.entry((call.unit, span)).or_default();
                    to.extend(&objects);
                }
                let gives = name == "partial" || flow::giver(name).is_some();
                for (at, path) in objects.iter().filter(|_| gives) {
                    let held = Self::at(*at, *path);
                    self.add_load(
                        *at,
                        Load {
                            unit: call.unit,
                            offset: call.range.start().to_u32(),
                            attr: Some(CALL),
                            path: path.then(&Path::one(ANY)),
                            does: Use::Read,
                        },
                    );
                    let given = match name {
                        // What a function of other code gives of what it gets.
                        "partial" => {
                            let mut given = self.load(&held, ANY);
                            given.extend(self.load(&given, ANY));
                            given
                        }
                        "copy" | "__iter__" => Self::same_items(&held),
                        "popitem" | "values" => Self::under(&self.load(&held, ANY), ANY),
                        // Pairs, each with the value in it.
                        "items" => Self::under(&Self::under(&self.load(&held, ANY), ANY), ANY),
                        _ => self.load(&held, ANY),
                    };
                    self.hold(&given, call.result, &HERE, false);
                }
                let mut from: Vec<Source> = Vec::new();
                if flow::adder(name).is_none() {
                    continue;
                }
                let given = call.values.iter().map(|(starred, v)| (None, *starred, v));
                let named = call.named.iter().map(|(n, v)| (*n, false, v));
                for (key, starred, v) in given.chain(named) {
                    // The method itself, given to code that calls it.
                    if call.handed && v.iter().any(|h| h.at == at && h.from.len() == 0) {
                        continue;
                    }
                    let key = match key {
                        Some(k) if name == "update" => self.text(k),
                        _ => ANY,
                    };
                    let mut all = Vec::new();
                    if !starred {
                        all.push(v.clone());
                    }
                    if starred || call.items {
                        all.push(self.load(v, ANY));
                    }
                    for v in all {
                        match name {
                            "extend" | "extendleft" | "update" if key == ANY => {
                                from.extend(Self::same_items(&v));
                            }
                            _ => from.extend(Self::under(&v, key)),
                        }
                    }
                }
                for (at, path) in &objects {
                    self.hold(&from, *at, path, true);
                }
            }
        }
    }

    /// The reads of the calls of `attrgetter("rate")` held in variables.
    fn bind_getters(&mut self) -> Result<(), Stop> {
        let mut done = Ok(());
        for u in std::mem::take(&mut self.getter_units) {
            if !self.units[u as usize].outside_scope {
                self.read_unit(u);
            }
        }
        let mut getters: Vec<((u32, u32), Vec<Path>)> = self.getters.drain().collect();
        getters.sort_unstable_by_key(|g| g.0);
        for ((unit, offset), keys) in getters {
            let at = self.place(Place::Name(unit, offset, String::new()));
            let (found, end) = self.calls_from(vec![State {
                at,
                path: HERE,
                way: Way::On(None),
                call: None,
            }]);
            done = done.and(end);
            for i in found {
                let call = self.value_calls[i as usize].clone();
                for ((_, from), seen) in call.values.iter().zip(&call.seen) {
                    let inner = if call.items { Path::one(ANY) } else { HERE };
                    for h in from.iter().filter(|h| h.to.len() == 0) {
                        for k in &keys {
                            let path = h.from.then(&inner).then(k);
                            let (offset, attr) = *seen;
                            self.add_load(
                                h.at,
                                Load {
                                    unit: call.unit,
                                    offset,
                                    attr,
                                    path,
                                    does: Use::Read,
                                },
                            );
                            self.hold(&Self::at(h.at, path), call.result, &HERE, false);
                            // An attribute of a class of the analyzed code.
                            let Some(name) = k.keys().first().filter(|k| *k & ATTR != 0) else {
                                continue;
                            };
                            let name = self.text_list[(name & !ATTR) as usize].clone();
                            if !self.stored.contains(name.as_str()) {
                                continue;
                            }
                            let at = self.place(Place::Attr(0, name));
                            let path = k.after(1);
                            self.add_load(
                                at,
                                Load {
                                    unit: call.unit,
                                    offset,
                                    attr,
                                    path,
                                    does: Use::Read,
                                },
                            );
                            self.hold(&Self::at(at, path), call.result, &HERE, false);
                        }
                    }
                }
            }
        }
        done
    }

    /// The object a call of a function outside the analyzed code gives.
    fn outside_function(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        symbol: &str,
        last: &str,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let args = &c.arguments.args;
        let first = args.first();
        if last == "import_module" {
            let offset = c.range().start().to_u32();
            return self.whole_module(r, module_named(first), offset, Some(CALL), path, does);
        }
        if symbol == "os.getenv" {
            let at = self.place(Place::Global("os.environ".to_owned()));
            let key = first.map_or(ANY, |k| self.key(k));
            let offset = c.range().start().to_u32();
            let path = Path::one(key).then(&path);
            self.see(r, at, offset, Some(CALL), path, Use::Read);
            return Self::at(at, path);
        }
        if matches!(last, "asdict" | "astuple")
            && let Some((x, _)) = flow::whole_object(c)
        {
            let held = self.found_at(r, x);
            if self.family_of(r, x, &held) != 0 {
                self.all(r, &args[1..]);
                self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
                return self.as_dict(r, (x, (c.range().start().to_u32(), CALL)), path);
            }
        }
        if NEW_CONTAINER.contains(&last) {
            let mut out = Vec::new();
            for a in args {
                if SAME_KEYS.contains(&last) && !matches!(a, Expr::Starred(_)) {
                    out.extend(self.copied(r, a, path, does));
                    if OF_PAIRS.contains(&last) {
                        out.extend(self.of_pairs(r, a, path, does));
                    }
                    if last == "copy" {
                        // Of a class of the analyzed code: attributes are
                        // found by the class.
                        let held = self.found_at(r, a);
                        let objects = held.iter().filter(|h| {
                            matches!(self.place_list[h.at as usize], Place::Instance(_))
                                || self.instances.contains_key(&h.at)
                        });
                        let objects: Vec<Source> = objects.copied().collect();
                        out.extend(path.keys().iter().fold(objects, |x, k| self.load(&x, *k)));
                    }
                    continue;
                }
                let inner = matches!(a, Expr::Starred(_)) || last == "from_iterable";
                let from = if inner {
                    Path::of(&[ANY, ANY])
                } else {
                    Path::one(ANY)
                };
                out.extend(self.view(r, a, from, Path::one(ANY), path, does));
            }
            for k in &c.arguments.keywords {
                match &k.arg {
                    Some(n) if SAME_KEYS.contains(&last) => {
                        let key = self.text(n.id.as_str());
                        out.extend(self.view(r, &k.value, HERE, Path::one(key), path, does));
                    }
                    _ => self.read(r, &k.value),
                }
            }
            return out;
        }
        // The items of iterators over several values.
        let row = match last {
            "zip_longest" | "product" => Some(None),
            "permutations"
            | "combinations"
            | "pairwise"
            | "batched"
            | "combinations_with_replacement" => Some(Some(Path::of(&[ANY, ANY]))),
            "groupby" if symbol == "itertools.groupby" => {
                let group = self.index_key(1);
                Some(Some(Path::of(&[ANY, group, ANY])))
            }
            _ => None,
        };
        if let Some(to) = row {
            let mut out = Vec::new();
            for (i, a) in args.iter().enumerate() {
                let to = match to {
                    Some(to) if i == 0 => to,
                    Some(_) => {
                        self.read(r, a);
                        continue;
                    }
                    None if args.iter().any(|a| matches!(a, Expr::Starred(_))) => {
                        Path::of(&[ANY, ANY])
                    }
                    None => Path::of(&[ANY, self.index_key(i)]),
                };
                out.extend(self.view(r, a, Path::one(ANY), to, path, does));
            }
            self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
            return out;
        }
        if symbol == "itertools.repeat"
            && let Some(a) = first
        {
            return self.view(r, a, HERE, Path::one(ANY), path, does);
        }
        if matches!(last, "ref" | "WeakMethod")
            && symbol.starts_with("weakref")
            && let Some(a) = first
        {
            let call = self.text("()");
            return self.view(r, a, HERE, Path::one(call), path, does);
        }
        if matches!(last, "replace" | "evolve" | "assoc")
            && let Some(a) = first
            && !c.arguments.keywords.is_empty()
        {
            return self.changed_copy(r, c, a, path, does);
        }
        if last == "defaultdict" {
            let mut out = Vec::new();
            if let Some(f) = first {
                self.read(r, f);
            }
            for a in args.iter().skip(1) {
                out.extend(self.view(r, a, Path::one(ANY), Path::one(ANY), path, does));
            }
            for k in &c.arguments.keywords {
                let key = k.arg.as_ref().map(|n| self.text(n.id.as_str()));
                let (from, to) = match key {
                    Some(key) => (HERE, Path::one(key)),
                    None => (Path::one(ANY), Path::one(ANY)),
                };
                out.extend(self.view(r, &k.value, from, to, path, does));
            }
            return out;
        }
        let copies = ["pickle.", "cloudpickle.", "dill.", "copy."]
            .iter()
            .any(|m| symbol.starts_with(m));
        if (SAME_ARGUMENT.contains(&last)
            || copies
            || matches!(
                symbol,
                "asyncio.run" | "weakref.proxy" | "anyio.run" | "csv.writer"
            ))
            && let Some(a) = if last == "cast" { args.get(1) } else { first }
        {
            for (i, x) in args.iter().enumerate() {
                if !std::ptr::eq(x, a) && i < 4 {
                    self.read(r, x);
                }
            }
            for k in &c.arguments.keywords {
                self.read(r, &k.value);
            }
            return self.sources(r, a, path, does);
        }
        // `heappush(heap, item)`, `insort(items, x)`, `iadd(items, more)`.
        if let Some((to, _)) = flow::added(c)
            && first.is_some_and(|f| std::ptr::eq(f, to))
        {
            let given = args.last().filter(|v| !std::ptr::eq(*v, to));
            let all = matches!(last, "iadd" | "iconcat" | "ior" | "extend" | "update");
            for a in &args[1..] {
                if given.is_none_or(|v| !std::ptr::eq(v, a)) {
                    self.read(r, a);
                }
            }
            let from = match given {
                Some(v) if all => self.copied(r, v, HERE, Use::Read),
                Some(v) => Self::under(&self.sources(r, v, HERE, Use::Read), ANY),
                None => Vec::new(),
            };
            self.sources(r, to, HERE, Use::Read);
            for h in self.found_at(r, to) {
                if h.to.len() == 0 {
                    self.assign(&from, h.at, &h.from, true);
                }
            }
            return match last {
                "iadd" | "iconcat" | "ior" => self.sources(r, to, path, does),
                "heappushpop" | "heapreplace" => {
                    self.sources(r, to, Path::one(ANY).then(&path), does)
                }
                _ => Vec::new(),
            };
        }
        if matches!(last, "heappop" | "choice" | "gather")
            && let Some(a) = first
        {
            if last == "gather" {
                let starred = args.iter().any(|a| matches!(a, Expr::Starred(_)));
                let mut out = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    out.extend(match a {
                        Expr::Starred(s) => {
                            self.view(r, &s.value, Path::one(ANY), Path::one(ANY), path, does)
                        }
                        a => {
                            let key = if starred { ANY } else { self.index_key(i) };
                            self.view(r, a, HERE, Path::one(key), path, does)
                        }
                    });
                }
                return out;
            }
            return self.sources(r, a, Path::one(ANY).then(&path), does);
        }
        self.all(r, args);
        self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
        // A function that by its name gives an object it keeps
        // (`get_settings()`, `logging.getLogger(name)`): every call of it
        // may give the same one. Others make a new object.
        let lower = last.to_ascii_lowercase();
        let class = last.chars().next().is_some_and(char::is_uppercase);
        let keeps = [
            "get", "current", "active", "default", "instance", "shared", "gcf", "gca",
        ]
        .iter()
        .any(|w| lower.starts_with(w));
        let request = ["requests.", "httpx.", "urllib"]
            .iter()
            .any(|m| symbol.starts_with(m));
        if keeps && !class && !request && !NEW_EACH_TIME.contains(&last) {
            // One for each first argument.
            let key = match first {
                None if c.arguments.keywords.is_empty() => self.text("()"),
                Some(e) => match self.key(e) {
                    ANY => match self.dotted_ref(r.unit, e) {
                        Some(Ref::Name(s))
                            if self.families.contains_key(&s) || self.outside(&s) =>
                        {
                            self.text(&s)
                        }
                        _ => ANY,
                    },
                    k => k,
                },
                None => ANY,
            };
            let at = self.place(Place::Global(format!("{symbol}()")));
            return Self::at(at, Path::one(key).then(&path));
        }
        if class && !PLAIN_DATA.contains(&last) {
            let held = self.kept_of(r, args, &c.arguments.keywords);
            let out = path.keys().iter().fold(held, |x, k| self.load(&x, *k));
            self.result_read(r, c, &out, does);
            return out;
        }
        Vec::new()
    }

    /// See `kept_arguments`.
    fn kept_of(
        &mut self,
        r: &mut Reader<'m>,
        args: &'m [Expr],
        keywords: &'m [ruff_python_ast::Keyword],
    ) -> Vec<Source> {
        let values: Vec<(bool, Vec<Source>)> = args
            .iter()
            .map(|a| match a {
                Expr::Starred(s) => (true, self.found_at(r, &s.value)),
                a => (false, self.found_at(r, a)),
            })
            .collect();
        let named: Vec<(Option<&'m str>, Vec<Source>)> = keywords
            .iter()
            .map(|k| {
                let from = self.found_at(r, &k.value);
                (k.arg.as_ref().map(|n| n.id.as_str()), from)
            })
            .collect();
        self.kept_arguments(&values, &named)
    }

    /// `super().__init__(rows)` and `dict.__init__(self, rows)` of a class
    /// with a base of other code, which may keep what it is given.
    fn outside_constructor(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        of_super: bool,
        dotted: Option<&Ref>,
    ) -> bool {
        let family = self.units[r.unit as usize].family;
        let classes = self.classes.get(&family);
        if family == 0
            || !of_super && !matches!(dotted, None | Some(Ref::Builtin | Ref::Name(_)))
            || !classes.is_some_and(|c| c.iter().any(|c| self.from_outside.contains(c)))
        {
            return false;
        }
        let args = &c.arguments.args;
        let own = self.units[r.unit as usize].def.and_then(first_param);
        let given = match (of_super, args.first()) {
            (true, _) => &args[..],
            (false, Some(Expr::Name(n))) if own == Some(n.id.as_str()) => &args[1..],
            _ => return false,
        };
        let Some(own) = own.and_then(|n| self.local(r, n)) else {
            return false;
        };
        self.all(r, args);
        self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
        let held = self.kept_of(r, given, &c.arguments.keywords);
        self.assign(&held, own, &HERE, true);
        true
    }

    /// `replace(config, rate=v)`: like the object, with other attributes.
    fn changed_copy(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        object: &'m Expr,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let mut out = self.sources(r, object, path, does);
        let held = self.found_at(r, object);
        let family = self.family_of(r, object, &held);
        for k in &c.arguments.keywords {
            let Some(n) = &k.arg else {
                self.read(r, &k.value);
                continue;
            };
            let from = self.sources(r, &k.value, HERE, Use::Pass);
            let at = self.place(Place::Attr(family, n.id.to_string()));
            self.assign(&from, at, &HERE, false);
            let key = self.text(n.id.as_str());
            out.extend(self.view(r, &k.value, HERE, Path::one(key), path, does));
        }
        out
    }

    /// `getattr(x, "rate", 0)`, `x.__getattribute__("rate")`.
    fn named_attribute(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let Some((object, name, default)) = flow::get_call(c) else {
            self.all(r, &c.arguments.args);
            return Vec::new();
        };
        let mut out = match name {
            Expr::StringLiteral(s) => {
                let attr = s.value.to_str();
                let seen = (c.range().start().to_u32(), self.text(attr));
                self.sources(r, object, HERE, Use::Look);
                self.attribute_of(r, object, attr, seen, path, does)
            }
            // Any attribute of the object.
            name => {
                let start = literal_start(name);
                let own = self.found_at(r, object);
                let family = self.family_of(r, object, &own);
                let mut out = self.sources(r, object, Path::one(ANY).then(&path), Use::Read);
                let like = names::like(&self.units[r.unit as usize].code.ast.body, name);
                let seen = (c.range().start().to_u32(), CALL);
                out.extend(self.any_attribute(r, (object, seen), like, path, does));
                if family != 0 || !start.is_empty() {
                    let named = (family, format!("{start}*"));
                    let at = self.place(Place::Method(family, named.1.clone()));
                    out.extend(Self::at(at, path));
                    self.taken.insert(named);
                }
                out
            }
        };
        if let Some(d) = default {
            out.extend(self.sources(r, d, path, does));
        }
        out
    }

    /// What the attributes of an object with such names hold.
    fn any_attribute(
        &mut self,
        r: &mut Reader<'m>,
        (object, seen): (&'m Expr, (u32, u32)),
        like: Option<Like>,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        // What a class has is found by where it is.
        let module = &self.units[r.unit as usize].code.ast.body;
        if super::class_like(object) || names::holds_class(module, object) {
            return Vec::new();
        }
        let held = self.found_at(r, object);
        let module = |h: &Source| matches!(self.place_list[h.at as usize], Place::Module(_));
        if held.iter().any(module) {
            return Vec::new();
        }
        let family = match (self.family_of(r, object, &held), &like) {
            // Any attribute of an object from elsewhere tells nothing.
            (0, None) => match self.object(&held, true) {
                0 => return Vec::new(),
                o => o,
            },
            (0, Some(_)) => self.object(&held, false),
            (f, _) => f,
        };
        let mut out = Vec::new();
        let names = match &like {
            Some(Like::OneOf(names)) => names.iter().cloned().collect(),
            like => vec![Like::pattern(like.as_ref())],
        };
        for name in names {
            let at = self.place(Place::Attr(family, name));
            self.see(r, at, seen.0, Some(seen.1), path, does);
            out.extend(Self::at(at, path));
        }
        out
    }

    /// The number of an object for `Place::Attr`, 0 when it is not known
    /// where it comes from; with `found`, it is of the classes that are
    /// found only.
    fn object(&mut self, held: &[Source], found: bool) -> u32 {
        if held.is_empty() || held.iter().any(|h| h.at == 0 || h.to.len() > 0) {
            return 0;
        }
        let mut at: Vec<(u32, Path)> = held.iter().map(|h| (h.at, h.from)).collect();
        at.sort_unstable_by(|a, b| (a.0, a.1.keys()).cmp(&(b.0, b.1.keys())));
        at.dedup();
        let key = (at, found);
        if let Some(i) = self.object_of.get(&key) {
            return *i;
        }
        let i = OBJECT | self.objects.len() as u32;
        self.object_of.insert(key.clone(), i);
        self.objects.push(Object {
            at: key.0,
            found,
            asked: false,
            sure: false,
            some: BTreeSet::new(),
            families: None,
        });
        i
    }

    /// Whether an object of one family may be of the other.
    fn may_be(&self, f: u32, g: u32) -> bool {
        let of = |f: u32| match f & OBJECT {
            0 => None,
            _ => Some(&self.objects[(f & !OBJECT) as usize].families),
        };
        match (of(f), of(g)) {
            _ if f == 0 || g == 0 || f == g => true,
            (Some(None), _) | (_, Some(None)) => true,
            (Some(Some(fs)), None) => fs.contains(&g),
            (None, Some(Some(gs))) => gs.contains(&f),
            (Some(Some(fs)), Some(Some(gs))) => !fs.is_disjoint(gs),
            (None, None) => false,
        }
    }

    /// Looks for the classes of the objects an attribute is read from.
    fn find_objects(&mut self, name: &str) {
        if self.inside > MAX_INSIDE {
            return;
        }
        let any = self.any_attrs.iter();
        let list = self.attr_places.get(name);
        let list = list.map(|l| &self.attr_lists[*l as usize]);
        let all = any.chain(list.into_iter().flatten());
        let ask: Vec<usize> = all
            .filter_map(|p| match &self.place_list[*p as usize] {
                Place::Attr(f, n) if f & OBJECT != 0 => {
                    let i = (f & !OBJECT) as usize;
                    (Like::in_pattern(n, name) && !self.objects[i].asked).then_some(i)
                }
                _ => None,
            })
            .collect();
        for i in ask {
            self.find_object(i);
        }
    }

    /// Looks for the classes of an object an attribute is read from.
    fn find_object(&mut self, i: usize) {
        if self.inside > MAX_INSIDE || std::mem::replace(&mut self.objects[i].asked, true) {
            return;
        }
        let start = self.objects[i].at.clone();
        let around = std::mem::replace(&mut self.any_class, false);
        let given = std::mem::replace(&mut self.given, false);
        let (families, known) = self.families_from(&start, MAX_CALLEE_STATES);
        let given = std::mem::replace(&mut self.given, given);
        let any = std::mem::replace(&mut self.any_class, around);
        let object = &mut self.objects[i];
        object.sure = known && !given && !any;
        self.same_changes += 1;
        object.some.clone_from(&families);
        object.families = match object.found {
            // One of any module, by a computed name.
            true if any => Some(BTreeSet::new()),
            true => Some(families),
            false => object.sure.then_some(families),
        };
    }

    /// The families of the objects that may be at some paths of places, and
    /// whether all are found.
    fn families_from(&mut self, start: &[(u32, Path)], most: usize) -> (BTreeSet<u32>, bool) {
        let start = start
            .iter()
            .map(|(at, path)| State {
                at: *at,
                path: *path,
                way: Way::Back(0),
                call: None,
            })
            .collect();
        let mut found = BTreeSet::new();
        self.inside += 1;
        let around = std::mem::replace(&mut self.lost, false);
        let done = self.walk(start, most, true, Sought::Code, &mut FamiliesAt(&mut found));
        let ended = self.ended.take().is_some();
        self.inside -= 1;
        let lost = std::mem::replace(&mut self.lost, around);
        (found, done.is_ok() && !lost && !ended)
    }

    /// `vars(x)`, `x.__dict__`: the attributes of an object as a dict, with
    /// where they are read.
    fn as_dict(
        &mut self,
        r: &mut Reader<'m>,
        (object, seen): (&'m Expr, (u32, u32)),
        path: Path,
    ) -> Vec<Source> {
        let one = Path::one(ANY);
        let mut out = self.view(r, object, one, one, path, Use::Read);
        let keys = path.keys();
        let rest = Path::of(keys.get(1..).unwrap_or(&[]));
        // `vars(x)["rate"]`
        let name = keys.first().filter(|k| *k & ATTR == 0);
        let name = name.and_then(|k| self.text_list.get(*k as usize));
        let name = name.filter(|n| self.stored.contains(n.as_str())).cloned();
        let like = name.map(|n| Like::OneOf(BTreeSet::from([n])));
        let held = self.any_attribute(r, (object, seen), like, rest, Use::Read);
        out.extend(held.into_iter().map(|h| match keys {
            [] => Source { to: one, ..h },
            _ => h,
        }));
        out
    }

    /// What a method of an object that is not one of the analyzed code's
    /// gives, and what it puts into the object.
    fn outside_method(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        method: Option<(&'m Expr, &'m str)>,
        path: Path,
        does: Use,
        args_done: bool,
    ) -> Vec<Source> {
        let args = &c.arguments.args;
        let Some((object, name)) = method else {
            self.read(r, &c.func);
            if !args_done {
                self.all(r, args);
                self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
            }
            return Vec::new();
        };
        if let Some((x, _)) = flow::whole_object(c) {
            let held = self.found_at(r, x);
            if self.family_of(r, x, &held) != 0 {
                self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
                return self.as_dict(r, (x, (c.range().start().to_u32(), CALL)), path);
            }
        }
        let mut done = args_done;
        let out = match name {
            "__getattribute__" => {
                done = true;
                if self.own_reads.contains(&(r.unit, c.range())) {
                    // The read the hook is called for has it.
                    return Vec::new();
                }
                self.named_attribute(r, c, path, does)
            }
            "get" | "pop" | "setdefault" | "popleft" | "popitem" | "get_nowait" | "__getitem__"
            | "getlist" | "result" | "__next__" | "scalar" => {
                let keyed = matches!(name, "get" | "pop" | "setdefault" | "__getitem__");
                let key = match args.first() {
                    Some(k) if keyed => self.key(k),
                    _ => ANY,
                };
                let mut out = Vec::new();
                out.extend(self.sources(r, object, Path::one(key).then(&path), does));
                if name == "popitem" {
                    out = self.view(r, object, Path::one(ANY), Path::one(ANY), path, does);
                }
                if name == "result" {
                    out.extend(self.sources(r, object, path, does));
                }
                if let (true, Some(d)) = (keyed && !done, args.get(1)) {
                    let default = self.sources(r, d, HERE, Use::Pass);
                    if name == "setdefault" {
                        let held = self.found_at(r, object);
                        self.put(r, c, &held, key);
                        for h in held {
                            if h.to.len() == 0 {
                                let at = h.from.then(&Path::one(key));
                                self.assign(&default, h.at, &at, true);
                            }
                        }
                    }
                    let mut d = default;
                    for k in path.keys() {
                        d = self.load(&d, *k);
                    }
                    out.extend(d);
                    if let Some(k) = args.first() {
                        self.read(r, k);
                    }
                    done = true;
                }
                out
            }
            "items" => {
                let to = {
                    let one = self.index_key(1);
                    Path::of(&[ANY, one])
                };
                self.view(r, object, Path::one(ANY), to, path, does)
            }
            "fromkeys" if args.len() == 2 => {
                self.all(r, args.iter().take(1));
                done = true;
                self.view(r, &args[1], HERE, Path::one(ANY), path, does)
            }
            "keys" => {
                self.sources(r, object, HERE, Use::Look);
                Vec::new()
            }
            "copy" => self.copied(r, object, path, does),
            "_replace" | "evolve" => {
                done = true;
                self.changed_copy(r, c, object, path, does)
            }
            // `Point._make(row)`.
            "_make" if args.len() == 1 => {
                let one = Path::one(ANY);
                let family = self.family_of(r, object, &[]);
                let items = self.sources(r, &args[0], one, Use::Read);
                let of = |(n, fs): (&&'m str, &Vec<u32>)| fs.contains(&family).then_some(*n);
                let fields: Vec<&str> = self.made_fields.iter().filter_map(of).collect();
                for n in fields {
                    let at = self.place(Place::Attr(family, n.to_owned()));
                    self.assign(&items, at, &HERE, false);
                }
                done = true;
                self.view(r, &args[0], one, one, path, does)
            }
            "_asdict" => {
                let one = Path::one(ANY);
                self.view(r, object, one, one, path, does)
            }
            "run_until_complete" | "create_task" if !args.is_empty() => {
                self.read(r, object);
                done = true;
                self.sources(r, &args[0], path, does)
            }
            "values" | "union" | "intersection" | "difference" | "elements" | "most_common"
            | "all" => self.view(r, object, Path::one(ANY), Path::one(ANY), path, does),
            "append" | "add" | "appendleft" | "put" | "put_nowait" | "insert" | "push" | "send"
            | "add_all" | "set" | "__setitem__" => {
                if !done {
                    let keyed = matches!(name, "insert" | "__setitem__") || name == "set";
                    let item = match &**args {
                        [_, item, ..] if keyed => Some(item),
                        [item, ..] => Some(item),
                        [] => c.arguments.keywords.first().map(|k| &k.value),
                    };
                    let key = match args.first() {
                        Some(k) if name == "__setitem__" => self.key(k),
                        _ => ANY,
                    };
                    if let Some(i) = item {
                        let does = self.adds(r, object);
                        let from = self.sources(r, i, HERE, does);
                        self.sources(r, object, HERE, Use::Look);
                        // `rows.__setitem__(slice(0, 1), [row])`.
                        let slice = name == "__setitem__" && key == ANY;
                        let items = match slice {
                            true => self.view(r, i, Path::one(ANY), HERE, HERE, Use::Read),
                            false => Vec::new(),
                        };
                        let from = [from, items].concat();
                        let held = self.found_at(r, object);
                        for h in held.iter().filter(|h| h.to.len() == 0) {
                            let at = h.from.then(&Path::one(key));
                            self.assign(&from, h.at, &at, true);
                        }
                        self.put(r, c, &held, key);
                    }
                }
                done = true;
                Vec::new()
            }
            "extend" | "update" | "extendleft" | "__iadd__" | "__ior__" => {
                if !done {
                    self.sources(r, object, HERE, Use::Look);
                    let held = self.found_at(r, object);
                    let key = match &*c.arguments.keywords {
                        [k] if args.is_empty()
                            && let Some(n) = &k.arg =>
                        {
                            self.text(n.id.as_str())
                        }
                        _ => ANY,
                    };
                    self.put(r, c, &held, key);
                    let does = self.adds(r, object);
                    for a in args {
                        let one = Path::one(ANY);
                        let mut from = if matches!(name, "update" | "__ior__") {
                            self.copied(r, a, HERE, does)
                        } else {
                            self.view(r, a, one, one, HERE, does)
                        };
                        if name == "update" && !flow_dotted(a) {
                            // Made of pairs.
                            let pair = Path::of(&[ANY, self.index_key(1)]);
                            from.extend(self.view(r, a, pair, one, HERE, does));
                        }
                        for h in held.iter().filter(|h| h.to.len() == 0) {
                            self.assign(&from, h.at, &h.from, true);
                        }
                    }
                    for k in &c.arguments.keywords {
                        let (from, key) = match &k.arg {
                            Some(n) => {
                                let key = self.text(n.id.as_str());
                                (self.sources(r, &k.value, HERE, Use::Pass), Path::one(key))
                            }
                            None => (self.copied(r, &k.value, HERE, Use::Read), HERE),
                        };
                        for h in held.iter().filter(|h| h.to.len() == 0) {
                            self.assign(&from, h.at, &h.from.then(&key), true);
                        }
                    }
                }
                done = true;
                Vec::new()
            }
            n if SAME_DATA_CALLS.contains(&n) => self.sources(r, object, path, does),
            _ => {
                self.read(r, object);
                Vec::new()
            }
        };
        if !done {
            self.all(r, args);
            self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
        }
        out
    }

    /// `setattr(object, name, value)`.
    fn set_attribute(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        [object, name, value]: [&'m Expr; 3],
    ) {
        let from = self.sources(r, value, HERE, Use::Pass);
        let (family, objects) = self.owner(r, object);
        let key = match name {
            Expr::StringLiteral(s) => {
                let attr = s.value.to_str();
                let at = self.place(Place::Attr(family, attr.to_owned()));
                self.assign(&from, at, &HERE, false);
                self.set_property(&from, attr, family, &objects);
                self.attr_key(attr)
            }
            name => {
                self.read(r, name);
                // In a hook: the attribute has it where it is set.
                if !self.own_sets.contains(&(r.unit, c.range())) {
                    for (at, p) in &objects {
                        self.assign(&from, *at, &p.then(&Path::one(ANY)), true);
                    }
                }
                ANY
            }
        };
        let base = matches!(c.func.as_ref(), Expr::Attribute(f)
            if flow::is_super(&f.value) || c.arguments.args.len() > 2);
        let hooks = match base {
            true => Hooked::Past,
            false => self.hooks_at(r, c.range()),
        };
        self.targets.insert(
            (r.unit, c.range()),
            Target {
                objects,
                family,
                key: Some(key),
                hooks,
            },
        );
    }

    /// Gives a value to the functions that set the property.
    fn set_property(&mut self, from: &[Source], attr: &str, family: u32, objects: &[(u32, Path)]) {
        for u in self.setters.get(attr).cloned().unwrap_or_default() {
            let unit = &self.units[u as usize];
            if family != 0 && unit.family != family {
                continue;
            }
            let Some(def) = unit.def else { continue };
            let ps = def
                .parameters
                .posonlyargs
                .iter()
                .chain(&def.parameters.args);
            let mut ps = ps.map(|p| p.parameter.name.id.to_string());
            let object: Vec<Source> = objects
                .iter()
                .flat_map(|(at, path)| Self::at(*at, *path))
                .collect();
            for (from, p) in [(&object[..], ps.next()), (from, ps.next())] {
                if let Some(p) = p {
                    let to = self.place(Place::Name(u, 0, p));
                    self.assign(from, to, &HERE, false);
                }
            }
        }
    }

    /// Keeps whether the name holds a container made there.
    fn note_container(&mut self, r: &Reader<'m>, target: &'m Expr, value: &Expr) {
        let Expr::Name(n) = target else { return };
        let made = match value {
            Expr::List(_) | Expr::Set(_) | Expr::Dict(_) => true,
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) => true,
            Expr::Call(c) => matches!(c.func.as_ref(), Expr::Name(f)
                if matches!(f.id.as_str(), "list" | "set" | "dict" | "deque" | "defaultdict")),
            _ => false,
        };
        if let Some(at) = self.local(r, n.id.as_str()) {
            self.containers.insert(at, made);
        }
    }

    /// How a method uses what it is given to add to the object: outside code
    /// may use it, but a container made here only holds it.
    fn adds(&mut self, r: &Reader<'m>, object: &Expr) -> Use {
        let Expr::Name(n) = object else {
            return Use::Read;
        };
        let at = self.local(r, n.id.as_str());
        match at.and_then(|at| self.containers.get(&at)) {
            Some(true) => Use::Pass,
            _ => Use::Read,
        }
    }

    fn put(&mut self, r: &Reader<'m>, at: &impl Ranged, held: &[Source], key: u32) {
        let objects = held.iter().filter(|h| h.to.len() == 0);
        self.targets.insert(
            (r.unit, at.range()),
            Target {
                objects: objects.map(|h| (h.at, h.from)).collect(),
                family: 0,
                key: Some(key),
                hooks: Hooked::default(),
            },
        );
    }

    /// The values of a dict made of pairs: `dict([("a", row)])`.
    fn of_pairs(&mut self, r: &mut Reader<'m>, a: &'m Expr, path: Path, does: Use) -> Vec<Source> {
        if matches!(a, Expr::Name(_) | Expr::Attribute(_)) {
            return Vec::new();
        }
        let pair = Path::of(&[ANY, self.index_key(1)]);
        self.view(r, a, pair, Path::one(ANY), path, does)
    }

    /// The classes in the class of an object an attribute names
    /// (`self.Item`).
    fn inner_class(&mut self, r: &mut Reader<'m>, object: &'m Expr, name: &str) -> Vec<String> {
        let Some(known) = self.inner.get(name).cloned() else {
            return Vec::new();
        };
        let held = self.found_at(r, object);
        let family = self.family_of(r, object, &held);
        let around = |c: &str| {
            let (around, _) = c.rsplit_once('.')?;
            self.families.get(around).copied()
        };
        let known = known.into_iter();
        known
            .filter(|c| family != 0 && around(c) == Some(family))
            .collect()
    }

    fn builtin_call(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        name: &str,
        path: Path,
        does: Use,
    ) -> Vec<Source> {
        let args = &c.arguments.args;
        let one = Path::one(ANY);
        if NEW_CONTAINER.contains(&name) || name == "map" {
            let mut out = Vec::new();
            let pairs = OF_PAIRS.contains(&name);
            for a in args {
                if !SAME_KEYS.contains(&name) {
                    out.extend(self.view(r, a, one, one, path, does));
                    continue;
                }
                out.extend(self.copied(r, a, path, does));
                if pairs {
                    out.extend(self.of_pairs(r, a, path, does));
                }
            }
            for k in &c.arguments.keywords {
                match &k.arg {
                    Some(n) if pairs => {
                        let key = self.text(n.id.as_str());
                        out.extend(self.view(r, &k.value, HERE, Path::one(key), path, does));
                    }
                    None => out.extend(self.copied(r, &k.value, path, does)),
                    _ => self.read(r, &k.value),
                }
            }
            return out;
        }
        match (name, args.first()) {
            ("staticmethod" | "classmethod", Some(a)) => self.sources(r, a, path, does),
            ("enumerate", Some(a)) => {
                let k = self.index_key(1);
                let to = Path::of(&[ANY, k]);
                let out = self.view(r, a, one, to, path, does);
                self.all(r, args.iter().skip(1));
                out
            }
            ("zip", _) => {
                let mut out = Vec::new();
                let starred = args.iter().any(|a| matches!(a, Expr::Starred(_)));
                for (i, a) in args.iter().enumerate() {
                    let k = if starred { ANY } else { self.index_key(i) };
                    let to = Path::of(&[ANY, k]);
                    out.extend(self.view(r, a, one, to, path, does));
                }
                out
            }
            // `sum(lists, [])`
            ("sum", Some(a)) => {
                let named = c.arguments.keywords.iter().map(|k| &k.value);
                let Some(start) = args.iter().skip(1).chain(named).next() else {
                    self.read(r, a);
                    return Vec::new();
                };
                let mut out = self.view(r, start, one, one, path, does);
                out.extend(self.view(r, a, Path::of(&[ANY, ANY]), one, path, does));
                out
            }
            ("next" | "min" | "max", Some(a)) => {
                let mut out = Vec::new();
                out.extend(self.sources(r, a, one.then(&path), does));
                for x in args.iter().skip(1) {
                    out.extend(self.sources(r, x, path, does));
                }
                self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
                out
            }
            ("getattr", Some(_)) => self.named_attribute(r, c, path, does),
            ("globals", None) => {
                let own = self.units[r.unit as usize].module;
                let offset = c.range().start().to_u32();
                self.whole_module(r, own, offset, Some(CALL), path, does)
            }
            ("locals" | "vars", None) => {
                let offset = c.range().start().to_u32();
                if self.units[r.unit as usize].def.is_none() {
                    let own = self.units[r.unit as usize].module;
                    return self.whole_module(r, own, offset, Some(CALL), path, does);
                }
                let at = self.place(Place::Names(r.unit));
                self.see(r, at, offset, Some(CALL), path, does);
                Self::at(at, path)
            }
            // What a name, or anything it holds, is.
            ("eval", Some(a)) => {
                self.read(r, a);
                let deep = Path::of(&[ANY, DEEP]).then(&path);
                if !super::own_names(c) {
                    // The names are the items of the mappings given.
                    let mut out = Vec::new();
                    let named = c.arguments.keywords.iter().map(|k| &k.value);
                    for a in args.iter().skip(1).chain(named) {
                        out.extend(self.sources(r, a, deep, Use::Read));
                    }
                    return out;
                }
                self.all(r, args.iter().skip(1));
                let offset = c.range().start().to_u32();
                let own = self.units[r.unit as usize].module;
                let mut out = self.whole_module(r, own, offset, Some(CALL), deep, Use::Read);
                if self.units[r.unit as usize].def.is_some() {
                    let at = self.place(Place::Names(r.unit));
                    self.see(r, at, offset, Some(CALL), deep, Use::Read);
                    out.extend(Self::at(at, deep));
                }
                out
            }
            ("__import__", Some(a)) => {
                let offset = c.range().start().to_u32();
                self.whole_module(r, module_named(Some(a)), offset, Some(CALL), path, does)
            }
            ("super", _) => {
                let mut at = Some(r.unit);
                while let Some(u) = at {
                    let x = &self.units[u as usize];
                    if x.bound
                        && let Some(first) = x.def.and_then(first_param)
                    {
                        let p = self.place(Place::Name(u, 0, first.to_owned()));
                        return Self::at(p, path);
                    }
                    at = x.parent;
                }
                Vec::new()
            }
            ("vars", Some(a)) => {
                if self.quiet > 0 && path.len() == 0 {
                    self.sources(r, a, path, does)
                } else {
                    self.as_dict(r, (a, (c.range().start().to_u32(), CALL)), path)
                }
            }
            (n, _) if LOOKS.contains(&n) => {
                for a in args {
                    self.sources(r, a, HERE, Use::Look);
                }
                Vec::new()
            }
            _ => {
                self.all(r, args);
                self.all(r, c.arguments.keywords.iter().map(|k| &k.value));
                Vec::new()
            }
        }
    }

    /// Binds the arguments of a call to the parameters of the functions of
    /// the analyzed code it may call.
    #[allow(clippy::too_many_arguments)]
    fn analyzed_call(
        &mut self,
        r: &mut Reader<'m>,
        c: &'m ruff_python_ast::ExprCall,
        method: Option<(&'m Expr, &'m str)>,
        called: &[u32],
        made: &BTreeSet<u32>,
        path: Path,
    ) -> Vec<Source> {
        let args = &c.arguments.args;
        let keywords = &c.arguments.keywords;
        let does = Use::Pass;
        // A class called: its constructors, when the call graph names only
        // the class.
        let mut functions = called.to_vec();
        let mut fields: Vec<(String, u32)> = Vec::new();
        if called.is_empty() {
            for f in made {
                let symbol = match self.dotted_ref(r.unit, &c.func) {
                    Some(Ref::Name(s)) => s,
                    _ => String::new(),
                };
                match self.unit_of.get(&format!("{symbol}.__init__")) {
                    Some(u) => functions.push(*u),
                    None => {
                        let us = self.methods_named(*f, &["__init__", "__new__"]);
                        if us.len() <= MAX_BY_NAME {
                            functions.extend(us);
                        }
                        // Fields set by a generated constructor.
                        fields.push((symbol, *f));
                    }
                }
            }
        }
        for f in made.iter().filter(|f| self.kept.contains(f)) {
            for u in self.methods_named(*f, &["__new__"]) {
                if !functions.contains(&u) {
                    functions.push(u);
                }
            }
        }
        // `Base.run(self, x)`: the instance is the first argument.
        let through_class = method.is_some_and(|(o, _)| {
            matches!(self.dotted_ref(r.unit, o), Some(Ref::Name(s)) if self.families.contains_key(&s))
        });
        let new: Vec<Source> = made
            .iter()
            .map(|f| Source {
                at: self.place(Place::Instance(*f)),
                from: HERE,
                to: HERE,
            })
            .collect();
        let receiver = match method {
            Some((o, _)) if made.is_empty() => {
                if through_class {
                    self.read(r, o);
                    Vec::new()
                } else {
                    self.sources(r, o, HERE, Use::Pass)
                }
            }
            _ => {
                if functions.is_empty() || !matches!(c.func.as_ref(), Expr::Name(_)) {
                    self.sources(r, &c.func, HERE, Use::Look);
                }
                Vec::new()
            }
        };
        let values: Vec<(bool, Vec<Source>)> = args
            .iter()
            .map(|a| match a {
                Expr::Starred(s) => (true, self.sources(r, &s.value, HERE, Use::Read)),
                a => (false, self.sources(r, a, HERE, does)),
            })
            .collect();
        let named: Vec<(Option<&'m str>, Vec<Source>)> = keywords
            .iter()
            .map(|k| {
                let does = if k.arg.is_none() { Use::Read } else { does };
                (
                    k.arg.as_ref().map(|n| n.id.as_str()),
                    self.sources(r, &k.value, HERE, does),
                )
            })
            .collect();
        let mut out: Vec<Source> = Vec::new();
        for s in &new {
            out.extend(path.keys().iter().fold(vec![*s], |x, k| self.load(&x, *k)));
        }
        for (class, family) in &fields {
            self.fields(&values, &named, class, *family);
            let held = self.made_of(&values, &named, class);
            out.extend(path.keys().iter().fold(held, |x, k| self.load(&x, *k)));
        }
        for u in functions {
            let unit = &self.units[u as usize];
            let Some(def) = unit.def else { continue };
            let (bound, unit_family) = (unit.bound, unit.family);
            let constructor = matches!(def.name.id.as_str(), "__init__" | "__new__");
            let class_method = has_decorator(def, "classmethod");
            let p = &def.parameters;
            let mut skip = usize::from(bound && (!through_class || class_method));
            if method.is_none() && !constructor && !class_method {
                skip = self.skipped(&values, &named, (p, skip));
            }
            if bound && let Some(first) = first_param(def) {
                let to = self.place(Place::Name(u, 0, first.to_owned()));
                let from = if constructor && !made.is_empty() {
                    new.clone()
                } else {
                    receiver.clone()
                };
                self.assign(&from, to, &HERE, false);
            }
            // A function held by the class of the object, or taken from it
            // before the call (`f = shape.area`).
            let held = unit_family == 0
                && made.is_empty()
                && match (method, c.func.as_ref()) {
                    (Some((o, m)), _) => self.on_classes.has(m) && !self.not_an_object(r, o),
                    (None, Expr::Name(n)) if n.id == def.name.id => false,
                    _ => self.on_classes.holds(&self.units[u as usize].symbol),
                };
            // `area = partialmethod(compute_area, 1)`.
            let mut given: BTreeSet<usize> = [0].into();
            if held {
                given.extend(Self::counts(&self.given_before(u, 0)));
            }
            given.retain(|n| held && self.takes(&values, &named, (p, 0), &(1 + n, Vec::new())));
            let on_class = !given.is_empty();
            if on_class {
                self.bind_object(u, 0, p, &receiver);
            }
            for n in given {
                self.bind_arguments(u, 0, p, 1 + n, &values, &named);
            }
            if !on_class || self.takes(&values, &named, (p, skip), &(0, Vec::new())) {
                self.bind_arguments(u, 0, p, skip, &values, &named);
            }
            // By another name: `g = partial(f, x)`, `g(y)`.
            let own_name = match (c.func.as_ref(), method) {
                (Expr::Name(n), _) => n.id == def.name.id,
                (_, Some((_, m))) => m == def.name.id.as_str(),
                _ => false,
            };
            if !own_name {
                for n in Self::counts(&self.given_before(u, 0)) {
                    self.bind_arguments(u, 0, p, skip + n, &values, &named);
                }
            }
            if !constructor || made.is_empty() || def.name.id.as_str() == "__new__" {
                let at = self.place(Place::Return(u));
                out.extend(Self::at(at, path));
            }
        }
        out
    }

    /// Binds the arguments of a call to the parameters of a function or a
    /// lambda (`frame`), after the first `skip`.
    fn bind_arguments(
        &mut self,
        u: u32,
        frame: u32,
        p: &'m Parameters,
        skip: usize,
        values: &[(bool, Vec<Source>)],
        named: &[(Option<&'m str>, Vec<Source>)],
    ) {
        let positional: Vec<&str> = p
            .posonlyargs
            .iter()
            .chain(&p.args)
            .map(|x| x.parameter.name.id.as_str())
            .collect();
        let by_keyword: Vec<&str> = positional
            .iter()
            .copied()
            .chain(p.kwonlyargs.iter().map(|x| x.parameter.name.id.as_str()))
            .collect();
        let rest = p.vararg.as_ref().map(|v| v.name.id.as_str());
        let others = p.kwarg.as_ref().map(|v| v.name.id.as_str());
        let any = Path::one(ANY);
        // After `*x` any place may be the one of an argument.
        let first_starred = values.iter().position(|v| v.0).unwrap_or(usize::MAX);
        for (i, (starred, from)) in values.iter().enumerate() {
            for (j, n) in positional.iter().enumerate().skip(skip + i) {
                let item = match (*starred, i.cmp(&first_starred)) {
                    // `f(*args)`: the parameters are its items in order.
                    (true, std::cmp::Ordering::Equal) => {
                        let key = self.index_key(j - skip - i);
                        self.load(from, key)
                    }
                    (true, _) => self.load(from, ANY),
                    (false, std::cmp::Ordering::Less) if j > skip + i => break,
                    (false, _) => from.clone(),
                };
                let to = self.place(Place::Name(u, frame, (*n).to_owned()));
                self.give(&item, to);
            }
            let Some(v) = rest else { continue };
            let left = positional.len().saturating_sub(skip);
            let to = self.place(Place::Name(u, frame, v.to_owned()));
            if *starred {
                let items = if i == first_starred && i == left {
                    Self::same_items(from)
                } else {
                    let items = self.load(from, ANY);
                    let within = |s: Source| Source {
                        to: any.then(&s.to),
                        ..s
                    };
                    items.into_iter().map(within).collect()
                };
                self.assign(&items, to, &HERE, false);
            } else if i > first_starred {
                self.assign(from, to, &any, false);
            } else if i >= left {
                let past = skip.saturating_sub(positional.len());
                let key = self.index_key(i - left + past);
                self.assign(from, to, &Path::one(key), false);
            }
        }
        for (name, from) in named {
            match name {
                Some(n) if by_keyword.contains(n) => {
                    let to = self.place(Place::Name(u, frame, (*n).to_owned()));
                    self.give(from, to);
                }
                Some(n) => {
                    if let Some(v) = others {
                        let key = self.text(n);
                        let to = self.place(Place::Name(u, frame, v.to_owned()));
                        self.assign(from, to, &Path::one(key), false);
                    }
                }
                None => {
                    for n in &by_keyword {
                        let key = self.text(n);
                        let item = self.load(from, key);
                        let to = self.place(Place::Name(u, frame, (*n).to_owned()));
                        self.assign(&item, to, &HERE, false);
                    }
                    if let Some(v) = others {
                        let items = Self::same_items(from);
                        let to = self.place(Place::Name(u, frame, v.to_owned()));
                        self.assign(&items, to, &HERE, false);
                    }
                }
            }
        }
    }

    /// `Config(rate=v)` where the class has no constructor of its own (a
    /// dataclass, a model): the arguments become attributes.
    fn fields(
        &mut self,
        values: &[(bool, Vec<Source>)],
        named: &[(Option<&'m str>, Vec<Source>)],
        class: &str,
        family: u32,
    ) {
        let taken = |by_place: bool| -> Vec<String> {
            let of = self.enums.records.get(class).map_or(&[][..], |d| d.taken());
            of.iter()
                .filter(|f| !f.no_init && !(by_place && f.kw_only))
                .map(|f| f.name.clone())
                .collect()
        };
        let (order, all) = (taken(true), taken(false));
        let mut starred = false;
        for (i, (star, from)) in values.iter().enumerate() {
            starred |= star;
            let given = if starred {
                &order[i.min(order.len())..]
            } else {
                order.get(i..=i).unwrap_or_default()
            };
            for n in given.iter().cloned() {
                let from = if *star {
                    self.load(from, ANY)
                } else {
                    from.clone()
                };
                let at = self.place(Place::Attr(family, n));
                self.assign(&from, at, &HERE, false);
            }
        }
        for (n, from) in named {
            match n {
                Some(n) => {
                    let at = self.place(Place::Attr(family, (*n).to_owned()));
                    self.assign(from, at, &HERE, false);
                }
                None => {
                    for n in &all {
                        let key = self.text(n);
                        let from = self.load(from, key);
                        let at = self.place(Place::Attr(family, n.clone()));
                        self.assign(&from, at, &HERE, false);
                    }
                }
            }
        }
    }

    /// The items of an object of a class of the analyzed code without a
    /// constructor there: what the one of a class of other code may keep
    /// (`class Settings(dict)`).
    fn made_of(
        &mut self,
        values: &[(bool, Vec<Source>)],
        named: &[(Option<&'m str>, Vec<Source>)],
        class: &str,
    ) -> Vec<Source> {
        let Some(d) = self.enums.records.get(class) else {
            return Vec::new();
        };
        match d.kind {
            // See `join_tuple_fields` for the items of a named tuple.
            enums::RecordKind::Dataclass | enums::RecordKind::NamedTuple => Vec::new(),
            enums::RecordKind::Plain => self.kept_arguments(values, named),
        }
    }

    /// What an object of a class of other code may hold of the arguments of
    /// its constructor: a keyword by its name, others anywhere, and what is
    /// in them (`SimpleNamespace(rate=v)`, `Sequential(a, b)`).
    fn kept_arguments(
        &mut self,
        values: &[(bool, Vec<Source>)],
        named: &[(Option<&'m str>, Vec<Source>)],
    ) -> Vec<Source> {
        let mut out = Vec::new();
        for (star, from) in values {
            if *star {
                let items = self.load(from, ANY);
                out.extend(Self::under(&items, ANY));
            } else {
                out.extend(Self::under(from, ANY));
                out.extend(Self::same_items(from));
                if self.attr_units.contains_key("args") {
                    // What an exception is given.
                    let key = self.attr_key("args");
                    out.extend(Self::under(&Self::under(from, ANY), key));
                }
            }
        }
        for (n, from) in named {
            match n {
                Some(n) => {
                    let key = self.text(n);
                    out.extend(Self::under(from, key));
                }
                None => out.extend(Self::same_items(from)),
            }
        }
        out
    }

    /// The sources of an object, for one that holds it at the key.
    fn under(from: &[Source], key: u32) -> Vec<Source> {
        let key = Path::one(key);
        let held = |s: &Source| Source {
            to: key.then(&s.to),
            ..*s
        };
        from.iter().map(held).collect()
    }

    // ---- questions ----

    /// Reads the units that may give a place what it holds (`back`), or take
    /// it from there.
    fn learn(&mut self, at: u32, back: bool) -> Result<(), Stop> {
        match self.place_list[at as usize] {
            Place::Attr(f, ref name) if back && f & OBJECT != 0 && name.contains('*') => {
                self.find_object((f & !OBJECT) as usize);
            }
            // Who calls a function matters for where its parameters come
            // from and where its result goes.
            Place::Return(u) if !back => self.value_callers(u, 0),
            Place::Name(u, 0, _) if back && self.is_parameter(at) => self.value_callers(u, 0),
            Place::Instance(f) if !back => {
                if self.find_class_calls(f).is_err() {
                    self.lost = true;
                    let class = self.classes.get(&f).and_then(|c| c.first()).cloned();
                    self.callers_lost.extend(class.filter(|_| self.inside == 0));
                }
            }
            Place::Called(i) if back => {
                self.find_callees(i);
                self.lost |= self.callees_lost.contains(&i);
                self.any_class |= self.callees_any.contains(&i);
            }
            Place::Name(u, frame, ref n) if frame != 0 && !n.is_empty() => {
                let gives = n == RESULT;
                self.read_unit(u);
                if self.lambdas.contains_key(&(u, frame)) && back != gives {
                    self.value_callers(u, frame);
                }
            }
            _ => {}
        }
        if self.learned[at as usize][usize::from(back)] {
            self.find_calls_given(at, back);
            return Ok(());
        }
        let units: Vec<u32> = match &self.place_list[at as usize] {
            Place::Unknown | Place::Called(_) | Place::Given(_) => Vec::new(),
            Place::Names(u) => vec![*u],
            Place::Method(_, m) => match m.strip_suffix('*') {
                Some(_) => Vec::new(),
                None => self.attr_units.get(m.as_str()).cloned().unwrap_or_default(),
            },
            Place::Module(m) => {
                let mut found = self.held_modules.get(m).cloned().unwrap_or_default();
                found.extend(self.module_unit.get(m.as_str()));
                found
            }
            Place::Name(u, frame, name) => {
                let u = *u;
                let unit = &self.units[u as usize];
                let mut found = vec![u];
                let mut inner = unit.nested.clone();
                while let Some(n) = inner.pop() {
                    found.push(n);
                    inner.extend(&self.units[n as usize].nested);
                }
                if let Some(def) = unit.def
                    && back
                    && *frame == 0
                    && is_param(def, name)
                {
                    found.extend(self.callers_of(u));
                    // `x.rate = value`
                    for name in self.sets.get(&u).into_iter().flatten() {
                        found.extend(self.attr_units.get(name).into_iter().flatten());
                    }
                }
                found
            }
            Place::Global(s) => {
                let s = s.strip_suffix("()").unwrap_or(s);
                let mut found = self.name_units.get(s).cloned().unwrap_or_default();
                if let Some((m, _)) = s.rsplit_once('.')
                    && let Some(u) = self.module_unit.get(m)
                {
                    found.push(*u);
                }
                found
            }
            Place::Attr(family, name) => {
                let mut found = self
                    .attr_units
                    .get(name.as_str())
                    .cloned()
                    .unwrap_or_default();
                found.extend(self.properties.get(name.as_str()).into_iter().flatten());
                if back && name.contains('*') {
                    // What the methods of its class set.
                    let families = match family & OBJECT {
                        0 => Some(BTreeSet::from([*family])),
                        _ => self.objects[(family & !OBJECT) as usize].families.clone(),
                    };
                    for f in families.iter().flatten() {
                        found.extend(self.methods.get(f).into_iter().flatten());
                        if self.with_fields.contains(f) {
                            found.extend(self.makers.get(f).into_iter().flatten());
                        }
                    }
                }
                if !back {
                    let any = self.any_readers.iter();
                    let named = |l: &Option<Like>| l.as_ref().is_none_or(|l| l.matches(name));
                    found.extend(any.filter(|r| named(&r.1)).map(|r| r.0));
                }
                if back {
                    // `Point(1, 2)` does not name the fields it sets.
                    for f in self.made_fields.get(name.as_str()).into_iter().flatten() {
                        if self.may_be(*family, *f) {
                            found.extend(self.makers.get(f).into_iter().flatten());
                        }
                    }
                }
                found
            }
            Place::Return(u) if back => vec![*u],
            Place::Return(u) => {
                let mut found = vec![*u];
                found.extend(self.callers_of(*u));
                if let Some(d) = self.units[*u as usize].def
                    && is_property(d)
                {
                    found.extend(
                        self.attr_units
                            .get(d.name.id.as_str())
                            .into_iter()
                            .flatten(),
                    );
                }
                for name in self.gives.get(u).into_iter().flatten() {
                    found.extend(self.attr_units.get(name).into_iter().flatten());
                }
                found
            }
            Place::Instance(f) => {
                let mut found = self.makers.get(f).cloned().unwrap_or_default();
                found.extend(self.methods.get(f).into_iter().flatten());
                found.extend(self.computed_in.get(f).into_iter().flatten());
                found
            }
        };
        let mut units: Vec<u32> = units
            .into_iter()
            .filter(|u| !self.units[*u as usize].outside_scope)
            .collect();
        units.sort_unstable();
        units.dedup();
        if units.len() > MAX_UNITS {
            return Err(Stop::Units);
        }
        for u in units {
            self.read_unit(u);
        }
        self.join_names(at);
        if let Place::Attr(_, name) = &self.place_list[at as usize]
            && !name.contains('*')
        {
            let name = name.clone();
            self.find_objects(&name);
        }
        self.learned[at as usize][usize::from(back)] = true;
        self.find_calls_given(at, back);
        // Calls by the name of a method many classes have.
        let method = match self.place_list[at as usize] {
            Place::Return(u) if !back => Some(u),
            Place::Name(u, 0, _)
                if back && self.is_parameter(at) && !self.selves.contains_key(&at) =>
            {
                Some(u)
            }
            _ => None,
        };
        if let Some(d) = method.and_then(|u| self.units[u as usize].def)
            && let Some(calls) = self.method_calls.get(d.name.id.as_str()).cloned()
        {
            if calls.len() > MAX_UNITS {
                return Err(Stop::Units);
            }
            for i in calls {
                self.find_callees(i);
                self.lost |= self.callees_lost.contains(&i);
            }
        }
        Ok(())
    }

    /// Binds the calls of values that get what the place holds.
    fn find_calls_given(&mut self, at: u32, back: bool) {
        // Each call is looked at once. Too deep in others it waits.
        if back || self.inside > MAX_INSIDE {
            return;
        }
        // What looks at one may look at the others.
        while let Some(i) = self.given_at.get_mut(&at).and_then(VecDeque::pop_front) {
            self.find_callees(i);
        }
    }

    /// Names of modules and functions read through an object that holds them
    /// all (`globals()[name]`).
    fn join_names(&mut self, at: u32) {
        let join = |a: &mut Self, name: u32, all: Place, text: &str| {
            let key = Path::one(a.text(text));
            let all = a.place(all);
            a.assign(&Self::at(name, HERE), all, &key, false);
            a.assign(&Self::at(all, key), name, &HERE, false);
        };
        match self.place_list[at as usize].clone() {
            Place::Global(s) => {
                let Some((m, name)) = s.rsplit_once('.') else {
                    return;
                };
                let inside = m;
                for m in [m, "*"] {
                    let own = || (inside.to_owned(), name.to_owned());
                    let named = m != "*"
                        || self.of_any_module(name) && !self.bindings.script.contains(&own());
                    if named && self.held_modules.contains_key(m) {
                        join(self, at, Place::Module(m.to_owned()), name);
                    }
                }
            }
            Place::Module(m) => {
                let names: Vec<String> = self.module_names(&m);
                for n in names {
                    let one = self.place(Place::Global(format!("{m}.{n}")));
                    join(self, one, Place::Module(m.clone()), &n);
                }
            }
            Place::Name(u, 0, n) if self.names_held(u) => {
                join(self, at, Place::Names(u), &n);
            }
            Place::Names(u) => {
                let unit = &self.units[u as usize];
                let mut names: Vec<String> = unit.locals.iter().map(Id::to_string).collect();
                if let Some(d) = unit.def {
                    names.extend(d.parameters.iter().map(|p| p.name().id.to_string()));
                }
                for n in names {
                    let one = self.place(Place::Name(u, 0, n.clone()));
                    join(self, one, Place::Names(u), &n);
                }
            }
            _ => {}
        }
    }

    /// Whether code may read the name of a module it gets by a computed
    /// name: a private one only when it says so (`module._cache`).
    fn of_any_module(&self, name: &str) -> bool {
        !name.starts_with('_') || name.starts_with("__") || self.attr_units.contains_key(name)
    }

    /// `import_module(name).CACHE`: that name of any module.
    fn join_any_module(&mut self, at: u32, path: &Path) {
        let Some(key) = path.keys().first().copied() else {
            return;
        };
        if !matches!(&self.place_list[at as usize], Place::Module(m) if m == "*")
            || !self.any_names.insert(key & !ATTR)
        {
            return;
        }
        let name = self.text_list[(key & !ATTR) as usize].clone();
        if !self.of_any_module(&name) {
            return;
        }
        let mut modules: Vec<String> = self
            .bindings
            .bindings
            .keys()
            .filter(|k| k.1 == name && !self.bindings.script.contains(k))
            .map(|(m, _)| m.clone())
            .collect();
        modules.sort_unstable();
        let to = Path::one(self.text(&name));
        for m in modules {
            let one = self.place(Place::Global(format!("{m}.{name}")));
            self.assign(&Self::at(one, HERE), at, &to, false);
        }
    }

    /// The function reads its names through an object that holds them.
    fn names_held(&self, unit: u32) -> bool {
        self.places.contains_key(&Place::Names(unit))
    }

    fn module_names(&self, module: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .bindings
            .bindings
            .keys()
            .filter(|(m, _)| m == module)
            .map(|(_, n)| n.clone())
            .collect();
        names.sort_unstable();
        names
    }

    fn callers_of(&self, unit: u32) -> Vec<u32> {
        let mut found = self.callers.get(&unit).cloned().unwrap_or_default();
        let u = &self.units[unit as usize];
        if let Some(d) = u.def {
            let name = d.name.id.as_str();
            if u.family != 0 {
                if matches!(name, "__init__" | "__new__") {
                    found.extend(self.makers.get(&u.family).into_iter().flatten());
                }
                found.extend(self.unresolved.get(name).into_iter().flatten());
            }
            // Handed to other code as a value.
            if self.values.contains(name) {
                found.extend(self.name_units.get(&u.symbol).into_iter().flatten());
                if u.family != 0
                    && let Some(us) = self.attr_units.get(name)
                    && us.len() <= MAX_TAKERS
                {
                    found.extend(us);
                }
                found.extend(u.parent);
            }
        }
        found
    }

    /// The places that may be the same one: an attribute of any class may
    /// be one of an object whose class is not known.
    fn same(&mut self, at: u32) -> Rc<[u32]> {
        let Some(list) = self.attr_lists.get(self.attr_list_of[at as usize] as usize) else {
            return [at].into();
        };
        let about = (self.same_changes, list.len() as u32);
        if let Some((of, known)) = &self.same_places[at as usize]
            && *of == about
        {
            return known.clone();
        }
        let found: Rc<[u32]> = match &self.place_list[at as usize] {
            Place::Attr(f, name) => list
                .iter()
                .chain(self.any_attrs.iter().filter(|p| {
                    matches!(&self.place_list[**p as usize], Place::Attr(_, n)
                        if Like::in_pattern(n, name))
                }))
                .copied()
                .filter(|p| {
                    matches!(self.place_list[*p as usize], Place::Attr(g, _) if self.may_be(*f, g))
                })
                .collect(),
            _ => [at].into(),
        };
        self.same_places[at as usize] = Some((about, found.clone()));
        found
    }

    /// The classes found of the object of an attribute, when it may be of
    /// others too.
    fn unsure(&self, family: u32) -> Option<&BTreeSet<u32>> {
        let object = (family & OBJECT != 0).then(|| &self.objects[(family & !OBJECT) as usize]);
        object.filter(|o| !o.sure).map(|o| &o.some)
    }

    /// The attributes a computed name may be. With nothing known of the name,
    /// only those of the classes known of the object.
    fn named_by(&self, at: u32, family: u32, pattern: &str) -> Vec<u32> {
        let any = pattern == "*";
        let some = self.unsure(family).filter(|_| any);
        let may_be = |f: u32| match (some, f & OBJECT) {
            (None, _) => self.may_be(family, f),
            (Some(some), 0) => some.contains(&f),
            (Some(some), _) => {
                let of = self.objects[(f & !OBJECT) as usize].families.as_ref();
                of.is_some_and(|of| !of.is_disjoint(some))
            }
        };
        let mut found: Vec<u32> = self
            .attr_places
            .iter()
            .filter(|(name, _)| Like::in_pattern(pattern, name))
            .flat_map(|(_, list)| &self.attr_lists[*list as usize])
            .copied()
            .filter(|p| {
                matches!(self.place_list[*p as usize], Place::Attr(f, _)
                    if !(any && f == 0) && may_be(f))
            })
            .collect();
        found.sort_unstable();
        found.insert(0, at);
        found
    }

    /// A parameter of the function of `unit`.
    fn is_parameter(&self, at: u32) -> bool {
        self.parameters_at[at as usize]
    }

    /// The function gives an object it keeps: a cache holds its results.
    fn keeps_result(&self, unit: u32) -> bool {
        let Some(def) = self.units[unit as usize].def else {
            return true;
        };
        def.decorator_list.iter().any(|d| {
            let e = match &d.expression {
                Expr::Call(c) => c.func.as_ref(),
                e => e,
            };
            let name = match e {
                Expr::Name(n) => n.id.as_str(),
                Expr::Attribute(a) => a.attr.as_str(),
                _ => return true,
            };
            let lower = name.to_ascii_lowercase();
            // A decorator of the analyzed code may do anything.
            self.functions_named.contains(name)
                || ["cache", "memo", "once", "lazy", "singleton", "shared"]
                    .iter()
                    .any(|w| lower.contains(w))
        })
    }

    /// The call an object found in one place still belongs to in another
    /// one it came from.
    fn same_call(&self, from: u32, to: u32, call: Option<u32>) -> Option<u32> {
        let u = call?;
        match &self.place_list[to as usize] {
            Place::Name(v, _, _) if *v == u && !self.is_parameter(from) => call,
            _ => None,
        }
    }

    /// Whether a first key of a path at a place is a name code gives: an
    /// attribute, or a name of a module. Other keys may be any data.
    fn by_name(&self, at: u32, key: u32) -> bool {
        match &self.place_list[at as usize] {
            Place::Module(_) | Place::Names(_) => key != ANY,
            _ => key & ATTR != 0,
        }
    }

    /// How many states a search that usually may visit `most` may visit now.
    fn patient(&self, most: usize) -> usize {
        most + (most * (PATIENCE - 1)).min(self.spare)
    }

    /// Starts the count of steps of a question.
    fn allow(&mut self) {
        self.until = MAX_STEPS.min(self.steps + MAX_QUESTION_STEPS);
    }

    /// Visits the places that may hold the objects of `start`: where they
    /// came from, and everywhere they go from there (with `origins`, only
    /// where the objects themselves came from).
    fn walk(
        &mut self,
        start: Vec<State>,
        most: usize,
        origins: bool,
        sought: Sought,
        visit: &mut dyn OnStates<'m>,
    ) -> Result<(), Stop> {
        let mut now = Progress {
            given: self.given_log.len(),
            ..Progress::default()
        };
        let usual = most;
        let most = match sought {
            Sought::Code if self.inside > 0 => self.patient(usual),
            _ => usual,
        };
        let about = (sought, self.inside > 0, origins);
        let going = Going {
            most,
            origins,
            about,
        };
        let done = self.search(start, going, visit, &mut now);
        let (states, own) = (now.count(), now.trail.states.len());
        self.spare = self.spare.saturating_sub(own.saturating_sub(usual));
        // States known to have as many ahead end the next search.
        let many = most / 6 * 5;
        match done {
            Ok(()) if states >= MIN_FOUND => self.keep_found(going, &now, true),
            Err(Stop::Reads) if states >= MIN_FOUND => self.keep_found(going, &now, false),
            Err(Stop::Places) if self.inside > 0 => match now.ended {
                Some((k, at)) => {
                    let last = Along::new(own, &[&now.trail.steps], true);
                    let before = last.reached(&[at]);
                    self.lead_to(k, now.trail.those(&before).map(|s| (about, s)));
                }
                None if states >= MIN_FOUND => self.keep_found(going, &now, false),
                None => {}
            },
            Err(stop @ Stop::Places) if states >= many => {
                let circle = now.trail.circle();
                let own = circle.ahead.iter().filter(|x| **x).count();
                let taken = now.taken.iter().filter(|t| circle.ahead[t.number as usize]);
                if own + taken.map(|t| t.more).sum::<usize>() >= many {
                    self.end_at(stop, most, about, now.trail.those(&circle.before));
                }
            }
            // In these it is the last state that ends it.
            Err(stop @ (Stop::Computed | Stop::Units | Stop::Hooks | Stop::Unknown))
                if states >= MIN_STOPPED =>
            {
                let last = Along::new(own, &[&now.trail.steps], true);
                let before = last.reached(&[now.last]);
                self.end_at(stop, MAX_STATES, about, now.trail.those(&before));
            }
            _ => {}
        }
        self.ended = now.ended.map(|e| e.0);
        done
    }

    /// Keeps where searches that come to these states end (see
    /// `Aliases::stops`).
    fn end_at(
        &mut self,
        stop: Stop,
        most: usize,
        about: About,
        states: impl Iterator<Item = Waiting>,
    ) {
        // Not every search ends at the first ones.
        let rank = |(stop, most): (Stop, usize)| match stop {
            Stop::Places if most < MAX_STATES => 0,
            Stop::Hooks | Stop::Unknown => 1,
            Stop::Places => 2,
            _ => 3,
        };
        for s in states {
            let known = self.stops.entry((about, s)).or_insert((stop, most));
            if rank((stop, most)) > rank(*known) {
                *known = (stop, most);
            }
        }
    }

    /// Keeps that the states lead to a part: one that has all of it goes
    /// before those of searches that stopped, the longest of them first.
    fn lead_to(&mut self, k: u32, states: impl Iterator<Item = (About, Waiting)>) {
        let rank = |k: u32| {
            let part = &self.parts[k as usize];
            (part.moves > 0, part.most)
        };
        for s in states {
            let known = self.leads_to.entry(s).or_insert(k);
            if rank(k) > rank(*known) {
                *known = k;
            }
        }
    }

    /// Keeps what a search found for the next ones (see `Found`).
    fn keep_found(&mut self, going: Going, now: &Progress, whole: bool) {
        if self.parts.len() >= MAX_FOUND {
            return;
        }
        let states = now.count();
        let new = whole && now.taken.iter().any(|t| t.found.moves == 0);
        let taken: usize = now.taken.iter().map(|t| t.found.states().len()).sum();
        let new = new || states >= taken + taken / 4 + MIN_FOUND / 4;
        if !new && (whole || self.inside == 0) {
            return;
        }
        let circle = now.trail.circle();
        let mut all_lead = vec![false; now.trail.states.len()];
        circle.of.iter().for_each(|i| all_lead[*i as usize] = true);
        if !now.visited.iter().any(|(_, i, _)| all_lead[*i as usize]) {
            return;
        }
        let ahead = |i: u32| circle.ahead[i as usize];
        let own = now.visited.iter().filter(|(_, i, _)| ahead(*i));
        let mut found: Vec<Waiting> = own.map(|(s, _, _)| *s).collect();
        for t in now.taken.iter().filter(|t| ahead(t.number)) {
            found.extend(t.found.states());
        }
        let moves = if whole { self.moves.len() as u32 } else { 0 };
        let mut found = Found::new(found, moves);
        if found.states().len() < MIN_FOUND / 2 {
            return;
        }
        let lost = |any| {
            let mut all = now.lost.iter();
            all.any(|(i, x)| *x == any && circle.ahead[*i as usize])
        };
        let most = match whole || self.inside == 0 || found.states().len() < going.most / 2 {
            true => 0,
            false => going.most,
        };
        if !new && most == 0 {
            return;
        }
        let mut near = Vec::new();
        if most > 0 {
            let mut known: HashSet<(u32, u32)> = HashSet::default();
            near = found.states().to_vec();
            near.retain(|s| {
                let p = &self.path_numbers.list[s.path as usize];
                let near = !going.origins || p.least() == 0 || p.len() == 1;
                near && known.insert((s.at, s.path))
            });
        }
        found.most = most;
        found.near = near;
        found.unknown = self.skip_unknown;
        found.lost = lost(false);
        found.any_class = lost(true);
        let k = self.add_part(found, now.given);
        let before = now.trail.those(&circle.before).map(|s| (going.about, s));
        self.lead_to(k, before);
    }

    fn state(&self, s: &Waiting) -> State {
        State {
            at: s.at,
            path: self.path_numbers.list[s.path as usize],
            way: s.way,
            call: s.call,
        }
    }

    fn search(
        &mut self,
        start: Vec<State>,
        going: Going,
        visit: &mut dyn OnStates<'m>,
        now: &mut Progress,
    ) -> Result<(), Stop> {
        let Going {
            mut most,
            origins,
            about,
        } = going;
        let sought = about.0;
        now.seen.deep = self.path_numbers.number(&Path::one(DEEP));
        let none = (Path::default(), self.path_numbers.number(&Path::default()));
        let mut queue: VecDeque<Next> = VecDeque::new();
        for s in start {
            queue.push_back(Next::One(self.waiting(s, &none), u32::MAX));
        }
        let mut late: Vec<(Waiting, u32, bool)> = Vec::new();
        now.moves = self.moves.len();
        let mut found: Vec<u32> = Vec::new();
        loop {
            // The next state and the number of the one that led to it.
            let next = self.next_of(&mut queue, origins, sought);
            let (s, number, before, own_state) = if let Some((mut s, before)) = next {
                let step = |trail: &mut Trail, to: u32, same: bool| {
                    if before != u32::MAX && before != to {
                        match same {
                            true => trail.steps.push((before, to)),
                            false => trail.wide.push((before, to)),
                        }
                    }
                };
                let mut p = self.path_numbers.list[s.path as usize];
                let (any, mut many) = now.seen.at(&s, p.least());
                if let Some(i) = any.or_else(|| now.taken_at(&s, p.least(), &mut many)) {
                    step(&mut now.trail, i, false);
                    continue;
                }
                if many >= MANY_PATHS
                    && let Some(first) = p.keys().first().copied()
                {
                    let steps = p.least();
                    if many >= 2 * MANY_PATHS && !self.by_name(s.at, first) {
                        p = Path::one(DEEP);
                    } else if p.len() > 1 {
                        p = Path::of(&[first, DEEP]);
                    }
                    s.path = self.path_numbers.number(&p);
                    s.way = match s.way {
                        Way::Back(c) => Way::Back(shorter(c, steps, &p)),
                        Way::On(c) => Way::On(c.map(|c| shorter(c, steps, &p))),
                    };
                }
                if let Some(i) = now.taken_to(&s) {
                    step(&mut now.trail, i, false);
                    continue;
                }
                let (number, same, new) = now.seen.add(&s);
                step(&mut now.trail, number, same);
                if !new {
                    continue;
                }
                now.trail.states.push(s);
                match self.stops.get(&(about, s)) {
                    Some((Stop::Unknown, _)) if self.skip_unknown => {}
                    // It depends on the hooks that get the value.
                    Some((Stop::Hooks, _))
                        if self.set.as_ref().is_none_or(|(hooks, of)| match hooks {
                            Hooked::By(f) => !f.is_empty() || self.item_hooked.contains(of),
                            Hooked::Past => true,
                        }) => {}
                    Some((Stop::Places, states)) if most > *states => {}
                    Some((stop, _)) => {
                        now.last = number;
                        return Err(*stop);
                    }
                    None => {}
                }
                if now.ended.is_none()
                    && let Some(k) = self.leads_to.get(&(about, s)).copied()
                    && now.taken.iter().all(|t| t.part != k)
                    && (self.skip_unknown || !self.parts[k as usize].unknown)
                {
                    self.take_over(k, number, going, visit, now)?;
                    if now.ended.is_some() {
                        most = most.min(now.count() + MORE_STATES);
                    }
                }
                (s, number, before, true)
            } else if let Some((s, number, own)) = late.pop() {
                (s, number, 0, own)
            } else {
                late = now.moved_since(&self.moved, self.moves.len());
                if late.is_empty() {
                    return match now.ended {
                        Some(_) => Err(Stop::Places),
                        None => Ok(()),
                    };
                }
                continue;
            };
            let waits = s;
            let p = self.path_numbers.list[s.path as usize];
            let own = (p, s.path);
            let s = State {
                at: s.at,
                path: p,
                way: s.way,
                call: s.call,
            };
            now.last = number;
            self.steps += 1;
            if self.steps > self.until {
                return Err(Stop::Places);
            }
            let State { at, way, call, .. } = s;
            if now.count() > most {
                return Err(Stop::Places);
            }
            if at == 0 && self.inside > 0 {
                self.lost = true;
                now.lost.push((number, false));
                continue;
            }
            if at == 0 && self.skip_unknown {
                continue;
            }
            if at == 0 {
                return Err(Stop::Unknown);
            }
            if !self.kind(at).may_hold(sought, p.least(), p.is_deep()) {
                continue;
            }
            // Inside the search for the calls of a function value: what is
            // not found is a call with an unresolved target, which the
            // report counts.
            let around = (
                std::mem::replace(&mut self.lost, false),
                std::mem::replace(&mut self.any_class, false),
            );
            match self.learn(at, matches!(way, Way::Back(_))) {
                Err(_) if self.inside > 0 => self.lost = true,
                done => done?,
            }
            let moves = self.moves.len() as u32;
            if own_state {
                now.visited.push((waits, number, moves));
            }
            let one;
            let several: Rc<[u32]>;
            let places: &[u32] = match &self.place_list[at as usize] {
                Place::Attr(f, name) if name.contains('*') && matches!(way, Way::Back(_)) => {
                    // `getattr(row, name)["rate"] = value`, with nothing known
                    // of `row`: read anywhere.
                    if name == "*"
                        && before == u32::MAX
                        && self.inside == 0
                        && sought == Sought::Written
                        && self.unsure(*f).is_some_and(BTreeSet::is_empty)
                    {
                        return Err(Stop::Computed);
                    }
                    several = self.named_by(at, *f, name).into();
                    &several
                }
                Place::Attr(..) => {
                    several = self.same(at);
                    &several
                }
                _ => {
                    one = [at];
                    &one
                }
            };
            let moves = |index: &MovesAt, out: &mut Vec<u32>| {
                out.clear();
                let of = places.iter().filter_map(|q| index.get(*q));
                of.map(|m| m.matching(&p, out)).sum::<usize>()
            };
            let ahead = |moves: &[u32], over: Over| {
                (!moves.is_empty()).then(|| {
                    Next::Many(Box::new(Ahead {
                        of: s,
                        own: own.1,
                        number,
                        over,
                        moves: moves.into(),
                        next: 0,
                        made: Vec::new(),
                    }))
                })
            };
            match way {
                Way::Back(c) => {
                    let on = Way::On((p.len() > 0).then_some(c));
                    // The result of a call: other calls of the function give
                    // other objects, unless it keeps the one it gives.
                    let result = match &self.place_list[at as usize] {
                        Place::Return(u) if !self.keeps_result(*u) => Some(*u),
                        _ => None,
                    };
                    let call = result.or(call);
                    if result.is_none() && !(origins && on == Way::On(None)) {
                        let next = State { way: on, call, ..s };
                        queue.push_back(Next::One(self.waiting(next, &own), number));
                    }
                    // Any name of any module: like an object from outside.
                    let any = matches!(&self.place_list[at as usize], Place::Module(m) if m == "*")
                        && p.keys().first().is_none_or(|k| matches!(*k, ANY | DEEP));
                    if any {
                        self.lost = true;
                        self.any_class = true;
                    } else {
                        self.join_any_module(at, &p);
                    }
                    self.steps += moves(&self.to, &mut found) / MOVES_PER_STEP;
                    queue.extend(ahead(&found, Over::To { c, call, any }));
                    if let Some(f) = self.selves.get(&at) {
                        let i = Place::Instance(*f);
                        let at = self.place(i);
                        for way in [way, on] {
                            let next = State {
                                at,
                                path: p,
                                way,
                                call: None,
                            };
                            queue.push_back(Next::One(self.waiting(next, &own), number));
                        }
                    }
                }
                Way::On(c) => {
                    // The methods of a named tuple get the object that an
                    // attribute of it leads to (see `join_tuple_fields`).
                    if let Place::Instance(f) = self.place_list[at as usize]
                        && self.tuples.contains(&f)
                    {
                        for at in self.instance_names(f).iter().copied() {
                            let next = State { at, ..s };
                            queue.push_back(Next::One(self.waiting(next, &own), number));
                        }
                    }
                    let module = matches!(self.place_list[at as usize], Place::Module(_));
                    let class = p.len() == 0 && self.is_class(at);
                    self.steps += moves(&self.from, &mut found) / MOVES_PER_STEP;
                    queue.extend(ahead(&found, Over::From { c, class, module }));
                    if let Some(c) = c {
                        self.steps += moves(&self.to, &mut found) / MOVES_PER_STEP;
                        queue.extend(ahead(&found, Over::Into { c }));
                    }
                    if let Place::Instance(f) = self.place_list[at as usize] {
                        for at in self.instance_names(f).iter().copied() {
                            let next = State {
                                at,
                                path: p,
                                way,
                                call: None,
                            };
                            queue.push_back(Next::One(self.waiting(next, &own), number));
                        }
                    }
                }
            }
            now.lost.extend(self.lost.then_some((number, false)));
            now.lost.extend(self.any_class.then_some((number, true)));
            self.lost |= around.0;
            self.any_class |= around.1;
            visit.visit(self, &s, places)?;
        }
    }

    /// Takes the next state of a search. Most searches end long before all
    /// the moves of the places they came to are looked at.
    fn next_of(
        &mut self,
        queue: &mut VecDeque<Next>,
        origins: bool,
        sought: Sought,
    ) -> Option<(Waiting, u32)> {
        loop {
            match queue.front_mut()? {
                Next::One(s, before) => {
                    let next = (*s, *before);
                    queue.pop_front();
                    return Some(next);
                }
                Next::Many(ahead) => {
                    if let Some(s) = ahead.made.pop() {
                        return Some((s, ahead.number));
                    }
                    let Some(i) = ahead.moves.get(ahead.next).copied() else {
                        queue.pop_front();
                        continue;
                    };
                    ahead.next += 1;
                    if let Some(s) = self.go_over(ahead, i, origins, sought) {
                        return Some((s, ahead.number));
                    }
                }
            }
        }
    }

    /// The state a move leads to; those of several places are kept in
    /// `Ahead::made`.
    fn go_over(
        &mut self,
        ahead: &mut Ahead,
        i: u32,
        origins: bool,
        sought: Sought,
    ) -> Option<Waiting> {
        let m = self.moves.get(i);
        let State { at, path: p, .. } = ahead.of;
        let own = (p, ahead.own);
        let next = match ahead.over {
            Over::To { c, call, any } => {
                let rest = p.past(&m.to_path)?;
                if any && !m.into {
                    return None;
                }
                let c = below(&m.to_path, &rest, c)?;
                let path = m.from_path.same(&m.to_path, &p).then(&rest);
                let c = shorter(c, m.from_path.least() + rest.least(), &path);
                if let Place::Instance(f) = self.place_list[m.from as usize]
                    && !self.kept.contains(&f)
                    && !(origins && path.len() == 0)
                {
                    // The object is made here: its methods get it, and what
                    // they do with it is all others hold.
                    let way = Way::On((path.len() > 0).then_some(c));
                    for at in self.instance_names(f).iter().copied().rev() {
                        let next = State {
                            at,
                            path,
                            way,
                            call: None,
                        };
                        ahead.made.push(self.waiting(next, &own));
                    }
                    return ahead.made.pop();
                }
                State {
                    at: m.from,
                    path,
                    way: Way::Back(c),
                    call: self.same_call(at, m.from, call),
                }
            }
            Over::From { c, class, module } => {
                let call = ahead.of.call;
                let rest = p.past(&m.from_path)?;
                // The read is found, and the flow goes on from it.
                if m.flows && p.len() == 0 && sought == Sought::Value {
                    return None;
                }
                // A subclass has the attributes of the class, but is another
                // object. A module kept in a table of them is not followed.
                if class && self.is_class(m.to) || module && m.into {
                    return None;
                }
                // A function called through a module imported by a computed
                // name: a call with an unresolved target, which the report
                // counts.
                if self.inside > 0
                    && matches!(&self.place_list[m.to as usize], Place::Module(n) if n == "*")
                {
                    return None;
                }
                let next = match &self.place_list[m.to as usize] {
                    Place::Return(u) if call == Some(*u) => return None,
                    // Handed to another call of the function.
                    Place::Name(u, _, _) if call == Some(*u) && self.is_parameter(m.to) => None,
                    Place::Name(..) | Place::Return(_) | Place::Called(_) => call,
                    _ => None,
                };
                let path = m.to_path.same(&m.from_path, &p).then(&rest);
                let keep = c.filter(|_| path.len() > 0);
                let keep = keep.and_then(|c| below(&m.from_path, &rest, c));
                let steps = m.to_path.least() + rest.least();
                let keep = keep.map(|c| shorter(c, steps, &path));
                let (way, call) = if m.into {
                    let new = || shorter(rest.least() as u8 + 1, steps, &path);
                    let way = Way::Back(keep.unwrap_or_else(new));
                    (way, self.same_call(at, m.to, call))
                } else {
                    (Way::On(keep), next)
                };
                State {
                    at: m.to,
                    path,
                    way,
                    call,
                }
            }
            Over::Into { c } => {
                if !m.into {
                    return None;
                }
                let rest = p.past(&m.to_path)?;
                let c = below(&m.to_path, &rest, c)?;
                let path = m.from_path.same(&m.to_path, &p).then(&rest);
                let steps = m.from_path.least() + rest.least();
                State {
                    at: m.from,
                    path,
                    way: Way::Back(shorter(c, steps, &path)),
                    call: self.same_call(at, m.from, ahead.of.call),
                }
            }
        };
        Some(self.waiting(next, &own))
    }

    fn waiting(&mut self, s: State, (path, number): &(Path, u32)) -> Waiting {
        let path = match s.path == *path {
            true => *number,
            false => self.path_numbers.number(&s.path),
        };
        Waiting {
            at: s.at,
            path,
            way: s.way,
            call: s.call,
        }
    }

    fn is_class(&self, at: u32) -> bool {
        matches!(&self.place_list[at as usize], Place::Global(s) if self.families.contains_key(s))
    }

    /// The first parameters (`self`) of the methods of a family, and the
    /// other operand of its operators (`a == b`).
    fn instance_names(&mut self, family: u32) -> Rc<[u32]> {
        if let Some(names) = self.own_names.get(&family) {
            return names.clone();
        }
        let mut out = Vec::new();
        for u in self.methods.get(&family).cloned().unwrap_or_default() {
            let unit = &self.units[u as usize];
            if unit.bound
                && !unit.outside_scope
                && let Some(d) = unit.def
            {
                let ps = &d.parameters;
                let both = TAKES_OTHER.contains(&d.name.id.as_str());
                let names = ps.posonlyargs.iter().chain(&ps.args);
                for p in names.take(1 + usize::from(both)) {
                    let name = p.parameter.name.id.to_string();
                    out.push(self.place(Place::Name(u, 0, name)));
                }
            }
        }
        let names: Rc<[u32]> = out.into();
        self.own_names.insert(family, names.clone());
        names
    }

    /// Code may read the name of the place by a computed name.
    fn open(&self, at: u32) -> bool {
        match &self.place_list[at as usize] {
            Place::Name(u, _, _) => self.open_units.contains(u),
            Place::Global(s) => s
                .rsplit_once('.')
                .is_some_and(|(m, _)| self.open_modules.contains(m)),
            _ => false,
        }
    }

    /// The reads of what is written at `target`. Those with `Use::Pass` only
    /// give the object away: from a function no analyzed code calls, a
    /// `return` gives it to other code.
    fn readers(&mut self, target: &Target) -> Result<Vec<Load>, Stop> {
        let mut found = self.readers_at(target)?;
        let of_items = match &target.hooks {
            Hooked::By(families) => families.iter().any(|f| self.item_hooked.contains(f)),
            Hooked::Past => false,
        };
        if let Some(k) = target.key.filter(|k| k & ATTR != 0)
            && (of_items || self.item_hooked.contains(&target.family))
        {
            // `self[name] = value` in `__setattr__`
            found.extend(self.readers_at(&Target {
                key: Some(k & !ATTR),
                ..target.clone()
            })?);
        }
        Ok(found)
    }

    fn readers_at(&mut self, target: &Target) -> Result<Vec<Load>, Stop> {
        let way = match target.key {
            Some(_) => Way::Back(0),
            None => Way::On(None),
        };
        let start = target
            .objects
            .iter()
            .map(|(at, path)| State {
                at: *at,
                path: *path,
                way,
                call: None,
            })
            .collect();
        self.bind_adders();
        self.bind_getters()?;
        let attribute = target.key.is_some_and(|k| k & ATTR != 0);
        self.set = attribute.then(|| (target.hooks.clone(), target.family));
        let sought = match target.key {
            Some(_) => Sought::Written,
            None => Sought::Value,
        };
        let mut reads = ReadsAt {
            key: target.key,
            found: Vec::new(),
            passed: 0,
            known: HashSet::default(),
            holders: HashSet::default(),
        };
        self.walk(start, self.most, false, sought, &mut reads)?;
        let ReadsAt {
            mut found,
            mut known,
            ..
        } = reads;
        // Objects of the same class other code gives to functions nothing
        // calls: the reads of the attribute of that class.
        if attribute
            && target.family != 0
            && let Some(k) = target.key
        {
            let name = self.text_list[(k & !ATTR) as usize].clone();
            let at = self.place(Place::Attr(target.family, name));
            if self.learn(at, false).is_ok()
                && let Some(ls) = self.loads.get(&at)
                && ls.len() <= MAX_READS
            {
                for l in ls {
                    if known.insert((l.unit, l.offset, l.attr, false)) {
                        found.push(Load {
                            does: Use::Read,
                            ..*l
                        });
                    }
                }
            }
        }
        Ok(found)
    }

    fn flow_of(&mut self, unit: u32) -> Option<Rc<UnitFlow>> {
        if let Some(f) = self.unit_flows.get(&unit) {
            return Some(f.clone());
        }
        let u = &self.units[unit as usize];
        let scope = &self.scopes[u.scope?];
        let root = scope_root(&u.code.ast, scope)?;
        let sites = self.implicit_calls(unit).into_keys().collect();
        let f = flow::build_recorded(&u.symbol, u.def?, root, u.code, self.prefix, &sites);
        let mut out = UnitFlow {
            names: HashMap::default(),
            attrs: HashMap::default(),
            calls: HashMap::default(),
            written: HashMap::default(),
        };
        for (offset, node, slot) in f.name_uses {
            out.names.entry(offset).or_default().push((node, slot));
        }
        for r in f.attr_reads {
            if let Some(c) = r.consumer {
                out.attrs
                    .entry((r.offset, r.attr))
                    .or_default()
                    .push((c, r.slot));
            }
        }
        for (node, range) in f.written {
            out.written.entry(node).or_default().push(range);
        }
        for (offset, node, slot) in f.calls_at {
            out.calls.entry(offset).or_default().push((node, slot));
        }
        for v in out.names.values_mut() {
            v.sort();
            v.dedup();
        }
        let out = Rc::new(out);
        self.unit_flows.insert(unit, out.clone());
        Some(out)
    }

    /// Links a written value to the reads of it.
    fn link(
        &mut self,
        g: &FlowGraph,
        node: &str,
        loads: &[Load],
        strict: bool,
        made: &mut Linked,
    ) -> Result<(), Stop> {
        for l in loads {
            if !made.known.insert((l.key(), strict)) {
                continue;
            }
            let u = &self.units[l.unit as usize];
            if u.outside_scope {
                continue;
            }
            if l.attr == Some(NOWHERE) {
                return Err(Stop::Computed);
            }
            if u.def.is_none() {
                match self.module_code(g, node, (l.unit, l.offset), None, &mut made.links) {
                    Some(found) => {
                        made.writes
                            .extend(found.into_iter().map(|(range, target)| ModuleWrite {
                                at: (l.unit, range),
                                target,
                                strict,
                            }));
                        continue;
                    }
                    // The names of a module are read by its own code when it
                    // is imported or run as a script.
                    None if strict => return Err(Stop::ModuleCode),
                    None => continue,
                }
            }
            let given = l.does == Use::Pass;
            if given
                && self
                    .callers_of(l.unit)
                    .iter()
                    .any(|c| !self.units[*c as usize].outside_scope)
                && !(l.attr == Some(CALL) && self.calls_lambda(l.unit, l.offset))
            {
                continue;
            }
            let Some(f) = self.flow_of(l.unit) else {
                continue;
            };
            let users = match l.attr {
                None => f.names.get(&l.offset),
                Some(CALL) => f.calls.get(&l.offset),
                Some(a) => f
                    .attrs
                    .get(&(l.offset, self.text_list[a as usize].as_str().into())),
            };
            for (to, slot) in users.into_iter().flatten() {
                let other = given
                    && l.attr != Some(CALL)
                    && g.nodes
                        .get(to.as_str())
                        .is_none_or(|n| n.kind != NodeKind::Return);
                if to != node && !other {
                    made.links.insert(link_to(node, to, slot.clone()));
                }
            }
        }
        if made.links.len() > MAX_READS {
            return Err(Stop::Reads);
        }
        Ok(())
    }

    /// The call at `offset` is one of a lambda, which has no `return` whose
    /// value is followed to the call.
    fn calls_lambda(&self, unit: u32, offset: u32) -> bool {
        let code = self.units[unit as usize].code;
        self.calls.get(&unit).into_iter().flatten().any(|i| {
            let e = &self.graph.edges[*i];
            let last = e.to.rsplit('.').next();
            let at = e.callsite.as_ref().and_then(|c| c.source.as_ref());
            last.is_some_and(|n| n.starts_with("<lambda"))
                && at
                    .and_then(|s| code.range(s))
                    .is_some_and(|r| r.start().to_u32() == offset)
        })
    }

    /// Links a value the code of a module outside its functions reads to
    /// the parameters that code passes it to (or what it makes of it). Gives
    /// the names, attributes and items it puts it into; none: what it does
    /// is not followed. With `call`, the value is what this call gives.
    fn module_code(
        &mut self,
        g: &FlowGraph,
        node: &str,
        (unit, offset): (u32, u32),
        call: Option<TextRange>,
        links: &mut BTreeSet<FlowLink>,
    ) -> Option<Vec<(TextRange, Target)>> {
        let u = &self.units[unit as usize];
        let (code, module) = (u.code, u.module);
        let body = u.def.map_or(&code.ast.body, |d| &d.body);
        let mut used = Used::default();
        if !used.find(body, offset) {
            return None;
        }
        if let Some(call) = call {
            let around = |r: TextRange| r != call && r.contains_range(call);
            used.calls.retain(|c| around(c.range()));
        }
        let mut params: BTreeSet<(u32, &'m str)> = BTreeSet::new();
        let mut targets: Vec<(TextRange, Target)> = Vec::new();
        let edges = self.calls.get(&unit).cloned().unwrap_or_default();
        // From the call the value is given to outwards.
        while let Some(c) = used.calls.pop() {
            let span = code.span(c.range());
            // Other code gets it, which may give it back.
            let mut other = true;
            for &i in &edges {
                let e = &self.graph.edges[i];
                let at = e.callsite.as_ref().and_then(|c| c.source.as_ref());
                if at != Some(&span) {
                    continue;
                }
                let symbol = e.to.splitn(3, ':').nth(2).unwrap_or(&e.to);
                let us = match (self.unit_of.get(symbol), self.families.get(symbol)) {
                    (Some(u), _) => vec![*u],
                    (None, Some(f)) => self.methods_named(*f, &["__init__", "__new__"]),
                    _ => Vec::new(),
                };
                other = us.is_empty();
                for u in us {
                    let taken = self.taken_by(u, c, offset);
                    other |= taken.is_empty();
                    params.extend(taken.into_iter().map(|p| (u, p)));
                }
            }
            if !other {
                // What it gives is followed from its `return`.
                (used.targets, used.default, used.lambda) = (Vec::new(), None, None);
                break;
            }
            if !c.arguments.range().contains(offset.into()) {
                continue;
            }
            let mut r = Reader {
                unit,
                class: None,
                frames: Vec::new(),
                calls: Rc::new(HashMap::default()),
                implicit: Rc::default(),
                gives: None,
            };
            for c in &used.classes {
                self.enter_class(&mut r, c);
            }
            // `setattr(Item, "rate", args.rate)`
            for s in flow::sets(c) {
                let within = |v: &Expr| v.range().contains(offset.into());
                if s.value.is_some_and(|v| !within(v)) {
                    continue;
                }
                let (family, objects) = self.owner(&mut r, s.object);
                let key = s.name.map_or(ANY, |n| self.attr_key(n));
                let target = Target {
                    objects,
                    family,
                    key: Some(key),
                    hooks: Hooked::default(),
                };
                targets.push((c.range(), target));
            }
            // `ROWS.append(args.rate)`
            if let Expr::Attribute(a) = c.func.as_ref()
                && PUTS.contains(&a.attr.as_str())
            {
                let held = self.found_at(&mut r, &a.value);
                let objects: Vec<(u32, Path)> = held
                    .iter()
                    .filter(|h| h.at != 0 && h.to.len() == 0)
                    .map(|h| (h.at, h.from))
                    .collect();
                let target = Target {
                    objects,
                    family: 0,
                    key: Some(ANY),
                    hooks: Hooked::default(),
                };
                targets.push((c.range(), target));
            }
        }
        if let Some((body, name)) = used.default {
            let of = |x: &Unit<'m>| {
                x.module == module && x.def.is_some_and(|d| body_range(&d.body, d.range) == body)
            };
            let unit = self.units.iter().position(of)?;
            params.insert((unit as u32, name));
        }
        for (u, name) in params {
            let unit = &self.units[u as usize];
            let to = format!("{}:param:{}@args.{name}", self.prefix, unit.symbol);
            if !unit.outside_scope && g.nodes.contains_key(to.as_str()) {
                links.insert(link_to(node, &to, None));
            }
        }
        if let Some(at) = used.lambda {
            // What the lambda gives when it is called.
            let given = self.place(Place::Name(unit, at, RESULT.to_owned()));
            let target = Target {
                objects: vec![(given, HERE)],
                family: 0,
                key: None,
                hooks: Hooked::default(),
            };
            targets.push((TextRange::empty(at.into()), target));
        }
        for t in used.targets {
            if let Some(found) = self.targets.get(&(unit, t.range())) {
                targets.push((t.range(), found.clone()));
            }
        }
        Some(targets)
    }

    /// The parameters of a function that may get what a call has at an
    /// offset.
    fn taken_by(&self, unit: u32, c: &ruff_python_ast::ExprCall, offset: u32) -> Vec<&'m str> {
        let Some((p, skip)) = self.parameters(unit, 0) else {
            return Vec::new();
        };
        let u = &self.units[unit as usize];
        // `shape.area(x)` of `Shape.area = compute_area`: the object is the
        // first argument.
        let held = u.family == 0
            && matches!(c.func.as_ref(), Expr::Attribute(a) if self.on_classes.has(a.attr.as_str()))
            && self.on_classes.holds(&u.symbol);
        if !held {
            return Self::taken_after((p, skip), c, offset);
        }
        let given = &c.arguments;
        let several = given.args.iter().any(Expr::is_starred_expr)
            || given.keywords.iter().any(|k| k.arg.is_none());
        let places = p.posonlyargs.iter().chain(&p.args);
        let needed = places.filter(|x| x.default.is_none()).count();
        let direct = several || given.args.len() + given.keywords.len() >= needed;
        let mut out = Self::taken_after((p, 1), c, offset);
        if direct {
            out.extend(Self::taken_after((p, 0), c, offset));
        }
        out
    }

    /// The same when the call gives the first `skip` parameters itself.
    fn taken_after(
        (p, skip): (&'m Parameters, usize),
        c: &ruff_python_ast::ExprCall,
        offset: u32,
    ) -> Vec<&'m str> {
        let name = |x: &'m ruff_python_ast::ParameterWithDefault| x.parameter.name.id.as_str();
        let positional: Vec<&'m str> = p.posonlyargs.iter().chain(&p.args).map(name).collect();
        let (rest, others) = (
            p.vararg.as_deref().map(|v| v.name.id.as_str()),
            p.kwarg.as_deref().map(|v| v.name.id.as_str()),
        );
        let has = |r: TextRange| r.contains(offset.into());
        if has(c.func.range()) {
            return match c.func.as_ref() {
                // A method of the value.
                Expr::Attribute(a) if has(a.value.range()) => {
                    positional.into_iter().take(skip).collect()
                }
                _ => Vec::new(),
            };
        }
        let mut starred = false;
        for (i, a) in c.arguments.args.iter().enumerate() {
            let star = matches!(a, Expr::Starred(_));
            if has(a.range()) {
                let from = positional.iter().skip(skip + i).copied();
                return match starred || star {
                    true => from.chain(rest).collect(),
                    false => from.chain(rest).take(1).collect(),
                };
            }
            starred |= star;
        }
        let named = positional.iter().skip(skip).copied();
        let named = named.chain(p.kwonlyargs.iter().map(name));
        for k in &c.arguments.keywords {
            if has(k.range()) {
                return match &k.arg {
                    Some(n) => match named.clone().find(|x| *x == n.id.as_str()) {
                        Some(x) => vec![x],
                        None => others.into_iter().collect(),
                    },
                    None => named.chain(others).collect(),
                };
            }
        }
        Vec::new()
    }

    /// The links from a written value to the reads of the object it was
    /// written into. With `added`, by a method: one of an object from other
    /// code is a call of that code, not a write.
    pub(super) fn follow(
        &mut self,
        g: &FlowGraph,
        node: &str,
        added: bool,
        patient: bool,
    ) -> Result<Vec<FlowLink>, Stop> {
        self.most = if patient { MAX_STATES } else { FEW_STATES };
        match self.linked(g, node, added) {
            Err(Stop::Places) if !patient => Err(Stop::Later),
            done => done,
        }
    }

    /// What a call of a method taken from an object adds to
    /// (`add = rows.append`).
    fn added_by(&mut self, unit: u32, s: &Span) -> Option<Target> {
        self.allow();
        self.bind_adders();
        let at = [s.start_line, s.start_column, s.end_line, s.end_column];
        let objects = self.added_to.get(&(unit, at))?.clone();
        Some(Target {
            objects,
            family: 0,
            key: Some(ANY),
            hooks: Hooked::default(),
        })
    }

    /// The analyzed code takes methods that add to an object as values.
    pub(super) fn takes_adders(&self) -> bool {
        self.adds
    }

    /// The links from what a function gives to the reads of where the code
    /// of modules and the bodies of classes put it.
    fn given_at_import(&mut self, g: &FlowGraph, node: &str) -> Result<Vec<FlowLink>, Stop> {
        let function = &g.nodes[node].function;
        let calls = self.at_import.get_or_insert_with(|| {
            let mut calls: HashMap<&'m str, Vec<(u32, &'m Span)>> = HashMap::default();
            for (unit, edges) in &self.calls {
                let u = &self.units[*unit as usize];
                if u.outside_scope {
                    continue;
                }
                for i in edges {
                    let e = &self.graph.edges[*i];
                    // What the function itself calls is in its flow.
                    if u.def.is_some() && e.from.splitn(3, ':').nth(2) == Some(&u.symbol) {
                        continue;
                    }
                    let at = e.callsite.as_ref().and_then(|c| c.source.as_ref());
                    if let (Some(to), Some(at)) = (e.to.splitn(3, ':').nth(2), at) {
                        calls.entry(to).or_default().push((*unit, at));
                    }
                }
            }
            for c in calls.values_mut() {
                c.sort_unstable_by_key(|(u, s)| {
                    (*u, s.start_line, s.start_column, s.end_line, s.end_column)
                });
            }
            calls
        });
        let calls = calls.get(function.as_str()).cloned().unwrap_or_default();
        self.skip_unknown = true;
        self.allow();
        let mut made = Linked::default();
        for (unit, at) in calls {
            self.read_unit(unit);
            let range = self.units[unit as usize]
                .code
                .range(at)
                .ok_or(Stop::ModuleCode)?;
            let from = (unit, range.start().into());
            let found = self.module_code(g, node, from, Some(range), &mut made.links);
            let found = found.ok_or(Stop::ModuleCode)?;
            made.writes
                .extend(found.into_iter().map(|(range, target)| ModuleWrite {
                    at: (unit, range),
                    target,
                    strict: true,
                }));
        }
        let mut links = self.written_by_modules(g, node, made)?;
        // Only what the function gives to these calls.
        for l in &mut links {
            l.kind = EdgeKind::ReturnToCall;
        }
        Ok(links)
    }

    fn linked(&mut self, g: &FlowGraph, node: &str, added: bool) -> Result<Vec<FlowLink>, Stop> {
        let function = &g.nodes.get(node).ok_or(Stop::Unknown)?.function;
        if added && g.nodes[node].kind == NodeKind::Return {
            return self.given_at_import(g, node);
        }
        let unit = *self.unit_of.get(function.as_str()).ok_or(Stop::Unknown)?;
        self.read_unit(unit);
        let flow = self.flow_of(unit).ok_or(Stop::Unknown)?;
        let mut targets: Vec<Target> = flow
            .written
            .get(node)
            .into_iter()
            .flatten()
            .filter_map(|r| self.targets.get(&(unit, *r)).cloned())
            .collect();
        if g.nodes[node].kind == NodeKind::Callsite {
            targets.extend(self.added_by(unit, &g.nodes[node].span));
        }
        let known = |t: &Target| t.family != 0 || t.objects.iter().any(|o| o.0 != 0);
        if targets.is_empty() || added && !targets.iter().any(known) {
            return Err(Stop::Unknown);
        }
        self.skip_unknown = added;
        self.allow();
        let mut made = Linked::default();
        for t in &targets {
            let loads = self.readers(t)?;
            let strict = t.key.is_none();
            self.link(g, node, &loads, strict, &mut made)?;
        }
        self.written_by_modules(g, node, made)
    }

    /// Follows the value on through the writes the code of modules makes.
    fn written_by_modules(
        &mut self,
        g: &FlowGraph,
        node: &str,
        mut made: Linked,
    ) -> Result<Vec<FlowLink>, Stop> {
        let mut seen: HashSet<(u32, TextRange)> = HashSet::default();
        while let Some(w) = made.writes.pop() {
            if !seen.insert(w.at) {
                continue;
            }
            if seen.len() > MAX_MODULE_WRITES {
                return Err(Stop::ModuleCode);
            }
            let loads = match self.module_reads.get(&w.at) {
                Some(known) => known.clone(),
                None => {
                    let found = self.readers(&w.target).map(|loads| {
                        let keys: Vec<LoadKey> = loads.iter().map(Load::key).collect();
                        let parts = self.read_parts.divide(&keys, |_| true);
                        Rc::new((loads, parts))
                    });
                    if self.most == MAX_STATES || !matches!(found, Err(Stop::Places)) {
                        self.module_reads.insert(w.at, found.clone());
                    }
                    found
                }
            };
            let strict = w.strict && w.target.key.is_none();
            let done = loads.and_then(|l| {
                for (part, number) in l.1.of(&l.0) {
                    if number.is_some_and(|n| made.parts.contains(&(n, strict))) {
                        continue;
                    }
                    self.link(g, node, part, strict, &mut made)?;
                    made.parts.extend(number.map(|n| (n, strict)));
                }
                Ok(())
            });
            if w.strict {
                done?;
            }
        }
        Ok(made.links.into_iter().collect())
    }
}

fn link_to(from: &str, to: &str, slot: Option<Id>) -> FlowLink {
    FlowLink {
        from: from.into(),
        to: to.into(),
        kind: EdgeKind::DefUse,
        slot,
        resolution: Resolution::Possible,
    }
}

/// The links made from a written value.
#[derive(Default)]
struct Linked {
    links: BTreeSet<FlowLink>,
    /// The reads linked already: where, of an attribute, only passed on, and
    /// `ModuleWrite::strict`.
    known: HashSet<(LoadKey, bool)>,
    /// The parts of lists whose reads all are.
    parts: HashSet<(u32, bool)>,
    /// What the code of modules writes the value to.
    writes: Vec<ModuleWrite>,
}

/// A write the code of a module makes of a value that is followed.
struct ModuleWrite {
    at: (u32, TextRange),
    target: Target,
    /// Only names of modules lead to it: the value is lost when the write
    /// is not followed.
    strict: bool,
}

/// What a statement of a module does with the value read at an offset.
#[derive(Default)]
struct Used<'m> {
    /// The classes whose bodies the statement is in.
    classes: Vec<&'m ruff_python_ast::StmtClassDef>,
    /// The calls the value is an argument of, or part of one.
    calls: Vec<&'m ruff_python_ast::ExprCall>,
    /// The targets the statement assigns.
    targets: Vec<&'m Expr>,
    /// The default of a parameter, by the body of its function.
    default: Option<(TextRange, &'m str)>,
    /// The lambda the value is in the body of.
    lambda: Option<u32>,
}

impl<'m> ruff_python_ast::statement_visitor::StatementVisitor<'m> for Used<'m> {
    fn visit_stmt(&mut self, s: &'m Stmt) {
        match s {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => return,
            Stmt::Assign(a) => a.targets.iter().for_each(|t| self.target(t)),
            Stmt::AnnAssign(a) if a.value.is_some() => self.target(&a.target),
            Stmt::AugAssign(a) => self.target(&a.target),
            Stmt::For(f) => self.target(&f.target),
            Stmt::With(w) => {
                let bound = w.items.iter().filter_map(|i| i.optional_vars.as_deref());
                bound.for_each(|t| self.target(t));
            }
            _ => {}
        }
        ruff_python_ast::statement_visitor::walk_stmt(self, s);
    }
}

impl<'m> Used<'m> {
    /// Finds the statement; false: what it does is not followed.
    fn find(&mut self, body: &'m [Stmt], offset: u32) -> bool {
        let has = |r: TextRange| r.contains(offset.into());
        let Some(stmt) = body.iter().find(|s| has(s.range())) else {
            return false;
        };
        let within = |e: &Expr| has(e.range());
        match stmt {
            Stmt::Assign(a) => {
                a.targets.iter().for_each(|t| self.target(t));
                self.expr(&a.value, offset);
            }
            Stmt::AnnAssign(a) => {
                self.target(&a.target);
                a.value.iter().for_each(|v| self.expr(v, offset));
            }
            Stmt::AugAssign(a) => {
                self.target(&a.target);
                self.expr(&a.value, offset);
            }
            Stmt::Expr(e) => self.expr(&e.value, offset),
            Stmt::Assert(a) => self.expr(&a.test, offset),
            Stmt::Raise(_) | Stmt::Delete(_) => {}
            Stmt::If(i) => {
                let tests = i.elif_else_clauses.iter().filter_map(|c| c.test.as_ref());
                if let Some(t) = [&*i.test].into_iter().chain(tests).find(|t| within(t)) {
                    self.expr(t, offset);
                    self.bound_in(&i.body);
                    for c in &i.elif_else_clauses {
                        self.bound_in(&c.body);
                    }
                    return true;
                }
                for c in &i.elif_else_clauses {
                    match &c.test {
                        _ if has(c.range) => return self.find(&c.body, offset),
                        _ => {}
                    }
                }
                return self.find(&i.body, offset);
            }
            Stmt::While(w) => {
                if within(&w.test) {
                    self.expr(&w.test, offset);
                    self.bound_in(&w.body);
                    return true;
                }
                return self.find(&w.body, offset) || self.find(&w.orelse, offset);
            }
            Stmt::For(f) => {
                if within(&f.iter) {
                    self.target(&f.target);
                    self.expr(&f.iter, offset);
                    return true;
                }
                return self.find(&f.body, offset) || self.find(&f.orelse, offset);
            }
            Stmt::With(w) => {
                if let Some(i) = w.items.iter().find(|i| within(&i.context_expr)) {
                    i.optional_vars.iter().for_each(|v| self.target(v));
                    self.expr(&i.context_expr, offset);
                    return true;
                }
                return self.find(&w.body, offset);
            }
            Stmt::Try(t) => {
                let handlers = t.handlers.iter().map(|h| {
                    let ExceptHandler::ExceptHandler(h) = h;
                    &h.body
                });
                let parts = [&t.body, &t.orelse, &t.finalbody];
                return parts
                    .into_iter()
                    .chain(handlers)
                    .any(|b| self.find(b, offset));
            }
            Stmt::Match(m) => {
                if within(&m.subject) {
                    self.expr(&m.subject, offset);
                    m.cases.iter().for_each(|c| self.bound_in(&c.body));
                    return true;
                }
                return m.cases.iter().any(|c| self.find(&c.body, offset));
            }
            Stmt::FunctionDef(f) => {
                for p in f.parameters.iter_non_variadic_params() {
                    if let Some(d) = p.default.as_deref().filter(|d| within(d)) {
                        let name = p.parameter.name.id.as_str();
                        self.default = Some((body_range(&f.body, f.range), name));
                        self.expr(d, offset);
                        return true;
                    }
                }
                let decorators = f.decorator_list.iter();
                for d in decorators.filter(|d| within(&d.expression)) {
                    self.expr(&d.expression, offset);
                }
            }
            Stmt::ClassDef(c) => {
                if c.body.iter().any(|s| has(s.range())) {
                    self.classes.push(c);
                    return self.find(&c.body, offset);
                }
                let arguments = c.arguments.iter();
                let given = arguments
                    .flat_map(|a| a.args.iter().chain(a.keywords.iter().map(|k| &k.value)));
                let decorators = c.decorator_list.iter().map(|d| &d.expression);
                for e in given.chain(decorators).filter(|e| within(e)) {
                    self.expr(e, offset);
                }
            }
            _ => return false,
        }
        true
    }

    /// What the statements of a branch bind depends on its condition.
    fn bound_in(&mut self, body: &'m [Stmt]) {
        ruff_python_ast::statement_visitor::StatementVisitor::visit_body(self, body);
    }

    fn target(&mut self, t: &'m Expr) {
        match t {
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.target(e)),
            Expr::List(l) => l.elts.iter().for_each(|e| self.target(e)),
            Expr::Starred(s) => self.target(&s.value),
            t => self.targets.push(t),
        }
    }

    fn expr(&mut self, e: &'m Expr, offset: u32) {
        struct Calls<'a, 'm> {
            used: &'a mut Used<'m>,
            offset: u32,
        }
        impl<'m> Visitor<'m> for Calls<'_, 'm> {
            fn visit_expr(&mut self, e: &'m Expr) {
                if !e.range().contains(self.offset.into()) {
                    return;
                }
                match e {
                    Expr::Call(c) => self.used.calls.push(c),
                    Expr::Named(n) => self.used.target(&n.target),
                    Expr::Lambda(l) if l.body.range().contains(self.offset.into()) => {
                        // Nothing else gets the value before it is called.
                        *self.used = Used {
                            classes: std::mem::take(&mut self.used.classes),
                            lambda: Some(l.range.start().into()),
                            ..Used::default()
                        };
                    }
                    _ => {}
                }
                walk_expr(self, e);
            }
        }
        Calls { used: self, offset }.visit_expr(e);
    }
}

/// `x`, `x.y`, `x.y.z`.
fn flow_dotted(e: &Expr) -> bool {
    match e {
        Expr::Name(_) => true,
        Expr::Attribute(a) => flow_dotted(&a.value),
        _ => false,
    }
}

/// Names imports in a function bind, not those in the functions and classes
/// in it.
fn collect_imports(body: &[Stmt], module: &str, package: bool, out: &mut HashMap<String, String>) {
    use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
    struct Imports<'o> {
        module: &'o str,
        package: bool,
        out: &'o mut HashMap<String, String>,
    }
    impl<'a> StatementVisitor<'a> for Imports<'_> {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            match s {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    self.out
                        .extend(enums::import_aliases(self.module, self.package, s));
                }
                _ => walk_stmt(self, s),
            }
        }
    }
    let mut v = Imports {
        module,
        package,
        out,
    };
    v.visit_body(body);
}

/// Whether a call goes to an object code outside the analyzed code made
/// (`partial(f)()`): it may call a function given to that code. What
/// `methodcaller("run", x)` calls is a call of that call.
pub(super) fn calls_an_object(kind: NodeKind, symbol: &str) -> bool {
    kind == NodeKind::External
        && symbol.ends_with(".__call__")
        && !symbol.ends_with("methodcaller.__call__")
}

/// What a function of `operator` calls of its first argument: a method, or
/// with none the argument itself (`operator.call(run, x)`).
fn operated(func: &Expr) -> Option<Option<&'static str>> {
    let call = |a: &ruff_python_ast::ExprAttribute| {
        a.attr.as_str() == "call"
            && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == "operator")
    };
    match func {
        Expr::Attribute(a) if call(a) => Some(None),
        f => flow::operator_method(f).map(Some),
    }
}

/// Whether a function by the name gives the function it gets with some
/// arguments given.
pub(super) fn makes_partial(name: &str) -> bool {
    matches!(name, "partial" | "partialmethod" | "MethodType")
}

/// Whether a text is, or is a part of, the name a private attribute has
/// outside its class: `_Node__rate`, the `__` of `f"_{name}__rate"`.
fn names_private(text: &str) -> bool {
    text == "__"
        || text.strip_prefix('_').is_some_and(|t| {
            !t.starts_with('_') && t.contains("__") && !t.contains(char::is_whitespace)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paths of up to two steps over keys that match each other in every
    /// way, and longer ones.
    pub(super) fn paths() -> Vec<Path> {
        let keys = [1, 2, 1 | ATTR, 3 | ATTR, ANY, SAME];
        let mut out = vec![Path::default(), Path::one(DEEP)];
        for a in keys {
            out.push(Path::one(a));
            out.push(Path::of(&[a, DEEP]));
            out.extend(keys.iter().map(|b| Path::of(&[a, *b])));
        }
        out
    }

    #[test]
    fn a_path_keeps_its_first_steps() {
        let long: Vec<u32> = (1..=DEPTH as u32 + 3).collect();
        let p = Path::of(&long);
        assert!(p.is_deep());
        assert_eq!((p.len(), p.least()), (DEPTH, DEPTH - 1));
        assert_eq!(p.then(&Path::one(9)), p);
        assert!(!Path::of(&long[..DEPTH]).is_deep());
        // Anything may follow in it, so it goes through longer ones.
        assert_eq!(p.past(&Path::of(&long[..2])).unwrap().least(), DEPTH - 3);
        assert_eq!(
            Path::of(&[1, 2]).past(&Path::of(&[1 | ATTR])),
            Some(Path::one(2))
        );
        assert_eq!(Path::of(&[1, 2]).past(&Path::one(2)), None);
    }

    #[test]
    fn a_trail_knows_what_its_largest_circle_leads_to() {
        // 0 -> 1 -> 2 -> 3 -> 1, 3 -> 4, 5 -> 4, 4 -> 6 (wide), and the
        // smaller circle 7 -> 8 -> 7.
        let at = |at| Waiting {
            at,
            path: 0,
            way: Way::On(None),
            call: None,
        };
        let trail = Trail {
            states: (0..9).map(at).collect(),
            steps: vec![
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 1),
                (3, 4),
                (5, 4),
                (7, 8),
                (8, 7),
            ],
            wide: vec![(4, 6)],
        };
        let circle = trail.circle();
        let places = |are: &[bool]| trail.those(are).map(|s| s.at).collect::<Vec<u32>>();
        let mut of = circle.of.clone();
        of.sort_unstable();
        assert_eq!(of, [1, 2, 3]);
        assert_eq!(places(&circle.ahead), [1, 2, 3, 4, 6]);
        assert_eq!(places(&circle.before), [0, 1, 2, 3]);
    }
}
