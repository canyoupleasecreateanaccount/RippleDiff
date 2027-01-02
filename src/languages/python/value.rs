//! Values of the simulation subset, with CPython semantics (ADR 0002).
//!
//! Anything outside the subset returns `Flow::Unknown` instead of guessing.
//! Semantics were checked against CPython in R1 (`research/r1/probes`).

use crate::fast::{HashMap, HashSet};
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{FromPrimitive, Signed, ToPrimitive, Zero};

use super::dates::{self, Date, DateTime, TimeDelta};
use super::decimal::{Dec, DecError, Rounding, Special};
use super::watch::{self, Tracked};

/// How an Enum class compares: a plain `Enum` member equals only itself;
/// `IntEnum`/`StrEnum` (and `int`/`str` mixins) behave like their value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnumKind {
    Plain,
    Int,
    Str,
    /// Members are also of another class (`class Price(float, Enum)`):
    /// what they do beyond being themselves is not modeled.
    Other,
}

/// One member of an Enum class defined in the analyzed code, or a
/// combination of members of a `Flag` (`R|W`, no name for none of them).
#[derive(Clone, Debug, PartialEq)]
pub struct EnumMember {
    /// Canonical symbol of the class, e.g. `shop.models.Color`.
    pub class: String,
    pub name: String,
    pub kind: EnumKind,
    /// `class C(int, Enum)` / `class C(str, Enum)` rather than IntEnum/StrEnum
    /// (only `str()` differs).
    pub mixin: bool,
    /// Of a `Flag` or `IntFlag`: false when its value is 0.
    pub flag: bool,
    /// Its class compares or hashes members with a method of its own.
    pub custom: bool,
    /// `None` when the member value is not a literal (identity still works).
    pub value: Option<Value>,
}

impl EnumMember {
    pub fn symbol(&self) -> String {
        format!("{}.{}", self.class, self.name)
    }
    fn class_name(&self) -> &str {
        self.class.rsplit('.').next().unwrap_or(&self.class)
    }
}

/// Which dict class a dict value is.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum DictKind {
    #[default]
    Plain,
    /// `collections.defaultdict` with its default factory (None: none).
    Default(Value),
    Counter,
    Ordered,
}

/// The items of a dict and its class; derefs to the items.
#[derive(Debug)]
pub struct DictObj {
    items: Tracked<Vec<(Value, Value)>>,
    pub kind: DictKind,
}

impl std::ops::Deref for DictObj {
    type Target = Tracked<Vec<(Value, Value)>>;
    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

/// Which sequence class a list value is.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ListKind {
    #[default]
    Plain,
    /// `collections.deque` with its `maxlen`.
    Deque(Option<usize>),
    /// `bytearray`: the items are its bytes, as ints.
    Bytes,
}

/// The items of a list and its class; derefs to the items.
#[derive(Debug)]
pub struct ListObj {
    items: Tracked<Vec<Value>>,
    pub kind: ListKind,
}

impl std::ops::Deref for ListObj {
    type Target = Tracked<Vec<Value>>;
    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

#[derive(Clone, Debug)]
pub enum Value {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    Enum(Rc<EnumMember>),
    /// Mutable and shared, like a Python list object (or a
    /// `collections.deque`).
    List(Rc<ListObj>),
    Tuple(Rc<[Value]>),
    /// Insertion-ordered (key, value) pairs; keys compare with Python `==`
    /// (also `defaultdict`, `Counter` and `OrderedDict`).
    Dict(Rc<DictObj>),
    /// `range(start, stop, step)`.
    Range(i64, i64, i64),
    /// `d.keys()`, `d.values()`, `d.items()`: they show what the dict holds
    /// when they are read.
    View(ViewKind, Rc<DictObj>),
    /// An instance of a class from the analyzed code.
    Object(Rc<Object>),
    Decimal(Rc<Dec>),
    Date(Date),
    DateTime(DateTime),
    TimeDelta(TimeDelta),
    /// A class of the analyzed code used as a value (`x.__class__`).
    Class(Rc<str>),
    /// An int outside the i64 range (CPython ints are unbounded); values
    /// that fit are always `Int`.
    BigInt(Rc<BigInt>),
    /// A function of the analyzed code as a value (nested defs, decorators,
    /// bound methods).
    Func(Rc<FuncVal>),
    /// A scenario input built by calling a class: `{"new": ..., "args": ...}`.
    New(Rc<NewVal>),
    /// `slice(start, stop, step)`.
    Slice(Rc<[Value; 3]>),
    /// A `set` (false) or `frozenset` (true): unique items in insertion
    /// order. CPython iterates sets in hash order, which is not modeled:
    /// only order-independent operations read the items.
    Set(Rc<Tracked<Vec<Value>>>, bool),
    /// A generator, evaluated when it was created: the items it yields and
    /// how it ended. Iterating consumes it.
    Gen(Rc<RefCell<GenState>>),
    /// A call of an `async def` function, run when it is awaited.
    Coro(Rc<CoroVal>),
    /// A module of the analyzed code used as a value (`m = block_token`).
    Module(Rc<str>),
    /// A compiled `re` pattern.
    Pattern(Rc<super::regex::Regex>),
    /// A match of a pattern (`re.Match`).
    Match(Rc<MatchVal>),
    /// An immutable `bytes` value.
    Bytes(Rc<[u8]>),
}

/// An `re.Match`: the pattern, the text and the group spans (in chars).
#[derive(Debug)]
pub struct MatchVal {
    pub re: Rc<super::regex::Regex>,
    /// The object matched against.
    pub string: Value,
    pub text: Rc<[char]>,
    pub spans: super::regex::Spans,
    pub pos: usize,
    pub endpos: usize,
}

impl MatchVal {
    /// The text of group `g`, `None` when it did not take part.
    pub fn group(&self, g: usize) -> Option<Value> {
        match (self.spans.get(2 * g)?, self.spans.get(2 * g + 1)?) {
            (Some(s), Some(e)) => Some(self.re.value(&self.text[*s..*e])),
            _ => None,
        }
    }
}

/// Structural (results of two runs compare this way); Python's `==` on
/// matches is identity, see [`equals`].
impl PartialEq for MatchVal {
    fn eq(&self, other: &Self) -> bool {
        self.re == other.re
            && self.string == other.string
            && self.spans == other.spans
            && self.pos == other.pos
            && self.endpos == other.endpos
    }
}

#[derive(Debug, PartialEq)]
pub struct CoroVal {
    pub symbol: String,
    pub args: Vec<Option<Value>>,
    pub kwargs: Vec<(String, Option<Value>)>,
    /// Variables of the enclosing call (a nested `async def`).
    pub captured: Option<Vec<(String, Option<Value>)>>,
    /// The function itself, not what its decorators made of it (the
    /// `func` a decorator's wrapper calls).
    pub raw: bool,
    /// Already awaited (Python refuses a second await).
    pub awaited: std::cell::Cell<bool>,
}

#[derive(Debug, PartialEq)]
pub struct GenState {
    /// The function's name (or `<genexpr>`).
    pub name: String,
    /// The iterator of a builtin (`map(...)`), not of a generator.
    pub kind: Option<ViewKind>,
    pub items: Vec<Value>,
    /// Items already taken.
    pub pos: usize,
    pub end: GenEnd,
    /// What the generator function returns at its end (`None`: not known).
    pub returned: Option<Value>,
    /// Whether its body uses what `send()` passes in (`x = yield`).
    pub reads_sent: bool,
    /// A group of `itertools.groupby`: its groupby and the group's index.
    /// The groups share one iterator, so a group is empty once its groupby
    /// moved past it.
    pub owner: Option<GroupOwner>,
    /// An iterator that makes its items when asked (`itertools.count`,
    /// `cycle`, `repeat` without a count, large combinatoric results).
    /// Consumers that read it to the end see `end` (unknown).
    pub lazy: Option<Lazy>,
    /// The containers the items not taken yet are read from.
    pub live: Option<Live>,
    /// The laziness check of a generator run ahead of time
    /// ([`watch`]), until it is exhausted.
    pub watch: Option<u64>,
    /// Its serial number for the checks of other generators, which may
    /// read it too (see [`watch::advance`]).
    pub serial: u64,
}

impl Drop for GenState {
    fn drop(&mut self) {
        if let Some(id) = self.watch.take() {
            watch::abandon(id);
        }
    }
}

/// Items made on demand.
#[derive(Debug, PartialEq, Clone)]
pub enum Lazy {
    Count {
        next: Value,
        step: Value,
    },
    Cycle {
        saved: Vec<Value>,
        idx: usize,
    },
    Repeat(Value),
    /// Index tuples over pools, in Python's order (`idx` is the tuple to
    /// make next; `None` once exhausted).
    Combo {
        kind: ComboKind,
        /// Shared: `product(xs, repeat=9000)` has 9000 times the same one.
        pools: Vec<Rc<[Value]>>,
        idx: Option<Vec<usize>>,
    },
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum ComboKind {
    Product,
    Permutations,
    Combinations,
    WithReplacement,
}

impl Lazy {
    /// The next item, `Ok(None)` at the end.
    fn produce(&mut self) -> Result<Option<Value>, Flow> {
        match self {
            Lazy::Count { next, step } => {
                let v = next.clone();
                *next = match binop(BinOp::Add, next, step) {
                    Flow::Value(x) => x,
                    other => return Err(other),
                };
                Ok(Some(v))
            }
            Lazy::Cycle { saved, idx } => {
                if saved.is_empty() {
                    return Ok(None);
                }
                let v = saved[*idx].clone();
                *idx = (*idx + 1) % saved.len();
                Ok(Some(v))
            }
            Lazy::Repeat(v) => Ok(Some(v.clone())),
            Lazy::Combo { kind, pools, idx } => {
                let Some(cur) = idx.clone() else {
                    return Ok(None);
                };
                let item = Value::tuple(
                    cur.iter()
                        .enumerate()
                        .map(|(i, &j)| match kind {
                            ComboKind::Product => pools[i][j].clone(),
                            _ => pools[0][j].clone(),
                        })
                        .collect(),
                );
                *idx = combo_next(*kind, pools, cur);
                Ok(Some(item))
            }
        }
    }
}

/// The index tuple after `cur`, in itertools order.
fn combo_next(kind: ComboKind, pools: &[Rc<[Value]>], mut cur: Vec<usize>) -> Option<Vec<usize>> {
    let r = cur.len();
    match kind {
        ComboKind::Product => {
            for i in (0..r).rev() {
                cur[i] += 1;
                if cur[i] < pools[i].len() {
                    return Some(cur);
                }
                cur[i] = 0;
            }
            None
        }
        ComboKind::Combinations => {
            let n = pools[0].len();
            let i = (0..r).rev().find(|&i| cur[i] != i + n - r)?;
            cur[i] += 1;
            for j in i + 1..r {
                cur[j] = cur[j - 1] + 1;
            }
            Some(cur)
        }
        ComboKind::WithReplacement => {
            let n = pools[0].len();
            let i = (0..r).rev().find(|&i| cur[i] != n - 1)?;
            let v = cur[i] + 1;
            for x in cur.iter_mut().skip(i) {
                *x = v;
            }
            Some(cur)
        }
        ComboKind::Permutations => {
            let n = pools[0].len();
            for i in (0..r).rev() {
                let used = &cur[..i];
                if let Some(c) = (cur[i] + 1..n).find(|c| !used.contains(c)) {
                    cur[i] = c;
                    for j in i + 1..r {
                        cur[j] = (0..n).find(|c| !cur[..j].contains(c))?;
                    }
                    return Some(cur);
                }
            }
            None
        }
    }
}

/// The groupby a group belongs to, and the group's index in it.
#[derive(Debug, Clone)]
pub struct GroupOwner(pub std::rc::Weak<RefCell<GenState>>, pub usize);

impl PartialEq for GroupOwner {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0) && self.1 == other.1
    }
}

/// What an iterator reads its items from: Python looks at the container
/// again for each item, which may have changed since the one before.
#[derive(Debug)]
pub struct Live {
    columns: Vec<Column>,
    row: Row,
}

/// Two iterators compare by the items they still give.
impl PartialEq for Live {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// How a row of values makes an item.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// `iter(v)`: the value of the only column.
    Item,
    /// `enumerate(v, start)`.
    Counted(i64),
    /// `zip(a, b)`.
    Zipped,
    /// `reversed(v)`, from this many items on.
    Backwards(usize),
}

#[derive(Debug)]
struct Column {
    of: Value,
    version: u64,
    /// The keys of a dict, the items of a set or `deque` when the iteration
    /// began: it may not get others.
    keys: Vec<Value>,
    /// What it gives, as last read.
    items: Vec<Value>,
}

impl Column {
    fn new(of: &Value) -> Result<Column, Flow> {
        let items = iterate(of)?;
        Ok(Column {
            version: Column::version(of),
            keys: Column::keys(of),
            of: of.clone(),
            items,
        })
    }

    fn version(of: &Value) -> u64 {
        match of {
            Value::List(l) => l.version(),
            Value::Dict(d) | Value::View(_, d) => d.version(),
            Value::Set(s, _) => s.version(),
            _ => 0,
        }
    }

    fn keys(of: &Value) -> Vec<Value> {
        match of {
            Value::Dict(d) | Value::View(_, d) => {
                d.borrow().iter().map(|(k, _)| k.clone()).collect()
            }
            Value::Set(s, _) => s.borrow().clone(),
            Value::List(l) if matches!(l.kind, ListKind::Deque(_)) => l.borrow().clone(),
            _ => Vec::new(),
        }
    }

    /// Reads the container again when it was written to, after `taken` items
    /// were given. `Some`: the iteration ends this way.
    fn refresh(&mut self, taken: usize) -> Option<GenEnd> {
        // Logged as a read even when it is as it was.
        match &self.of {
            Value::List(l) => drop(l.borrow()),
            Value::Dict(d) | Value::View(_, d) => drop(d.borrow()),
            Value::Set(s, _) => drop(s.borrow()),
            _ => return None,
        }
        let version = Column::version(&self.of);
        if version == self.version {
            return None;
        }
        self.version = version;
        // An OrderedDict finds the next key when it gives one: after the
        // last key the iteration is over, whatever is added.
        let ordered =
            matches!(&self.of, Value::Dict(d) | Value::View(_, d) if d.kind == DictKind::Ordered);
        if ordered && taken >= self.keys.len() {
            return Some(GenEnd::Done);
        }
        let keys = Column::keys(&self.of);
        let moved = || keys.iter().zip(&self.keys).any(|(a, b)| !a.same(b));
        if keys.len() != self.keys.len() || ordered && moved() {
            let message = match &self.of {
                Value::Set(..) => "Set changed size during iteration",
                Value::List(_) => "deque mutated during iteration",
                _ if ordered => "OrderedDict mutated during iteration",
                _ => "dictionary changed size during iteration",
            };
            return Some(GenEnd::Raise("RuntimeError".into(), message.into()));
        }
        // Where Python goes on depends on its hash table.
        if moved() {
            return Some(GenEnd::Unknown(
                "the items of the iterated container changed during the loop".into(),
            ));
        }
        if !matches!(self.of, Value::Set(..)) {
            match iterate(&self.of) {
                Ok(items) => self.items = items,
                Err(Flow::Unknown(why)) => return Some(GenEnd::Unknown(why)),
                Err(_) => {}
            }
        }
        None
    }
}

impl Live {
    /// The items at `from` and later.
    fn rows(&self, from: usize) -> Vec<Value> {
        let columns = &self.columns;
        let shortest = columns.iter().map(|c| c.items.len()).min().unwrap_or(0);
        match &self.row {
            Row::Item => columns[0].items.get(from..).unwrap_or_default().to_vec(),
            Row::Counted(start) => (from..shortest)
                .map(|i| {
                    let n = num_bigint::BigInt::from(*start) + num_bigint::BigInt::from(i);
                    Value::tuple(vec![int_value(n), columns[0].items[i].clone()])
                })
                .collect(),
            Row::Zipped => (from..shortest)
                .map(|i| Value::tuple(columns.iter().map(|c| c.items[i].clone()).collect()))
                .collect(),
            Row::Backwards(n) => (from..*n)
                .map_while(|i| columns[0].items.get(n - 1 - i).cloned())
                .collect(),
        }
    }
}

/// Whether what `v` gives to an iteration may change while it goes on.
pub fn is_live(v: &Value) -> bool {
    matches!(
        v,
        Value::List(_) | Value::Dict(_) | Value::View(..) | Value::Set(..)
    )
}

impl GenState {
    /// Reads the containers its items come from again.
    fn refresh(&mut self) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        let before: Vec<u64> = live.columns.iter().map(|c| c.version).collect();
        for c in &mut live.columns {
            if let Some(end) = c.refresh(self.pos) {
                self.items.truncate(self.pos);
                self.end = end;
                return;
            }
        }
        if live.columns.iter().zip(before).any(|(c, v)| c.version != v) {
            self.items.truncate(self.pos);
            self.items.extend(live.rows(self.pos));
        }
        self.live = Some(live);
    }

    /// Items not taken yet (none for a group its groupby moved past).
    pub fn rest(&self) -> &[Value] {
        let stale = self
            .owner
            .as_ref()
            .and_then(|GroupOwner(o, i)| o.upgrade().map(|o| o.borrow().pos > i + 1))
            .unwrap_or(false);
        if stale {
            return &[];
        }
        &self.items[self.pos.min(self.items.len())..]
    }

    /// The next item, `Ok(None)` at the end, or how the generator ends
    /// (an exception ends it: later pulls stop).
    pub fn pull(&mut self) -> Result<Option<Value>, Flow> {
        watch::advance(self.serial);
        if let Some(lazy) = &mut self.lazy {
            let r = lazy.produce();
            if matches!(r, Ok(None)) {
                self.lazy = None;
                self.items.clear();
                self.pos = 1;
                self.end = GenEnd::Done;
            }
            return r;
        }
        self.refresh();
        if let Some(v) = self.rest().first().cloned() {
            self.pos += 1;
            return Ok(Some(v));
        }
        self.past_end();
        match self.end.clone() {
            GenEnd::Done => Ok(None),
            GenEnd::Raise(exc, msg) => {
                self.end = GenEnd::Done;
                Err(raise(&exc, &msg))
            }
            GenEnd::Unknown(r) => Err(unknown(r)),
        }
    }

    /// What the generator returned, given once: a later `next()` raises a
    /// `StopIteration` without it.
    pub fn take_returned(&mut self) -> Option<Value> {
        self.returned.replace(Value::None)
    }

    /// Takes the remaining items; the generator is then past its end.
    pub fn take_rest(&mut self) -> Vec<Value> {
        watch::advance(self.serial);
        self.refresh();
        let items = self.rest().to_vec();
        self.past_end();
        items
    }

    /// Moves past the last item: a generator run ahead of time has then
    /// made all its changes (unless how it ends is unknown).
    pub fn past_end(&mut self) {
        self.pos = self.items.len() + 1;
        self.live = None;
        if !matches!(self.end, GenEnd::Unknown(_))
            && let Some(id) = self.watch.take()
        {
            watch::finish(id);
        }
    }
}

/// Most containers [`poison_all`] marks and [`poisoned_in`] looks at.
const MAX_POISON_WALK: usize = 50_000;

/// The state that ends [`walk_state`]; other state no container has is
/// passed over.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EndsAt {
    /// What cannot be marked: a generator or a coroutine, which a callee may
    /// advance, a module or a class, whose attributes it may set.
    Unmarked,
    /// A generator or a coroutine, whose variables are not looked at.
    Frames,
    Nothing,
}

/// The state each container in `v` and in what it reaches (`v` itself
/// excluded when it is not one), without reading it: `Err` when it reaches
/// state that cannot be marked or too much of it.
fn reached(v: &Value, each: impl FnMut(&Value) -> bool) -> Result<(), ()> {
    walk_state(v, EndsAt::Unmarked, each)
}

/// The objects in `v` and in what it reaches, at most `most`.
pub fn objects_in(v: &Value, most: usize) -> Vec<Rc<Object>> {
    let mut out = Vec::new();
    // Too much state, or some that cannot be walked: those found are given.
    let _ = walk_state(v, EndsAt::Nothing, |v| {
        if let Value::Object(o) = v {
            out.push(o.clone());
        }
        out.len() < most
    });
    out
}

/// See [`reached`].
fn walk_state(v: &Value, ends: EndsAt, mut each: impl FnMut(&Value) -> bool) -> Result<(), ()> {
    let mut seen: HashSet<usize> = HashSet::default();
    let mut stack: Vec<Value> = vec![v.clone()];
    while let Some(v) = stack.pop() {
        let key = match &v {
            Value::List(l) => Some(address(l)),
            Value::Dict(d) => Some(address(d)),
            Value::Object(o) => Some(address(o)),
            Value::Set(items, _) => Some(address(items)),
            Value::Func(f) => Some(address(f)),
            Value::Gen(_) | Value::Coro(_) if ends != EndsAt::Nothing => return Err(()),
            Value::Module(_) | Value::Class(_) if ends == EndsAt::Unmarked => return Err(()),
            Value::Tuple(_) | Value::Slice(_) | Value::New(_) => None,
            Value::View(_, d) => Some(address(d)),
            _ => continue,
        };
        if let Some(k) = key {
            if !seen.insert(k) {
                continue;
            }
            if seen.len() > MAX_POISON_WALK {
                return Err(());
            }
            if !each(&v) {
                return Ok(());
            }
        }
        match &v {
            Value::List(l) => stack.extend(l.quiet().iter().cloned()),
            Value::Dict(d) => {
                if let DictKind::Default(f) = &d.kind {
                    stack.push(f.clone());
                }
                for (k, x) in d.quiet().iter() {
                    stack.push(k.clone());
                    stack.push(x.clone());
                }
            }
            Value::Set(items, _) => stack.extend(items.quiet().iter().cloned()),
            Value::Object(o) => stack.extend(o.attrs.quiet().iter().map(|(_, x)| x.clone())),
            Value::Func(f) => {
                stack.extend(f.attrs.quiet().iter().map(|(_, x)| x.clone()));
                stack.extend(f.captured.iter().filter_map(|(_, x)| x.clone()));
                stack.extend(f.bound.iter().cloned());
                stack.extend(f.partial.iter().flatten().cloned());
                stack.extend(f.partial_kwargs.iter().filter_map(|(_, x)| x.clone()));
            }
            Value::Tuple(items) => stack.extend(items.iter().cloned()),
            Value::View(_, d) => {
                stack.extend(d.quiet().iter().flat_map(|(k, x)| [k.clone(), x.clone()]));
            }
            Value::Slice(items) => stack.extend(items.iter().cloned()),
            Value::New(n) => stack.extend(n.args.iter().map(|(_, x)| x.clone())),
            _ => {}
        }
    }
    Ok(())
}

/// Mark the state of `values` and of everything they reach as unknown (see
/// [`Tracked::poison`]): a function that stopped before finishing
/// received it and may have changed any of it. False, with nothing
/// marked, when that is not possible (see [`reached`]).
pub fn poison_all(values: &[Value], why: &str) -> bool {
    let mut found = Vec::new();
    for v in values {
        if reached(v, |x| {
            found.push(x.clone());
            true
        })
        .is_err()
        {
            return false;
        }
    }
    for x in &found {
        match x {
            Value::List(l) => l.poison(why),
            Value::Dict(d) => d.poison(why),
            Value::Set(items, _) => items.poison(why),
            Value::Object(o) => o.attrs.poison(why),
            Value::Func(f) => f.attrs.poison(why),
            _ => {}
        }
    }
    true
}

/// Whether `v` or something it holds was written to after there were
/// `writes` writes (see [`watch::writes`]), or its state is not known.
pub fn written_since(v: &Value, writes: u64) -> bool {
    let mut written = false;
    let r = reached(v, |x| {
        written |= match x {
            Value::List(l) => l.poisoned() || l.version() > writes,
            Value::Dict(d) => d.poisoned() || d.version() > writes,
            Value::Set(items, _) => items.poisoned() || items.version() > writes,
            Value::Object(o) => o.attrs.poisoned() || o.has_unknown() || o.attrs.version() > writes,
            Value::Func(f) => f.attrs.poisoned() || f.attrs.version() > writes,
            _ => false,
        };
        !written
    });
    written || r.is_err()
}

/// Whether some state `v` holds is not known: marked (see [`poison_all`]),
/// or an attribute assigned an unknown value.
pub fn has_unknown_parts(v: &Value) -> bool {
    let mut open = false;
    let r = walk_state(v, EndsAt::Nothing, |x| {
        open |= match x {
            Value::List(l) => l.poisoned(),
            Value::Dict(d) => d.poisoned(),
            Value::Set(items, _) => items.poisoned(),
            Value::Object(o) if is_external(&o.class) => false,
            Value::Object(o) => o.attrs.poisoned() || o.has_unknown(),
            Value::Func(f) => f.attrs.poisoned(),
            _ => false,
        };
        !open
    });
    open || r.is_err()
}

/// Why some state `v` holds is not known (see [`poison_all`]), without
/// reading it. That of a class or a module it holds is a state of its own:
/// a function that may have changed it stops its caller, or leaves the
/// attribute itself unknown.
pub fn poisoned_in(v: &Value) -> Option<String> {
    if !watch::any_poisoned() {
        return None;
    }
    let mut why = None;
    let r = walk_state(v, EndsAt::Frames, |x| {
        let serial = match x {
            Value::List(l) if l.poisoned() => l.serial(),
            Value::Dict(d) if d.poisoned() => d.serial(),
            Value::Set(items, _) if items.poisoned() => items.serial(),
            Value::Object(o) if o.attrs.poisoned() => o.attrs.serial(),
            Value::Func(f) if f.attrs.poisoned() => f.attrs.serial(),
            _ => return true,
        };
        why = Some(watch::poisoned_reason(serial));
        false
    });
    match (why, r) {
        (Some(w), _) => Some(w),
        // Too much to look at, or state that cannot be marked: whether
        // it holds such state is not known.
        (None, Err(())) => Some(watch::poisoned_reason(0)),
        (None, Ok(())) => None,
    }
}

/// Serials of the containers and objects in `v` (nested ones too, a few
/// levels deep).
pub fn container_serials(v: &Value) -> Vec<u64> {
    fn walk(v: &Value, depth: usize, out: &mut Vec<u64>) {
        if depth > 4 || out.len() > 256 {
            return;
        }
        match v {
            Value::List(l) => {
                out.push(l.serial());
                for x in l.quiet().iter() {
                    walk(x, depth + 1, out);
                }
            }
            Value::Dict(d) => {
                out.push(d.serial());
                for (k, x) in d.quiet().iter() {
                    walk(k, depth + 1, out);
                    walk(x, depth + 1, out);
                }
            }
            Value::Set(items, _) => {
                out.push(items.serial());
                for x in items.quiet().iter() {
                    walk(x, depth + 1, out);
                }
            }
            Value::Object(o) => {
                out.push(o.attrs.serial());
                for (_, x) in o.attrs.quiet().iter() {
                    walk(x, depth + 1, out);
                }
            }
            Value::Tuple(items) => {
                for x in items.iter() {
                    walk(x, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, 0, &mut out);
    out
}

/// How a generator's body ended after its last item.
#[derive(Debug, PartialEq, Clone)]
pub enum GenEnd {
    Done,
    /// It raises this exception (type, message) after its items.
    Raise(String, String),
    /// What it does after its items is not known.
    Unknown(String),
}

impl GenEnd {
    /// Whether two generators end alike. Of an exception only the type
    /// counts, as for the error a function ends with.
    pub fn is_like(&self, other: &GenEnd) -> bool {
        match (self, other) {
            (GenEnd::Raise(a, _), GenEnd::Raise(b, _)) => a == b,
            (a, b) => a == b,
        }
    }
}

impl Value {
    pub fn generator(name: &str, items: Vec<Value>, end: GenEnd) -> Value {
        Value::Gen(Rc::new(RefCell::new(GenState {
            name: name.to_owned(),
            kind: None,
            items,
            pos: 0,
            end,
            returned: Some(Value::None),
            reads_sent: false,
            owner: None,
            lazy: None,
            live: None,
            watch: None,
            serial: watch::new_serial(),
        })))
    }

    /// The iterator `map`, `zip` and the like give.
    pub fn iterator(kind: ViewKind, items: Vec<Value>, end: GenEnd) -> Value {
        let made = Value::generator(kind.name(), items, end);
        if let Value::Gen(g) = &made {
            g.borrow_mut().kind = Some(kind);
        }
        made
    }

    /// An iterator over containers that may change while it goes on.
    pub fn live(kind: Option<ViewKind>, of: &[Value], row: Row) -> Result<Value, Flow> {
        let columns = of.iter().map(Column::new).collect::<Result<_, _>>()?;
        let live = Live { columns, row };
        let name = kind.map_or("iterator", ViewKind::name);
        let made = Value::generator(name, live.rows(0), GenEnd::Done);
        if let Value::Gen(g) = &made {
            let mut g = g.borrow_mut();
            g.kind = kind;
            g.live = Some(live);
        }
        Ok(made)
    }

    /// A generator that makes its items on demand.
    pub fn lazy_generator(name: &str, lazy: Lazy) -> Value {
        let reason = match lazy {
            Lazy::Combo { .. } => {
                "reading this many combinations to the end is outside the simulation subset"
            }
            _ => {
                "an infinite iterator never ends; reading it to the end is outside the simulation subset"
            }
        };
        Value::Gen(Rc::new(RefCell::new(GenState {
            name: name.to_owned(),
            kind: None,
            items: Vec::new(),
            pos: 0,
            end: GenEnd::Unknown(reason.into()),
            returned: Some(Value::None),
            reads_sent: false,
            owner: None,
            lazy: Some(lazy),
            live: None,
            watch: None,
            serial: watch::new_serial(),
        })))
    }
}

#[derive(Debug)]
pub struct FuncVal {
    /// Scope symbol of the `def`.
    pub symbol: String,
    /// Variables of the enclosing function when the `def` ran.
    pub captured: Vec<(String, Option<Value>)>,
    /// `self` (or `cls`) of a bound method.
    pub bound: Option<Value>,
    /// Call the `def` itself, not what its decorators made of it.
    pub raw: bool,
    /// A lambda: the function that contains it and its source range.
    pub lambda: Option<(String, u32, u32)>,
    /// Arguments bound by `functools.partial`.
    pub partial: Vec<Option<Value>>,
    pub partial_kwargs: Vec<(String, Option<Value>)>,
    /// Attributes code set on the function (`func.is_idempotent = True`).
    pub attrs: Tracked<Vec<(String, Value)>>,
}

/// The symbol of a function a context manager made by decorating another
/// one (`@timed()`): what it holds is in its variables.
pub const MANAGED: &str = "<builtin>.contextlib.ContextDecorator.(inner)";

/// Hidden attribute of a function whose attributes are not known: a
/// decorator that gives back the function it is given could not be
/// followed, and it may have set any of them.
pub const FUNC_ATTRS_UNKNOWN: &str = "(attributes)";

/// Hidden attribute of a `functools.partial` with the function it is of,
/// when that one has attributes or the partial gives it nothing.
pub const PARTIAL_OF: &str = "(function)";

/// The docstring Python 3.13 makes of the text in the source: tabs become
/// spaces, and the indentation all lines after the first share goes.
/// `None` for one too long for a value.
pub fn docstring(text: &str) -> Option<Value> {
    let mut plain = String::with_capacity(text.len());
    let mut column = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let n = 8 - column % 8;
                plain.extend(std::iter::repeat_n(' ', n));
                column += n;
            }
            _ => {
                plain.push(c);
                column = if matches!(c, '\n' | '\r') {
                    0
                } else {
                    column + 1
                };
            }
        }
    }
    let (first, rest) = match plain.split_once('\n') {
        Some((first, rest)) => (first, Some(rest)),
        None => (plain.as_str(), None),
    };
    let mut out = first.trim_start_matches(' ').to_owned();
    if let Some(rest) = rest {
        let indent = |l: &str| l.len() - l.trim_start_matches(' ').len();
        let margin = rest.split('\n').filter(|l| indent(l) < l.len());
        let margin = margin.map(indent).min().unwrap_or(0);
        for l in rest.split('\n') {
            out.push('\n');
            out.push_str(&l[margin.min(indent(l))..]);
        }
    }
    (out.len() <= MAX_STR_LEN).then(|| Value::str(&out))
}

impl FuncVal {
    /// Whether it is a `functools.partial` of a function.
    pub fn is_partial(&self) -> bool {
        !self.partial.is_empty()
            || !self.partial_kwargs.is_empty()
            || self.attrs.quiet().iter().any(|(k, _)| k == PARTIAL_OF)
    }

    /// Whether code the simulation could not follow may have set
    /// attributes on the function.
    pub fn attrs_unknown(&self) -> bool {
        self.attrs
            .borrow()
            .iter()
            .any(|(k, _)| k == FUNC_ATTRS_UNKNOWN)
    }

    pub fn attr(&self, name: &str) -> Option<Value> {
        self.attrs
            .borrow()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    pub fn set_attr(&self, name: &str, v: Value) {
        let mut attrs = self.attrs.borrow_mut();
        match attrs.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = v,
            None => attrs.push((name.to_owned(), v)),
        }
    }
}

// Containers can hold themselves (`d["f"] = f` where `f` closes over
// `d`): equality short-cuts on identity and compares a function's
// captured variables by identity, so it never loops.
impl PartialEq for DictObj {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.kind == other.kind
                && visit(1 + 2 * self.items.quiet().len())
                && paired_eq(self, other, || self.items == other.items))
    }
}

impl PartialEq for ListObj {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.kind == other.kind
                && visit(1 + self.items.quiet().len())
                && paired_eq(self, other, || self.items == other.items))
    }
}

/// Structural equality, variant by variant (what `derive` would write).
/// Every container on the way is counted and nested through
/// [`guarded_eq`]: values that share structure compare as trees, and the
/// tree can be far larger than the objects in it.
impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        let items = |a: &[Value], b: &[Value]| {
            a.len() == b.len() && visit(1 + a.len()) && guarded_eq(|| a == b)
        };
        match (self, other) {
            (Value::None, Value::None) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Enum(a), Value::Enum(b)) => a == b,
            (Value::List(a), Value::List(b)) => a == b,
            (Value::Tuple(a), Value::Tuple(b)) => items(a, b),
            (Value::Dict(a), Value::Dict(b)) => a == b,
            (Value::Range(a, b, c), Value::Range(x, y, z)) => (a, b, c) == (x, y, z),
            (Value::View(k, a), Value::View(j, b)) => k == j && a == b,
            (Value::Object(a), Value::Object(b)) => a == b,
            (Value::Decimal(a), Value::Decimal(b)) => a == b,
            (Value::Date(a), Value::Date(b)) => a == b,
            (Value::DateTime(a), Value::DateTime(b)) => a == b,
            (Value::TimeDelta(a), Value::TimeDelta(b)) => a == b,
            (Value::Class(a), Value::Class(b)) => a == b,
            (Value::BigInt(a), Value::BigInt(b)) => a == b,
            (Value::Func(a), Value::Func(b)) => guarded_eq(|| a == b),
            (Value::New(a), Value::New(b)) => visit(1 + a.args.len()) && guarded_eq(|| a == b),
            (Value::Slice(a), Value::Slice(b)) => items(&a[..], &b[..]),
            (Value::Set(a, f), Value::Set(b, g)) => {
                Rc::ptr_eq(a, b)
                    || f == g && visit(1 + a.quiet().len()) && paired_eq(&**a, &**b, || a == b)
            }
            (Value::Gen(a), Value::Gen(b)) => visit(1) && guarded_eq(|| a == b),
            (Value::Coro(a), Value::Coro(b)) => visit(1) && guarded_eq(|| a == b),
            (Value::Module(a), Value::Module(b)) => a == b,
            (Value::Pattern(a), Value::Pattern(b)) => a == b,
            (Value::Match(a), Value::Match(b)) => a == b,
            (Value::Bytes(a), Value::Bytes(b)) => a == b,
            _ => false,
        }
    }
}

/// `f()` one level deeper in a nested equality; false past the depth limit
/// (two different self-containing values; CPython raises RecursionError).
/// During a run that is not an answer: the run stops as too deep.
fn guarded_eq(f: impl FnOnce() -> bool) -> bool {
    let depth = EQ_DEPTH.with(|d| d.get());
    if depth > MAX_DEPTH {
        too_deep();
        return false;
    }
    EQ_DEPTH.with(|d| d.set(depth + 1));
    let r = f();
    EQ_DEPTH.with(|d| d.set(depth));
    r
}

/// [`guarded_eq`] for two values that may hold themselves
/// (`self.references = {self}`): a pair met again inside itself differs
/// in nothing of its own.
fn paired_eq<T>(a: &T, b: &T, f: impl FnOnce() -> bool) -> bool {
    let pair = [a, b].map(|x| std::ptr::from_ref(x) as usize);
    if EQ_PATH.with(|p| p.borrow().contains(&pair)) {
        return true;
    }
    EQ_PATH.with(|p| p.borrow_mut().push(pair));
    let r = guarded_eq(f);
    EQ_PATH.with(|p| p.borrow_mut().pop());
    r
}

/// The same value for a function's captured variable: identity for shared
/// objects, structure for the rest.
fn same_capture(a: &Option<Value>, b: &Option<Value>) -> bool {
    match (a, b) {
        (Some(Value::List(x)), Some(Value::List(y))) => Rc::ptr_eq(x, y),
        (Some(Value::Dict(x)), Some(Value::Dict(y))) => Rc::ptr_eq(x, y),
        (Some(Value::Object(x)), Some(Value::Object(y))) => Rc::ptr_eq(x, y),
        (Some(Value::Func(x)), Some(Value::Func(y))) => Rc::ptr_eq(x, y),
        (Some(Value::Gen(x)), Some(Value::Gen(y))) => Rc::ptr_eq(x, y),
        (Some(Value::Set(x, _)), Some(Value::Set(y, _))) => Rc::ptr_eq(x, y),
        _ => a == b,
    }
}

impl PartialEq for FuncVal {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        let pairs = |a: &[(String, Option<Value>)], b: &[(String, Option<Value>)]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((n, x), (m, y))| n == m && same_capture(x, y))
        };
        self.symbol == other.symbol
            && self.raw == other.raw
            && self.is_partial() == other.is_partial()
            && self.lambda == other.lambda
            && same_capture(&self.bound, &other.bound)
            && pairs(&self.captured, &other.captured)
            && self.partial.len() == other.partial.len()
            && self
                .partial
                .iter()
                .zip(&other.partial)
                .all(|(x, y)| same_capture(x, y))
            && pairs(&self.partial_kwargs, &other.partial_kwargs)
    }
}

#[derive(Debug, PartialEq)]
pub struct NewVal {
    pub class: String,
    pub args: Vec<(String, Value)>,
    /// The constructor goes on after what fails in it (`eval::unfinished`).
    pub unfinished: bool,
}

/// Most decimal digits of an int the evaluator builds.
pub const MAX_INT_DIGITS: u64 = 20_000;

/// An int value, as `Int` when it fits.
pub fn int_value(b: BigInt) -> Value {
    match b.to_i64() {
        Some(i) => Value::Int(i),
        None => Value::BigInt(Rc::new(b)),
    }
}

/// The int of a literal as written (`0xFF_FF`).
pub fn big_literal(text: &str) -> Option<Value> {
    let clean = text.replace('_', "").to_ascii_lowercase();
    let (digits, base) = match clean.get(..2) {
        Some("0x") => (&clean[2..], 16),
        Some("0o") => (&clean[2..], 8),
        Some("0b") => (&clean[2..], 2),
        _ => (clean.as_str(), 10),
    };
    let long = digits.len() as u64 > MAX_INT_DIGITS;
    let n = BigInt::parse_bytes(digits.as_bytes(), base).filter(|_| !long)?;
    Some(int_value(n))
}

/// Any int-like value (bool, int, big int) as a big integer.
pub fn as_bigint(v: &Value) -> Option<BigInt> {
    match v {
        Value::Int(i) => Some(BigInt::from(*i)),
        Value::Bool(b) => Some(BigInt::from(*b as i64)),
        Value::BigInt(b) => Some((**b).clone()),
        _ => None,
    }
}

fn is_intlike(v: &Value) -> bool {
    matches!(v, Value::Int(_) | Value::Bool(_) | Value::BigInt(_))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Dataclass,
    NamedTuple,
    Plain,
}

/// How the entries start that stand for attributes set under a name from
/// outside the analyzed code.
const NAMED_OUTSIDE: &str = "<named ";

/// An instance: class symbol and attributes in definition order.
#[derive(Debug)]
pub struct Object {
    pub class: String,
    pub kind: ObjectKind,
    pub frozen: bool,
    /// Hashed by its fields although it can change (`unsafe_hash=True`).
    pub hashed: bool,
    pub eq: bool,
    pub order: bool,
    /// Fields of a dataclass or a NamedTuple.
    pub fields: Vec<String>,
    /// Fields with `repr=False` and with `compare=False`.
    pub unshown: Vec<String>,
    pub uncompared: Vec<String>,
    pub attrs: Tracked<Vec<(String, Value)>>,
    /// Whether its constructor left out fields that have a default, which
    /// the class holds: what compares all fields is not known then.
    pub left: std::cell::Cell<bool>,
    /// Set by a scenario before the class is looked up in a version.
    pub unresolved: bool,
    /// The class defines comparison, hashing, truthiness or length
    /// methods, which the evaluator calls, or has a base class outside the
    /// analyzed code, which may define them; value-level rules do not
    /// apply.
    pub custom: bool,
    /// Attributes assigned a value the run does not know, with the reason:
    /// reading one is unknown, and so is anything that depends on all of
    /// the object's attributes (equality of fields, repr, the result).
    pub unknown: RefCell<Vec<(String, String)>>,
}

thread_local! {
    /// Nesting of object comparisons: objects can refer to each other
    /// (`app.ctx = ctx; ctx.app = app`), so equality stops at a depth.
    static EQ_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The pairs being compared, outermost first.
    static EQ_PATH: RefCell<Vec<[usize; 2]>> = const { RefCell::new(Vec::new()) };
}

impl PartialEq for Object {
    fn eq(&self, other: &Object) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        self.class == other.class
            && visit(1 + self.attrs.quiet().len())
            && paired_eq(self, other, || {
                *self.attrs.borrow() == *other.attrs.borrow()
            })
            && !self.has_unknown()
            && !other.has_unknown()
    }
}

impl Object {
    /// Its class as a value, as `type(o)` gives it.
    pub fn class_value(&self) -> Value {
        let class = self.class.as_str();
        Value::Class(class.strip_prefix(EXCEPTION_PREFIX).unwrap_or(class).into())
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        // Changed by a generator ahead of Python: unknown, like an
        // attribute assigned an unknown value.
        if watch::pending(self.attrs.serial(), name).is_some() {
            return None;
        }
        let own = !name.starts_with('<');
        for (k, v) in self.attrs.borrow().iter().rev() {
            if k == name {
                return Some(v.clone());
            }
            // It may be the one: see `store_named`.
            if own && k.starts_with(NAMED_OUTSIDE) {
                return None;
            }
        }
        let own = self.attrs_in_items(name)?;
        let items = own.borrow();
        items
            .iter()
            .find(|(k, _)| matches!(k, Value::Str(s) if **s == *name))
            .map(|(_, v)| v.clone())
    }

    /// The items attribute `name` is one of (see `DICT_SELF`).
    fn attrs_in_items(&self, name: &str) -> Option<Rc<DictObj>> {
        if is_hidden(name) || !self.attrs_are_items() {
            return None;
        }
        match self.get(super::library::HELD) {
            Some(Value::Dict(d)) => Some(d),
            _ => None,
        }
    }

    /// Whether `obj.__dict__` is the object itself.
    pub fn attrs_are_items(&self) -> bool {
        self.attrs.quiet().iter().any(|(k, _)| k == DICT_SELF)
    }

    /// `obj.__dict__ = obj`, of an object of a class derived from `dict`.
    pub fn make_attrs_items(&self) {
        self.attrs.borrow_mut().retain(|(k, _)| is_hidden(k));
        self.set(DICT_SELF, Value::Bool(true));
    }

    /// `setattr(self, name, v)` with a name from outside the analyzed code,
    /// `text` in short: kept after the attributes it may replace. From here
    /// on `get` gives only what is written later, and a read has to ask
    /// whether the name is the attribute's (`named_after`).
    pub fn store_named(&self, text: &str, name: Value, v: Value) {
        self.set(
            &format!("{NAMED_OUTSIDE}{text}>"),
            Value::tuple(vec![name, v]),
        );
    }

    /// The same for all items of `mapping`, one from outside the analyzed
    /// code (`self.__dict__.update(mapping)`): it is kept as its own name.
    pub fn store_mapping(&self, mapping: Value) {
        let text = match &mapping {
            Value::Object(m) => format!("**{}", placeholder_label(&m.class)),
            _ => "**".to_owned(),
        };
        self.store_named(&text, mapping.clone(), mapping);
    }

    /// The names from outside, with their values, set after attribute
    /// `name` was last written, the last one first; and what was written.
    pub fn named_after(&self, name: &str) -> (Vec<(Value, Value)>, Option<Value>) {
        let mut out = Vec::new();
        for (k, v) in self.attrs.borrow().iter().rev() {
            if k == name {
                return (out, Some(v.clone()));
            }
            if k.starts_with(NAMED_OUTSIDE)
                && let Value::Tuple(t) = v
                && let [n, v] = &t[..]
            {
                out.push((n.clone(), v.clone()));
            }
        }
        (out, None)
    }

    pub fn set(&self, name: &str, v: Value) {
        if let Some(items) = self.attrs_in_items(name) {
            dict_set(&items, Value::str(name), v);
            return;
        }
        watch::write(self.attrs.serial(), Some(name));
        self.attrs.touch();
        self.unknown.borrow_mut().retain(|(k, _)| k != name);
        let reads = self.attrs.may_hold_reads() || is_grown(self, name, &v);
        let mut attrs = self.attrs.quiet_mut();
        self.attrs.set_may_hold_reads(reads);
        match attrs.iter().position(|(k, _)| k == name) {
            // Written after a name from outside: known again.
            Some(i)
                if attrs[i + 1..]
                    .iter()
                    .any(|(k, _)| k.starts_with(NAMED_OUTSIDE)) =>
            {
                attrs.remove(i);
                attrs.push((name.to_owned(), v));
            }
            Some(i) => attrs[i].1 = v,
            None => attrs.push((name.to_owned(), v)),
        }
    }

    /// The external value attribute `name` of a placeholder stands for,
    /// kept so that every read gives the same object. Not a change of the
    /// object: nothing is recorded as written.
    pub fn grow(&self, name: &str) -> Option<Value> {
        let suffix = format!(".{name}");
        self.grow_as(name, &suffix, &suffix)
    }

    /// The external value this external value gives for `self[key]`,
    /// stored under the name `[key]`.
    /// Questions name it with `named` in place of `key`.
    pub fn grow_item(&self, key: &str, named: &str) -> Option<Value> {
        let name = format!("[{key}]");
        self.grow_as(&name, &name, &format!("[{named}]"))
    }

    /// What reading `self[key]` gives after the code wrote that item: an
    /// external value, which depends on what was written.
    pub fn grow_written(&self, key: &str) -> Option<Value> {
        let name = format!("[{key}]{READ_BACK}");
        self.get(&name)
            .or_else(|| self.grow_as(&name, &name, &name))
    }

    fn grow_as(&self, name: &str, suffix: &str, named: &str) -> Option<Value> {
        let origin = grown_label(placeholder_label(&self.class), suffix)?;
        let child = external_named(&origin, &grown_label(&question_label(self), named)?);
        // What this value was computed from, its parts were computed from.
        if let (Some(args), Value::Object(c)) = (self.get(OPAQUE_ARGS), &child) {
            c.attrs.quiet_mut().push((OPAQUE_ARGS.to_owned(), args));
        }
        // And what the code wrote into its items before this read.
        if let (Some(w), Value::Object(c)) = (item_writes(self), &child) {
            keep_with_args(c, w);
        }
        self.attrs
            .quiet_mut()
            .push((name.to_owned(), child.clone()));
        Some(child)
    }

    /// Record that attribute `name` now holds a value the run does not know.
    pub fn set_unknown(&self, name: &str, reason: String) {
        watch::write(self.attrs.serial(), Some(name));
        self.attrs.touch();
        self.attrs.quiet_mut().retain(|(k, _)| k != name);
        let mut unknown = self.unknown.borrow_mut();
        match unknown.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = reason,
            None => unknown.push((name.to_owned(), reason)),
        }
    }

    /// Why attribute `name` is unknown, when it is.
    pub fn unknown_reason(&self, name: &str) -> Option<String> {
        self.reason_of(name).or_else(|| {
            (!self.named_after(name).0.is_empty())
                .then(|| "it may have been set under a name from outside the analyzed code".into())
        })
    }

    /// As `unknown_reason`, once the names from outside were asked about.
    pub fn reason_of(&self, name: &str) -> Option<String> {
        self.unknown
            .borrow()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, r)| r.clone())
            .or_else(|| watch::pending(self.attrs.serial(), name))
            .or_else(|| {
                let items = self.attrs_in_items(name)?;
                let known = |k: &Value| !matches!(k, Value::Object(o) if is_placeholder(&o.class));
                (items.poisoned() || !items.borrow().iter().all(|(k, _)| known(k)))
                    .then(|| "its attributes are its items, which are not all known".into())
            })
    }

    /// Whether some attribute is unknown.
    pub fn has_unknown(&self) -> bool {
        !self.unknown.borrow().is_empty() || !watch::pending_all(self.attrs.serial()).is_empty()
    }

    /// An unknown attribute and why it is unknown, as text.
    fn first_unknown(&self) -> Option<String> {
        if !self.has_unknown() {
            return None;
        }
        self.unknown_list()
            .first()
            .map(|(name, why)| format!(".{name} of {}: {why}", self.class))
    }

    /// The unknown attributes with their reasons.
    pub fn unknown_list(&self) -> Vec<(String, String)> {
        let mut out = self.unknown.borrow().clone();
        for (k, r) in watch::pending_all(self.attrs.serial()) {
            if !out.iter().any(|(n, _)| *n == k) {
                out.push((k, r));
            }
        }
        out
    }

    /// Remove attribute `name`; whether it was there.
    pub fn remove(&self, name: &str) -> bool {
        if let Some(items) = self.attrs_in_items(name) {
            let before = items.borrow().len();
            let is = |k: &Value| matches!(k, Value::Str(s) if **s == *name);
            items.borrow_mut().retain(|(k, _)| !is(k));
            return before != items.borrow().len();
        }
        let before = self.attrs.borrow().len() + self.unknown.borrow().len();
        self.attrs.borrow_mut().retain(|(k, _)| k != name);
        self.unknown.borrow_mut().retain(|(k, _)| k != name);
        before != self.attrs.borrow().len() + self.unknown.borrow().len()
    }

    /// Values of the fields the generated `==` compares, in order.
    pub fn field_values(&self) -> Option<Vec<Value>> {
        let compared = |f: &&String| !self.uncompared.contains(f);
        let fields = self.fields.iter().filter(compared);
        fields.map(|f| self.get(f)).collect()
    }

    /// The first field that was never given a value (`field(init=False)`)
    /// among those the generated repr shows, or `==` compares.
    pub fn unset_field(&self, shown: bool) -> Option<&String> {
        let left_out = match shown {
            true => &self.unshown,
            false => &self.uncompared,
        };
        (self.fields.iter())
            .filter(|f| !left_out.contains(f))
            .find(|f| self.get(f).is_none() && self.unknown_reason(f).is_none())
    }

    /// The fields the generated repr shows, in order.
    pub fn shown_fields(&self) -> impl Iterator<Item = &String> {
        self.fields.iter().filter(|f| !self.unshown.contains(f))
    }

    pub fn class_name(&self) -> &str {
        // The class of an external value is not known. Error texts built
        // from this name are recognized by `EXTERNAL_TYPE` and never raised.
        if is_placeholder(&self.class) {
            return EXTERNAL_TYPE;
        }
        self.class.rsplit('.').next().unwrap_or(&self.class)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    Keys,
    Values,
    Items,
    Enumerate,
    Zip,
    Map,
    Filter,
    Reversed,
}

impl ViewKind {
    pub fn name(self) -> &'static str {
        match self {
            ViewKind::Keys => "dict_keys",
            ViewKind::Values => "dict_values",
            ViewKind::Items => "dict_items",
            ViewKind::Enumerate => "enumerate",
            ViewKind::Zip => "zip",
            ViewKind::Map => "map",
            ViewKind::Filter => "filter",
            ViewKind::Reversed => "reversed",
        }
    }
}

/// What a view of `d` shows now.
pub fn view_items(kind: ViewKind, d: &DictObj) -> Vec<Value> {
    d.borrow()
        .iter()
        .map(|(k, v)| match kind {
            ViewKind::Keys => k.clone(),
            ViewKind::Values => v.clone(),
            _ => Value::tuple(vec![k.clone(), v.clone()]),
        })
        .collect()
}

/// A set, or the items a view of keys or items shows as one.
pub fn as_set(v: &Value) -> Option<Value> {
    match v {
        Value::Set(..) => Some(v.clone()),
        Value::View(k, d) if *k != ViewKind::Values => {
            Some(Value::Set(Rc::new(Tracked::new(view_items(*k, d))), false))
        }
        _ => None,
    }
}

/// Whether an attribute of an object is one the analyzed code does not see.
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('(') || name == super::library::HELD
}

/// Most elements a container built by the evaluator may hold.
pub const MAX_ITEMS: usize = 10_000;
/// Containers nested deeper than this (or cyclic) are not compared or shown.
/// What a library builds step by step (`fst = insert("a") + fst + delete("b")`)
/// nests by one with each step.
pub const MAX_DEPTH: usize = 250;

/// Result of evaluating one step: a value, a Python exception, or "the
/// analyzer cannot say" (unsupported construct, missing input, budget).
#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    Value(Value),
    Raise { exc: String, msg: String },
    Unknown(String),
}

pub fn raise(exc: &str, msg: &str) -> Flow {
    Flow::Raise {
        exc: exc.into(),
        msg: msg.into(),
    }
}

pub fn unknown(reason: impl Into<String>) -> Flow {
    Flow::Unknown(reason.into())
}

/// Longest string the evaluator builds (repetition and concatenation).
pub const MAX_STR_LEN: usize = 10_000;

/// The reason for a string the evaluator does not build.
pub fn str_too_long() -> Flow {
    unknown(format!(
        "strings longer than {MAX_STR_LEN} bytes are outside the subset"
    ))
}

/// Most nested items one run may copy, compare, hash or print, each
/// counted every time a walk reaches it. Values that share structure
/// (`a = [a, a]` in a loop) are few objects but grow as a tree: this
/// bounds the work of every walk over them.
pub const MAX_WALK: u64 = 2_000_000;

/// The reason for a value nested deeper than the walks over values go.
pub const TOO_DEEP: &str = "nesting too deep for the simulation subset";

/// Most items one run may compare in looking up set items and dict keys.
/// The simulation finds them by comparing with each item in turn, where
/// CPython hashes: `len(set(items))` in a loop that grows `items` is
/// quadratic work in every step, which the step budget does not see.
pub const MAX_LOOKUPS: u64 = 20_000_000;

/// Most items the lists, tuples and dicts one run makes may hold in all.
/// A step can make [`MAX_ITEMS`] of them (`rows.append([0] * 9000)`), so
/// neither that limit nor the step budget keeps the memory of a run small.
pub const MAX_MADE: u64 = 20_000_000;

/// Why the walks over values stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// More than [`MAX_WALK`] items (or a caller's own budget).
    Items,
    /// Nested deeper than `MAX_DEPTH`.
    Depth,
    /// More than [`MAX_LOOKUPS`] items compared in set and dict lookups.
    Lookups,
    /// More than [`MAX_MADE`] items in the containers it made.
    Made,
}

impl Stop {
    pub fn reason(self) -> String {
        match self {
            Stop::Items => format!(
                "copying, comparing or printing more than {MAX_WALK} nested items is outside the subset"
            ),
            Stop::Depth => TOO_DEEP.to_owned(),
            Stop::Lookups => format!(
                "comparing more than {MAX_LOOKUPS} items in set and dict lookups is outside the subset"
            ),
            Stop::Made => {
                format!(
                    "making containers of more than {MAX_MADE} items in all is outside the subset"
                )
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Walk {
    /// A run is counting.
    on: bool,
    walked: u64,
    /// Items compared in set and dict lookups.
    looked: u64,
    /// Items of the containers made.
    made: u64,
    stop: Option<Stop>,
}

const IDLE: Walk = Walk {
    on: false,
    walked: 0,
    looked: 0,
    made: 0,
    stop: None,
};

thread_local! {
    static WALK: std::cell::Cell<Walk> = const { std::cell::Cell::new(IDLE) };
    /// The containers being printed, outermost first: one that holds
    /// itself is shown as CPython shows it (`[...]`).
    static REPR_PATH: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    /// Texts cut out of the names of outside values, by what stands for
    /// them there (`...8f148bea`): a report shows them again.
    static LONG_TEXTS: RefCell<(crate::fast::HashMap<String, String>, usize)> = RefCell::default();
}

/// Forget the texts of the case before.
pub fn begin_case() {
    LONG_TEXTS.with(|t| *t.borrow_mut() = Default::default());
}

/// Keep what `short` stands for in the names of outside values.
pub fn keep_long_text(short: &str, text: &str) {
    /// How long one text may be, and all of a case.
    const MOST: (usize, usize) = (100_000, 8_000_000);
    LONG_TEXTS.with(|t| {
        let (all, size) = &mut *t.borrow_mut();
        if text.len() <= MOST.0 && *size + text.len() <= MOST.1 && !all.contains_key(short) {
            *size += text.len();
            all.insert(short.to_owned(), text.to_owned());
        }
    });
}

/// The text kept for `short` in this case.
pub fn long_text(short: &str) -> Option<String> {
    LONG_TEXTS.with(|t| t.borrow().0.get(short).cloned())
}

/// Count the walks of a new run. Also clears what a run that panicked
/// left behind.
pub fn begin_run() {
    WALK.with(|w| w.set(Walk { on: true, ..IDLE }));
    EQ_DEPTH.with(|d| d.set(0));
    EQ_PATH.with(|p| p.borrow_mut().clear());
    REPR_PATH.with(|p| p.borrow_mut().clear());
}

/// Stop counting: the items walked and why the walks stopped, if they did.
pub fn end_run() -> (u64, Option<Stop>) {
    let w = WALK.with(|w| w.replace(IDLE));
    (w.walked, w.stop)
}

/// Why the run's walks stopped, once they have: values computed after
/// that are not to be used.
pub fn stopped() -> Option<Stop> {
    WALK.with(|w| w.get().stop)
}

/// Count `n` more items; false once the run walked too many (the walk
/// then ends early and its result is not used: the run stops).
pub fn visit(n: usize) -> bool {
    WALK.with(|w| {
        let mut m = w.get();
        if !m.on {
            return true;
        }
        if m.stop.is_none() {
            m.walked += n as u64;
            if m.walked > MAX_WALK {
                m.stop = Some(Stop::Items);
            }
            w.set(m);
        }
        m.stop.is_none()
    })
}

/// Count a lookup among `n` set items or dict keys; false once the run
/// compared too many (the run then stops and the lookup's result is not
/// used).
fn lookup(n: usize) -> bool {
    WALK.with(|w| {
        let mut m = w.get();
        if !m.on {
            return true;
        }
        if m.stop.is_none() {
            m.looked += n as u64;
            if m.looked > MAX_LOOKUPS {
                m.stop = Some(Stop::Lookups);
            }
            w.set(m);
        }
        m.stop.is_none()
    })
}

/// Count the `n` items of a container the run makes (or adds to one): it
/// stops once it made too many.
pub fn count_made(n: usize) {
    WALK.with(|w| {
        let mut m = w.get();
        if m.on && m.stop.is_none() {
            m.made += n as u64;
            if m.made > MAX_MADE {
                m.stop = Some(Stop::Made);
            }
            w.set(m);
        }
    });
}

/// A walk met nesting deeper than it goes: the run stops.
fn too_deep() {
    WALK.with(|w| {
        let mut m = w.get();
        if m.on && m.stop.is_none() {
            m.stop = Some(Stop::Depth);
            w.set(m);
        }
    });
}

/// `f()` without counting, for walks bounded another way (a value
/// [`measure`] accepted).
pub fn unmetered<T>(f: impl FnOnce() -> T) -> T {
    let on = WALK.with(|w| {
        let m = w.get();
        w.set(Walk { on: false, ..m });
        m.on
    });
    let r = f();
    WALK.with(|w| {
        let m = w.get();
        w.set(Walk { on, ..m });
    });
    r
}

/// The address of a shared container, to recognize it again in a walk.
pub fn address<T: ?Sized>(rc: &Rc<T>) -> usize {
    Rc::as_ptr(rc) as *const u8 as usize
}

/// The size of `v` as its repr, a comparison or its JSON form walk it:
/// every item counted each time it is reached, a container inside itself
/// once more. `Err` when that is more than `budget`, or when containers
/// nest deeper than those walks go.
pub fn measure(v: &Value, budget: usize) -> Result<usize, Stop> {
    measured(v, &mut Vec::new(), budget)
}

/// Like [`measure`], with a container that several others hold counted
/// once: the size of `v` for a comparison that remembers what it compared.
pub fn measure_shared(v: &Value, budget: usize) -> Result<usize, Stop> {
    measured(v, &mut crate::fast::HashSet::default(), budget)
}

/// The containers a walk does not enter again.
trait Entered {
    /// False when `container` is one of them already.
    fn enter(&mut self, container: usize) -> bool;
    fn leave(&mut self);
}

/// Those around the current place.
impl Entered for Vec<usize> {
    fn enter(&mut self, container: usize) -> bool {
        let new = !self.contains(&container);
        if new {
            self.push(container);
        }
        new
    }

    fn leave(&mut self) {
        self.pop();
    }
}

/// All seen so far.
impl Entered for crate::fast::HashSet<usize> {
    fn enter(&mut self, container: usize) -> bool {
        self.insert(container)
    }

    fn leave(&mut self) {}
}

fn measured<E: Entered>(v: &Value, entered: &mut E, budget: usize) -> Result<usize, Stop> {
    fn walk<E: Entered>(
        v: &Value,
        depth: usize,
        entered: &mut E,
        left: &mut usize,
    ) -> Result<(), Stop> {
        // Long strings and ints weigh as much as the items their text
        // would be.
        let own = match v {
            Value::Str(s) => 1 + s.len() / 4,
            Value::Bytes(b) => 1 + b.len() / 4,
            Value::BigInt(b) => 1 + (b.bits() / 16) as usize,
            Value::Match(m) => 1 + m.text.len() / 4,
            _ => 1,
        };
        if *left < own {
            return Err(Stop::Items);
        }
        *left -= own;
        let key = match v {
            Value::List(l) => Some(address(l)),
            Value::Dict(d) => Some(address(d)),
            Value::Object(o) => Some(address(o)),
            Value::Set(items, _) => Some(address(items)),
            Value::Gen(g) => Some(address(g)),
            Value::Tuple(_) | Value::Slice(_) | Value::New(_) => None,
            Value::View(_, d) => Some(address(d)),
            _ => return Ok(()),
        };
        if depth >= MAX_DEPTH {
            return Err(Stop::Depth);
        }
        if key.is_some_and(|k| !entered.enter(k)) {
            return Ok(());
        }
        let mut each = |x: &Value| walk(x, depth + 1, entered, left);
        let r = match v {
            Value::List(l) => l.quiet().iter().try_for_each(&mut each),
            Value::Dict(d) => match &d.kind {
                DictKind::Default(f) => each(f),
                _ => Ok(()),
            }
            .and_then(|()| {
                d.quiet()
                    .iter()
                    .try_for_each(|(k, x)| each(k).and_then(|()| each(x)))
            }),
            Value::Object(o) => o.attrs.quiet().iter().try_for_each(|(_, x)| each(x)),
            Value::Set(items, _) => items.quiet().iter().try_for_each(&mut each),
            Value::Gen(g) => match g.try_borrow() {
                Ok(g) => g.rest().iter().try_for_each(&mut each),
                Err(_) => Ok(()),
            },
            Value::Tuple(items) => items.iter().try_for_each(&mut each),
            Value::View(_, d) => {
                for (k, x) in d.quiet().iter() {
                    each(k)?;
                    each(x)?;
                }
                Ok(())
            }
            Value::Slice(items) => items.iter().try_for_each(&mut each),
            Value::New(n) => n.args.iter().try_for_each(|(_, x)| each(x)),
            _ => Ok(()),
        };
        if key.is_some() {
            entered.leave();
        }
        r
    }
    let mut left = budget;
    walk(v, 0, entered, &mut left).map(|()| budget - left)
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Rc::from(s))
    }

    pub fn list(items: Vec<Value>) -> Value {
        Value::list_of(ListKind::Plain, items)
    }

    pub fn list_of(kind: ListKind, items: Vec<Value>) -> Value {
        count_made(items.len());
        Value::List(Rc::new(ListObj {
            items: Tracked::new(items),
            kind,
        }))
    }

    pub fn tuple(items: Vec<Value>) -> Value {
        count_made(items.len());
        Value::Tuple(Rc::from(items))
    }

    pub fn dict(items: Vec<(Value, Value)>) -> Value {
        Value::dict_of(DictKind::Plain, items)
    }

    pub fn dict_of(kind: DictKind, items: Vec<(Value, Value)>) -> Value {
        count_made(items.len());
        Value::Dict(Rc::new(DictObj {
            items: Tracked::new(items),
            kind,
        }))
    }

    /// An independent copy of nested lists and dicts (for stub results,
    /// which must not be shared between calls).
    /// A copy that shares nothing mutable with the original. Containers
    /// and objects that refer to each other (or to themselves) are copied
    /// once each, so cycles and sharing are preserved.
    ///
    /// During a run the copy is counted, and nesting deeper than
    /// `MAX_DEPTH` stops the run; elsewhere the caller copies values
    /// [`measure`] accepted.
    pub fn deep_copy(&self) -> Value {
        self.copy_with(&mut crate::fast::HashMap::default(), 0, false)
    }

    /// A copy of the value as it is now, for comparing it later (`self`
    /// before a method runs), made without logging reads or spending the
    /// run's budget: `None` when it holds state that is not known or more
    /// than `budget` items.
    pub fn snapshot(&self, budget: usize) -> Option<Value> {
        if poisoned_in(self).is_some() || measure(self, budget).is_err() {
            return None;
        }
        Some(self.copy_with(&mut crate::fast::HashMap::default(), 0, true))
    }

    fn copy_with(
        &self,
        memo: &mut crate::fast::HashMap<usize, Value>,
        depth: usize,
        quiet: bool,
    ) -> Value {
        let key = match self {
            Value::List(l) => address(l),
            Value::Dict(d) => address(d),
            Value::Tuple(items) => address(items),
            Value::Set(items, _) => address(items),
            Value::Object(o) => address(o),
            other => return other.clone(),
        };
        if let Some(v) = memo.get(&key) {
            return v.clone();
        }
        if depth > MAX_DEPTH {
            if !quiet {
                too_deep();
            }
            return Value::None;
        }
        if !quiet && !visit(1) {
            return Value::None;
        }
        let depth = depth + 1;
        match self {
            Value::List(l) => {
                let out = Value::list_of(l.kind, Vec::new());
                memo.insert(key, out.clone());
                let items: Vec<Value> = if quiet { l.quiet() } else { l.borrow() }
                    .iter()
                    .map(|v| v.copy_with(memo, depth, quiet))
                    .collect();
                if let Value::List(cell) = &out {
                    *cell.borrow_mut() = items;
                }
                out
            }
            Value::Dict(d) => {
                let out = Value::dict_of(d.kind.clone(), Vec::new());
                memo.insert(key, out.clone());
                let pairs: Vec<(Value, Value)> = if quiet { d.quiet() } else { d.borrow() }
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.copy_with(memo, depth, quiet),
                            v.copy_with(memo, depth, quiet),
                        )
                    })
                    .collect();
                if let Value::Dict(cell) = &out {
                    *cell.borrow_mut() = pairs;
                }
                out
            }
            // Shared tuples and sets are copied once too: a tuple of
            // tuples built in a loop is small, its expansion is not.
            Value::Tuple(items) => {
                let out = Value::tuple(
                    items
                        .iter()
                        .map(|v| v.copy_with(memo, depth, quiet))
                        .collect(),
                );
                memo.insert(key, out.clone());
                out
            }
            Value::Set(items, frozen) => {
                let out = Value::Set(
                    Rc::new(Tracked::new(
                        if quiet { items.quiet() } else { items.borrow() }
                            .iter()
                            .map(|v| v.copy_with(memo, depth, quiet))
                            .collect(),
                    )),
                    *frozen,
                );
                memo.insert(key, out.clone());
                out
            }
            Value::Object(o) => {
                let out = Rc::new(Object {
                    class: o.class.clone(),
                    kind: o.kind,
                    frozen: o.frozen,
                    hashed: o.hashed,
                    eq: o.eq,
                    order: o.order,
                    fields: o.fields.clone(),
                    unshown: o.unshown.clone(),
                    uncompared: o.uncompared.clone(),
                    attrs: Tracked::new(Vec::new()),
                    unresolved: o.unresolved,
                    left: o.left.clone(),
                    unknown: std::cell::RefCell::new(o.unknown_list()),
                    custom: o.custom,
                });
                memo.insert(key, Value::Object(out.clone()));
                let attrs: Vec<(String, Value)> = if quiet {
                    o.attrs.quiet()
                } else {
                    o.attrs.borrow()
                }
                .iter()
                .map(|(k, v)| (k.clone(), v.copy_with(memo, depth, quiet)))
                .collect();
                if quiet {
                    *out.attrs.quiet_mut() = attrs;
                } else {
                    *out.attrs.borrow_mut() = attrs;
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }

    pub fn type_name(&self) -> &str {
        match self {
            Value::None => "NoneType",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "str",
            Value::Enum(m) => m.class_name(),
            Value::List(l) => match l.kind {
                ListKind::Plain => "list",
                ListKind::Deque(_) => "deque",
                ListKind::Bytes => "bytearray",
            },
            Value::Tuple(_) => "tuple",
            Value::Dict(d) => match d.kind {
                DictKind::Plain => "dict",
                DictKind::Default(_) => "defaultdict",
                DictKind::Counter => "Counter",
                DictKind::Ordered => "OrderedDict",
            },
            Value::Range(..) => "range",
            Value::View(k, _) => k.name(),
            Value::Object(o) => o.class_name(),
            Value::Decimal(_) => "Decimal",
            Value::Date(_) => "date",
            Value::DateTime(_) => "datetime",
            Value::TimeDelta(_) => "timedelta",
            Value::Class(_) => "type",
            Value::BigInt(_) => "int",
            Value::Func(f) if f.is_partial() => "functools.partial",
            Value::Func(f) if f.symbol == MANAGED => "function",
            Value::Func(f) if f.symbol.starts_with("<builtin>.") => {
                match f.symbol.strip_prefix("<builtin>.object.") {
                    Some(name) if f.bound.is_none() => slot_kind(name),
                    _ => "builtin_function_or_method",
                }
            }
            Value::Func(f) if f.bound.is_some() => "method",
            Value::Func(_) => "function",
            Value::New(n) => n.class.rsplit('.').next().unwrap_or(&n.class),
            Value::Slice(_) => "slice",
            Value::Set(_, false) => "set",
            Value::Set(_, true) => "frozenset",
            Value::Gen(g) => g.borrow().kind.map_or("generator", ViewKind::name),
            Value::Coro(_) => "coroutine",
            Value::Module(_) => "module",
            Value::Pattern(_) => "Pattern",
            Value::Match(_) => "Match",
            Value::Bytes(_) => "bytes",
        }
    }

    /// Type tag used in reports and scenario values.
    pub fn type_tag(&self) -> &'static str {
        match self {
            Value::None => "NoneType",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "str",
            Value::Enum(_) => "enum",
            Value::List(l) => match l.kind {
                ListKind::Plain => "list",
                ListKind::Deque(_) => "deque",
                ListKind::Bytes => "bytearray",
            },
            Value::Tuple(_) => "tuple",
            Value::Dict(d) => match d.kind {
                DictKind::Plain => "dict",
                DictKind::Default(_) => "defaultdict",
                DictKind::Counter => "Counter",
                DictKind::Ordered => "OrderedDict",
            },
            Value::Range(..) => "range",
            Value::View(k, _) => k.name(),
            // Objects the evaluator builds for the standard library show
            // their class, as `type(x).__name__` does.
            Value::Object(o) => match o.class.as_str() {
                "inspect.FullArgSpec" => "FullArgSpec",
                "urllib.parse.SplitResult" => "SplitResult",
                "urllib.parse.ParseResult" => "ParseResult",
                "urllib.parse.SplitResultBytes" => "SplitResultBytes",
                "urllib.parse.ParseResultBytes" => "ParseResultBytes",
                UNION_CLASS => "UnionType",
                "inspect.Signature" => "Signature",
                "inspect.Parameter" => "Parameter",
                "io.StringIO" => "StringIO",
                "io.BytesIO" => "BytesIO",
                "asyncio.Lock" => "Lock",
                "asyncio.Event" => "Event",
                "asyncio.Semaphore" => "Semaphore",
                "asyncio.BoundedSemaphore" => "BoundedSemaphore",
                _ => "object",
            },
            Value::Decimal(_) => "decimal",
            Value::Date(_) => "date",
            Value::DateTime(_) => "datetime",
            Value::TimeDelta(_) => "timedelta",
            Value::Class(_) => "type",
            Value::BigInt(_) => "int",
            Value::Func(_) => "function",
            Value::New(_) => "object",
            Value::Slice(_) => "slice",
            Value::Set(_, false) => "set",
            Value::Set(_, true) => "frozenset",
            Value::Gen(g) => g.borrow().kind.map_or("generator", ViewKind::name),
            Value::Coro(_) => "coroutine",
            Value::Module(_) => "module",
            Value::Pattern(_) => "Pattern",
            Value::Match(_) => "Match",
            Value::Bytes(_) => "bytes",
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::None => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Enum(m) => match (&m.kind, &m.value) {
                (EnumKind::Plain, _) if !m.flag => true,
                (_, None) => true,
                (_, Some(v)) => v.truthy(),
            },
            Value::List(l) => !l.borrow().is_empty(),
            Value::Tuple(items) => !items.is_empty(),
            Value::Dict(d) => !d.borrow().is_empty(),
            Value::Range(..) => range_len(self) > 0,
            Value::View(_, d) => !d.borrow().is_empty(),
            // Classes with __bool__/__len__ are opaque, so instances are true;
            // a NamedTuple is a tuple.
            Value::Object(o) if o.kind == ObjectKind::NamedTuple => !o.fields.is_empty(),
            Value::Object(_) => true,
            Value::Decimal(d) => !d.is_zero(),
            Value::Date(_) | Value::DateTime(_) => true,
            Value::TimeDelta(td) => !td.is_zero(),
            Value::Class(_) => true,
            Value::BigInt(_) => true,
            Value::Func(_) | Value::New(_) | Value::Slice(_) => true,
            Value::Set(items, _) => !items.borrow().is_empty(),
            Value::Gen(_) | Value::Coro(_) | Value::Module(_) => true,
            Value::Pattern(_) | Value::Match(_) => true,
            Value::Bytes(b) => !b.is_empty(),
        }
    }

    /// Exact equality of value *and* type, for comparing engines and oracle.
    /// Objects, lists and dicts may refer to themselves: a pair of containers
    /// already being compared counts as equal (the rest of the comparison
    /// decides), so cyclic values compare structurally and in linear time.
    pub fn same(&self, other: &Value) -> bool {
        // Values that hold no others need no record of the pairs met.
        let plain = match (self, other) {
            (Value::None, Value::None) => Some(true),
            (Value::Int(a), Value::Int(b)) => Some(a == b),
            (Value::Bool(a), Value::Bool(b)) => Some(a == b),
            (Value::Str(a), Value::Str(b)) => Some(a == b),
            _ => None,
        };
        if let Some(same) = plain {
            return visit(1) && same;
        }
        self.same_at(other, 0, &mut HashSet::default())
    }

    fn same_at(&self, other: &Value, depth: usize, seen: &mut HashSet<(usize, usize)>) -> bool {
        if depth > MAX_DEPTH || !visit(1) {
            return false;
        }
        let seq = |a: &[Value], b: &[Value], seen: &mut HashSet<(usize, usize)>| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same_at(y, depth + 1, seen))
        };
        match (self, other) {
            (Value::Float(a), Value::Float(b)) => {
                a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
            }
            // A member the versions give another value is not the same one.
            (Value::Enum(a), Value::Enum(b)) => {
                a.class == b.class
                    && a.name == b.name
                    && match (&a.value, &b.value) {
                        (Some(x), Some(y)) => x.same_at(y, depth + 1, seen),
                        _ => true,
                    }
            }
            (Value::List(a), Value::List(b)) => {
                if Rc::ptr_eq(a, b)
                    || !seen.insert((
                        Rc::as_ptr(a) as *const u8 as usize,
                        Rc::as_ptr(b) as *const u8 as usize,
                    ))
                {
                    return true;
                }
                a.kind == b.kind && seq(&a.borrow(), &b.borrow(), seen)
            }
            (Value::Tuple(a), Value::Tuple(b)) => seq(a, b, seen),
            (Value::View(ka, a), Value::View(kb, b)) => {
                ka == kb && seq(&view_items(*ka, a), &view_items(*kb, b), seen)
            }
            // Generators: the items still to come and how they end, whatever
            // function they are of.
            (Value::Gen(a), Value::Gen(b)) => {
                if Rc::ptr_eq(a, b) {
                    return true;
                }
                let (a, b) = (a.borrow(), b.borrow());
                a.kind == b.kind
                    && a.lazy.is_none()
                    && b.lazy.is_none()
                    && a.owner.is_none()
                    && b.owner.is_none()
                    && a.end.is_like(&b.end)
                    && match (&a.returned, &b.returned) {
                        (Some(x), Some(y)) => x.same_at(y, depth + 1, seen),
                        _ => false,
                    }
                    && seq(
                        &a.items[a.pos.min(a.items.len())..],
                        &b.items[b.pos.min(b.items.len())..],
                        seen,
                    )
            }
            (Value::Object(a), Value::Object(b)) => {
                if Rc::ptr_eq(a, b)
                    || !seen.insert((
                        Rc::as_ptr(a) as *const u8 as usize,
                        Rc::as_ptr(b) as *const u8 as usize,
                    ))
                {
                    return true;
                }
                if a.has_unknown() || b.has_unknown() {
                    return false;
                }
                // External values are the same when they came from the
                // same place and the code assigned them the same
                // attributes; which other attributes a version happened to
                // read does not matter.
                if is_placeholder(&a.class) || is_placeholder(&b.class) {
                    if a.class != b.class {
                        return false;
                    }
                    // A call with an argument the run did not know: two
                    // runs cannot tell whether they made the same call.
                    if a.class.contains(UNKNOWN_ARGUMENT) && !Rc::ptr_eq(a, b) {
                        return false;
                    }
                    // A call that was passed code or objects of the
                    // analyzed code: their text does not say what they do,
                    // so two runs' results are compared by `same_behavior`.
                    if (has_opaque_args(a) || has_opaque_args(b)) && !Rc::ptr_eq(a, b) {
                        return false;
                    }
                    let assigned = |o: &Object| -> Vec<(String, Value)> {
                        o.attrs
                            .borrow()
                            .iter()
                            .filter(|(k, v)| !is_grown_child(o, k, v))
                            .cloned()
                            .collect()
                    };
                    let (x, y) = (assigned(a), assigned(b));
                    return x.len() == y.len()
                        && x.iter().all(|(k, va)| {
                            y.iter()
                                .any(|(kb, vb)| k == kb && va.same_at(vb, depth + 1, seen))
                        });
                }
                // Attributes by name: the order they were set in is no
                // state of the object (`==` of `vars()` ignores it too).
                let (x, y) = (a.attrs.borrow(), b.attrs.borrow());
                a.class == b.class
                    && x.len() == y.len()
                    && x.iter().all(|(ka, va)| {
                        y.iter()
                            .find(|(kb, _)| kb == ka)
                            .is_some_and(|(_, vb)| va.same_at(vb, depth + 1, seen))
                    })
            }
            (Value::Dict(a), Value::Dict(b)) => {
                if Rc::ptr_eq(a, b)
                    || !seen.insert((
                        Rc::as_ptr(a) as *const u8 as usize,
                        Rc::as_ptr(b) as *const u8 as usize,
                    ))
                {
                    return true;
                }
                if a.kind != b.kind {
                    return false;
                }
                let (a, b) = (a.borrow(), b.borrow());
                a.len() == b.len()
                    && a.iter().zip(b.iter()).all(|((ka, va), (kb, vb))| {
                        ka.same_at(kb, depth + 1, seen) && va.same_at(vb, depth + 1, seen)
                    })
            }
            (a, b) => a == b,
        }
    }

    /// Items of a list or tuple (a copy for lists).
    pub fn seq_items(&self) -> Option<Vec<Value>> {
        match self {
            Value::List(l) => Some(l.borrow().clone()),
            Value::Tuple(items) => Some(items.to_vec()),
            _ => None,
        }
    }

    /// The value an `IntEnum`/`StrEnum` member stands for in arithmetic and
    /// comparisons; other values unchanged. `Err` when it is not known.
    pub fn underlying(&self) -> Result<&Value, Flow> {
        match self {
            Value::Enum(m) if m.kind == EnumKind::Other => Err(unknown(format!(
                "what {} does as a member of another class is outside the simulation subset",
                m.symbol()
            ))),
            Value::Enum(m) if m.kind != EnumKind::Plain => match &m.value {
                Some(v) => Ok(v),
                None => Err(unknown(format!("value of {} is not a literal", m.symbol()))),
            },
            v => Ok(v),
        }
    }
}

/// Python's `str.isprintable()` for one character, which `repr` keeps
/// as is: not a control, format, separator (other than space) or
/// private-use character. Matches CPython for every assigned character of
/// Unicode 15.1; unassigned ones are kept, where CPython escapes them.
fn py_printable(c: char) -> bool {
    const FORMAT: &[(u32, u32)] = &[
        (0xAD, 0xAD),
        (0x600, 0x605),
        (0x61C, 0x61C),
        (0x6DD, 0x6DD),
        (0x70F, 0x70F),
        (0x890, 0x891),
        (0x8E2, 0x8E2),
        (0x180E, 0x180E),
        (0x200B, 0x200F),
        (0x202A, 0x202E),
        (0x2060, 0x2064),
        (0x2066, 0x206F),
        (0xFEFF, 0xFEFF),
        (0xFFF9, 0xFFFB),
        (0x110BD, 0x110BD),
        (0x110CD, 0x110CD),
        (0x13430, 0x1343F),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0001, 0xE0001),
        (0xE0020, 0xE007F),
    ];
    let n = c as u32;
    !(n < 0x20
        || (0x7f..=0x9f).contains(&n)
        || (c != ' ' && is_py_space(c))
        || FORMAT.iter().any(|&(a, b)| (a..=b).contains(&n))
        || (0xE000..=0xF8FF).contains(&n)
        || n >= 0xF0000)
}

/// Python `repr` of a str.
pub fn str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if !py_printable(c) => match c as u32 {
                n @ 0..=0xff => out.push_str(&format!("\\x{n:02x}")),
                n @ 0x100..=0xffff => out.push_str(&format!("\\u{n:04x}")),
                n => out.push_str(&format!("\\U{n:08x}")),
            },
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `repr`, close enough for display (floats use the shortest
/// round-trip form, like CPython).
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", repr_at(self, 0))
    }
}

thread_local! {
    /// Texts of objects only the evaluator can make, by address, while it
    /// shows a container that holds them.
    static TEXTS: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::default());
}

/// `repr(v)` with the texts of the objects in it that a method of the
/// analyzed code gives, by address.
pub fn repr_with(v: &Value, texts: HashMap<usize, String>) -> String {
    let before = TEXTS.replace(texts);
    let text = v.to_string();
    TEXTS.replace(before);
    text
}

fn given_text(at: usize) -> Option<String> {
    TEXTS.with_borrow(|t| {
        if t.is_empty() {
            None
        } else {
            t.get(&at).cloned()
        }
    })
}

/// What a value counts as where an int or a str is needed: the value of a
/// member of an `IntEnum`.
pub fn own_value(v: &Value) -> Flow {
    match v.underlying() {
        Ok(v) => Flow::Value(v.clone()),
        Err(e) => e,
    }
}

fn join_repr(items: &[Value], depth: usize) -> String {
    items
        .iter()
        .map(|v| repr_at(v, depth + 1))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The items of a Counter in `most_common()` order: by count, largest
/// first, ties in insertion order (insertion order when counts do not
/// compare).
pub fn counts_order(items: &[(Value, Value)]) -> Vec<(Value, Value)> {
    let mut out = items.to_vec();
    let comparable = out.iter().all(|(_, v)| {
        matches!(
            v,
            Value::Int(_) | Value::Bool(_) | Value::Float(_) | Value::BigInt(_)
        )
    }) || out.iter().all(|(_, v)| matches!(v, Value::Str(_)));
    if !comparable {
        return out;
    }
    out.sort_by(|a, b| {
        let gt = |x: &Value, y: &Value| {
            matches!(compare(CmpOp::Gt, x, y), Flow::Value(Value::Bool(true)))
        };
        if gt(&b.1, &a.1) {
            std::cmp::Ordering::Greater
        } else if gt(&a.1, &b.1) {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Equal
        }
    });
    out
}

/// A container on [`REPR_PATH`] while its items are printed.
struct OnPath;

impl OnPath {
    /// `None` when the container is already being printed.
    fn enter(key: usize) -> Option<OnPath> {
        REPR_PATH.with(|p| {
            let mut p = p.borrow_mut();
            if p.contains(&key) {
                None
            } else {
                p.push(key);
                Some(OnPath)
            }
        })
    }
}

impl Drop for OnPath {
    fn drop(&mut self) {
        REPR_PATH.with(|p| {
            p.borrow_mut().pop();
        });
    }
}

fn repr_at(v: &Value, depth: usize) -> String {
    if depth > MAX_DEPTH {
        too_deep();
        return "...".into();
    }
    let own = match v {
        Value::Str(s) => 1 + s.len() / 16,
        Value::Bytes(b) => 1 + b.len() / 16,
        _ => 1,
    };
    if !visit(own) {
        return String::new();
    }
    if let Value::Object(o) = v
        && let Some(text) = given_text(address(o))
    {
        return text;
    }
    if let Value::Enum(m) = v
        && let Some(text) = given_text(address(m))
    {
        return text;
    }
    if let Value::Class(c) = v
        && let Some(text) = given_text(address(c))
    {
        return text;
    }
    // A list, tuple, dict, set or dataclass instance that holds itself:
    // CPython prints a placeholder where it comes up again.
    let key = match v {
        Value::List(l) => Some(address(l)),
        Value::Tuple(items) => Some(address(items)),
        Value::Dict(d) => Some(address(d)),
        Value::Set(items, _) => Some(address(items)),
        Value::Object(o) if o.kind == ObjectKind::Dataclass => Some(address(o)),
        _ => None,
    };
    let _on_path = match key.map(OnPath::enter) {
        Some(None) => {
            return match v {
                Value::List(_) => "[...]".into(),
                Value::Tuple(_) => "(...)".into(),
                Value::Set(_, false) => "set(...)".into(),
                Value::Set(_, true) => "frozenset(...)".into(),
                Value::Dict(d) => match &d.kind {
                    DictKind::Plain => "{...}".into(),
                    DictKind::Default(f) => {
                        format!("defaultdict({}, {{...}})", repr_at(f, depth + 1))
                    }
                    DictKind::Counter => "Counter({...})".into(),
                    DictKind::Ordered => "...".into(),
                },
                _ => "...".into(),
            };
        }
        Some(on) => on,
        None => None,
    };
    match v {
        Value::Bytes(b) => super::bytes::repr(b),
        Value::List(l) => match l.kind {
            ListKind::Plain => format!("[{}]", join_repr(&l.borrow(), depth)),
            ListKind::Deque(None) => format!("deque([{}])", join_repr(&l.borrow(), depth)),
            ListKind::Deque(Some(n)) => {
                format!("deque([{}], maxlen={n})", join_repr(&l.borrow(), depth))
            }
            ListKind::Bytes => match byte_items(&l.borrow()) {
                Some(b) => format!("bytearray({})", super::bytes::repr(&b)),
                None => "bytearray(...)".into(),
            },
        },
        Value::Dict(d) if d.kind != DictKind::Plain => {
            let pairs = match d.kind {
                DictKind::Counter => counts_order(&d.borrow()),
                _ => d.borrow().clone(),
            };
            let body = repr_at(&Value::dict(pairs), depth);
            match &d.kind {
                DictKind::Default(f) => format!("defaultdict({}, {body})", repr_at(f, depth + 1)),
                k if d.borrow().is_empty() => format!(
                    "{}()",
                    match k {
                        DictKind::Counter => "Counter",
                        _ => "OrderedDict",
                    }
                ),
                DictKind::Counter => format!("Counter({body})"),
                _ => format!("OrderedDict({body})"),
            }
        }
        Value::Tuple(items) if items.len() == 1 => format!("({},)", repr_at(&items[0], depth + 1)),
        Value::Tuple(items) => format!("({})", join_repr(items, depth)),
        Value::Dict(d) => format!(
            "{{{}}}",
            d.borrow()
                .iter()
                .map(|(k, v)| format!("{}: {}", repr_at(k, depth + 1), repr_at(v, depth + 1)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Gen(g) if let Some(kind) = g.borrow().kind => format!("<{} object>", kind.name()),
        Value::Gen(g) => match &g.borrow().lazy {
            Some(Lazy::Count {
                next,
                step: Value::Int(1),
            }) => {
                format!("count({})", repr_at(next, depth + 1))
            }
            Some(Lazy::Count { next, step }) => {
                format!(
                    "count({}, {})",
                    repr_at(next, depth + 1),
                    repr_at(step, depth + 1)
                )
            }
            Some(Lazy::Repeat(v)) => format!("repeat({})", repr_at(v, depth + 1)),
            _ => format!("<generator object {}>", g.borrow().name),
        },
        Value::Coro(c) => format!(
            "<coroutine object {}>",
            c.symbol.rsplit('.').next().unwrap_or(&c.symbol)
        ),
        // CPython adds the file path, which differs between checkouts.
        Value::Module(m) => format!("<module '{m}'>"),
        Value::Pattern(r) => {
            let pat = repr_at(&r.source(), depth + 1);
            let names = [
                (super::regex::IGNORECASE, "re.IGNORECASE"),
                (super::regex::MULTILINE, "re.MULTILINE"),
                (super::regex::DOTALL, "re.DOTALL"),
                (super::regex::VERBOSE, "re.VERBOSE"),
                (super::regex::ASCII, "re.ASCII"),
            ];
            let shown: Vec<&str> = names
                .iter()
                .filter(|(f, _)| r.flags & f != 0)
                .map(|(_, n)| *n)
                .collect();
            if shown.is_empty() {
                format!("re.compile({pat})")
            } else {
                format!("re.compile({pat}, {})", shown.join("|"))
            }
        }
        Value::Match(m) => format!(
            "<re.Match object; span=({}, {}), match={}>",
            m.spans[0].unwrap_or(0),
            m.spans[1].unwrap_or(0),
            repr_at(&m.group(0).unwrap_or(Value::None), depth + 1)
        ),
        Value::Range(a, b, 1) => format!("range({a}, {b})"),
        Value::Range(a, b, s) => format!("range({a}, {b}, {s})"),
        // Items in sorted order where they compare (CPython prints small
        // ints this way; its order for other items follows hashes).
        Value::Set(items, frozen) => {
            let items = sorted_set_items(&items.borrow());
            let body = join_repr(&items, depth);
            match (frozen, items.is_empty()) {
                (false, true) => "set()".into(),
                (true, true) => "frozenset()".into(),
                (false, false) => format!("{{{body}}}"),
                (true, false) => format!("frozenset({{{body}}})"),
            }
        }
        Value::View(k, d) => {
            let name = match d.kind {
                DictKind::Ordered => format!("o{}", k.name()),
                _ => k.name().to_owned(),
            };
            format!("{name}([{}])", join_repr(&view_items(*k, d), depth))
        }
        Value::Object(o) if o.kind != ObjectKind::Plain => format!(
            "{}({})",
            o.class_name(),
            o.shown_fields()
                .map(|f| match o.get(f) {
                    Some(v) => format!("{f}={}", repr_at(&v, depth + 1)),
                    None => format!("{f}=?"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(o) if is_external(&o.class) => {
            format!("<external {}>", placeholder_label(&o.class))
        }
        Value::Object(o) if is_synthesized(&o.class) => {
            let attrs = o
                .attrs
                .borrow()
                .iter()
                .filter(|(k, v)| !is_grown_child(o, k, v))
                .map(|(k, v)| format!("{k}={}", repr_at(v, depth + 1)))
                .collect::<Vec<_>>()
                .join(", ");
            if attrs.is_empty() {
                format!("<{}>", synthesized_label(&o.class))
            } else {
                format!("<{}: {attrs}>", synthesized_label(&o.class))
            }
        }
        Value::Object(o) if o.class.starts_with(EXCEPTION_PREFIX) => match o.get("args") {
            Some(Value::Tuple(args)) if args.len() == 1 => {
                format!("{}({})", o.class_name(), repr_at(&args[0], depth + 1))
            }
            Some(args @ Value::Tuple(_)) if !args.truthy() => format!("{}()", o.class_name()),
            Some(args) => format!("{}{}", o.class_name(), repr_at(&args, depth + 1)),
            None => format!("{}()", o.class_name()),
        },
        Value::Object(o) if o.class == UNION_CLASS => {
            union_repr(o).unwrap_or_else(|| format!("<{} object>", o.class))
        }
        Value::Object(o) => format!("<{} object>", o.class),
        Value::Decimal(d) => format!("Decimal('{}')", d.to_sci_string()),
        Value::Date(d) => dates::date_repr(*d),
        Value::DateTime(d) => dates::datetime_repr(*d),
        Value::TimeDelta(d) => dates::timedelta_repr(*d),
        Value::Class(c) if matches!(&**c, "Ellipsis" | "NotImplemented") => c.to_string(),
        v if is_deleted(v) => DELETED.into(),
        Value::Class(c) => format!("<class '{c}'>"),
        Value::BigInt(b) => b.to_string(),
        Value::Func(f)
            if let Some(obj) = &f.bound
                && let Some(name) = f.symbol.strip_prefix("<builtin>.") =>
        {
            format!(
                "<built-in method {} of {} object>",
                name.rsplit('.').next().unwrap_or(name),
                obj.type_name()
            )
        }
        // It is shown as the function it was made of.
        Value::Func(f)
            if f.symbol == MANAGED
                && let Some(of) = f.attr("__wrapped__") =>
        {
            repr_at(&of, depth + 1)
        }
        Value::Func(f) if let Some(name) = f.symbol.strip_prefix("<builtin>.") => {
            match name.split_once('.') {
                Some((
                    c @ ("str" | "list" | "dict" | "set" | "frozenset" | "tuple" | "bytes"),
                    m,
                )) => {
                    format!("<method '{m}' of '{c}' objects>")
                }
                Some(("object", m)) if m != "__new__" => {
                    format!("<slot wrapper '{m}' of 'object' objects>")
                }
                _ => format!("<built-in function {name}>"),
            }
        }
        Value::Func(f) => format!("<function {}>", f.symbol),
        Value::Slice(s) => format!(
            "slice({}, {}, {})",
            repr_at(&s[0], depth + 1),
            repr_at(&s[1], depth + 1),
            repr_at(&s[2], depth + 1)
        ),
        Value::New(n) => format!(
            "{}({}){}",
            n.class,
            n.args
                .iter()
                .map(
                    |(k, v)| match k.chars().all(|c| c.is_alphanumeric() || c == '_') {
                        true => format!("{k}={}", repr_at(v, depth + 1)),
                        // A key of `**config` that is no name.
                        false => format!("**{{{}: {}}}", Value::str(k), repr_at(v, depth + 1)),
                    }
                )
                .collect::<Vec<_>>()
                .join(", "),
            if n.unfinished { GOES_ON } else { "" }
        ),
        other => ScalarRepr(other).to_string(),
    }
}

struct ScalarRepr<'a>(&'a Value);

impl fmt::Display for ScalarRepr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Value::None => write!(f, "None"),
            Value::Bool(true) => write!(f, "True"),
            Value::Bool(false) => write!(f, "False"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) if x.is_nan() => write!(f, "nan"),
            Value::Float(x) if x.is_infinite() => {
                write!(f, "{}", if *x > 0.0 { "inf" } else { "-inf" })
            }
            Value::Float(x) => write!(f, "{}", float_repr(*x)),
            Value::Str(s) => write!(f, "{}", str_repr(s)),
            Value::Enum(m) => match &m.value {
                Some(v) if m.name.is_empty() => write!(f, "<{}: {v}>", m.class_name()),
                Some(v) => write!(f, "<{}.{}: {v}>", m.class_name(), m.name),
                None => write!(f, "<{}.{}>", m.class_name(), m.name),
            },
            _ => write!(f, "?"),
        }
    }
}

/// CPython `repr(float)` for a finite value: the shortest round-trip digits,
/// positional for 1e-4 <= |x| < 1e16, otherwise `d.ddde+XX`.
fn float_repr(x: f64) -> String {
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if (-4..16).contains(&exp) {
        let point = exp + 1;
        let body = if point <= 0 {
            format!("0.{}{digits}", "0".repeat((-point) as usize))
        } else if point as usize >= digits.len() {
            format!("{digits}{}.0", "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        };
        format!("{sign}{body}")
    } else {
        let mantissa = match digits.len() {
            1 => digits,
            _ => format!("{}.{}", &digits[..1], &digits[1..]),
        };
        let esign = if exp < 0 { '-' } else { '+' };
        format!("{sign}{mantissa}e{esign}{:02}", exp.abs())
    }
}

/// A value whose repr includes an object address in CPython (functions,
/// generators, coroutines, directly or inside containers), or holds an
/// external value, whose text is not known either.
pub fn shows_address(v: &Value, depth: usize) -> bool {
    text_hidden(v, depth, true)
}

/// A value whose text is not known only because it holds external values:
/// its text is the same whenever it holds the same ones (see
/// `Interp::external_text`).
pub fn text_from_external(v: &Value) -> bool {
    text_hidden(v, 0, true) && !text_hidden(v, 0, false)
}

fn text_hidden(v: &Value, depth: usize, external: bool) -> bool {
    // Each container is searched once: one that holds itself, or is
    // shared, has nothing new the second time.
    fn walk(v: &Value, depth: usize, external: bool, seen: &mut HashSet<usize>) -> bool {
        if depth > 20 || !visit(1) {
            return false;
        }
        let key = match v {
            Value::Gen(g) => {
                return !matches!(g.borrow().lazy, Some(Lazy::Count { .. } | Lazy::Repeat(_)));
            }
            Value::Func(_) | Value::Coro(_) | Value::Module(_) => return true,
            // The class of an external value is not known, so neither is its text.
            Value::Object(o) if is_external(&o.class) => return external,
            Value::List(l) => address(l),
            Value::Tuple(items) => address(items),
            Value::Set(items, _) => address(items),
            Value::Dict(d) => address(d),
            _ => return false,
        };
        if !seen.insert(key) {
            return false;
        }
        let mut walk = |x: &Value| walk(x, depth + 1, external, seen);
        match v {
            Value::List(l) => l.borrow().iter().any(walk),
            Value::Tuple(items) => items.iter().any(walk),
            Value::Set(items, _) => items.borrow().iter().any(walk),
            Value::Dict(d) => {
                matches!(&d.kind, DictKind::Default(f) if walk(f))
                    || d.borrow().iter().any(|(k, x)| walk(k) || walk(x))
            }
            _ => false,
        }
    }
    walk(v, depth, external, &mut HashSet::default())
}

/// Python `str(v)`; `None` when it depends on something not modeled.
pub fn to_str(v: &Value) -> Option<String> {
    if shows_address(v, 0) {
        return None;
    }
    match v {
        Value::Str(s) => Some(s.to_string()),
        Value::Bytes(b) => Some(super::bytes::repr(b)),
        // `inspect.Parameter.KEYWORD_ONLY` formats as its name.
        Value::Enum(m) if m.class == "inspect._ParameterKind" => Some(m.name.clone()),
        Value::Enum(m) => match m.kind {
            // Python 3.11+: IntEnum/StrEnum format as their value; plain Enum
            // and mixins as `Class.MEMBER`.
            EnumKind::Plain if m.name.is_empty() => {
                let v = m.value.as_ref()?;
                Some(format!("{}({v})", m.class_name()))
            }
            EnumKind::Plain | EnumKind::Other => Some(format!("{}.{}", m.class_name(), m.name)),
            _ if m.mixin => Some(format!("{}.{}", m.class_name(), m.name)),
            _ => m.value.as_ref().and_then(to_str),
        },
        // str() of a dataclass/NamedTuple is its repr; a plain object's
        // repr has an address, which is not reproducible.
        // str() of a builtin exception: its message.
        Value::Object(o) if o.class.starts_with(EXCEPTION_PREFIX) && o.has_unknown() => None,
        Value::Object(o) if o.class.starts_with(EXCEPTION_PREFIX) => match o.get("args") {
            Some(Value::Tuple(args)) if args.is_empty() => Some(String::new()),
            // KeyError shows its key as a repr.
            Some(Value::Tuple(args))
                if args.len() == 1
                    && (o.class_name() == "KeyError" || o.get(OF_KEY_ERROR).is_some()) =>
            {
                Some(repr_at(&args[0], 0))
            }
            Some(Value::Tuple(args)) if args.len() == 1 => to_str(&args[0]),
            Some(Value::Tuple(args))
                if matches!(o.class_name(), "UnicodeEncodeError" | "UnicodeDecodeError") =>
            {
                super::bytes::unicode_error_str(o.class_name(), &args)
            }
            Some(_) if o.get("errno").is_some() => os_error_text(o),
            Some(args) => Some(args.to_string()),
            None => Some(String::new()),
        },
        Value::Object(o) if o.class == UNION_CLASS => union_repr(o),
        Value::Object(o) if o.kind == ObjectKind::Plain => None,
        // CPython names these after their C modules (`<class '_io.StringIO'>`).
        Value::Class(c) if c.starts_with("io.") => None,
        Value::Decimal(d) => Some(d.to_sci_string()),
        Value::Date(d) => Some(d.to_string()),
        Value::DateTime(d) => Some(d.to_string()),
        Value::TimeDelta(d) => Some(d.to_string()),
        other => Some(other.to_string()),
    }
}

/// `x ** y` with a float operand (CPython's float_pow).
fn float_pow(x: f64, y: f64) -> Flow {
    if x == 0.0 && y < 0.0 {
        return raise(
            "ZeroDivisionError",
            "0.0 cannot be raised to a negative power",
        );
    }
    if x < 0.0 && y.is_finite() && y.fract() != 0.0 {
        return unknown(
            "a negative number to a fractional power is complex, which is outside the subset",
        );
    }
    let r = x.powf(y);
    if r.is_infinite() && x.is_finite() && y.is_finite() {
        return raise("OverflowError", "(34, 'Numerical result out of range')");
    }
    Flow::Value(Value::Float(r))
}

/// Class of `X | Y` on types (Python 3.10+).
pub const UNION_CLASS: &str = "types.UnionType";
const UNION_ARGS: &str = "\u{0}args";

/// Members of a type union, or the type itself; `None` stands for
/// `NoneType`. Values that are not types give `None`.
pub fn union_members(v: &Value) -> Option<Vec<Value>> {
    match v {
        Value::Class(_) | Value::None => Some(vec![v.clone()]),
        Value::Object(o) if o.class == UNION_CLASS => match o.get(UNION_ARGS) {
            Some(Value::Tuple(items)) => Some(items.to_vec()),
            _ => None,
        },
        _ => None,
    }
}

/// `a | b` on types: a `types.UnionType` with the members in order and
/// without repeats; `None | None` is not a union.
pub fn type_union(a: &Value, b: &Value) -> Option<Value> {
    let (x, y) = (union_members(a)?, union_members(b)?);
    if matches!((a, b), (Value::None, Value::None)) {
        return None;
    }
    let mut members: Vec<Value> = Vec::new();
    for m in x.into_iter().chain(y) {
        let dup = members.iter().any(|e| match (e, &m) {
            (Value::Class(p), Value::Class(q)) => p == q,
            (Value::None, Value::None) => true,
            _ => false,
        });
        if !dup {
            members.push(m);
        }
    }
    // `int | int` is `int`.
    if members.len() == 1 {
        return members.pop();
    }
    let u = plain_object(UNION_CLASS);
    if let Value::Object(o) = &u {
        o.set(UNION_ARGS, Value::Tuple(members.into()));
    }
    Some(u)
}

fn union_repr(o: &Object) -> Option<String> {
    let Some(Value::Tuple(items)) = o.get(UNION_ARGS) else {
        return None;
    };
    let names: Vec<String> = items
        .iter()
        .map(|m| match m {
            Value::Class(c) => c.to_string(),
            _ => "None".to_owned(),
        })
        .collect();
    Some(names.join(" | "))
}

/// `&`, `|`, `^`, `<<`, `>>` on ints and bools.
pub fn bitop(op: &str, a: &Value, b: &Value) -> Flow {
    if op == "|"
        && let Some(u) = type_union(a, b)
    {
        return Flow::Value(u);
    }
    if let (Value::Set(x, frozen), Value::Set(y, _)) = (a, b)
        && matches!(op, "|" | "&" | "-" | "^")
    {
        let (x, y) = (x.borrow().clone(), y.borrow().clone());
        return set_op(op, &x, &y, *frozen);
    }
    let int = |v: &Value| -> Option<BigInt> {
        match as_index(v) {
            Value::Int(i) => Some(BigInt::from(*i)),
            Value::Bool(b) => Some(BigInt::from(*b as i64)),
            Value::BigInt(b) => Some((**b).clone()),
            _ => None,
        }
    };
    let (Some(x), Some(y)) = (int(a), int(b)) else {
        return raise(
            "TypeError",
            &format!(
                "unsupported operand type(s) for {op}: '{}' and '{}'",
                a.type_name(),
                b.type_name()
            ),
        );
    };
    // bool & bool stays a bool.
    if let (Value::Bool(p), Value::Bool(q)) = (a, b) {
        match op {
            "&" => return Flow::Value(Value::Bool(*p & *q)),
            "|" => return Flow::Value(Value::Bool(*p | *q)),
            "^" => return Flow::Value(Value::Bool(*p ^ *q)),
            _ => {}
        }
    }
    let r = match op {
        "&" => x & y,
        "|" => x | y,
        "^" => x ^ y,
        "<<" | ">>" => {
            if y.is_negative() {
                return raise("ValueError", "negative shift count");
            }
            let Some(n) = y.to_usize() else {
                return unknown("shift count too large for the simulation");
            };
            if op == "<<" {
                if n > 4096 {
                    return unknown("shift count too large for the simulation");
                }
                x << n
            } else {
                // Python's >> floors (arithmetic shift).
                if n > 100_000 {
                    if x.is_negative() {
                        BigInt::from(-1)
                    } else {
                        BigInt::from(0)
                    }
                } else {
                    x >> n
                }
            }
        }
        _ => return unknown(format!("operator {op} is outside the simulation subset")),
    };
    Flow::Value(int_value(r))
}

/// The objects a walk through values has met: a list while they are few, as
/// in most walks, then a set.
#[derive(Default)]
pub struct Seen {
    few: Vec<usize>,
    many: Option<HashSet<usize>>,
}

impl Seen {
    /// Whether the object at the address `p` is met for the first time.
    pub fn first(&mut self, p: usize) -> bool {
        const FEW: usize = 32;
        if let Some(many) = &mut self.many {
            return many.insert(p);
        }
        if self.few.contains(&p) {
            return false;
        }
        self.few.push(p);
        if self.few.len() > FEW {
            self.many = Some(self.few.drain(..).collect());
        }
        true
    }
}

/// Whether a value holds an object with an attribute the run does not know.
pub fn holds_unknown_attr(v: &Value) -> bool {
    first_unknown_attr(v).is_some()
}

/// Why the first unknown attribute of the objects `v` holds is unknown.
pub fn first_unknown_attr(v: &Value) -> Option<String> {
    fn any<'a>(
        items: impl IntoIterator<Item = &'a Value>,
        depth: usize,
        seen: &mut Seen,
    ) -> Option<String> {
        items.into_iter().find_map(|x| walk(x, depth + 1, seen))
    }
    fn walk(v: &Value, depth: usize, seen: &mut Seen) -> Option<String> {
        if depth > MAX_DEPTH {
            too_deep();
            return Some("the value is nested too deeply".into());
        }
        if !visit(1) {
            return Some("the value is too large".into());
        }
        let place = match v {
            Value::Object(o) => Some(Rc::as_ptr(o) as *const u8 as usize),
            Value::List(l) => Some(Rc::as_ptr(l) as *const u8 as usize),
            Value::Dict(d) => Some(Rc::as_ptr(d) as *const u8 as usize),
            _ => None,
        };
        if place.is_some_and(|p| !seen.first(p)) {
            return None;
        }
        match v {
            Value::Object(o) => match o.first_unknown() {
                Some(why) => Some(why),
                None => any(o.attrs.borrow().iter().map(|(_, x)| x), depth, seen),
            },
            Value::List(l) => any(l.borrow().iter(), depth, seen),
            Value::Dict(d) => any(d.borrow().iter().flat_map(|(k, x)| [k, x]), depth, seen),
            Value::Tuple(items) => any(items.iter(), depth, seen),
            Value::View(_, d) => walk(&Value::Dict(d.clone()), depth + 1, seen),
            Value::Set(items, _) => any(items.borrow().iter(), depth, seen),
            Value::Gen(g) => {
                let g = g.borrow();
                any(g.items.iter().chain(&g.returned), depth, seen)
            }
            _ => None,
        }
    }
    walk(v, 0, &mut Seen::default())
}

/// Why some of what `v`, held by `root`, holds is not known: the state of a
/// container or an attribute of an object. What `root` itself holds beside
/// `v` does not count when `v` leads back to it.
pub fn unknown_beside(v: &Value, root: &Object) -> Option<String> {
    fn any<'a>(
        mut items: impl Iterator<Item = &'a Value>,
        depth: usize,
        seen: &mut Vec<usize>,
    ) -> Option<String> {
        items.find_map(|x| walk(x, depth + 1, seen))
    }
    fn walk(v: &Value, depth: usize, seen: &mut Vec<usize>) -> Option<String> {
        if depth > MAX_DEPTH {
            return Some("it is nested too deeply".into());
        }
        let (place, poisoned) = match v {
            Value::Object(o) => (address(o), o.attrs.poisoned().then(|| o.attrs.serial())),
            Value::List(l) => (address(l), l.poisoned().then(|| l.serial())),
            Value::Dict(d) => (address(d), d.poisoned().then(|| d.serial())),
            Value::View(_, d) => (address(d), d.poisoned().then(|| d.serial())),
            Value::Set(items, _) => (address(items), items.poisoned().then(|| items.serial())),
            Value::Tuple(items) => (address(items), None),
            Value::Gen(g) => (address(g), None),
            Value::Func(f) => {
                return f
                    .attrs
                    .poisoned()
                    .then(|| watch::poisoned_reason(f.attrs.serial()));
            }
            _ => return None,
        };
        if let Some(serial) = poisoned {
            return Some(watch::poisoned_reason(serial));
        }
        if seen.contains(&place) {
            return None;
        }
        seen.push(place);
        if seen.len() > 2_000 {
            return Some("it is too large".into());
        }
        match v {
            Value::Object(o) => match o.first_unknown() {
                Some(why) => Some(why),
                None => any(o.attrs.quiet().iter().map(|(_, x)| x), depth, seen),
            },
            Value::List(l) => any(l.quiet().iter(), depth, seen),
            Value::Dict(d) | Value::View(_, d) => {
                any(d.quiet().iter().flat_map(|(k, x)| [k, x]), depth, seen)
            }
            Value::Tuple(items) => any(items.iter(), depth, seen),
            Value::Set(items, _) => any(items.quiet().iter(), depth, seen),
            Value::Gen(g) => {
                let g = g.borrow();
                any(g.items.iter().chain(&g.returned), depth, seen)
            }
            _ => None,
        }
    }
    walk(
        v,
        0,
        &mut vec![std::ptr::from_ref(root).cast::<u8>() as usize],
    )
}

/// Class prefix of objects exploration builds for parameters from the
/// attributes a function reads (duck-typed inputs).
pub const SYNTHESIZED_PREFIX: &str = "<input>.";

pub fn is_synthesized(class: &str) -> bool {
    class.starts_with(SYNTHESIZED_PREFIX)
}

/// `<input>.config` -> `config`.
pub fn synthesized_label(class: &str) -> &str {
    class.strip_prefix(SYNTHESIZED_PREFIX).unwrap_or(class)
}

/// Between the class a made-up input is named after and its number, when
/// other inputs are named after the same class (`Foo@2`).
pub const NUMBERED: char = '@';

/// The class that `label` (or its first part, before an attribute) names:
/// `Foo@2` stands for a `Foo`.
pub fn unnumbered(label: &str) -> &str {
    label.split(NUMBERED).next().unwrap_or(label)
}

/// An object with exactly these attributes.
pub fn synthesized_object(label: &str, attrs: Vec<(String, Value)>) -> Value {
    stand_in(label, attrs, false)
}

/// The same; `custom`: the class it is named after compares or hashes its
/// objects with methods of its own.
pub fn stand_in(label: &str, attrs: Vec<(String, Value)>, custom: bool) -> Value {
    Value::Object(Rc::new(Object {
        class: format!("{SYNTHESIZED_PREFIX}{label}"),
        kind: ObjectKind::Plain,
        frozen: false,
        hashed: false,
        eq: false,
        order: false,
        fields: Vec::new(),
        unshown: Vec::new(),
        uncompared: Vec::new(),
        attrs: Tracked::new(attrs),
        unresolved: false,
        left: Default::default(),
        unknown: Default::default(),
        custom,
    }))
}

/// Class prefix of values from outside the analyzed code (the result of a
/// call that has no stub, an attribute of an input whose class is not
/// known). The rest of the class is where the value came from, written as
/// an expression (`requests.get()#1.status_code`). Such a value is not
/// known, but it keeps its identity: it can be stored, passed on and
/// returned, attributes and calls on it give further external values, and
/// two versions that return the same external value return the same thing.
/// Anything that would need its real value (truth, comparison, arithmetic,
/// text) is unknown.
pub const EXTERNAL_PREFIX: &str = "<external>.";
/// What stands for the type of an external value in an error text. Python
/// never writes it, so an exception whose message holds it was made by
/// treating an external value as an object without the operation: the
/// evaluator turns it into an unknown result instead of raising it.
pub const EXTERNAL_TYPE: &str = "<external>";

pub fn is_external(class: &str) -> bool {
    class.starts_with(EXTERNAL_PREFIX)
}

/// What an object is told by whose constructor went on after errors.
pub const GOES_ON: &str = " as far as its constructor gets";

/// An external value that is the text of other external values (see
/// `Interp::external_text`): a str whose content is not known.
pub fn is_external_text(v: &Value) -> bool {
    let Value::Object(o) = v else { return false };
    if !is_external(&o.class) {
        return false;
    }
    let label = placeholder_label(&o.class);
    // The name of a class (`type(x).__name__`), which Python keeps a str.
    // The same attribute of an instance may be anything.
    let of_type = |rest: &str| {
        rest.starts_with("type(") && rest.ends_with(')') || rest.ends_with(".__class__")
    };
    if ["__name__", "__qualname__", "__module__"].iter().any(|n| {
        label
            .strip_suffix(n)
            .and_then(|l| l.strip_suffix('.'))
            .is_some_and(of_type)
    }) {
        return true;
    }
    // Made by the run, so without the `#n` of a call outside the code. The
    // last one is a variable of the environment a stub sets.
    label.ends_with(')')
        && ["str(", "repr(", "join(", "format(", "os.getenv("]
            .iter()
            .any(|p| label.starts_with(p))
        || is_text_of_the_library(label)
}

/// Functions of the standard library that give a str whenever they give
/// anything.
const TEXT_FUNCTIONS: &[&str] = &[
    "getpass.getuser",
    "html.escape",
    "html.unescape",
    "inspect.getsource",
    "json.dumps",
    "os.getcwd",
    "os.strerror",
    "platform.machine",
    "platform.node",
    "platform.platform",
    "platform.processor",
    "platform.python_version",
    "platform.release",
    "platform.system",
    "platform.version",
    "pprint.pformat",
    "secrets.token_hex",
    "secrets.token_urlsafe",
    "shlex.join",
    "shlex.quote",
    "socket.gethostname",
    "textwrap.dedent",
    "textwrap.fill",
    "textwrap.indent",
    "time.asctime",
    "time.ctime",
    "time.strftime",
    "traceback.format_exc",
    "urllib.parse.quote",
    "urllib.parse.quote_plus",
    "urllib.parse.unquote",
    "urllib.parse.urlencode",
];

/// Whether `label` is what one call of such a function gave
/// (`time.strftime('%Y')#1`), or `os.path.join` with a known text among the
/// parts, which must all be of one kind.
fn is_text_of_the_library(label: &str) -> bool {
    let Some((function, rest)) = label.split_once('(') else {
        return false;
    };
    let joined = function == "os.path.join";
    if !joined && !TEXT_FUNCTIONS.contains(&function) {
        return false;
    }
    let (mut depth, mut quote, mut escaped) = (1usize, None, false);
    let (mut text, mut before) = (false, '(');
    for (at, c) in rest.char_indices() {
        match (quote, c) {
            (Some(_), _) if escaped => escaped = false,
            (Some(_), '\\') => escaped = true,
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => {
                text |= depth == 1 && matches!(before, '(' | ' ' | ',');
                quote = Some(c);
            }
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    let rest = &rest[at + 1..];
                    let number = rest.strip_prefix('#').unwrap_or("0");
                    return (rest.is_empty() || number.bytes().all(|b| b.is_ascii_digit()))
                        && (!joined || text);
                }
            }
            _ => {}
        }
        before = c;
    }
    false
}

/// An object whose class is not known: a synthesized input or an external
/// value.
pub fn is_placeholder(class: &str) -> bool {
    is_synthesized(class) || is_external(class)
}

/// A placeholder whose items (`o[key]`) are external values, as its
/// attributes are: a value from outside the analyzed code or an input the
/// run made up. Not one that stands for a module-level object the run could
/// not build: its items come from that object's source.
pub fn has_outside_items(class: &str) -> bool {
    is_external(class)
        || (is_synthesized(class) && !placeholder_label(class).starts_with("module-level "))
}

/// Where a placeholder came from (`<external>.a.b()#1` -> `a.b()#1`).
pub fn placeholder_label(class: &str) -> &str {
    class
        .strip_prefix(EXTERNAL_PREFIX)
        .or_else(|| class.strip_prefix(SYNTHESIZED_PREFIX))
        .unwrap_or(class)
}

/// How an argument the run does not know is written in the origin of an
/// external call's result.
pub const UNKNOWN_ARGUMENT: &str = "<unknown>";

/// Follows the class of an object in the origin of its attributes when the
/// class may have refused the values it was made of.
pub const IF_MADE: &str = " (if it is made)";

/// Longest origin of an external value; a longer chain is unknown.
pub const MAX_EXTERNAL_LABEL: usize = 200;

/// An external value that came from `origin`.
pub fn external_object(origin: &str) -> Value {
    Value::Object(Rc::new(Object {
        class: format!("{EXTERNAL_PREFIX}{origin}"),
        kind: ObjectKind::Plain,
        frozen: false,
        hashed: false,
        eq: false,
        order: false,
        fields: Vec::new(),
        unshown: Vec::new(),
        uncompared: Vec::new(),
        attrs: Tracked::new(Vec::new()),
        unresolved: false,
        left: Default::default(),
        unknown: Default::default(),
        custom: false,
    }))
}

/// The hidden attribute that holds an external value's name in questions.
const QUESTION_NAME: &str = "(name)";

/// An external value shown as `origin` (with the arguments of the calls
/// that gave it) and named `name` in questions (without them, so that one
/// question covers every input of an exploration).
pub fn external_named(origin: &str, name: &str) -> Value {
    let v = external_object(origin);
    if origin != name
        && let Value::Object(o) = &v
    {
        o.attrs
            .quiet_mut()
            .push((QUESTION_NAME.to_owned(), Value::str(name)));
    }
    v
}

/// The hidden attribute that holds the arguments of the calls an external
/// value came from, when their text does not say everything about them (a
/// function, a bound method, an object of the analyzed code).
const OPAQUE_ARGS: &str = "(args)";

/// The hidden attribute of an object of a class derived from `dict` whose
/// `__dict__` is the object itself (`self.__dict__ = self`): its attributes
/// are its items.
const DICT_SELF: &str = "(dict)";

/// Starts the digest of the code that computes a module-level value at
/// import time, kept as the argument of the outside value that stands for
/// it: other code may well compute the same value.
pub const IMPORT_DIGEST: &str = "import: ";

/// Starts the name of the function of the analyzed code whose result an
/// outside value stands for, kept as its first argument: the value is the
/// same in both versions only when the function is.
pub const RESULT_OF: &str = "result of: ";

/// Ends the name of what an outside object gives for an item the code
/// wrote into it.
const READ_BACK: &str = " (as written)";

/// The class of the method `name` of `object`, read from the class.
fn slot_kind(name: &str) -> &'static str {
    match name {
        "__reduce_ex__" | "__reduce__" | "__getstate__" | "__format__" | "__sizeof__"
        | "__dir__" => "method_descriptor",
        "__new__" | "__subclasshook__" | "__init_subclass__" => "builtin_function_or_method",
        _ => "wrapper_descriptor",
    }
}

/// Whether two values, one or both from outside the analyzed code, are
/// names that stand for different things: classes with different names, and
/// (`constants`) different constants of one module or class
/// (`signal.SIGINT` and `signal.SIGTERM` as keys of a dict).
pub fn distinct_names(a: &Value, b: &Value, constants: bool) -> bool {
    fn name(v: &Value) -> Option<(&str, &str)> {
        if let Value::Class(c) = v {
            return c.rsplit_once('.');
        }
        let Value::Object(o) = v else { return None };
        let label = o.class.strip_prefix(EXTERNAL_PREFIX)?;
        let plain = label
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
        plain.then(|| label.rsplit_once('.'))?
    }
    // `datetime.datetime` and `str`, or a class of the analyzed code: the
    // classes of the standard library go by one name each.
    let of_stdlib = |v: &Value| match v {
        Value::Object(o) => o
            .class
            .strip_prefix(EXTERNAL_PREFIX)
            .is_some_and(super::stdlib_classes::is_class),
        _ => false,
    };
    fn whole(v: &Value) -> Option<&str> {
        match v {
            Value::Class(c) => Some(c),
            Value::Object(o) => o.class.strip_prefix(EXTERNAL_PREFIX),
            _ => None,
        }
    }
    let last = |n: &str| n.rsplit('.').next().unwrap_or(n).to_owned();
    if let (Some(x), Some(y)) = (whole(a), whole(b)) {
        let both = of_stdlib(a) && of_stdlib(b);
        let one = matches!(a, Value::Class(_)) && of_stdlib(b)
            || matches!(b, Value::Class(_)) && of_stdlib(a);
        if both && x != y || one && last(x) != last(y) {
            return true;
        }
    }
    let class = |n: &str| {
        n.starts_with(|c: char| c.is_uppercase()) && n.contains(|c: char| c.is_lowercase())
    };
    let constant = |n: &str| {
        n.starts_with(|c: char| c.is_uppercase()) && !n.contains(|c: char| c.is_lowercase())
    };
    match (name(a), name(b)) {
        (Some((pa, a)), Some((pb, b))) => {
            a != b && (class(a) && class(b) || constants && pa == pb && constant(a) && constant(b))
        }
        _ => false,
    }
}

/// The label of an external value made from another one by `suffix`. A
/// label that grew too long keeps its last part and a digest of the rest;
/// `None` after that happened a few times.
pub fn grown_label(from: &str, suffix: &str) -> Option<String> {
    const TIMES: usize = 4;
    watch::note_read(suffix);
    let label = format!("{from}{suffix}");
    if label.len() <= MAX_EXTERNAL_LABEL {
        return Some(label);
    }
    let times = label
        .strip_prefix("(long ")
        .and_then(|rest| rest.split(' ').next())
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    if times >= TIMES {
        return None;
    }
    let digest = label.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let short = format!("(long {} {:08x})", times + 1, digest as u32);
    // A suffix that is itself long (a key) is in the digest.
    let shown = if suffix.len() <= 60 { suffix } else { "" };
    Some(format!("{short}{shown}"))
}

/// Notes the arguments of a call of an exception class outside the analyzed
/// code: its text comes from them.
pub fn note_exception_args(v: &Value, class: &str, args: Vec<Value>) {
    if let Value::Object(o) = v {
        note_outside_init(o, class, args);
    }
}

/// The arguments of the last constructor outside the analyzed code that ran
/// for `o`: positional ones, and pairs of a keyword and its value.
pub fn outside_init_args(o: &Object) -> Option<Vec<Value>> {
    match o.get(OUTSIDE_INIT) {
        Some(Value::Tuple(calls)) => match calls.last() {
            Some(Value::Tuple(parts)) => Some(parts.iter().skip(1).cloned().collect()),
            _ => None,
        },
        _ => None,
    }
}

/// The class outside the analyzed code whose constructor ran last for `o`.
pub fn outside_init_class(o: &Object) -> Option<String> {
    let Some(Value::Tuple(calls)) = o.get(OUTSIDE_INIT) else {
        return None;
    };
    match calls.last() {
        Some(Value::Tuple(parts)) => match parts.first() {
            Some(Value::Str(class)) => Some(class.to_string()),
            _ => None,
        },
        _ => None,
    }
}

/// Whether an external value came from a call whose arguments are kept
/// for comparison (see [`set_opaque_args`]).
pub fn has_opaque_args(o: &Object) -> bool {
    is_external(&o.class) && o.get(OPAQUE_ARGS).is_some()
}

/// The arguments kept by [`set_opaque_args`].
pub fn opaque_args(o: &Object) -> Option<Value> {
    o.get(OPAQUE_ARGS)
}

/// Whether the kept argument is the digest of the code that computes a
/// module-level value.
pub fn computed_at_import(kept: &Value) -> bool {
    matches!(kept, Value::Tuple(t)
        if matches!(&t[..], [Value::Str(s)] if s.starts_with(IMPORT_DIGEST)))
}

/// The function of the analyzed code whose result (see [`RESULT_OF`]) the
/// arguments `kept` belong to.
pub fn result_of(kept: &Value) -> Option<&str> {
    match kept {
        Value::Tuple(t) => match t.first() {
            Some(Value::Str(s)) => s.strip_prefix(RESULT_OF),
            _ => None,
        },
        _ => None,
    }
}

/// Keeps the arguments of the call that gave the external value `v`.
pub fn set_opaque_args(v: &Value, args: Vec<Value>) {
    if let Value::Object(o) = v {
        o.attrs
            .quiet_mut()
            .push((OPAQUE_ARGS.to_owned(), Value::Tuple(args.into())));
    }
}

/// The arguments `args` of a call outside the analyzed code, as they are
/// kept with its result: the arguments themselves, and what the objects of
/// the analyzed code among them hold now. The code may change them after
/// the call, and the text of the call does not show their attributes.
pub fn as_given(args: Vec<Value>) -> Vec<Value> {
    const MAX_ITEMS: usize = 5_000;
    fn holds_object(v: &Value, depth: usize) -> bool {
        if depth > 8 {
            return false;
        }
        let below = |x: &Value| holds_object(x, depth + 1);
        match v {
            Value::Object(o) => !is_placeholder(&o.class),
            Value::List(l) => l.quiet().iter().any(below),
            Value::Tuple(items) => items.iter().any(below),
            Value::Dict(d) => d.quiet().iter().any(|(k, x)| below(k) || below(x)),
            Value::Set(items, _) => items.quiet().iter().any(below),
            _ => false,
        }
    }
    let now: Vec<Value> = args
        .iter()
        .filter(|v| holds_object(v, 0))
        .filter_map(|v| v.snapshot(MAX_ITEMS))
        .collect();
    let mut kept = args;
    if !now.is_empty() {
        kept.push(Value::Tuple(now.into()));
    }
    kept
}

/// Whether the text of `v` in the origin of an external value says
/// everything about it: plain data, and external values that came from
/// such data. A function, a class or an object of the analyzed code does
/// not: the same text can stand for code that changed.
pub fn described_by_text(v: &Value) -> bool {
    fn walk(v: &Value, depth: usize) -> bool {
        if depth > 8 || !visit(1) {
            return false;
        }
        match v {
            Value::None
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::Str(_)
            | Value::Enum(_)
            | Value::Range(..)
            | Value::Decimal(_)
            | Value::Date(_)
            | Value::DateTime(_)
            | Value::TimeDelta(_)
            | Value::BigInt(_)
            | Value::Bytes(_)
            | Value::Pattern(_) => true,
            // A module of the standard library, named by its name.
            Value::Module(m) => {
                super::stdlib_names::STDLIB_MODULES.contains(&m.split('.').next().unwrap_or(m))
            }
            // `x[..., 1]`.
            Value::Class(c) => &**c == "Ellipsis",
            Value::List(l) => l.borrow().iter().all(|x| walk(x, depth + 1)),
            Value::Tuple(items) => items.iter().all(|x| walk(x, depth + 1)),
            Value::Set(items, _) => items.borrow().iter().all(|x| walk(x, depth + 1)),
            Value::Dict(d) => d
                .borrow()
                .iter()
                .all(|(k, x)| walk(k, depth + 1) && walk(x, depth + 1)),
            Value::Slice(parts) => parts.iter().all(|x| walk(x, depth + 1)),
            // An external value is named by its origin, unless the code
            // assigned attributes to it or it came from opaque arguments.
            Value::Object(o) if is_external(&o.class) => o
                .attrs
                .borrow()
                .iter()
                .all(|(k, x)| k == QUESTION_NAME || is_grown_child(o, k, x)),
            _ => false,
        }
    }
    walk(v, 0)
}

/// The attributes of an external value that the code assigned or that
/// were kept for comparison, without the values it gave for reads.
pub fn assigned_attrs(o: &Object) -> Vec<(String, Value)> {
    o.attrs
        .borrow()
        .iter()
        .filter(|(k, v)| !is_grown_child(o, k, v))
        .cloned()
        .collect()
}

/// The hidden attribute of an object of the analyzed code that holds the
/// arguments given to a constructor outside the analyzed code (a base
/// class from another package): what the object inherits depends on them.
const OUTSIDE_INIT: &str = "(init)";

/// Notes that `base.__init__`, which is outside the analyzed code, was
/// called on `o` with `args`.
pub fn note_outside_init(o: &Object, base: &str, args: Vec<Value>) {
    let mut call = vec![Value::str(base)];
    call.extend(args);
    let mut kept: Vec<Value> = match o.get(OUTSIDE_INIT) {
        Some(Value::Tuple(t)) => t.to_vec(),
        _ => Vec::new(),
    };
    kept.push(Value::tuple(call));
    o.attrs.touch();
    let mut attrs = o.attrs.quiet_mut();
    attrs.retain(|(k, _)| k != OUTSIDE_INIT);
    attrs.push((OUTSIDE_INIT.to_owned(), Value::tuple(kept)));
}

/// The base class outside the analyzed code whose constructor got keyword
/// `name` for `o` (`Trip(nights=n)` of a pydantic model): that constructor
/// sets the attribute, to a value the run does not know unless the
/// analyzed code's model of it set it already.
pub fn outside_init_keyword(o: &Object, name: &str) -> Option<String> {
    let Some(Value::Tuple(calls)) = o.get(OUTSIDE_INIT) else {
        return None;
    };
    calls.iter().find_map(|call| {
        let Value::Tuple(parts) = call else {
            return None;
        };
        let (Some(Value::Str(base)), rest) = (parts.first(), parts.get(1..).unwrap_or(&[])) else {
            return None;
        };
        rest.iter()
            .any(|a| matches!(a, Value::Tuple(kv) if matches!(kv.first(), Some(Value::Str(k)) if &**k == name)))
            .then(|| base.to_string())
    })
}

/// Whether `label` names a sum with a text that is not empty (`(name +
/// 's')`), which is never empty.
pub fn is_sum_with_text(label: &str) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0_i32, false, false);
    // Where the texts of the outermost brackets begin and end.
    let mut texts: Vec<(usize, usize)> = Vec::new();
    for (at, c) in label.char_indices() {
        if quoted {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '\'' => {
                    quoted = false;
                    if let Some(last) = texts.last_mut().filter(|_| depth == 1) {
                        last.1 = at;
                    }
                }
                _ => {}
            }
            continue;
        }
        match c {
            '\'' => {
                quoted = true;
                if depth == 1 {
                    texts.push((at, at));
                }
            }
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => {
                depth -= 1;
                if depth == 0 && at + 1 != label.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    label.starts_with('(')
        && depth == 0
        && texts.iter().any(|(start, end)| {
            let (before, after) = (&label[..*start], &label[(*end + 1).min(label.len())..]);
            end - start > 1
                && (before.ends_with(" + ") && after == ")"
                    || before == "(" && after.starts_with(" + "))
        })
}

/// How a placeholder is named in a question about it.
pub fn question_label(o: &Object) -> String {
    match o.get(QUESTION_NAME) {
        Some(Value::Str(s)) => s.to_string(),
        _ => placeholder_label(&o.class).to_owned(),
    }
}

/// What stands before the number of an object in a question about what a
/// class outside the analyzed code gives for it (`m.Panel object#2.shown`).
pub const OBJECT_NUMBER: &str = " object#";

/// The value a question is about, as facts on its answers name it: with the
/// arguments of the calls that gave it, and with the number of the object
/// where questions tell objects apart.
pub fn about_label(o: &Object) -> String {
    let asked = question_label(o);
    match asked.contains(OBJECT_NUMBER) {
        true => asked,
        false => placeholder_label(&o.class).to_owned(),
    }
}

/// Whether `v` is the external value its holder `parent` gives for
/// attribute `name` when nothing was assigned to it, and nothing was
/// written into it either (`resp.headers["X"] = v` is a change of `resp`).
fn is_grown_child(parent: &Object, name: &str, v: &Value) -> bool {
    is_grown(parent, name, v) && matches!(v, Value::Object(c) if untouched(c, 0))
}

/// Whether `v` is the external value its holder `parent` gives for
/// attribute `name` (`[key]` for an item), whatever was done to it since.
pub fn is_grown(parent: &Object, name: &str, v: &Value) -> bool {
    let label = placeholder_label(&parent.class);
    let Value::Object(c) = v else { return false };
    let Some(held) = c.class.strip_prefix(EXTERNAL_PREFIX) else {
        return false;
    };
    let dot = if name.starts_with('[') { "" } else { "." };
    match held.strip_prefix(label) {
        Some(rest) => rest.strip_prefix(dot) == Some(name),
        None => {
            held.starts_with("(long ")
                && grown_label(label, &format!("{dot}{name}")).as_deref() == Some(held)
        }
    }
}

/// Whether nothing was assigned or written into an external value or into
/// the values it gave for reads.
fn untouched(o: &Object, depth: usize) -> bool {
    // Labels are bounded (`MAX_EXTERNAL_LABEL`), and so is this nesting.
    depth <= 64
        && o.unknown.borrow().is_empty()
        && o.attrs.borrow().iter().all(|(k, v)| {
            k == QUESTION_NAME
                || k == OPAQUE_ARGS
                || (is_grown(o, k, v) && matches!(v, Value::Object(c) if untouched(c, depth + 1)))
        })
}

/// What the code assigned or wrote into an external value (attributes,
/// items, and the same in the values it gave for reads), as a tuple of
/// names and values; `None` when nothing was. Kept with what is computed
/// from the value later (`d.get(k)` after `d[k] = v`), whose text does not
/// show it.
pub fn writes(o: &Object) -> Option<Value> {
    let mut parts: Vec<Value> = assigned_attrs(o)
        .into_iter()
        .filter(|(k, _)| k != QUESTION_NAME && k != OPAQUE_ARGS)
        .flat_map(|(k, v)| [Value::str(&k), v])
        .collect();
    // An attribute assigned a value the run does not know: what is
    // computed from the object is not comparable.
    if !o.unknown.borrow().is_empty() {
        parts.push(external_object(UNKNOWN_ARGUMENT));
    }
    (!parts.is_empty()).then(|| Value::tuple(parts))
}

/// The hidden attribute of an outside object that holds what the code
/// wrote into its items, in the order it did, from the first write under a
/// key that may be the key of another item (`a[i]`, `a[-1]`, `a[1:n]`):
/// pairs of a key and a value.
pub const ITEM_LOG: &str = "(items written)";

/// Whether what was written into `o` before may have been written over, or
/// a read may give what was written under another key.
pub fn has_item_log(o: &Object) -> bool {
    o.attrs.borrow().iter().any(|(k, _)| k == ITEM_LOG)
}

/// Starts the list of [`ITEM_LOG`] with the items written so far.
pub fn start_item_log(o: &Object) {
    if has_item_log(o) {
        return;
    }
    let before: Vec<Value> = assigned_attrs(o)
        .into_iter()
        .filter(|(k, _)| k.starts_with('['))
        .map(|(k, v)| Value::tuple(vec![Value::str(&k), v]))
        .collect();
    o.attrs
        .quiet_mut()
        .push((ITEM_LOG.to_owned(), Value::tuple(before)));
}

/// Adds the write `o[key] = v` to the list of [`ITEM_LOG`].
pub fn log_item(o: &Object, key: Value, v: Value) {
    /// Writes in one tuple; the next ones go to a new one that holds it.
    const TOGETHER: usize = 200;
    let old = o.get(ITEM_LOG);
    let mut all = match &old {
        Some(Value::Tuple(t)) if t.len() < TOGETHER => t.to_vec(),
        Some(t) => vec![t.clone()],
        None => Vec::new(),
    };
    all.push(Value::tuple(vec![key, v]));
    o.attrs.touch();
    let mut attrs = o.attrs.quiet_mut();
    match attrs.iter_mut().find(|(k, _)| k == ITEM_LOG) {
        Some(slot) => slot.1 = Value::tuple(all),
        None => attrs.push((ITEM_LOG.to_owned(), Value::tuple(all))),
    }
}

/// Whether the name `[...]` of an item is one of a key written out as a
/// plain value (`['a']`, `[3]`): two of them are the same key only when
/// they are the same text.
fn plain_item(name: &str) -> bool {
    let key = &name[1..];
    key.starts_with(['\'', '"', '-', '('])
        || key.starts_with(|c: char| c.is_ascii_digit())
        || ["None]", "True]", "False]"].contains(&key)
}

/// What an outside object holds for an item the run took out of it.
const DELETED: &str = "(deleted)";

/// Notes that the run took the item `name` (`[key]`) out of `o`.
pub fn delete_item(o: &Object, name: &str) {
    o.set(name, Value::Class(DELETED.into()));
}

/// Whether the run took the item `name` out of `o`.
pub fn item_deleted(o: &Object, name: &str) -> bool {
    o.get(name).as_ref().is_some_and(is_deleted)
}

fn is_deleted(v: &Value) -> bool {
    matches!(v, Value::Class(c) if &**c == DELETED)
}

/// Forgets the items of `o`, a dict from outside, that a write under
/// `[text]` may have changed: those kept under a key from outside, and all
/// of them when `text` is such a key (`outside`). What the code wrote stays
/// in [`ITEM_LOG`]; without one, only what `o` gave for reads is forgotten.
pub fn forget_items(o: &Object, text: &str, outside: bool) {
    let name = format!("[{text}]");
    let logged = has_item_log(o);
    if !logged && !o.attrs.may_hold_reads() {
        return;
    }
    let stale: Vec<String> = o
        .attrs
        .borrow()
        .iter()
        .filter(|(k, v)| {
            k.starts_with('[')
                && *k != name
                && (outside || !plain_item(k))
                && (logged || is_grown(o, k, v))
        })
        .map(|(k, _)| k.clone())
        .collect();
    if !stale.is_empty() {
        o.attrs.quiet_mut().retain(|(k, _)| !stale.contains(k));
    }
}

/// What the code wrote into the items of `o` (`a[1] = n`), an outside
/// object that is not a plain dict, with what it assigned to it: what `o`
/// gives for a read afterwards (`a[:, 0]`, `a.T`) may depend on it. `None`
/// when no item was written. A dict gives another item than the one written
/// as before, unless a key from outside was used ([`ITEM_LOG`]).
pub fn item_writes(o: &Object) -> Option<Value> {
    if is_outside_dict(o) {
        return if has_item_log(o) { writes(o) } else { None };
    }
    let wrote = assigned_attrs(o).iter().any(|(k, _)| k.starts_with('['));
    if wrote { writes(o) } else { None }
}

/// Keeps `more` with the arguments the external value `c` was computed
/// from: two versions' values are the same only when those are.
pub fn keep_with_args(c: &Object, more: Value) {
    let kept = match c.get(OPAQUE_ARGS) {
        Some(old) => Value::tuple(vec![old, more]),
        None => more,
    };
    let mut attrs = c.attrs.quiet_mut();
    attrs.retain(|(k, _)| k != OPAQUE_ARGS);
    attrs.push((OPAQUE_ARGS.to_owned(), kept));
}

/// Makes `d`, the dictionary of the attributes of the outside object `o`,
/// one that depends on what the code set in `o` so far.
pub fn keep_args_of(d: &Object, o: &Object) {
    let mut kept: Vec<Value> = o.get(OPAQUE_ARGS).into_iter().collect();
    for (k, v) in assigned_attrs(o) {
        if k != QUESTION_NAME && k != OPAQUE_ARGS && k != "__dict__" {
            kept.extend([Value::str(&k), v]);
        }
    }
    let mut attrs = d.attrs.quiet_mut();
    attrs.retain(|(k, _)| k != OPAQUE_ARGS);
    if !kept.is_empty() {
        attrs.push((OPAQUE_ARGS.to_owned(), Value::tuple(kept)));
    }
}

/// Forgets the values an outside object gave for reads before an item was
/// written into it: a read afterwards may give another one. What was
/// assigned or written into them stays.
pub fn forget_reads(o: &Object) {
    let attrs = o.attrs.borrow();
    // A loop that writes thousands of items looks once.
    if !o.attrs.may_hold_reads() {
        return;
    }
    let mut left = false;
    let stale: Vec<String> = attrs
        .iter()
        .filter(|(k, v)| {
            let grown = is_grown(o, k, v);
            let stale = grown && is_grown_child(o, k, v);
            left |= grown && !stale;
            stale
        })
        .map(|(k, _)| k.clone())
        .collect();
    drop(attrs);
    if !stale.is_empty() {
        o.attrs.quiet_mut().retain(|(k, _)| !stale.contains(k));
    }
    o.attrs.set_may_hold_reads(left);
}

/// `json.loads` or `json.load` gave (an item written into it with a key
/// is read back as written; a `pandas.DataFrame` or a `numpy` array
/// converts what is written).
pub fn is_outside_dict(o: &Object) -> bool {
    let label = placeholder_label(&o.class);
    // The whole label is one call: what follows the parenthesis that
    // closes the first one is nothing or the call number.
    let one_call = |prefix: &str| {
        let Some(rest) = label.strip_prefix(prefix) else {
            return false;
        };
        let mut depth = 1usize;
        for (i, c) in rest.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        let tail = &rest[i + 1..];
                        return tail.is_empty()
                            || tail.strip_prefix('#').is_some_and(|n| {
                                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                            });
                    }
                }
                _ => {}
            }
        }
        false
    };
    one_call("dict(") || one_call("json.loads(") || one_call("json.load(")
}

/// The values from outside the analyzed code that `v` holds (itself, or
/// in its items and attributes), each once; not those read from them.
pub fn held_externals(v: &Value) -> Vec<Value> {
    fn walk(v: &Value, depth: usize, seen: &mut Seen, out: &mut Vec<Value>) {
        if depth > 32 {
            return;
        }
        let mut first = |p: usize| seen.first(p);
        match v {
            Value::Object(o) => {
                if !first(Rc::as_ptr(o) as *const u8 as usize) {
                    return;
                }
                if is_external(&o.class) {
                    out.push(v.clone());
                    return;
                }
                for (_, x) in o.attrs.borrow().iter() {
                    walk(x, depth + 1, seen, out);
                }
            }
            Value::List(l) => {
                if first(Rc::as_ptr(l) as *const u8 as usize) {
                    for x in l.borrow().iter() {
                        walk(x, depth + 1, seen, out);
                    }
                }
            }
            Value::Dict(d) => {
                if first(Rc::as_ptr(d) as *const u8 as usize) {
                    for (k, x) in d.borrow().iter() {
                        walk(k, depth + 1, seen, out);
                        walk(x, depth + 1, seen, out);
                    }
                }
            }
            Value::Tuple(items) => {
                for x in items.iter() {
                    walk(x, depth + 1, seen, out);
                }
            }
            Value::View(_, d) => walk(&Value::Dict(d.clone()), depth + 1, seen, out),
            Value::Set(items, _) => {
                for x in items.borrow().iter() {
                    walk(x, depth + 1, seen, out);
                }
            }
            Value::Gen(g) => {
                for x in g.borrow().items.iter() {
                    walk(x, depth + 1, seen, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, 0, &mut Seen::default(), &mut out);
    out
}

/// Whether `a` and `b` are the same object (not only equal).
pub fn same_object(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

/// Whether a value is or holds an external value named by `text`.
pub fn holds_text_of(v: &Value, text: &str) -> bool {
    held_externals(v)
        .iter()
        .any(|x| matches!(x, Value::Object(o) if o.class.contains(text)))
}

/// Whether a value is or holds an external value.
pub fn holds_external(v: &Value) -> bool {
    fn walk(v: &Value, depth: usize, seen: &mut Seen) -> bool {
        if depth > 32 {
            return true;
        }
        let mut first = |p: usize| seen.first(p);
        match v {
            Value::Object(o) => {
                is_external(&o.class)
                    || (first(Rc::as_ptr(o) as *const u8 as usize)
                        && o.attrs
                            .borrow()
                            .iter()
                            .any(|(_, x)| walk(x, depth + 1, seen)))
            }
            Value::List(l) => {
                first(Rc::as_ptr(l) as *const u8 as usize)
                    && l.borrow().iter().any(|x| walk(x, depth + 1, seen))
            }
            Value::Dict(d) => {
                first(Rc::as_ptr(d) as *const u8 as usize)
                    && d.borrow()
                        .iter()
                        .any(|(k, x)| walk(k, depth + 1, seen) || walk(x, depth + 1, seen))
            }
            Value::Tuple(items) => items.iter().any(|x| walk(x, depth + 1, seen)),
            Value::View(_, d) => walk(&Value::Dict(d.clone()), depth + 1, seen),
            Value::Set(items, _) => items.borrow().iter().any(|x| walk(x, depth + 1, seen)),
            Value::Gen(g) => g.borrow().items.iter().any(|x| walk(x, depth + 1, seen)),
            _ => false,
        }
    }
    walk(v, 0, &mut Seen::default())
}

/// Whether an external value is what decoding a text gives, or an item of
/// it (`requests.get(url).json()["data"]`, `yaml.safe_load(f).get("jobs")`):
/// dicts, lists, texts, numbers, booleans and `None`, never an object of a
/// class of the analyzed code.
fn decoded_data(label: &str) -> bool {
    /// The text before the bracket that the last one of `text` closes.
    fn opened(text: &str, open: u8, close: u8) -> Option<usize> {
        let mut level = 0usize;
        for (i, c) in text.bytes().enumerate().rev() {
            if c == close {
                level += 1;
            } else if c == open {
                level = level.checked_sub(1)?;
                if level == 0 {
                    return Some(i);
                }
            }
        }
        None
    }
    let mut label = label;
    loop {
        if label.ends_with(']') {
            let Some(at) = opened(label, b'[', b']') else {
                return false;
            };
            label = &label[..at];
            continue;
        }
        let Some((call, n)) = label.rsplit_once('#') else {
            return false;
        };
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) || !call.ends_with(')') {
            return false;
        }
        let Some(at) = opened(call, b'(', b')') else {
            return false;
        };
        let (callee, args) = call.split_at(at);
        if let Some(of) = callee.strip_suffix(".get") {
            label = of;
            continue;
        }
        let from_text = ["json.loads", "json.load", "yaml.safe_load"].contains(&callee)
            || callee.starts_with("tomllib.")
            || callee.starts_with("tomli.");
        // `object_hook=Job` and `cls=Decoder` make what they like; a long
        // list of arguments is shown by a digest.
        return callee.ends_with(".json") && args == "()"
            || from_text && !args.contains('=') && !args.contains("...");
    }
}

/// Whether one is the data a response holds and the other an object of the
/// analyzed code (made from that data, say).
pub fn data_and_object(a: &Value, b: &Value) -> bool {
    let (Value::Object(x), Value::Object(y)) = (a, b) else {
        return false;
    };
    let made = |data: &Object, object: &Object| {
        is_external(&data.class)
            && !is_placeholder(&object.class)
            && decoded_data(placeholder_label(&data.class))
    };
    made(x, y) || made(y, x)
}

/// How two results that may hold external values compare: `Some(true)`
/// when they are the same, `Some(false)` when a part both versions know
/// differs, `None` when they differ only in external values, which may or
/// may not be equal (`resp.text` against `resp.content`, or an external
/// value against a known one).
pub fn same_known_parts(a: &Value, b: &Value) -> Option<bool> {
    // (a known part differs, an external part differs). `seen`: the pairs
    // of containers and objects already compared, so that objects that
    // refer to each other are walked once, not along every path to them.
    type Seen = HashSet<(usize, usize)>;
    fn walk(a: &Value, b: &Value, depth: usize, out: &mut (bool, bool), seen: &mut Seen) {
        // Too many items for the run: it stops, and this result is not used.
        if !visit(1) {
            out.1 = true;
            return;
        }
        let first = |seen: &mut Seen, x: usize, y: usize| seen.insert((x, y));
        let external = |v: &Value| matches!(v, Value::Object(o) if is_external(&o.class));
        // The same outside dict (`dict(row)`) with items written into it:
        // what both versions wrote under one key is known and compared as
        // known; the rest may or may not be equal.
        if let (Value::Object(x), Value::Object(y)) = (a, b)
            && x.class == y.class
            && is_outside_dict(x)
            && !x.has_unknown()
            && !y.has_unknown()
            && depth <= 32
        {
            if !first(seen, address(x), address(y)) {
                return;
            }
            let (wx, wy) = (assigned_attrs(x), assigned_attrs(y));
            let written = |k: &str| k.starts_with('[');
            for (k, va) in &wx {
                match wy.iter().find(|(kb, _)| kb == k) {
                    Some((_, vb)) if written(k) => walk(va, vb, depth + 1, out, seen),
                    Some((_, vb)) => {
                        if !va.same(vb) {
                            out.1 = true;
                        }
                    }
                    None => out.1 = true,
                }
            }
            if wy.iter().any(|(k, _)| !wx.iter().any(|(kb, _)| kb == k)) {
                out.1 = true;
            }
            return;
        }
        if external(a) || external(b) {
            if data_and_object(a, b) {
                out.0 = true;
            } else if !a.same(b) {
                out.1 = true;
            }
            return;
        }
        if depth > 32 || !(holds_external(a) || holds_external(b)) {
            if !a.same(b) {
                out.0 = true;
            }
            return;
        }
        let mut seq = |x: &[Value], y: &[Value], seen: &mut Seen| {
            if x.len() != y.len() {
                out.0 = true;
                return;
            }
            for (p, q) in x.iter().zip(y) {
                walk(p, q, depth + 1, out, seen);
            }
        };
        match (a, b) {
            (Value::List(x), Value::List(y)) if x.kind == y.kind => {
                if first(seen, address(x), address(y)) {
                    seq(&x.borrow(), &y.borrow(), seen);
                }
            }
            (Value::Tuple(x), Value::Tuple(y)) => seq(x, y, seen),
            (Value::Dict(x), Value::Dict(y)) => {
                if !first(seen, address(x), address(y)) {
                    return;
                }
                let (x, y) = (x.borrow(), y.borrow());
                if x.len() != y.len() {
                    out.0 = true;
                    return;
                }
                for ((ka, va), (kb, vb)) in x.iter().zip(y.iter()) {
                    walk(ka, kb, depth + 1, out, seen);
                    walk(va, vb, depth + 1, out, seen);
                }
            }
            (Value::Object(x), Value::Object(y)) if x.class == y.class => {
                if !first(seen, address(x), address(y)) {
                    return;
                }
                // What was assigned: an attribute only read from a made-up
                // object (`dep.page` of an input) is no change of it.
                let (x, y) = (assigned_attrs(x), assigned_attrs(y));
                if x.len() != y.len() {
                    out.0 = true;
                    return;
                }
                // By name: the order attributes were set in does not matter.
                for (ka, va) in x.iter() {
                    match y.iter().find(|(kb, _)| kb == ka) {
                        Some((_, vb)) => walk(va, vb, depth + 1, out, seen),
                        None => {
                            out.0 = true;
                            return;
                        }
                    }
                }
            }
            // Other holders of external values (sets, views, generators).
            _ if a.same(b) => {}
            // `None` against an object that holds one: of different types
            // whatever the external value is.
            _ if a.type_name() != b.type_name() => out.0 = true,
            _ => out.1 = true,
        }
    }
    let mut out = (false, false);
    walk(a, b, 0, &mut out, &mut HashSet::default());
    match out {
        (true, _) => Some(false),
        (false, true) => None,
        (false, false) => Some(true),
    }
}

/// Whether `after` equals `before` except for attributes that only `after`
/// sets on objects of the same class (a new `__init__` that adds
/// `self._extra`). Code of the old version cannot read such attributes, so
/// they are not a change of the value; an attribute only `before` has
/// still is. Values from outside the analyzed code compare as in
/// `same_known_parts`: `None` when the rest is equal but such a value may
/// differ.
pub fn same_but_added_attrs(before: &Value, after: &Value) -> Option<bool> {
    same_but_added_attrs_within(before, after, &[])
}

/// [`same_but_added_attrs`] for values held by the objects `outer` (their
/// addresses, before and after): a value that refers back to them is the
/// same there, as they are compared on their own.
pub fn same_but_added_attrs_within(
    before: &Value,
    after: &Value,
    outer: &[(usize, usize)],
) -> Option<bool> {
    fn all(items: impl Iterator<Item = Option<bool>>) -> Option<bool> {
        let mut out = Some(true);
        for r in items {
            match r {
                Some(false) => return Some(false),
                None => out = None,
                Some(true) => {}
            }
        }
        out
    }
    // `pairs`: the objects of the two versions being compared further up.
    // Objects that refer back to them (`AddHashes(self)` keeps its
    // controller) are the same there unless something else differs.
    fn walk(b: &Value, a: &Value, depth: usize, pairs: &mut Vec<(usize, usize)>) -> Option<bool> {
        // Too many items for the run: it stops, and this result is not used.
        if !visit(1) {
            return None;
        }
        if depth > 32 {
            return same_known_parts(b, a);
        }
        let seq = |x: &[Value], y: &[Value], pairs: &mut Vec<(usize, usize)>| {
            if x.len() != y.len() {
                return Some(false);
            }
            all(x.iter().zip(y).map(|(p, q)| walk(p, q, depth + 1, pairs)))
        };
        match (b, a) {
            (Value::Object(x), Value::Object(y))
                if x.class == y.class && !is_external(&x.class) =>
            {
                let pair = (address(x), address(y));
                if pairs.contains(&pair) {
                    return Some(true);
                }
                pairs.push(pair);
                let (xa, ya) = (assigned_attrs(x), assigned_attrs(y));
                let out = all(xa.iter().map(|(k, v)| {
                    ya.iter()
                        .find(|(k2, _)| k2 == k)
                        .map_or(Some(false), |(_, w)| walk(v, w, depth + 1, pairs))
                }));
                pairs.pop();
                out
            }
            (Value::List(x), Value::List(y)) if x.kind == y.kind => {
                seq(&x.borrow(), &y.borrow(), pairs)
            }
            (Value::Tuple(x), Value::Tuple(y)) => seq(x, y, pairs),
            (Value::Dict(x), Value::Dict(y)) => {
                let (x, y) = (x.borrow(), y.borrow());
                if x.len() != y.len()
                    || x.iter()
                        .zip(y.iter())
                        .any(|((ka, _), (kb, _))| !ka.same(kb))
                {
                    return Some(false);
                }
                all(x
                    .iter()
                    .zip(y.iter())
                    .map(|((_, va), (_, vb))| walk(va, vb, depth + 1, pairs)))
            }
            _ => same_known_parts(b, a),
        }
    }
    walk(before, after, 0, &mut outer.to_vec())
}

/// Class prefix of builtin exception instances (`except ValueError as e`).
pub const EXCEPTION_PREFIX: &str = "<exception>.";

/// A builtin exception instance with one message argument (none if empty).
pub fn exception_object(name: &str, msg: &str) -> Value {
    if msg.is_empty() {
        exception_with_args(name, Vec::new())
    } else {
        exception_with_args(name, vec![Value::str(msg)])
    }
}

/// An instance of a class without fields (`object()`), compared by identity.
pub fn plain_object(class: &str) -> Value {
    Value::Object(Rc::new(Object {
        class: class.to_owned(),
        kind: ObjectKind::Plain,
        frozen: false,
        hashed: false,
        eq: false,
        order: false,
        fields: Vec::new(),
        unshown: Vec::new(),
        uncompared: Vec::new(),
        attrs: Tracked::new(Vec::new()),
        unresolved: false,
        left: Default::default(),
        unknown: Default::default(),
        custom: false,
    }))
}

/// What the constructor of `OSError` takes from its arguments.
struct OsError {
    /// What `args` keeps: a file name moves to its own attribute.
    args: Vec<Value>,
    /// `errno`, `strerror` and, when given, `filename` and `filename2`.
    attrs: Vec<(String, Value)>,
}

/// `OSError(errno, strerror[, filename[, winerror[, filename2]]])`; `None`
/// for another number of arguments, which it only keeps.
fn os_error(args: &[Value]) -> Option<OsError> {
    if !(2..=5).contains(&args.len()) {
        return None;
    }
    let mut attrs = vec![
        ("errno".to_owned(), args[0].clone()),
        ("strerror".to_owned(), args[1].clone()),
    ];
    let named = args.get(2).filter(|f| !matches!(f, Value::None));
    if let Some(f) = named {
        attrs.push(("filename".to_owned(), f.clone()));
        if let Some(f) = args.get(4).filter(|f| !matches!(f, Value::None)) {
            attrs.push(("filename2".to_owned(), f.clone()));
        }
    }
    let kept = if named.is_some() { 2 } else { args.len() };
    Some(OsError {
        args: args[..kept].to_vec(),
        attrs,
    })
}

/// Sets what the constructor of the builtin exception `base` sets on `o`,
/// an object of a class derived from it.
pub fn set_exception_args(o: &Object, base: &str, args: Vec<Value>) {
    if super::eval::is_os_error(base)
        && let Some(e) = os_error(&args)
    {
        o.set("args", Value::tuple(e.args));
        // The first two are in `args`.
        for (k, v) in e.attrs.into_iter().skip(2) {
            o.set(&k, v);
        }
        return;
    }
    o.set("args", Value::tuple(args));
}

/// The attribute `name` the builtin exception `base` gives the exception
/// `o`, of that class or one derived from it, from its arguments.
pub fn exception_attr(o: &Object, base: &str, name: &str) -> Option<Value> {
    if o.has_unknown() {
        return None;
    }
    let Some(Value::Tuple(args)) = o.get("args") else {
        return None;
    };
    let first = || args.first().cloned().unwrap_or(Value::None);
    match (base, name) {
        ("StopIteration", "value") => Some(first()),
        ("SystemExit", "code") => Some(match args.len() {
            0 | 1 => first(),
            _ => Value::Tuple(args.clone()),
        }),
        ("ImportError" | "ModuleNotFoundError", "msg") => Some(match args.len() {
            1 => first(),
            _ => Value::None,
        }),
        ("ImportError" | "ModuleNotFoundError", "name" | "path") => Some(Value::None),
        (_, "errno" | "strerror") if super::eval::is_os_error(base) => {
            Some(match (2..=5).contains(&args.len()) {
                true => args[usize::from(name == "strerror")].clone(),
                false => Value::None,
            })
        }
        (_, "filename" | "filename2") if super::eval::is_os_error(base) => {
            Some(o.get(name).unwrap_or(Value::None))
        }
        ("json.decoder.JSONDecodeError", "msg" | "lineno" | "colno" | "pos") => {
            let [Value::Str(text)] = args.as_ref() else {
                return None;
            };
            json_error_part(text, name)
        }
        _ => None,
    }
}

/// What a `JSONDecodeError` keeps of its text, `msg: line 1 column 2 (char
/// 1)`.
fn json_error_part(text: &str, name: &str) -> Option<Value> {
    let (msg, at) = text.rsplit_once(": line ")?;
    let (line, rest) = at.split_once(" column ")?;
    let (column, rest) = rest.split_once(" (char ")?;
    let number = |s: &str| s.parse().ok().map(Value::Int);
    match name {
        "msg" => Some(Value::str(msg)),
        "lineno" => number(line),
        "colno" => number(column),
        _ => number(rest.strip_suffix(')')?),
    }
}

/// Marks the view of an exception whose class derives from `KeyError`.
const OF_KEY_ERROR: &str = "(a KeyError)";

/// An exception of class `name`, derived from the builtin exception `base`,
/// as its text shows it.
pub fn exception_as(o: &Object, name: &str, base: &str) -> Option<Value> {
    let Value::Tuple(args) = o.get("args")? else {
        return None;
    };
    let v = plain_exception(name, args.to_vec());
    // Shows its key as a repr, whatever the name of the class.
    if base == "KeyError"
        && let Value::Object(e) = &v
    {
        e.set(OF_KEY_ERROR, Value::Bool(true));
    }
    if super::eval::is_os_error(base)
        && let Value::Object(e) = &v
        && let Some(parts) = os_error(&args)
    {
        for (k, v) in parts.attrs {
            e.set(&k, v);
        }
        for k in ["filename", "filename2"] {
            if let Some(v) = o.get(k) {
                e.set(k, v);
            }
        }
    }
    Some(v)
}

/// `str()` of an `OSError` made with a number and a text.
fn os_error_text(o: &Object) -> Option<String> {
    let (errno, text) = (o.get("errno")?, o.get("strerror")?);
    let mut out = format!("[Errno {}] {}", to_str(&errno)?, to_str(&text)?);
    if let Some(f) = o.get("filename") {
        out.push_str(&format!(": {}", repr_at(&f, 0)));
        if let Some(f) = o.get("filename2") {
            out.push_str(&format!(" -> {}", repr_at(&f, 0)));
        }
    }
    Some(out)
}

/// A builtin exception object made with the given arguments. `OSError`
/// makes an object of the subclass its number stands for.
pub fn exception_with_args(name: &str, args: Vec<Value>) -> Value {
    let name = super::eval::exception_name(name);
    if super::eval::is_os_error(name)
        && let Some(e) = os_error(&args)
    {
        let by_number = match &e.attrs[0].1 {
            Value::Int(n) if name == "OSError" => super::eval::os_error_class(*n),
            Value::Bool(true) if name == "OSError" => super::eval::os_error_class(1),
            _ => name,
        };
        let v = plain_exception(by_number, e.args);
        if let Value::Object(o) = &v {
            for (k, v) in e.attrs {
                o.set(&k, v);
            }
        }
        return v;
    }
    plain_exception(name, args)
}

fn plain_exception(name: &str, args: Vec<Value>) -> Value {
    let mut attrs = Vec::new();
    // `UnicodeDecodeError(encoding, object, start, end, reason)` keeps its
    // arguments as attributes too.
    if matches!(name, "UnicodeEncodeError" | "UnicodeDecodeError") && args.len() == 5 {
        for (k, v) in ["encoding", "object", "start", "end", "reason"]
            .into_iter()
            .zip(&args)
        {
            attrs.push((k.to_owned(), v.clone()));
        }
    }
    attrs.insert(0, ("args".into(), Value::tuple(args)));
    Value::Object(Rc::new(Object {
        class: format!("{EXCEPTION_PREFIX}{name}"),
        kind: ObjectKind::Plain,
        frozen: false,
        hashed: false,
        eq: false,
        order: false,
        fields: Vec::new(),
        unshown: Vec::new(),
        uncompared: Vec::new(),
        attrs: Tracked::new(attrs),
        unresolved: false,
        left: Default::default(),
        unknown: Default::default(),
        custom: false,
    }))
}

/// What `v.__index__()` gives where it is an integer: a member of an
/// `IntEnum` is its number.
pub fn as_index(v: &Value) -> &Value {
    match v.underlying() {
        Ok(n @ (Value::Int(_) | Value::Bool(_) | Value::BigInt(_))) => n,
        _ => v,
    }
}

/// Integer view of int and bool (bool is a subclass of int in Python).
fn as_int(v: &Value) -> Option<i64> {
    match as_index(v) {
        Value::Int(i) => Some(*i),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

/// A slice bound: big ints are clipped, as CPython clips them to the
/// size limit, far beyond any sequence the subset holds.
pub fn slice_int(v: &Value) -> Option<i64> {
    match v {
        Value::BigInt(b) => Some(if b.sign() == num_bigint::Sign::Minus {
            -(1 << 62)
        } else {
            1 << 62
        }),
        other => as_int(other),
    }
}

fn is_number(v: &Value) -> bool {
    matches!(
        v,
        Value::Int(_) | Value::Bool(_) | Value::Float(_) | Value::BigInt(_)
    )
}

const EXACT_F64_INT: i64 = 1 << 53;

/// Float view of a number for arithmetic with a float: ints are rounded to
/// the nearest float like CPython's int-to-float conversion.
fn as_float_rounded(v: &Value) -> Result<f64, Flow> {
    match v {
        Value::BigInt(b) => match b.to_f64().filter(|f| f.is_finite()) {
            Some(f) => Ok(f),
            None => Err(raise("OverflowError", "int too large to convert to float")),
        },
        _ => match as_int(v) {
            Some(i) => Ok(i as f64),
            None => as_float(v),
        },
    }
}

/// Float view of a number. Ints are converted only when the conversion is
/// exact; otherwise CPython's arbitrary-precision behavior could differ.
fn as_float(v: &Value) -> Result<f64, Flow> {
    match v {
        Value::Float(f) => Ok(*f),
        Value::BigInt(_) => Err(unknown("int too large for exact float conversion")),
        _ => match as_int(v) {
            // -2**63 has no i64 absolute value, and is a power of two.
            Some(i) if i == i64::MIN || i.abs() <= EXACT_F64_INT => Ok(i as f64),
            Some(_) => Err(unknown("int too large for exact float conversion")),
            None => Err(raise(
                "TypeError",
                &format!("unsupported operand type: '{}'", v.type_name()),
            )),
        },
    }
}

#[derive(Clone, Copy, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Pow,
}

impl BinOp {
    fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::FloorDiv => "//",
            BinOp::Mod => "%",
            BinOp::Pow => "**",
        }
    }
}

fn unsupported(op: BinOp, a: &Value, b: &Value) -> Flow {
    let sequence = |v: &Value| {
        matches!(
            v,
            Value::Str(_) | Value::Bytes(_) | Value::List(_) | Value::Tuple(_)
        )
    };
    if matches!(op, BinOp::Mul)
        && let Some(by) = match (sequence(a), sequence(b)) {
            (true, _) => Some(b),
            (_, true) => Some(a),
            _ => None,
        }
        && !matches!(by, Value::Object(_))
    {
        return raise(
            "TypeError",
            &format!(
                "can't multiply sequence by non-int of type '{}'",
                by.type_name()
            ),
        );
    }
    raise(
        "TypeError",
        &format!(
            "unsupported operand type(s) for {}: '{}' and '{}'",
            op.symbol(),
            a.type_name(),
            b.type_name()
        ),
    )
}

fn repeat(s: &str, n: i64) -> Flow {
    let n = n.max(0) as usize;
    match s.len().checked_mul(n) {
        Some(len) if len <= MAX_STR_LEN => Flow::Value(Value::str(&s.repeat(n))),
        _ => unknown(format!(
            "strings longer than {MAX_STR_LEN} bytes are outside the subset"
        )),
    }
}

/// `n // 0` and `n % 0`.
fn int_by_zero(op: BinOp) -> Flow {
    raise(
        "ZeroDivisionError",
        match op {
            BinOp::Mod => "integer modulo by zero",
            _ => "integer division or modulo by zero",
        },
    )
}

/// The bytes of the items of a `bytearray`.
pub fn byte_items(items: &[Value]) -> Option<Vec<u8>> {
    items
        .iter()
        .map(|x| match x {
            Value::Int(n) => u8::try_from(*n).ok(),
            _ => None,
        })
        .collect()
}

/// The bytes a `bytearray` holds now; `None` for other values.
pub fn byte_view(v: &Value) -> Option<Rc<[u8]>> {
    match v {
        Value::List(l) if l.kind == ListKind::Bytes => byte_items(&l.borrow()).map(Rc::from),
        _ => None,
    }
}

/// A `bytearray` of these bytes.
pub fn byte_array(b: &[u8]) -> Value {
    Value::list_of(
        ListKind::Bytes,
        b.iter().map(|b| Value::Int((*b).into())).collect(),
    )
}

/// An operation on a `bytearray` done on its `bytes`; the result is a
/// `bytearray` when `own` says so.
fn on_bytes(own: bool, f: impl FnOnce() -> Flow) -> Flow {
    match f() {
        Flow::Value(Value::Bytes(b)) if own => Flow::Value(byte_array(&b)),
        other => other,
    }
}

pub fn binop(op: BinOp, a: &Value, b: &Value) -> Flow {
    if let (Some(x), y) | (y, Some(x)) = (byte_view(a), byte_view(b)) {
        // `a + b` is of the type of `a`.
        let own = byte_view(a).is_some() || !matches!(op, BinOp::Add);
        let x = Value::Bytes(x);
        let y = y.map(Value::Bytes);
        let done = on_bytes(own, || match (byte_view(a).is_some(), &y) {
            (true, Some(y)) => binop(op, &x, y),
            (true, None) => binop(op, &x, b),
            (false, _) => binop(op, a, &x),
        });
        return match done {
            Flow::Raise { exc, msg } if own && msg.ends_with(" to bytes") => Flow::Raise {
                exc,
                msg: format!("{}bytearray", msg.trim_end_matches("bytes")),
            },
            done => done,
        };
    }
    if let (BinOp::Sub, Value::Set(x, frozen), Value::Set(y, _)) = (op, a, b) {
        let (x, y) = (x.borrow().clone(), y.borrow().clone());
        return set_op("-", &x, &y, *frozen);
    }
    let (ua, ub) = match (a.underlying(), b.underlying()) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    if let Some(flow) = container_binop(op, ua, ub) {
        return flow;
    }
    if let Some(flow) = special_binop(op, ua, ub) {
        return flow;
    }
    match (ua, ub) {
        (Value::Bytes(x), y) if matches!(op, BinOp::Add) => return super::bytes::binop_add(x, y),
        (Value::Bytes(x), n) | (n, Value::Bytes(x))
            if matches!(op, BinOp::Mul) && as_int(n).is_some() =>
        {
            return super::bytes::repeat(x, as_int(n).unwrap_or(0));
        }
        (Value::Bytes(fmt), args) if matches!(op, BinOp::Mod) => {
            return super::bytes::percent(fmt, args, &|_| false);
        }
        (Value::Str(x), Value::Str(y)) => {
            return match op {
                BinOp::Add if x.len() + y.len() <= MAX_STR_LEN => {
                    Flow::Value(Value::str(&format!("{x}{y}")))
                }
                BinOp::Add => unknown(format!(
                    "strings longer than {MAX_STR_LEN} bytes are outside the subset"
                )),
                BinOp::Mod => percent_format(x, b),
                _ => unsupported(op, a, b),
            };
        }
        (Value::Str(s), n) | (n, Value::Str(s))
            if matches!(op, BinOp::Mul) && as_int(n).is_some() =>
        {
            return repeat(s, as_int(n).unwrap_or(0));
        }
        (Value::Str(_), _) if matches!(op, BinOp::Add) => {
            return raise(
                "TypeError",
                &format!(
                    "can only concatenate str (not \"{}\") to str",
                    b.type_name()
                ),
            );
        }
        (Value::Str(s), _) if matches!(op, BinOp::Mod) => {
            return percent_format(s, b);
        }
        (x, y) if !is_number(x) || !is_number(y) => return unsupported(op, a, b),
        _ => {}
    }
    let (a, b) = (ua, ub);
    if is_intlike(a) && is_intlike(b) {
        return int_binop(op, a, b);
    }
    if matches!(op, BinOp::Pow) {
        let (x, y) = match (as_float_rounded(a), as_float_rounded(b)) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        return float_pow(x, y);
    }
    if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        let r = match op {
            BinOp::Pow => None,
            BinOp::Add => x.checked_add(y),
            BinOp::Sub => x.checked_sub(y),
            BinOp::Mul => x.checked_mul(y),
            BinOp::Div => {
                if y == 0 {
                    return raise("ZeroDivisionError", "division by zero");
                }
                return match (as_float(&Value::Int(x)), as_float(&Value::Int(y))) {
                    (Ok(fx), Ok(fy)) => Flow::Value(Value::Float(fx / fy)),
                    _ => unknown("int too large for exact true division"),
                };
            }
            BinOp::FloorDiv | BinOp::Mod => {
                if y == 0 {
                    return int_by_zero(op);
                }
                let (q, r) = (x.div_euclid(y), x.rem_euclid(y));
                // Python floors toward negative infinity; euclid differs when y < 0.
                let (q, r) = if y < 0 && r != 0 {
                    (q + 1, r + y)
                } else {
                    (q, r)
                };
                Some(if matches!(op, BinOp::FloorDiv) { q } else { r })
            }
        };
        return match r {
            Some(v) => Flow::Value(Value::Int(v)),
            None => unknown("integer overflow beyond i64 (CPython has arbitrary precision)"),
        };
    }
    // A float operand: the int is rounded to a float, as in CPython.
    let (x, y) = match (as_float_rounded(a), as_float_rounded(b)) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    match op {
        BinOp::Add => Flow::Value(Value::Float(x + y)),
        BinOp::Sub => Flow::Value(Value::Float(x - y)),
        BinOp::Mul => Flow::Value(Value::Float(x * y)),
        BinOp::Div if y == 0.0 => raise("ZeroDivisionError", "float division by zero"),
        BinOp::Div => Flow::Value(Value::Float(x / y)),
        BinOp::Pow => float_pow(x, y),
        BinOp::FloorDiv | BinOp::Mod if y == 0.0 => raise(
            "ZeroDivisionError",
            if matches!(op, BinOp::FloorDiv) {
                "float floor division by zero"
            } else {
                "float modulo by zero"
            },
        ),
        BinOp::FloorDiv | BinOp::Mod => {
            // CPython's float_divmod.
            let mut m = x % y;
            let mut div = (x - m) / y;
            if m != 0.0 {
                if (y < 0.0) != (m < 0.0) {
                    m += y;
                    div -= 1.0;
                }
            } else {
                m = 0.0f64.copysign(y);
            }
            let floordiv = if div != 0.0 {
                let mut fd = div.floor();
                if div - fd > 0.5 {
                    fd += 1.0;
                }
                fd
            } else {
                0.0f64.copysign(x / y)
            };
            Flow::Value(Value::Float(if matches!(op, BinOp::FloorDiv) {
                floordiv
            } else {
                m
            }))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Lt,
    LtE,
    Gt,
    GtE,
    Eq,
    NotEq,
}

fn ordered<T: PartialOrd>(op: CmpOp, x: T, y: T) -> bool {
    match op {
        CmpOp::Lt => x < y,
        CmpOp::LtE => x <= y,
        CmpOp::Gt => x > y,
        CmpOp::GtE => x >= y,
        CmpOp::Eq => x == y,
        CmpOp::NotEq => x != y,
    }
}

/// Python `==` (`None` when it cannot be decided).
pub fn equals(a: &Value, b: &Value) -> Result<bool, Flow> {
    match compare(CmpOp::Eq, a, b) {
        Flow::Value(v) => Ok(v.truthy()),
        other => Err(other),
    }
}

/// Set items in a canonical order: sorted when they compare, else by repr.
fn sorted_set_items(items: &[Value]) -> Vec<Value> {
    let mut out = items.to_vec();
    let comparable = out
        .windows(2)
        .all(|w| matches!(compare(CmpOp::Lt, &w[0], &w[1]), Flow::Value(_)));
    if comparable {
        out.sort_by(|x, y| match compare(CmpOp::Lt, x, y) {
            Flow::Value(Value::Bool(true)) => std::cmp::Ordering::Less,
            _ => match compare(CmpOp::Lt, y, x) {
                Flow::Value(Value::Bool(true)) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            },
        });
    } else {
        out.sort_by_key(|v| v.to_string());
    }
    out
}

pub fn compare(op: CmpOp, a: &Value, b: &Value) -> Flow {
    // Views of keys and items compare as sets do.
    if let (Value::View(..), _) | (_, Value::View(..)) = (a, b)
        && let (Some(a), Some(b)) = (as_set(a), as_set(b))
    {
        return compare(op, &a, &b);
    }
    if let (x, y) = (byte_view(a), byte_view(b))
        && (x.is_some() || y.is_some())
    {
        let x = x.map_or_else(|| a.clone(), Value::Bytes);
        let y = y.map_or_else(|| b.clone(), Value::Bytes);
        return compare(op, &x, &y);
    }
    // Sets: equality ignores order and kind; ordering is subset testing.
    if let (Value::Set(x, _), Value::Set(y, _)) = (a, b) {
        let (x, y) = (x.borrow().clone(), y.borrow().clone());
        let sub = |p: &[Value], q: &[Value]| set_subset(p, q);
        let r = match op {
            CmpOp::Eq | CmpOp::NotEq => {
                let eq = x.len() == y.len()
                    && match sub(&x, &y) {
                        Ok(b) => b,
                        Err(e) => return e,
                    };
                eq == matches!(op, CmpOp::Eq)
            }
            CmpOp::LtE | CmpOp::Lt => match sub(&x, &y) {
                Ok(b) => b && (op == CmpOp::LtE || x.len() < y.len()),
                Err(e) => return e,
            },
            _ => match sub(&y, &x) {
                Ok(b) => b && (op == CmpOp::GtE || y.len() < x.len()),
                Err(e) => return e,
            },
        };
        return Flow::Value(Value::Bool(r));
    }
    if matches!(a, Value::Set(..)) != matches!(b, Value::Set(..))
        && matches!(op, CmpOp::Eq | CmpOp::NotEq)
    {
        return Flow::Value(Value::Bool(op == CmpOp::NotEq));
    }
    let ordering = matches!(op, CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE);
    let result =
        |eq: bool| Flow::Value(Value::Bool(if matches!(op, CmpOp::Eq) { eq } else { !eq }));
    // `int | None == None | int`: the same types in any order.
    if let (Value::Object(x), Value::Object(y)) = (a, b)
        && x.class == UNION_CLASS
        && y.class == UNION_CLASS
        && !ordering
        && let (Some(x), Some(y)) = (union_members(a), union_members(b))
    {
        let same = |p: &Value, q: &Value| match (p, q) {
            (Value::Class(p), Value::Class(q)) => p == q,
            _ => matches!((p, q), (Value::None, Value::None)),
        };
        return result(x.len() == y.len() && x.iter().all(|p| y.iter().any(|q| same(p, q))));
    }
    let not_supported = || {
        let sym = match op {
            CmpOp::Lt => "<",
            CmpOp::LtE => "<=",
            CmpOp::Gt => ">",
            _ => ">=",
        };
        raise(
            "TypeError",
            &format!(
                "'{sym}' not supported between instances of '{}' and '{}'",
                a.type_name(),
                b.type_name()
            ),
        )
    };
    // Plain Enum members: identity only, no ordering.
    match (a, b) {
        (Value::Enum(x), Value::Enum(y))
            if x.kind == EnumKind::Plain || y.kind == EnumKind::Plain =>
        {
            if ordering {
                return not_supported();
            }
            return result(x.class == y.class && x.name == y.name);
        }
        // Members whose values are not known: a class that names two of
        // them writes different values for them.
        (Value::Enum(x), Value::Enum(y))
            if !ordering
                && x.class == y.class
                && (x.value.is_none() || y.value.is_none() || x.kind == EnumKind::Other) =>
        {
            return result(x.name == y.name);
        }
        (Value::Enum(x), _) | (_, Value::Enum(x)) if x.kind == EnumKind::Plain => {
            if ordering {
                return not_supported();
            }
            return result(false);
        }
        _ => {}
    }
    let (a, b) = match (a.underlying(), b.underlying()) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    if matches!(a, Value::Object(_)) || matches!(b, Value::Object(_)) {
        return compare_objects(op, a, b, 0);
    }
    if let Some(flow) = special_compare(op, a, b) {
        return flow;
    }
    if matches!(a, Value::Func(_)) || matches!(b, Value::Func(_)) {
        if ordering {
            return compare_objects_unsupported(op, a, b);
        }
        return result(matches!(identical(a, b), Flow::Value(Value::Bool(true))));
    }
    if matches!(a, Value::Class(_)) || matches!(b, Value::Class(_)) {
        if ordering {
            return compare_objects_unsupported(op, a, b);
        }
        return result(matches!((a, b), (Value::Class(x), Value::Class(y)) if x == y));
    }
    if matches!(a, Value::Module(_)) || matches!(b, Value::Module(_)) {
        if ordering {
            return compare_objects_unsupported(op, a, b);
        }
        return result(matches!((a, b), (Value::Module(x), Value::Module(y)) if x == y));
    }
    if matches!(a, Value::Pattern(_) | Value::Match(_))
        || matches!(b, Value::Pattern(_) | Value::Match(_))
    {
        if ordering {
            return compare_objects_unsupported(op, a, b);
        }
        return result(match (a, b) {
            (Value::Pattern(x), Value::Pattern(y)) => x == y,
            (Value::Match(x), Value::Match(y)) => Rc::ptr_eq(x, y),
            _ => false,
        });
    }
    if is_container(a) || is_container(b) {
        return compare_containers(op, a, b, 0);
    }
    match (a, b) {
        (Value::None, Value::None) if !ordering => return result(true),
        (Value::Str(x), Value::Str(y)) => return Flow::Value(Value::Bool(ordered(op, x, y))),
        (Value::Bytes(x), Value::Bytes(y)) => return Flow::Value(Value::Bool(ordered(op, x, y))),
        (x, y) if !is_number(x) || !is_number(y) => {
            return if ordering {
                not_supported()
            } else {
                result(false)
            };
        }
        _ => {}
    }
    if matches!(a, Value::BigInt(_)) || matches!(b, Value::BigInt(_)) {
        return match (as_bigint(a), as_bigint(b), a, b) {
            (Some(x), Some(y), _, _) => Flow::Value(Value::Bool(ordered(op, x, y))),
            (Some(x), None, _, Value::Float(f)) => match cmp_int_float(&x, *f) {
                Some(o) => Flow::Value(Value::Bool(ordered(op, o, std::cmp::Ordering::Equal))),
                None => Flow::Value(Value::Bool(matches!(op, CmpOp::NotEq))),
            },
            (None, Some(y), Value::Float(f), _) => match cmp_int_float(&y, *f) {
                Some(o) => Flow::Value(Value::Bool(ordered(
                    op,
                    o.reverse(),
                    std::cmp::Ordering::Equal,
                ))),
                None => Flow::Value(Value::Bool(matches!(op, CmpOp::NotEq))),
            },
            _ => unknown("comparison with a big int is outside the subset"),
        };
    }
    let r = if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        ordered(op, x, y)
    } else {
        let (x, y) = match (as_float(a), as_float(b)) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        ordered(op, x, y)
    };
    Flow::Value(Value::Bool(r))
}

/// Python `a is b` where it does not depend on object caching: `None`,
/// `bool` and Enum members are singletons; values of different types are
/// never identical. Two equal ints, floats or strs may or may not be.
pub fn identical(a: &Value, b: &Value) -> Flow {
    let external = |v: &Value| matches!(v, Value::Object(o) if is_external(&o.class));
    if external(a) || external(b) {
        return match (a, b) {
            (Value::Object(x), Value::Object(y)) if Rc::ptr_eq(x, y) => {
                Flow::Value(Value::Bool(true))
            }
            _ => unknown("identity of a value from outside the analyzed code is not known"),
        };
    }
    match (a, b) {
        (Value::None, Value::None) => Flow::Value(Value::Bool(true)),
        (Value::Bool(x), Value::Bool(y)) => Flow::Value(Value::Bool(x == y)),
        (Value::Enum(x), Value::Enum(y)) => {
            Flow::Value(Value::Bool(x.class == y.class && x.name == y.name))
        }
        (Value::Object(x), Value::Object(y)) => Flow::Value(Value::Bool(Rc::ptr_eq(x, y))),
        (Value::Class(x), Value::Class(y)) => Flow::Value(Value::Bool(x == y)),
        (Value::Module(x), Value::Module(y)) => Flow::Value(Value::Bool(x == y)),
        // `re.compile` caches patterns: the same text and flags give the
        // same object.
        (Value::Pattern(x), Value::Pattern(y)) => Flow::Value(Value::Bool(x == y)),
        (Value::Match(x), Value::Match(y)) => Flow::Value(Value::Bool(Rc::ptr_eq(x, y))),
        (Value::Func(x), Value::Func(y)) => Flow::Value(Value::Bool(
            Rc::ptr_eq(x, y)
                || x.symbol == y.symbol
                    && x.bound.is_none()
                    && y.bound.is_none()
                    && !x.is_partial()
                    && !y.is_partial()
                    && x.lambda == y.lambda
                    && (x.captured.is_empty() && y.captured.is_empty() || x == y),
        )),
        (Value::List(x), Value::List(y)) => Flow::Value(Value::Bool(Rc::ptr_eq(x, y))),
        (Value::Dict(x), Value::Dict(y)) => Flow::Value(Value::Bool(Rc::ptr_eq(x, y))),
        (Value::Set(x, fx), Value::Set(y, fy)) if !(*fx && *fy) || Rc::ptr_eq(x, y) => {
            Flow::Value(Value::Bool(Rc::ptr_eq(x, y)))
        }
        (Value::None | Value::Bool(_) | Value::Enum(_), _)
        | (_, Value::None | Value::Bool(_) | Value::Enum(_)) => Flow::Value(Value::Bool(false)),
        (x, y) if std::mem::discriminant(x) != std::mem::discriminant(y) => {
            Flow::Value(Value::Bool(false))
        }
        // The same object, whatever names or containers hold it.
        (Value::Str(x), Value::Str(y)) if Rc::ptr_eq(x, y) => Flow::Value(Value::Bool(true)),
        (Value::Bytes(x), Value::Bytes(y)) if Rc::ptr_eq(x, y) => Flow::Value(Value::Bool(true)),
        (Value::Tuple(x), Value::Tuple(y)) if Rc::ptr_eq(x, y) => Flow::Value(Value::Bool(true)),
        // CPython keeps one object for each of these.
        (Value::Int(x), Value::Int(y)) if x == y && (-5..=256).contains(x) => {
            Flow::Value(Value::Bool(true))
        }
        (Value::Str(x), Value::Str(y)) if x == y && x.len() <= 1 => Flow::Value(Value::Bool(true)),
        (Value::Tuple(x), Value::Tuple(y)) if x.is_empty() && y.is_empty() => {
            Flow::Value(Value::Bool(true))
        }
        // Values that differ are different objects.
        (Value::Int(x), Value::Int(y)) if x != y => Flow::Value(Value::Bool(false)),
        (Value::Str(x), Value::Str(y)) if x != y => Flow::Value(Value::Bool(false)),
        (Value::Float(x), Value::Float(y)) if x.partial_cmp(y).is_some_and(|o| o.is_ne()) => {
            Flow::Value(Value::Bool(false))
        }
        (Value::Tuple(x), Value::Tuple(y)) if x.len() != y.len() => Flow::Value(Value::Bool(false)),
        _ => unknown("identity of equal int, float or str objects depends on the interpreter"),
    }
}

/// Python `needle in haystack` for a str haystack.
pub fn contains_str(needle: &Value, haystack: &str) -> Flow {
    match needle.underlying() {
        Ok(Value::Str(n)) => Flow::Value(Value::Bool(haystack.contains(&**n))),
        Ok(other) => raise(
            "TypeError",
            &format!(
                "'in <string>' requires string as left operand, not {}",
                other.type_name()
            ),
        ),
        Err(e) => e,
    }
}

/// The str inside a str value or `StrEnum` member.
pub fn as_str(v: &Value) -> Option<&str> {
    match v.underlying() {
        Ok(Value::Str(s)) => Some(s),
        _ => None,
    }
}

pub fn negate(v: &Value) -> Flow {
    let v = match v.underlying() {
        Ok(v) => v,
        Err(e) => return e,
    };
    match v {
        Value::Decimal(d) => dec_flow(d.negate()),
        Value::TimeDelta(td) => match TimeDelta::from_us(-td.total_us()) {
            Some(n) => Flow::Value(Value::TimeDelta(n)),
            None => raise(
                "OverflowError",
                "days=1000000000; must have magnitude <= 999999999",
            ),
        },
        Value::Float(f) => Flow::Value(Value::Float(-f)),
        Value::BigInt(b) => Flow::Value(int_value(-(**b).clone())),
        Value::Int(_) | Value::Bool(_) => match as_int(v).and_then(i64::checked_neg) {
            Some(i) => Flow::Value(Value::Int(i)),
            None => Flow::Value(int_value(-BigInt::from(as_int(v).unwrap_or(0)))),
        },
        other => raise(
            "TypeError",
            &format!("bad operand type for unary -: '{}'", other.type_name()),
        ),
    }
}

/// `min`/`max` over two or more positional values: CPython keeps the first
/// extreme element on ties.
pub fn min_max(is_min: bool, items: &[Value]) -> Flow {
    if items.len() < 2 {
        return unknown("min/max over an iterable is outside the subset");
    }
    let mut best = &items[0];
    for item in &items[1..] {
        let better = compare(if is_min { CmpOp::Lt } else { CmpOp::Gt }, item, best);
        match better {
            Flow::Value(Value::Bool(true)) => best = item,
            Flow::Value(_) => {}
            other => return other,
        }
    }
    Flow::Value(best.clone())
}

/// Python's `str.isspace()` for one character: Unicode White_Space plus
/// the ASCII separators U+001C..U+001F.
pub fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// str methods with exact CPython results (case mappings ASCII only).
/// Length of `s` after replacing at most `count` occurrences of `a` (not
/// empty) with `b`, without building the string.
fn replaced_len(s: &str, a: &str, b: &str, count: usize) -> usize {
    let hits = s.matches(a).take(count).count();
    (s.len() - hits * a.len()).saturating_add(hits.saturating_mul(b.len()))
}

/// `str.maketrans(...)`: characters by number.
pub fn maketrans(args: &[Value]) -> Flow {
    let one = |s: &str| {
        let mut c = s.chars();
        c.next().filter(|_| c.next().is_none())
    };
    match args {
        [Value::Dict(d)] => {
            let mut out = Vec::new();
            for (k, v) in d.borrow().iter() {
                let key = match k {
                    Value::Int(_) => k.clone(),
                    Value::Str(s) => match one(s) {
                        Some(c) => Value::Int(i64::from(u32::from(c))),
                        None => {
                            return raise(
                                "ValueError",
                                "string keys in translate table must be of length 1",
                            );
                        }
                    },
                    _ => {
                        return raise(
                            "TypeError",
                            "keys in translate table must be strings or integers",
                        );
                    }
                };
                out.retain(|(x, _)| *x != key);
                out.push((key, v.clone()));
            }
            Flow::Value(Value::dict(out))
        }
        [Value::Str(from), Value::Str(to), rest @ ..] if rest.len() <= 1 => {
            if from.chars().count() != to.chars().count() {
                return raise(
                    "ValueError",
                    "the first two maketrans arguments must have equal length",
                );
            }
            let mut out: Vec<(Value, Value)> = Vec::new();
            let mut set = |k: char, v: Value| {
                let k = Value::Int(i64::from(u32::from(k)));
                match out.iter_mut().find(|(x, _)| *x == k) {
                    Some(slot) => slot.1 = v,
                    None => out.push((k, v)),
                }
            };
            for (a, b) in from.chars().zip(to.chars()) {
                set(a, Value::Int(i64::from(u32::from(b))));
            }
            match rest {
                [] => {}
                [Value::Str(gone)] => gone.chars().for_each(|c| set(c, Value::None)),
                _ => return unknown("str.maketrans() with these arguments is outside the subset"),
            }
            Flow::Value(Value::dict(out))
        }
        _ => unknown("str.maketrans() with these arguments is outside the subset"),
    }
}

/// `s.translate(table)` with a dict of character numbers.
fn translate(s: &str, table: &DictObj) -> Flow {
    let table = table.borrow();
    if !table
        .iter()
        .all(|(k, _)| matches!(k, Value::Int(_) | Value::Str(_)))
    {
        return unknown("str.translate() with this table is outside the subset");
    }
    let mut out = String::new();
    for c in s.chars() {
        let key = i64::from(u32::from(c));
        match table
            .iter()
            .find(|(k, _)| matches!(k, Value::Int(i) if *i == key))
            .map(|(_, v)| v)
        {
            None => out.push(c),
            Some(Value::None) => {}
            Some(Value::Str(t)) => out.push_str(t),
            Some(Value::Int(i)) => match u32::try_from(*i).ok().and_then(char::from_u32) {
                Some(t) => out.push(t),
                None => return unknown("str.translate() to this character is outside the subset"),
            },
            Some(_) => return unknown("str.translate() with this table is outside the subset"),
        }
        if out.len() > MAX_STR_LEN {
            return str_too_long();
        }
    }
    Flow::Value(Value::str(&out))
}

const SLICE_BOUND: &str = "slice indices must be integers or None or have an __index__ method";

/// The TypeError for `v` of a wrong kind, with a text that does not name
/// its type. A value from outside the analyzed code may be of the right one.
fn refused(v: &Value, text: &str) -> Flow {
    match matches!(v, Value::Object(o) if is_placeholder(&o.class)) {
        true => raise("TypeError", &format!("{text}, not {}", v.type_name())),
        false => raise("TypeError", text),
    }
}

/// The type of an argument as the errors of builtin functions name it.
pub fn argument_type(v: &Value) -> String {
    match v {
        Value::None => "None".into(),
        _ => v.type_name().to_string(),
    }
}

/// The TypeError of `v` where an integer is needed; `None` for one.
fn no_index(v: &Value) -> Option<Flow> {
    let kind = match v {
        Value::None
        | Value::Float(_)
        | Value::Str(_)
        | Value::Bytes(_)
        | Value::List(_)
        | Value::Tuple(_)
        | Value::Dict(_)
        | Value::Set(..) => v.type_name(),
        _ => return None,
    };
    Some(raise(
        "TypeError",
        &format!("'{kind}' object cannot be interpreted as an integer"),
    ))
}

/// The TypeError of `str.method(*args)` for arguments of a wrong kind or
/// number, as far as it is known.
fn wrong_arguments(method: &str, args: &[Value]) -> Option<Flow> {
    let error = |text: String| Some(raise("TypeError", &text));
    let no_text = |v: &Value| !matches!(v.underlying(), Ok(Value::Str(_)) | Err(_));
    match (method, args) {
        ("replace", [] | [_]) => error(format!(
            "replace() takes at least 2 positional arguments ({} given)",
            args.len()
        )),
        ("replace", [a, b, rest @ ..]) if rest.len() < 2 => {
            let wrong = [a, b].into_iter().position(no_text);
            if let Some(i) = wrong {
                return error(format!(
                    "replace() argument {} must be str, not {}",
                    i + 1,
                    argument_type(&args[i])
                ));
            }
            rest.first().and_then(no_index)
        }
        ("split" | "rsplit", [sep, rest @ ..]) if rest.len() < 2 => {
            if !matches!(sep, Value::None) && no_text(sep) {
                return error(format!("must be str or None, not {}", sep.type_name()));
            }
            rest.first().and_then(no_index)
        }
        ("zfill" | "expandtabs", [width]) => no_index(width),
        ("ljust" | "rjust" | "center", [width, rest @ ..]) if rest.len() < 2 => no_index(width)
            .or_else(|| {
                let fill = rest.first().filter(|v| no_text(v))?;
                error(format!(
                    "The fill character must be a unicode character, not {}",
                    fill.type_name()
                ))
            }),
        ("removeprefix" | "removesuffix", [x]) if no_text(x) => error(format!(
            "{method}() argument must be str, not {}",
            argument_type(x)
        )),
        (
            "upper" | "lower" | "casefold" | "capitalize" | "title" | "swapcase" | "isalpha"
            | "isdigit" | "isalnum" | "isspace" | "isupper" | "islower" | "isnumeric" | "isdecimal"
            | "isidentifier" | "istitle" | "isascii" | "isprintable",
            [_, ..],
        ) => error(format!(
            "str.{method}() takes no arguments ({} given)",
            args.len()
        )),
        _ => None,
    }
}

pub fn str_method(s: &str, method: &str, args: &[Value]) -> Flow {
    if let Some(error) = wrong_arguments(method, args) {
        return error;
    }
    let ascii = s.is_ascii();
    match (method, args) {
        ("maketrans", args) => maketrans(args),
        ("translate", [Value::Dict(table)]) if matches!(table.kind, DictKind::Plain) => {
            translate(s, table)
        }
        ("lower" | "casefold", []) if ascii => Flow::Value(Value::str(&s.to_ascii_lowercase())),
        ("upper", []) if ascii => Flow::Value(Value::str(&s.to_ascii_uppercase())),
        ("strip", []) => Flow::Value(Value::str(s.trim_matches(is_py_space))),
        ("lstrip", []) => Flow::Value(Value::str(s.trim_start_matches(is_py_space))),
        ("rstrip", []) => Flow::Value(Value::str(s.trim_end_matches(is_py_space))),
        ("split", []) => Flow::Value(Value::list(
            s.split(is_py_space)
                .filter(|x| !x.is_empty())
                .map(Value::str)
                .collect(),
        )),
        ("split", [Value::None]) => str_method(s, "split", &[]),
        ("split", [sep]) => match as_str(sep) {
            Some("") => raise("ValueError", "empty separator"),
            Some(sep) => Flow::Value(Value::list(s.split(sep).map(Value::str).collect())),
            None => raise(
                "TypeError",
                &format!("must be str or None, not {}", sep.type_name()),
            ),
        },
        ("replace", [a, b] | [a, b, Value::Int(_)])
            if as_str(a) == Some("") && as_str(b).is_some() =>
        {
            let b = as_str(b).unwrap_or_default();
            let limit = match args.get(2) {
                Some(Value::Int(n)) if *n >= 0 => *n as usize,
                _ => usize::MAX,
            };
            let mut out = String::new();
            let mut done = 0;
            for c in s.chars() {
                if done < limit {
                    out.push_str(b);
                    done += 1;
                }
                out.push(c);
                if out.len() > MAX_STR_LEN {
                    return str_too_long();
                }
            }
            if done < limit {
                out.push_str(b);
            }
            if out.len() > MAX_STR_LEN {
                return str_too_long();
            }
            Flow::Value(Value::str(&out))
        }
        ("replace", [a, b]) => match (as_str(a), as_str(b)) {
            (Some(a), Some(b)) if !a.is_empty() => {
                if replaced_len(s, a, b, usize::MAX) > MAX_STR_LEN {
                    return str_too_long();
                }
                let out = s.replace(a, b);
                if out.len() > MAX_STR_LEN {
                    unknown(format!(
                        "strings longer than {MAX_STR_LEN} bytes are outside the subset"
                    ))
                } else {
                    Flow::Value(Value::str(&out))
                }
            }
            _ => unknown("str.replace() with these arguments is outside the subset"),
        },
        ("replace", [a, b, Value::Int(n)]) => match (as_str(a), as_str(b)) {
            (Some(a), Some(b)) if !a.is_empty() => {
                let count = usize::try_from(*n).unwrap_or(usize::MAX);
                if replaced_len(s, a, b, count) > MAX_STR_LEN {
                    return str_too_long();
                }
                let out = if *n < 0 {
                    s.replace(a, b)
                } else {
                    s.replacen(a, b, count)
                };
                if out.len() > MAX_STR_LEN {
                    unknown(format!(
                        "strings longer than {MAX_STR_LEN} bytes are outside the subset"
                    ))
                } else {
                    Flow::Value(Value::str(&out))
                }
            }
            _ => unknown("str.replace() with these arguments is outside the subset"),
        },
        ("join", [items]) => match iterate(items) {
            Err(Flow::Raise { exc, msg }) if msg.ends_with("' object is not iterable") => {
                Flow::Raise {
                    exc,
                    msg: "can only join an iterable".into(),
                }
            }
            Ok(items) => join(s, &items),
            Err(e) => e,
        },
        ("strip" | "lstrip" | "rstrip", [Value::None]) => str_method(s, method, &[]),
        ("strip" | "lstrip" | "rstrip", [c]) => match as_str(c) {
            Some(chars) => {
                let set = |ch: char| chars.contains(ch);
                Flow::Value(Value::str(match method {
                    "strip" => s.trim_matches(set),
                    "lstrip" => s.trim_start_matches(set),
                    _ => s.trim_end_matches(set),
                }))
            }
            None => refused(&args[0], &format!("{method} arg must be None or str")),
        },
        ("find" | "rfind" | "index" | "rindex" | "count", [sub, rest @ ..])
            if rest.len() <= 2 && !rest.is_empty() =>
        {
            // `s.find(sub, start, end)`: search s[start:end] and report
            // positions in s.
            let n = s.chars().count() as i64;
            let bound = |v: Option<&Value>, default: i64| -> Option<i64> {
                match v {
                    None | Some(Value::None) => Some(default),
                    Some(x) => slice_int(x).map(|i| if i < 0 { (i + n).max(0) } else { i.min(n) }),
                }
            };
            let (Some(start), Some(end)) = (bound(rest.first(), 0), bound(rest.get(1), n)) else {
                let wrong = rest.iter().find(|x| slice_int(x).is_none());
                return refused(wrong.unwrap_or(sub), SLICE_BOUND);
            };
            let Some(sub_s) = as_str(sub) else {
                return raise(
                    "TypeError",
                    &format!("must be str, not {}", sub.type_name()),
                );
            };
            // A start past the end finds nothing, not even the empty string.
            let past_end = matches!(rest.first().and_then(slice_int), Some(i) if i > n);
            if start > end || past_end {
                return match method {
                    "count" => Flow::Value(Value::Int(0)),
                    "find" | "rfind" => Flow::Value(Value::Int(-1)),
                    _ => raise("ValueError", "substring not found"),
                };
            }
            let window: String = s
                .chars()
                .skip(start as usize)
                .take((end - start) as usize)
                .collect();
            match str_method(&window, method, &[Value::str(sub_s)]) {
                Flow::Value(Value::Int(i)) if method != "count" && i >= 0 => {
                    Flow::Value(Value::Int(i + start))
                }
                other => other,
            }
        }
        ("find" | "rfind" | "index" | "rindex" | "count", [sub]) => {
            let Some(sub) = as_str(sub) else {
                return raise(
                    "TypeError",
                    &format!("must be str, not {}", sub.type_name()),
                );
            };
            let chars_before = |byte: usize| s[..byte].chars().count() as i64;
            match method {
                "count" if sub.is_empty() => Flow::Value(Value::Int(s.chars().count() as i64 + 1)),
                "count" => Flow::Value(Value::Int(s.matches(sub).count() as i64)),
                _ => {
                    let pos = if method.starts_with('r') {
                        s.rfind(sub)
                    } else {
                        s.find(sub)
                    };
                    match (pos, method) {
                        (Some(b), _) => Flow::Value(Value::Int(chars_before(b))),
                        (None, "find" | "rfind") => Flow::Value(Value::Int(-1)),
                        (None, _) => raise("ValueError", "substring not found"),
                    }
                }
            }
        }
        ("partition" | "rpartition", [sep]) => match as_str(sep) {
            Some("") => raise("ValueError", "empty separator"),
            Some(sep) => {
                let found = if method == "partition" {
                    s.find(sep)
                } else {
                    s.rfind(sep)
                };
                let parts = match found {
                    Some(i) => vec![&s[..i], sep, &s[i + sep.len()..]],
                    None if method == "partition" => vec![s, "", ""],
                    None => vec!["", "", s],
                };
                Flow::Value(Value::tuple(parts.into_iter().map(Value::str).collect()))
            }
            None => raise(
                "TypeError",
                &format!("must be str, not {}", sep.type_name()),
            ),
        },
        ("istitle", []) if ascii => {
            // Uppercase only after uncased characters, lowercase only after
            // cased ones, and at least one cased character.
            let (mut cased, mut prev_cased, mut ok) = (false, false, true);
            for b in s.bytes() {
                if b.is_ascii_uppercase() {
                    ok &= !prev_cased;
                    prev_cased = true;
                    cased = true;
                } else if b.is_ascii_lowercase() {
                    ok &= prev_cased;
                    prev_cased = true;
                    cased = true;
                } else {
                    prev_cased = false;
                }
            }
            Flow::Value(Value::Bool(ok && cased))
        }
        ("isidentifier", []) if ascii => Flow::Value(Value::Bool(
            s.bytes()
                .next()
                .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
                && s.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric()),
        )),
        ("isprintable", []) if ascii => {
            Flow::Value(Value::Bool(s.bytes().all(|b| (0x20..0x7f).contains(&b))))
        }
        ("isascii", []) => Flow::Value(Value::Bool(ascii)),
        ("isspace", []) => Flow::Value(Value::Bool(!s.is_empty() && s.chars().all(is_py_space))),
        ("islower" | "isupper" | "istitle", []) if !ascii => {
            match super::unicode::predicate(s, method) {
                Some(b) => Flow::Value(Value::Bool(b)),
                None => unknown(format!(
                    "str.{method}() of characters whose case data differ between Unicode versions is outside the subset"
                )),
            }
        }
        ("isdigit" | "isalpha" | "isalnum" | "isdecimal" | "isnumeric", [])
            if !ascii && let Some(is) = super::unicode::sort_predicate(s, method) =>
        {
            Flow::Value(Value::Bool(is))
        }
        ("lower" | "casefold" | "upper" | "swapcase" | "title" | "capitalize", []) if !ascii => {
            let r = match method {
                "casefold" => super::unicode::casefold(s),
                "lower" => super::unicode::lower(s),
                "upper" => super::unicode::upper(s),
                "swapcase" => super::unicode::swapcase(s),
                "title" => super::unicode::title(s),
                _ => super::unicode::capitalize(s),
            };
            match r {
                Some(out) if out.len() <= MAX_STR_LEN => Flow::Value(Value::str(&out)),
                Some(_) => unknown(format!(
                    "strings longer than {MAX_STR_LEN} bytes are outside the subset"
                )),
                None => unknown(format!(
                    "str.{method}() of these characters is outside the subset (Unicode version differences, capital sigma)"
                )),
            }
        }
        (
            "isdigit" | "isalpha" | "isalnum" | "islower" | "isupper" | "isdecimal" | "isnumeric",
            [],
        ) if ascii => {
            let r = match method {
                "isdigit" | "isdecimal" | "isnumeric" => {
                    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
                }
                "isalpha" => !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic()),
                "isalnum" => !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()),
                "islower" => {
                    s.bytes().any(|b| b.is_ascii_lowercase())
                        && !s.bytes().any(|b| b.is_ascii_uppercase())
                }
                _ => {
                    s.bytes().any(|b| b.is_ascii_uppercase())
                        && !s.bytes().any(|b| b.is_ascii_lowercase())
                }
            };
            Flow::Value(Value::Bool(r))
        }
        ("capitalize", []) if ascii => {
            let mut out = s.to_ascii_lowercase();
            if let Some(f) = out.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            Flow::Value(Value::str(&out))
        }
        ("title", []) if ascii => {
            let mut out = String::with_capacity(s.len());
            let mut prev_cased = false;
            for c in s.chars() {
                out.push(if prev_cased {
                    c.to_ascii_lowercase()
                } else {
                    c.to_ascii_uppercase()
                });
                prev_cased = c.is_ascii_alphabetic();
            }
            Flow::Value(Value::str(&out))
        }
        ("swapcase", []) if ascii => Flow::Value(Value::str(
            &s.chars()
                .map(|c| {
                    if c.is_ascii_uppercase() {
                        c.to_ascii_lowercase()
                    } else {
                        c.to_ascii_uppercase()
                    }
                })
                .collect::<String>(),
        )),
        ("removeprefix", [x]) => match as_str(x) {
            Some(x) => Flow::Value(Value::str(s.strip_prefix(x).unwrap_or(s))),
            None => unknown("removeprefix() of this value is outside the subset"),
        },
        ("removesuffix", [x]) => match as_str(x) {
            Some(x) => Flow::Value(Value::str(s.strip_suffix(x).unwrap_or(s))),
            None => unknown("removesuffix() of this value is outside the subset"),
        },
        ("zfill" | "ljust" | "rjust" | "center", [Value::Int(w), rest @ ..]) if rest.len() <= 1 => {
            let fill = match rest {
                [] => ' ',
                [f] => match as_str(f) {
                    Some(f) if f.chars().count() == 1 => f.chars().next().unwrap_or(' '),
                    _ => {
                        return refused(f, "The fill character must be exactly one character long");
                    }
                },
                _ => unreachable!(),
            };
            let len = s.chars().count() as i64;
            let pad = w.saturating_sub(len).max(0) as usize;
            if pad > MAX_STR_LEN {
                return str_too_long();
            }
            let fills = |n: usize| std::iter::repeat_n(fill, n).collect::<String>();
            let out = match method {
                "zfill" => {
                    let (sign, body) = match s.as_bytes().first() {
                        Some(b'+' | b'-') => (&s[..1], &s[1..]),
                        _ => ("", s),
                    };
                    format!("{sign}{}{body}", "0".repeat(pad))
                }
                "ljust" => format!("{s}{}", fills(pad)),
                "rjust" => format!("{}{s}", fills(pad)),
                _ => {
                    let left = pad / 2 + (pad & (*w as usize) & 1);
                    format!("{}{s}{}", fills(left), fills(pad - left))
                }
            };
            Flow::Value(Value::str(&out))
        }
        ("split" | "rsplit", [sep, Value::Int(max)]) => {
            let max = if *max < 0 { usize::MAX } else { *max as usize };
            match sep {
                Value::None => {
                    // Whitespace split with a limit: the rest after `max`
                    // splits keeps its inner and far-side whitespace.
                    let ws = is_py_space;
                    let mut out: Vec<&str> = Vec::new();
                    if method == "split" {
                        let mut rest = s.trim_start_matches(ws);
                        while !rest.is_empty() {
                            if out.len() == max {
                                out.push(rest);
                                break;
                            }
                            let end = rest.find(ws).unwrap_or(rest.len());
                            out.push(&rest[..end]);
                            rest = rest[end..].trim_start_matches(ws);
                        }
                    } else {
                        let mut rest = s.trim_end_matches(ws);
                        while !rest.is_empty() {
                            if out.len() == max {
                                out.push(rest);
                                break;
                            }
                            let start = rest.rfind(ws).map_or(0, |i| i + 1);
                            out.push(&rest[start..]);
                            rest = rest[..start].trim_end_matches(ws);
                        }
                        out.reverse();
                    }
                    Flow::Value(Value::list(out.into_iter().map(Value::str).collect()))
                }
                other => match as_str(other) {
                    Some("") => raise("ValueError", "empty separator"),
                    Some(sep) => {
                        let parts: Vec<&str> = if method == "split" {
                            s.splitn(max.saturating_add(1), sep).collect()
                        } else {
                            let mut v: Vec<&str> = s.rsplitn(max.saturating_add(1), sep).collect();
                            v.reverse();
                            v
                        };
                        Flow::Value(Value::list(parts.into_iter().map(Value::str).collect()))
                    }
                    None => unknown("split with this separator is outside the subset"),
                },
            }
        }
        ("rsplit", []) => str_method(s, "split", &[]),
        ("rsplit", [sep]) => str_method(s, "rsplit", &[sep.clone(), Value::Int(-1)]),
        ("splitlines", [] | [_]) => {
            // `splitlines(True)` keeps the line endings.
            let keep = args.first().is_some_and(Value::truthy);
            let mut out = Vec::new();
            let mut cur = String::new();
            let mut chars = s.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\r' => {
                        if keep {
                            cur.push('\r');
                        }
                        if chars.peek() == Some(&'\n') {
                            chars.next();
                            if keep {
                                cur.push('\n');
                            }
                        }
                        out.push(Value::str(&std::mem::take(&mut cur)));
                    }
                    '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}'
                    | '\u{2029}' => {
                        if keep {
                            cur.push(c);
                        }
                        out.push(Value::str(&std::mem::take(&mut cur)))
                    }
                    c => cur.push(c),
                }
            }
            if !cur.is_empty() {
                out.push(Value::str(&cur));
            }
            Flow::Value(Value::list(out))
        }
        ("startswith" | "endswith", [p, rest @ ..]) if !rest.is_empty() && rest.len() <= 2 => {
            let n = s.chars().count() as i64;
            let bound = |v: Option<&Value>, default: i64| -> Option<i64> {
                match v {
                    None | Some(Value::None) => Some(default),
                    Some(x) => slice_int(x).map(|i| if i < 0 { (i + n).max(0) } else { i }),
                }
            };
            let (Some(start), Some(end)) = (bound(rest.first(), 0), bound(rest.get(1), n)) else {
                let wrong = rest.iter().find(|x| slice_int(x).is_none());
                return refused(wrong.unwrap_or(p), SLICE_BOUND);
            };
            if start > n || start > end.min(n) {
                // Still validates the prefix argument.
                return match str_method("", method, std::slice::from_ref(p)) {
                    Flow::Value(_) => Flow::Value(Value::Bool(false)),
                    other => other,
                };
            }
            let end = end.min(n);
            let window: String = s
                .chars()
                .skip(start as usize)
                .take((end - start) as usize)
                .collect();
            str_method(&window, method, std::slice::from_ref(p))
        }
        ("startswith" | "endswith", [p]) => {
            let prefixes: Vec<&str> = match p {
                Value::Tuple(items) => match items.iter().map(as_str).collect::<Option<Vec<_>>>() {
                    Some(v) => v,
                    None => {
                        return raise(
                            "TypeError",
                            &format!("tuple for {method} must only contain str"),
                        );
                    }
                },
                other => match as_str(other) {
                    Some(x) => vec![x],
                    None => {
                        return raise(
                            "TypeError",
                            &format!(
                                "{method} first arg must be str or a tuple of str, not {}",
                                other.type_name()
                            ),
                        );
                    }
                },
            };
            let hit = prefixes.iter().any(|x| {
                if method == "startswith" {
                    s.starts_with(x)
                } else {
                    s.ends_with(x)
                }
            });
            Flow::Value(Value::Bool(hit))
        }
        ("expandtabs", [] | [Value::Int(_)] | [Value::Bool(_)]) => {
            let size = args.first().and_then(as_int).unwrap_or(8);
            // The tab size is a C int in CPython.
            if i32::try_from(size).is_err() {
                return raise("OverflowError", "Python int too large to convert to C int");
            }
            let mut out = String::new();
            let mut column: i64 = 0;
            for c in s.chars() {
                match c {
                    '\t' => {
                        if size > 0 {
                            let n = size - column % size;
                            if n as usize > MAX_STR_LEN {
                                return str_too_long();
                            }
                            out.extend(std::iter::repeat_n(' ', n as usize));
                            column += n;
                        }
                    }
                    '\n' | '\r' => {
                        out.push(c);
                        column = 0;
                    }
                    c => {
                        out.push(c);
                        column += 1;
                    }
                }
                if out.len() > MAX_STR_LEN {
                    return str_too_long();
                }
            }
            Flow::Value(Value::str(&out))
        }
        _ => unknown(format!(
            "str.{method}() with these arguments is outside the simulation subset"
        )),
    }
}

/// `format(v, spec)` for the specs `""`, `"d"` and `".Nf"`.
pub fn format_value(v: &Value, spec: &str) -> Flow {
    if let Value::Enum(m) = v
        && (m.mixin || matches!(m.kind, EnumKind::Plain | EnumKind::Other))
    {
        // `Enum.__format__` formats the `str()`.
        return match to_str(v) {
            Some(s) => format_value(&Value::str(&s), spec),
            None => unknown(format!("the text of {} is not known", m.symbol())),
        };
    }
    let v = match v.underlying() {
        Ok(u) if !matches!(v, Value::Enum(m) if m.kind == EnumKind::Plain) => u,
        Ok(_) => v,
        Err(e) => return e,
    };
    if let Value::Decimal(d) = v {
        if !spec.is_empty()
            && let Some(s) = parse_spec(spec)
            && !s.alt
            && s.zeros != Some(false)
            && matches!(s.ty, None | Some('e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%'))
        {
            // Every digit before the point is written out.
            if d.adjusted() > MAX_STR_LEN as i64 {
                return str_too_long();
            }
            return Flow::Value(Value::str(&decimal_text(d, &s)));
        }
        if !spec.is_empty() {
            return unknown(format!(
                "Decimal format spec {spec:?} is outside the simulation subset"
            ));
        }
    }
    if let Value::Date(_) | Value::DateTime(_) = v
        && !spec.is_empty()
    {
        let dt = match v {
            Value::Date(d) => DateTime {
                date: *d,
                hour: 0,
                minute: 0,
                second: 0,
                micro: 0,
            },
            Value::DateTime(dt) => *dt,
            _ => unreachable!(),
        };
        return match dates::strftime(dt, spec) {
            Some(s) => Flow::Value(Value::str(&s)),
            None => unknown(format!(
                "strftime format {spec:?} is outside the simulation subset"
            )),
        };
    }
    if matches!(
        v,
        Value::None | Value::List(_) | Value::Tuple(_) | Value::Dict(_)
    ) && !spec.is_empty()
    {
        return raise(
            "TypeError",
            &format!(
                "unsupported format string passed to {}.__format__",
                v.type_name()
            ),
        );
    }
    if spec.is_empty() {
        return match to_str(v) {
            Some(s) => Flow::Value(Value::str(&s)),
            None => unknown(format!("formatting {v} is outside the simulation subset")),
        };
    }
    if spec == "d" {
        return match v {
            Value::Int(_) | Value::Bool(_) => {
                Flow::Value(Value::str(&as_int(v).unwrap_or(0).to_string()))
            }
            Value::BigInt(b) => Flow::Value(Value::str(&b.to_string())),
            other => raise(
                "ValueError",
                &format!(
                    "Unknown format code 'd' for object of type '{}'",
                    other.type_name()
                ),
            ),
        };
    }
    if let Some(digits) = spec.strip_prefix('.').and_then(|s| s.strip_suffix('f'))
        && let Ok(n) = digits.parse::<usize>()
        && n <= 50
    {
        let x = match v {
            Value::Float(f) => *f,
            Value::Int(_) | Value::Bool(_) => match as_float(v) {
                Ok(f) => f,
                Err(e) => return e,
            },
            other => {
                return raise(
                    "ValueError",
                    &format!(
                        "Unknown format code 'f' for object of type '{}'",
                        other.type_name()
                    ),
                );
            }
        };
        let s = if x.is_nan() {
            "nan".to_owned()
        } else if x.is_infinite() {
            (if x > 0.0 { "inf" } else { "-inf" }).to_owned()
        } else {
            // Rust rounds the exact binary value half-to-even, like CPython.
            format!("{x:.n$}")
        };
        return Flow::Value(Value::str(&s));
    }
    match format_general(v, spec) {
        Some(flow) => flow,
        None => unknown(format!(
            "format spec {spec:?} is outside the simulation subset"
        )),
    }
}

/// A parsed format spec: `[[fill]align][sign][#][0][width][,|_][.precision][type]`.
struct Spec {
    fill: char,
    align: Option<char>,
    /// The `0` before the width, and whether it says how to align: not next
    /// to an alignment.
    zeros: Option<bool>,
    sign: char,
    alt: bool,
    width: usize,
    grouping: Option<char>,
    precision: Option<usize>,
    ty: Option<char>,
}

fn parse_spec(spec: &str) -> Option<Spec> {
    let chars: Vec<char> = spec.chars().collect();
    let mut i = 0;
    let (mut fill, mut align) = (' ', None);
    if chars.len() >= 2 && matches!(chars[1], '<' | '>' | '^' | '=') {
        fill = chars[0];
        align = Some(chars[1]);
        i = 2;
    } else if !chars.is_empty() && matches!(chars[0], '<' | '>' | '^' | '=') {
        align = Some(chars[0]);
        i = 1;
    }
    let mut sign = '-';
    if i < chars.len() && matches!(chars[i], '+' | '-' | ' ') {
        sign = chars[i];
        i += 1;
    }
    let mut alt = false;
    if i < chars.len() && chars[i] == '#' {
        alt = true;
        i += 1;
    }
    let mut zeros = None;
    if i < chars.len() && chars[i] == '0' {
        zeros = Some(align.is_none());
        if align.is_none() {
            fill = '0';
            align = Some('=');
        }
        i += 1;
    }
    let start = i;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    let width: usize = if i > start {
        chars[start..i].iter().collect::<String>().parse().ok()?
    } else {
        0
    };
    let mut grouping = None;
    if i < chars.len() && matches!(chars[i], ',' | '_') {
        grouping = Some(chars[i]);
        i += 1;
    }
    let mut precision = None;
    if i < chars.len() && chars[i] == '.' {
        i += 1;
        let s = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i == s {
            return None;
        }
        precision = Some(chars[s..i].iter().collect::<String>().parse().ok()?);
    }
    let mut ty = None;
    if i < chars.len() {
        ty = Some(chars[i]);
        i += 1;
    }
    if i != chars.len() || width > 1000 || precision.is_some_and(|p| p > 100) {
        return None;
    }
    Some(Spec {
        fill,
        align,
        zeros,
        sign,
        alt,
        width,
        grouping,
        precision,
        ty,
    })
}

/// Insert a separator every `every` digits from the right of `digits`.
fn group_digits(digits: &str, sep: char, every: usize) -> String {
    let mut out = String::new();
    let n = digits.len();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (n - i).is_multiple_of(every) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// `format(d, spec)` of a Decimal.
fn decimal_text(d: &Dec, spec: &Spec) -> String {
    let sign = match (d.neg, spec.sign) {
        (true, _) => "-",
        (false, '+') => "+",
        (false, ' ') => " ",
        _ => "",
    };
    if d.special.is_some() {
        let mut body = d.to_sci_string();
        if d.neg {
            body.remove(0);
        }
        if spec.ty == Some('%') {
            body.push('%');
        }
        // Zeros are for digits.
        let spec = match spec.zeros {
            Some(_) => &Spec {
                fill: ' ',
                align: None,
                ..*spec
            },
            _ => spec,
        };
        return pad(spec, sign, &body, true);
    }
    let (mut whole, rest) = d.digits(spec.precision, spec.ty.unwrap_or('G'));
    if let Some(sep) = spec.grouping {
        // Zeros that fill the width are grouped too.
        if spec.zeros.is_some() {
            let width = |digits: usize| digits + (digits - 1) / 3;
            let room = spec.width.saturating_sub(sign.len() + rest.len());
            let mut digits = whole.len();
            while width(digits) < room {
                digits += 1;
            }
            whole = format!("{whole:0>digits$}");
        }
        whole = group_digits(&whole, sep, 3);
    }
    pad(spec, sign, &format!("{whole}{rest}"), true)
}

/// Pad `body` (after `sign`/`prefix`) to the spec's width.
fn pad(spec: &Spec, sign: &str, body: &str, numeric: bool) -> String {
    let len = sign.chars().count() + body.chars().count();
    if len >= spec.width {
        return format!("{sign}{body}");
    }
    let n = spec.width - len;
    let fill = |k: usize| spec.fill.to_string().repeat(k);
    match spec.align.unwrap_or(if numeric { '>' } else { '<' }) {
        '<' => format!("{sign}{body}{}", fill(n)),
        '^' => format!("{}{sign}{body}{}", fill(n / 2), fill(n - n / 2)),
        '=' => format!("{sign}{}{body}", fill(n)),
        _ => format!("{}{sign}{body}", fill(n)),
    }
}

/// Python's `e` format: mantissa with `p` digits, exponent with a sign and
/// at least two digits.
fn sci(x: f64, p: usize, upper: bool) -> String {
    let s = format!("{x:.p$e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = e.parse().unwrap_or(0);
    let out = format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    if upper { out.to_uppercase() } else { out }
}

/// A float spec with a precision and no type (`.3`): like `g`, but
/// scientific from exponent `p - 1` and fixed notation keeps `.0`.
fn precision_only(x: f64, p: usize) -> String {
    let p = p.max(1);
    let s = format!("{:.*e}", p - 1, x);
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if exp < -4 || exp >= p as i32 - 1 {
        let m = if mantissa.contains('.') {
            mantissa.trim_end_matches('0').trim_end_matches('.')
        } else {
            mantissa
        };
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{m}e{sign}{:02}", exp.abs())
    } else {
        let decimals = (p as i32 - 1 - exp).max(0) as usize;
        let fixed = format!("{x:.decimals$}");
        if fixed.contains('.') {
            let t = fixed.trim_end_matches('0');
            if t.ends_with('.') {
                format!("{t}0")
            } else {
                t.to_owned()
            }
        } else {
            format!("{fixed}.0")
        }
    }
}

/// Python's `g` format.
fn general(x: f64, p: usize, alt: bool, upper: bool) -> String {
    let p = p.max(1);
    let s = format!("{:.*e}", p - 1, x);
    let exp: i32 = s
        .split_once('e')
        .and_then(|(_, e)| e.parse().ok())
        .unwrap_or(0);
    let strip = |s: String| -> String {
        if alt || !s.contains('.') {
            return s;
        }
        let (m, rest) = match s.find(['e', 'E']) {
            Some(k) => (s[..k].to_owned(), s[k..].to_owned()),
            None => (s.clone(), String::new()),
        };
        let m = m.trim_end_matches('0').trim_end_matches('.').to_owned();
        m + &rest
    };
    if -4 <= exp && exp < p as i32 {
        let decimals = (p as i32 - 1 - exp).max(0) as usize;
        strip(format!("{x:.decimals$}"))
    } else {
        strip(sci(x, p - 1, upper))
    }
}

/// Format specs for int, bool, float and str values (CPython's
/// `__format__`); `None` for combinations outside the subset.
fn format_general(v: &Value, spec: &str) -> Option<Flow> {
    let s = parse_spec(spec)?;
    let numeric_only = s.sign != '-' || s.alt || s.grouping.is_some() || s.align == Some('=');
    match v {
        Value::Str(text) => {
            if let Some(t) = s.ty.filter(|t| *t != 's') {
                return Some(raise(
                    "ValueError",
                    &format!("Unknown format code '{t}' for object of type 'str'"),
                ));
            }
            if s.align == Some('=') {
                return Some(raise(
                    "ValueError",
                    "'=' alignment not allowed in string format specifier",
                ));
            }
            if s.sign != '-' {
                return Some(raise(
                    "ValueError",
                    "Sign not allowed in string format specifier",
                ));
            }
            if numeric_only {
                return None;
            }
            let body: String = match s.precision {
                Some(p) => text.chars().take(p).collect(),
                None => text.to_string(),
            };
            Some(Flow::Value(Value::str(&pad(&s, "", &body, false))))
        }
        Value::Int(_) | Value::Bool(_) | Value::BigInt(_) => {
            let n: BigInt = match v {
                Value::Int(i) => BigInt::from(*i),
                Value::Bool(b) => BigInt::from(*b as i64),
                Value::BigInt(b) => (**b).clone(),
                _ => unreachable!(),
            };
            let (radix, prefix, upper) = match s.ty {
                None | Some('d') => (10, "", false),
                Some('b') => (2, "0b", false),
                Some('o') => (8, "0o", false),
                Some('x') => (16, "0x", false),
                Some('X') => (16, "0X", true),
                Some('e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%') => {
                    let f = n.to_f64()?;
                    return format_general(&Value::Float(f), spec);
                }
                Some('c')
                    if s.sign == '-' && !s.alt && s.grouping.is_none() && s.precision.is_none() =>
                {
                    let c = n.to_u32().and_then(char::from_u32);
                    return Some(match c {
                        Some(c) => Flow::Value(Value::str(&pad(&s, "", &c.to_string(), false))),
                        None => raise("OverflowError", "%c arg not in range(0x110000)"),
                    });
                }
                Some('n') => return None,
                Some(t) if t.is_ascii_alphabetic() => {
                    return Some(raise(
                        "ValueError",
                        &format!(
                            "Unknown format code '{t}' for object of type '{}'",
                            v.type_name()
                        ),
                    ));
                }
                _ => return None,
            };
            if s.precision.is_some() || (s.grouping == Some(',') && radix != 10) {
                return None;
            }
            let mut digits = n.abs().to_str_radix(radix);
            if upper {
                digits = digits.to_uppercase();
            }
            if let Some(sep) = s.grouping {
                digits = group_digits(&digits, sep, if radix == 10 { 3 } else { 4 });
            }
            let sign = match (n.is_negative(), s.sign) {
                (true, _) => "-",
                (false, '+') => "+",
                (false, ' ') => " ",
                _ => "",
            };
            let lead = format!("{sign}{}", if s.alt { prefix } else { "" });
            Some(Flow::Value(Value::str(&pad(&s, &lead, &digits, true))))
        }
        Value::Float(x) => {
            let x = *x;
            let upper = matches!(s.ty, Some('F' | 'E' | 'G'));
            let neg = x.is_sign_negative() && !x.is_nan();
            let a = x.abs();
            let mut body = if !a.is_finite() {
                let t = if a.is_nan() { "nan" } else { "inf" };
                let t = if upper {
                    t.to_uppercase()
                } else {
                    t.to_owned()
                };
                if s.ty == Some('%') {
                    format!("{t}%")
                } else {
                    t
                }
            } else {
                match s.ty {
                    None if s.precision.is_none() => to_str(&Value::Float(a)).unwrap_or_default(),
                    None => precision_only(a, s.precision.unwrap_or(6)),
                    Some('f' | 'F') => format!("{a:.*}", s.precision.unwrap_or(6)),
                    Some('e' | 'E') => sci(a, s.precision.unwrap_or(6), upper),
                    Some('g' | 'G') => general(a, s.precision.unwrap_or(6), s.alt, upper),
                    Some('%') => format!("{:.*}%", s.precision.unwrap_or(6), a * 100.0),
                    Some(t) if t.is_ascii_alphabetic() && t != 'n' => {
                        return Some(raise(
                            "ValueError",
                            &format!("Unknown format code '{t}' for object of type 'float'"),
                        ));
                    }
                    _ => return None,
                }
            };
            if let Some(sep) = s.grouping {
                if body.contains(['e', 'E'])
                    || !body.chars().next().is_some_and(|c| c.is_ascii_digit())
                {
                    return None;
                }
                let end = body
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(body.len());
                body = format!("{}{}", group_digits(&body[..end], sep, 3), &body[end..]);
            }
            let sign = match (neg, s.sign) {
                (true, _) => "-",
                (false, '+') => "+",
                (false, ' ') => " ",
                _ => "",
            };
            Some(Flow::Value(Value::str(&pad(&s, sign, &body, true))))
        }
        _ => None,
    }
}

/// Python `int(v)` for numbers and decimal strings.
pub fn to_int(v: &Value) -> Flow {
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    match v {
        Value::BigInt(_) => Flow::Value(v.clone()),
        Value::Decimal(d) if d.special.is_some() => not_an_int(d),
        Value::Decimal(d) => match d.to_i64(Rounding::Down) {
            Some(i) => Flow::Value(Value::Int(i)),
            None => unknown("integer overflow beyond i64 (CPython has arbitrary precision)"),
        },
        Value::Int(_) | Value::Bool(_) => Flow::Value(Value::Int(as_int(v).unwrap_or(0))),
        Value::Float(f) if f.is_nan() => raise("ValueError", "cannot convert float NaN to integer"),
        Value::Float(f) if f.is_infinite() => {
            raise("OverflowError", "cannot convert float infinity to integer")
        }
        Value::Float(f) if f.abs() < 9.2e18 => Flow::Value(Value::Int(f.trunc() as i64)),
        Value::Float(f) => match BigInt::from_f64(f.trunc()) {
            Some(b) => Flow::Value(int_value(b)),
            None => unknown("int() of this float is outside the subset"),
        },
        Value::Str(s) => {
            let t = s.trim_matches(is_py_space);
            if !t.is_ascii() {
                // Python also reads non-ASCII decimal digits; any other
                // non-ASCII character makes the text invalid.
                if t.chars().any(|c| !c.is_ascii() && !c.is_numeric()) {
                    return raise(
                        "ValueError",
                        &format!("invalid literal for int() with base 10: {}", str_repr(s)),
                    );
                }
                return unknown("int() of non-ASCII digits is outside the subset");
            }
            let (sign, digits) = match t.as_bytes().first() {
                Some(b'-') => (-1, &t[1..]),
                Some(b'+') => (1, &t[1..]),
                _ => (1, t),
            };
            let valid = !digits.is_empty()
                && !digits.starts_with('_')
                && !digits.ends_with('_')
                && !digits.contains("__")
                && digits.chars().all(|c| c.is_ascii_digit() || c == '_');
            if !valid {
                return raise(
                    "ValueError",
                    &format!("invalid literal for int() with base 10: {}", str_repr(s)),
                );
            }
            let digits = digits.replace('_', "");
            if digits.len() as u64 > MAX_INT_DIGITS.min(4300) {
                // CPython limits str -> int conversion to 4300 digits by default.
                return raise(
                    "ValueError",
                    "Exceeds the limit (4300 digits) for integer string conversion",
                );
            }
            match digits.parse::<BigInt>() {
                Ok(n) => Flow::Value(int_value(if sign < 0 { -n } else { n })),
                Err(_) => unknown("int() of this string is outside the subset"),
            }
        }
        other => raise(
            "TypeError",
            &format!(
                "int() argument must be a string, a bytes-like object or a real number, not '{}'",
                other.type_name()
            ),
        ),
    }
}

/// Python `float(v)` for numbers and decimal strings.
pub fn to_float(v: &Value) -> Flow {
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    match v {
        Value::Decimal(d) if d.special == Some(Special::Signaling) => {
            raise("ValueError", "cannot convert signaling NaN to float")
        }
        Value::Decimal(d) => Flow::Value(Value::Float(d.to_f64())),
        Value::Float(f) => Flow::Value(Value::Float(*f)),
        Value::BigInt(b) => match b.to_f64() {
            Some(f) if f.is_finite() => Flow::Value(Value::Float(f)),
            _ => raise("OverflowError", "int too large to convert to float"),
        },
        Value::Int(_) | Value::Bool(_) => match as_float(v) {
            Ok(f) => Flow::Value(Value::Float(f)),
            Err(e) => e,
        },
        Value::Str(s) => {
            let t = s.trim_matches(is_py_space);
            if !t.is_ascii() {
                if t.chars().any(|c| !c.is_ascii() && !c.is_numeric()) {
                    return raise(
                        "ValueError",
                        &format!("could not convert string to float: {}", str_repr(s)),
                    );
                }
                return unknown("float() of non-ASCII digits is outside the subset");
            }
            let lower = t.to_ascii_lowercase();
            let (neg, body) = match lower.as_bytes().first() {
                Some(b'-') => (true, &lower[1..]),
                Some(b'+') => (false, &lower[1..]),
                _ => (false, lower.as_str()),
            };
            let special = match body {
                "inf" | "infinity" => Some(f64::INFINITY),
                "nan" => Some(f64::NAN),
                _ => None,
            };
            if let Some(x) = special {
                return Flow::Value(Value::Float(if neg { -x } else { x }));
            }
            // Underscores are allowed only between two digits.
            let bytes = body.as_bytes();
            let underscores_ok = bytes.iter().enumerate().all(|(i, b)| {
                *b != b'_'
                    || (i > 0
                        && i + 1 < bytes.len()
                        && bytes[i - 1].is_ascii_digit()
                        && bytes[i + 1].is_ascii_digit())
            });
            if !underscores_ok {
                return raise(
                    "ValueError",
                    &format!("could not convert string to float: {}", str_repr(s)),
                );
            }
            let body_owned = body.replace('_', "");
            let body = body_owned.as_str();
            let mut seen_digit = false;
            let mut seen_dot = false;
            let mut seen_exp = false;
            let mut exp_digits = true;
            for (i, c) in body.char_indices() {
                match c {
                    '0'..='9' => {
                        if seen_exp {
                            exp_digits = true;
                        } else {
                            seen_digit = true;
                        }
                    }
                    '.' if !seen_dot && !seen_exp => seen_dot = true,
                    'e' if seen_digit && !seen_exp => {
                        seen_exp = true;
                        exp_digits = false;
                    }
                    '+' | '-' if seen_exp && body[..i].ends_with('e') => {}
                    _ => {
                        seen_digit = false;
                        break;
                    }
                }
            }
            match (seen_digit && exp_digits, t.replace('_', "").parse::<f64>()) {
                (true, Ok(x)) => Flow::Value(Value::Float(x)),
                _ => raise(
                    "ValueError",
                    &format!("could not convert string to float: {}", str_repr(s)),
                ),
            }
        }
        other => raise(
            "TypeError",
            &format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        ),
    }
}

/// Python `round(v)` and `round(v, ndigits)` for ints and floats.
pub fn round_value(v: &Value, ndigits: Option<&Value>) -> Flow {
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    let nd = match ndigits {
        None | Some(Value::None) => None,
        Some(n) => match as_int(n) {
            Some(n) => Some(n),
            None => {
                return raise(
                    "TypeError",
                    &format!(
                        "'{}' object cannot be interpreted as an integer",
                        n.type_name()
                    ),
                );
            }
        },
    };
    match (v, nd) {
        (Value::BigInt(_), None) => Flow::Value(v.clone()),
        (Value::BigInt(_), Some(n)) if n >= 0 => Flow::Value(v.clone()),
        (Value::Decimal(d), None) if d.special.is_some() => not_an_int(d),
        (Value::Decimal(d), None) => match d.to_i64(Rounding::HalfEven) {
            Some(i) => Flow::Value(Value::Int(i)),
            None => unknown("integer overflow beyond i64 (CPython has arbitrary precision)"),
        },
        (Value::Decimal(d), Some(n)) => dec_flow(d.quantize(-n, Rounding::HalfEven)),
        (Value::Int(_) | Value::Bool(_), None) => Flow::Value(Value::Int(as_int(v).unwrap_or(0))),
        (Value::Int(_) | Value::Bool(_), Some(n)) if n >= 0 => {
            Flow::Value(Value::Int(as_int(v).unwrap_or(0)))
        }
        // round(1234, -2) == 1200: half to even on multiples of 10**-n.
        (Value::Int(_) | Value::Bool(_) | Value::BigInt(_), Some(n)) if n >= -400 => {
            let x: BigInt = match v {
                Value::BigInt(b) => (**b).clone(),
                other => BigInt::from(as_int(other).unwrap_or(0)),
            };
            let m = num_traits::pow(BigInt::from(10), (-n) as usize);
            let (q, r) = x.div_mod_floor(&m);
            let twice = &r * 2;
            let q = if twice > m || (twice == m && q.is_odd()) {
                q + 1
            } else {
                q
            };
            Flow::Value(int_value(q * m))
        }
        (Value::Float(f), None) => {
            if f.is_nan() {
                raise("ValueError", "cannot convert float NaN to integer")
            } else if f.is_infinite() {
                raise("OverflowError", "cannot convert float infinity to integer")
            } else if f.abs() < 9.2e18 {
                Flow::Value(Value::Int(f.round_ties_even() as i64))
            } else {
                unknown("integer overflow beyond i64 (CPython has arbitrary precision)")
            }
        }
        (Value::Float(f), Some(n)) if (0..=15).contains(&n) => {
            if !f.is_finite() {
                return Flow::Value(Value::Float(*f));
            }
            // CPython rounds the exact value to n decimals, half to even,
            // which is what Rust's fixed-precision formatting does.
            let s = format!("{f:.prec$}", prec = n as usize);
            match s.parse::<f64>() {
                Ok(x) => Flow::Value(Value::Float(x)),
                Err(_) => unknown("round() result could not be parsed"),
            }
        }
        // round(1234.5, -2) == 1200.0: half to even on multiples of 10**-n.
        (Value::Float(f), Some(n)) if (-30..0).contains(&n) && f.abs() < 1e36 => {
            let m = 10i128.pow((-n) as u32);
            let a = f.abs();
            let i = a.trunc() as i128;
            let frac = a - a.trunc();
            let r = i % m;
            let base = i - r;
            let up = 2 * r > m || (2 * r == m && (frac > 0.0 || (base / m) % 2 == 1));
            let x = (base + if up { m } else { 0 }) as f64;
            Flow::Value(Value::Float(if f.is_sign_negative() { -x } else { x }))
        }
        (Value::Int(_) | Value::Bool(_) | Value::Float(_), Some(_)) => {
            unknown("round() with these ndigits is outside the simulation subset")
        }
        (other, _) => raise(
            "TypeError",
            &format!("type {} doesn't define __round__ method", other.type_name()),
        ),
    }
}

fn is_container(v: &Value) -> bool {
    matches!(
        v,
        Value::List(_) | Value::Tuple(_) | Value::Dict(_) | Value::Range(..) | Value::View(..)
    )
}

pub fn too_long() -> Flow {
    unknown(format!(
        "containers with more than {MAX_ITEMS} items are outside the subset"
    ))
}

fn container_binop(op: BinOp, a: &Value, b: &Value) -> Option<Flow> {
    if (!is_container(a) && !is_container(b))
        || (matches!(op, BinOp::Mod) && matches!(a, Value::Str(_) | Value::Bytes(_)))
    {
        return None;
    }
    let repeat = |items: Vec<Value>, n: i64, tuple: bool| -> Flow {
        // Nothing times anything is nothing: no loop over a huge count.
        let n = if items.is_empty() {
            0
        } else {
            n.max(0) as usize
        };
        match items.len().checked_mul(n) {
            Some(len) if len <= MAX_ITEMS => {
                let mut out = Vec::with_capacity(len);
                for _ in 0..n {
                    out.extend(items.iter().cloned());
                }
                Flow::Value(if tuple {
                    Value::tuple(out)
                } else {
                    Value::list(out)
                })
            }
            _ => too_long(),
        }
    };
    Some(match (op, a, b) {
        (BinOp::Add, Value::List(x), Value::List(y)) => {
            let mut out = x.borrow().clone();
            out.extend(y.borrow().iter().cloned());
            if out.len() > MAX_ITEMS {
                return Some(too_long());
            }
            Flow::Value(Value::list(out))
        }
        (BinOp::Add, Value::Tuple(x), Value::Tuple(y)) => {
            let mut out = x.to_vec();
            out.extend(y.iter().cloned());
            if out.len() > MAX_ITEMS {
                return Some(too_long());
            }
            Flow::Value(Value::tuple(out))
        }
        (BinOp::Add, Value::List(_) | Value::Tuple(_), other) => raise(
            "TypeError",
            &format!(
                "can only concatenate {} (not \"{}\") to {}",
                a.type_name(),
                other.type_name(),
                a.type_name()
            ),
        ),
        (BinOp::Mul, Value::List(_) | Value::Tuple(_), n)
        | (BinOp::Mul, n, Value::List(_) | Value::Tuple(_))
            if as_int(n).is_some() =>
        {
            let seq = if is_container(a) { a } else { b };
            repeat(
                seq.seq_items().unwrap_or_default(),
                as_int(n).unwrap_or(0),
                matches!(seq, Value::Tuple(_)),
            )
        }
        _ => unsupported(op, a, b),
    })
}

/// `a // b` as Python rounds it: toward negative infinity.
fn floor_div(a: i128, b: i128) -> i128 {
    let q = a / b;
    if a % b != 0 && (a < 0) != (b < 0) {
        q - 1
    } else {
        q
    }
}

fn compare_containers(op: CmpOp, a: &Value, b: &Value, depth: usize) -> Flow {
    let ordering = matches!(op, CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE);
    let result =
        |eq: bool| Flow::Value(Value::Bool(if matches!(op, CmpOp::Eq) { eq } else { !eq }));
    if depth > MAX_DEPTH {
        return unknown("containers nested too deeply (or cyclic) to compare");
    }
    if !visit(1) {
        return unknown(Stop::Items.reason());
    }
    // One count per 8 items compared: the scalars of long containers are
    // work too, and shared containers are compared once per place.
    let tick = |i: usize| i % 8 != 7 || visit(1);
    let seq_cmp = |x: &[Value], y: &[Value]| -> Flow {
        // Python: find the first pair that is not equal, then compare it.
        for (i, (p, q)) in x.iter().zip(y).enumerate() {
            if !tick(i) {
                return unknown(Stop::Items.reason());
            }
            match equals_at(p, q, depth + 1) {
                Ok(true) => continue,
                Ok(false) => {
                    return if ordering {
                        compare(op, p, q)
                    } else {
                        result(false)
                    };
                }
                Err(e) => return e,
            }
        }
        if ordering {
            Flow::Value(Value::Bool(ordered(op, x.len(), y.len())))
        } else {
            result(x.len() == y.len())
        }
    };
    match (a, b) {
        // A deque equals only a deque, and orders only against one.
        (Value::List(x), Value::List(y))
            if matches!(x.kind, ListKind::Deque(_)) != matches!(y.kind, ListKind::Deque(_)) =>
        {
            if ordering {
                raise(
                    "TypeError",
                    &format!(
                        "'{}' not supported between instances of '{}' and '{}'",
                        match op {
                            CmpOp::Lt => "<",
                            CmpOp::LtE => "<=",
                            CmpOp::Gt => ">",
                            _ => ">=",
                        },
                        a.type_name(),
                        b.type_name()
                    ),
                )
            } else {
                result(false)
            }
        }
        (Value::List(x), Value::List(y)) => {
            let (x, y) = (x.borrow().clone(), y.borrow().clone());
            seq_cmp(&x, &y)
        }
        // Two OrderedDicts compare in order.
        (Value::Dict(x), Value::Dict(y))
            if !ordering && x.kind == DictKind::Ordered && y.kind == DictKind::Ordered =>
        {
            let (x, y) = (x.borrow().clone(), y.borrow().clone());
            if x.len() != y.len() {
                return result(false);
            }
            for (i, ((kx, vx), (ky, vy))) in x.iter().zip(&y).enumerate() {
                if !tick(i) {
                    return unknown(Stop::Items.reason());
                }
                for (p, q) in [(kx, ky), (vx, vy)] {
                    match equals_at(p, q, depth + 1) {
                        Ok(true) => {}
                        Ok(false) => return result(false),
                        Err(e) => return e,
                    }
                }
            }
            result(true)
        }
        // Two Counters: a missing element counts as zero.
        (Value::Dict(x), Value::Dict(y))
            if !ordering && x.kind == DictKind::Counter && y.kind == DictKind::Counter =>
        {
            let (x, y) = (x.borrow().clone(), y.borrow().clone());
            for (p, q) in [(&x, &y), (&y, &x)] {
                for (k, v) in p {
                    let other = match dict_find(q, k) {
                        Ok(Some(i)) => q[i].1.clone(),
                        Ok(None) => Value::Int(0),
                        Err(e) => return e,
                    };
                    match equals_at(v, &other, depth + 1) {
                        Ok(true) => {}
                        Ok(false) => return result(false),
                        Err(e) => return e,
                    }
                }
            }
            result(true)
        }
        (Value::Tuple(x), Value::Tuple(y)) => seq_cmp(x, y),
        (Value::Dict(x), Value::Dict(y)) if !ordering => {
            let (x, y) = (x.borrow().clone(), y.borrow().clone());
            if x.len() != y.len() {
                return result(false);
            }
            for (n, (k, v)) in x.iter().enumerate() {
                if !tick(n) {
                    return unknown(Stop::Items.reason());
                }
                // Equal dicts mostly hold their keys in the same order:
                // look there first, then search (and count the search).
                let plain = matches!(k, Value::Int(_) | Value::Str(_) | Value::None);
                let found = match y.get(n) {
                    Some((ky, _)) if plain && ky == k => Ok(Some(n)),
                    _ => dict_find(&y, k),
                };
                if !matches!(found, Ok(Some(i)) if i == n) && !visit(y.len() / 16) {
                    return unknown(Stop::Items.reason());
                }
                match found {
                    Ok(Some(i)) => match equals_at(v, &y[i].1, depth + 1) {
                        Ok(true) => {}
                        Ok(false) => return result(false),
                        Err(e) => return e,
                    },
                    Ok(None) => return result(false),
                    Err(e) => return e,
                }
            }
            result(true)
        }
        (Value::Range(..), Value::Range(..)) if !ordering => {
            let (x, y) = (range_items(a), range_items(b));
            match (x, y) {
                (Ok(x), Ok(y)) => result(x == y),
                (Err(e), _) | (_, Err(e)) => e,
            }
        }
        (Value::View(..), Value::View(..)) => {
            unknown("comparing the values() of dicts is outside the subset")
        }
        _ if ordering => raise(
            "TypeError",
            &format!(
                "'<' not supported between instances of '{}' and '{}'",
                a.type_name(),
                b.type_name()
            ),
        ),
        _ => result(false),
    }
}

fn equals_at(a: &Value, b: &Value, depth: usize) -> Result<bool, Flow> {
    // Items of containers compare with `PyObject_RichCompareBool`, which
    // takes the same object as equal (also a list that holds itself).
    let same_object = match (a, b) {
        (Value::List(x), Value::List(y)) => Rc::ptr_eq(x, y),
        (Value::Dict(x), Value::Dict(y)) => Rc::ptr_eq(x, y),
        (Value::Set(x, _), Value::Set(y, _)) => Rc::ptr_eq(x, y),
        (Value::Object(x), Value::Object(y)) => Rc::ptr_eq(x, y),
        (Value::Func(x), Value::Func(y)) => Rc::ptr_eq(x, y),
        _ => false,
    };
    if same_object {
        return Ok(true);
    }
    let (ua, ub) = match (a.underlying(), b.underlying()) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(e), _) | (_, Err(e)) => return Err(e),
    };
    let flow = if matches!(ua, Value::Object(_)) || matches!(ub, Value::Object(_)) {
        compare_objects(CmpOp::Eq, ua, ub, depth)
    } else if is_container(ua) || is_container(ub) {
        compare_containers(CmpOp::Eq, ua, ub, depth)
    } else {
        compare(CmpOp::Eq, a, b)
    };
    match flow {
        Flow::Value(v) => Ok(v.truthy()),
        other => Err(other),
    }
}

/// Whether `v` can be a dict key.
pub fn check_hashable(v: &Value) -> Result<(), Flow> {
    hashable_at(v, 0)
}

fn hashable_at(v: &Value, depth: usize) -> Result<(), Flow> {
    let check_hashable = |x: &Value| hashable_at(x, depth + 1);
    if matches!(v, Value::Tuple(_) | Value::Set(..) | Value::Object(_)) {
        if depth > MAX_DEPTH {
            return Err(unknown(TOO_DEEP));
        }
        if !visit(1) {
            return Err(unknown(Stop::Items.reason()));
        }
    }
    match v {
        Value::List(_) | Value::Dict(_) | Value::View(..) | Value::Set(_, false) => Err(raise(
            "TypeError",
            &format!("unhashable type: '{}'", v.type_name()),
        )),
        Value::Tuple(items) => items.iter().try_for_each(check_hashable),
        Value::Set(items, true) => items.borrow().iter().try_for_each(check_hashable),
        v if matches!(v, Value::Object(o) if o.custom)
            || matches!(v, Value::Enum(m) if m.custom) =>
        {
            Err(unknown(
                "hashing an object with custom __eq__/__hash__ is outside the subset",
            ))
        }
        Value::Func(_)
        | Value::Class(_)
        | Value::Module(_)
        | Value::Pattern(_)
        | Value::Bytes(_)
        | Value::Match(_) => Ok(()),
        Value::Object(o) if o.kind == ObjectKind::NamedTuple => o
            .field_values()
            .unwrap_or_default()
            .iter()
            .try_for_each(check_hashable),
        // Hashed by the fields it compares.
        Value::Object(o) if o.kind == ObjectKind::Dataclass && (o.hashed || o.eq && o.frozen) => {
            (o.field_values().unwrap_or_default().iter()).try_for_each(check_hashable)
        }
        // A dataclass with eq=True and frozen=False sets __hash__ to None.
        Value::Object(o) if o.kind == ObjectKind::Dataclass && o.eq => Err(raise(
            "TypeError",
            &format!("unhashable type: '{}'", o.class_name()),
        )),
        _ => Ok(()),
    }
}

/// Index of `key` in dict items (Python `==` on hashable keys).
pub fn dict_find(items: &[(Value, Value)], key: &Value) -> Result<Option<usize>, Flow> {
    check_hashable(key)?;
    if !lookup(items.len()) {
        return Ok(None);
    }
    for (i, (k, _)) in items.iter().enumerate() {
        if let Flow::Value(Value::Bool(true)) = identical(k, key) {
            return Ok(Some(i));
        }
        if equals(k, key)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// Index of `x` among set items (Python `==` on hashable items).
pub fn set_find(items: &[Value], x: &Value) -> Result<Option<usize>, Flow> {
    check_hashable(x)?;
    if !lookup(items.len()) {
        return Ok(None);
    }
    for (i, item) in items.iter().enumerate() {
        if let Flow::Value(Value::Bool(true)) = identical(item, x) {
            return Ok(Some(i));
        }
        if equals(item, x)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// Whether nothing can change `v` in place: a number, a text, a date, a
/// compiled pattern, a tuple of such.
pub fn unchanging(v: &Value) -> bool {
    match v {
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::BigInt(_)
        | Value::Float(_)
        | Value::Str(_)
        | Value::Bytes(_)
        | Value::Decimal(_)
        | Value::Date(_)
        | Value::DateTime(_)
        | Value::TimeDelta(_)
        | Value::Range(..)
        | Value::Pattern(_) => true,
        Value::Tuple(items) => items.iter().all(unchanging),
        Value::Set(items, true) => items.borrow().iter().all(unchanging),
        _ => false,
    }
}

/// Whether `v` is a value from outside the analyzed code, or a container
/// with such an item.
pub fn holds_outside(v: &Value) -> bool {
    holds(
        v,
        &|v| matches!(v, Value::Object(o) if is_external(&o.class)),
    )
}

/// Whether comparing `v` asks about a value from outside the analyzed code
/// or calls a method of it: `v` or an item in it is such a value.
pub fn needs_code(v: &Value) -> bool {
    holds(v, &|v| match v {
        Value::Object(o) => is_external(&o.class) || o.custom,
        Value::Enum(m) => m.custom,
        _ => false,
    })
}

/// What the generated `==` of an object compares: the fields of a dataclass
/// or a named tuple. `None` for other values, and when a field has no value
/// or an unknown one.
pub fn compared_fields(v: &Value) -> Option<Vec<Value>> {
    match v {
        Value::Object(o) if o.custom || is_placeholder(&o.class) => None,
        Value::Object(o) if compares_fields(o) => o.field_values(),
        _ => None,
    }
}

/// Whether the generated `==` of `o` compares its fields.
pub fn compares_fields(o: &Object) -> bool {
    o.kind == ObjectKind::NamedTuple || o.kind == ObjectKind::Dataclass && (o.eq || o.order)
}

pub fn holds(v: &Value, wanted: &dyn Fn(&Value) -> bool) -> bool {
    let container = |x: &Value| {
        matches!(
            x,
            Value::Object(_)
                | Value::Enum(_)
                | Value::List(_)
                | Value::Tuple(_)
                | Value::Dict(_)
                | Value::Set(..)
        )
    };
    if !container(v) {
        return false;
    }
    // Each container is searched once, however often it is held
    // (`[[0] * 9999] * 9999`).
    let mut seen: HashSet<usize> = HashSet::default();
    let mut stack: Vec<Value> = vec![v.clone()];
    while let Some(v) = stack.pop() {
        let key = match &v {
            Value::Object(_) | Value::Enum(_) if wanted(&v) => return true,
            Value::Object(o) => address(o),
            Value::Set(items, _) => address(items),
            Value::List(l) => address(l),
            Value::Tuple(items) => address(items),
            Value::Dict(d) => address(d),
            _ => continue,
        };
        if !seen.insert(key) {
            continue;
        }
        let items: Vec<Value> = match &v {
            Value::List(l) => l
                .borrow()
                .iter()
                .filter(|x| container(x))
                .cloned()
                .collect(),
            Value::Tuple(items) => items.iter().filter(|x| container(x)).cloned().collect(),
            Value::Set(items, _) => items
                .borrow()
                .iter()
                .filter(|x| container(x))
                .cloned()
                .collect(),
            Value::Object(_) => {
                let mut fields = compared_fields(&v).unwrap_or_default();
                fields.retain(&container);
                fields
            }
            Value::Dict(d) => d
                .borrow()
                .iter()
                .flat_map(|(k, x)| [k, x])
                .filter(|x| container(x))
                .cloned()
                .collect(),
            _ => continue,
        };
        if !visit(1 + items.len()) {
            return false;
        }
        stack.extend(items);
    }
    false
}

/// The set of `items`, which are known to differ.
pub fn set_of(items: Vec<Value>, frozen: bool) -> Flow {
    if items.len() > MAX_ITEMS {
        return too_long();
    }
    Flow::Value(Value::Set(Rc::new(Tracked::new(items)), frozen))
}

/// A set of `items` (duplicates dropped, first occurrence kept).
pub fn make_set(items: Vec<Value>, frozen: bool) -> Flow {
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        match set_find(&out, &item) {
            Ok(Some(_)) => {}
            Ok(None) if out.len() >= MAX_ITEMS => return too_long(),
            Ok(None) => out.push(item),
            Err(e) => return e,
        }
    }
    Flow::Value(Value::Set(Rc::new(Tracked::new(out)), frozen))
}

/// Set algebra: `|`, `&`, `-`, `^` (the result has the left operand's kind).
pub fn set_op(op: &str, a: &[Value], b: &[Value], frozen: bool) -> Flow {
    set_op_by(op, a, b, frozen, &mut set_find)
}

/// Finds a value among the items of a set.
type SetFind<'f> = &'f mut dyn FnMut(&[Value], &Value) -> Result<Option<usize>, Flow>;

pub fn set_op_by(op: &str, a: &[Value], b: &[Value], frozen: bool, find: SetFind) -> Flow {
    let mut out = Vec::new();
    let mut has = |items: &[Value], x: &Value| find(items, x).map(|i| i.is_some());
    let push = |out: &mut Vec<Value>, x: &Value| out.push(x.clone());
    match op {
        "|" => {
            out = a.to_vec();
            for x in b {
                match has(&out, x) {
                    Ok(false) => push(&mut out, x),
                    Ok(true) => {}
                    Err(e) => return e,
                }
            }
        }
        "&" | "-" => {
            for x in a {
                match has(b, x) {
                    Ok(found) if found == (op == "&") => push(&mut out, x),
                    Ok(_) => {}
                    Err(e) => return e,
                }
            }
        }
        _ => {
            for (xs, ys) in [(a, b), (b, a)] {
                for x in xs {
                    match has(ys, x) {
                        Ok(false) => push(&mut out, x),
                        Ok(true) => {}
                        Err(e) => return e,
                    }
                }
            }
        }
    }
    if out.len() > MAX_ITEMS {
        return too_long();
    }
    Flow::Value(Value::Set(Rc::new(Tracked::new(out)), frozen))
}

/// Whether every item of `a` is in `b`.
pub fn set_subset(a: &[Value], b: &[Value]) -> Result<bool, Flow> {
    for x in a {
        if set_find(b, x)?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `d[key] = value`.
pub fn dict_set(d: &Rc<DictObj>, key: Value, value: Value) -> Flow {
    let found = match dict_find(&d.borrow(), &key) {
        Ok(f) => f,
        Err(e) => return e,
    };
    let mut items = d.borrow_mut();
    match found {
        Some(i) => items[i].1 = value,
        None if items.len() >= MAX_ITEMS => return too_long(),
        None => items.push((key, value)),
    }
    Flow::Value(Value::None)
}

/// Items of a range. The bounds are any i64, so the count (up to 2**64)
/// and the arithmetic on the way are done in i128.
fn range_len(v: &Value) -> i128 {
    let Value::Range(a, b, s) = v else { return 0 };
    let (a, b, s) = (*a as i128, *b as i128, *s as i128);
    if s > 0 && b > a {
        (b - a - 1) / s + 1
    } else if s < 0 && a > b {
        (a - b - 1) / (-s) + 1
    } else {
        0
    }
}

/// Item `i` of a range (`0 <= i < len`), which is always an i64.
fn range_item(v: &Value, i: i128) -> i64 {
    let Value::Range(a, _, s) = v else { return 0 };
    (*a as i128 + i * *s as i128) as i64
}

fn range_items(v: &Value) -> Result<Vec<i64>, Flow> {
    let n = range_len(v);
    if n > (MAX_ITEMS * 10) as i128 {
        return Err(too_long());
    }
    Ok((0..n).map(|i| range_item(v, i)).collect())
}

/// `range(...)` from 1 to 3 int arguments.
pub fn make_range(args: &[Value]) -> Flow {
    let mut ints = Vec::new();
    for a in args {
        match as_int(a) {
            Some(i) => ints.push(i),
            None => {
                return raise(
                    "TypeError",
                    &format!(
                        "'{}' object cannot be interpreted as an integer",
                        a.type_name()
                    ),
                );
            }
        }
    }
    let (a, b, s) = match ints.as_slice() {
        [b] => (0, *b, 1),
        [a, b] => (*a, *b, 1),
        [a, b, s] => (*a, *b, *s),
        _ => return raise("TypeError", "range expected at most 3 arguments"),
    };
    if s == 0 {
        return raise("ValueError", "range() arg 3 must not be zero");
    }
    Flow::Value(Value::Range(a, b, s))
}

/// How often a case runs when it iterates over a set of values whose
/// hashes Python draws anew for each process.
pub const SET_ORDERS: u8 = 3;

/// The order of a set in this run, and whether the run used it.
#[derive(Clone, Copy)]
struct SetOrder {
    /// `0..SET_ORDERS`; `None` while no order may be taken.
    order: Option<u8>,
    paused: bool,
    used: bool,
}

thread_local! {
    static SET_ORDER: std::cell::Cell<SetOrder> = const {
        std::cell::Cell::new(SetOrder { order: None, paused: false, used: false })
    };
}

/// The runs from here on iterate over sets in this order.
pub fn begin_set_order(order: Option<u8>) {
    SET_ORDER.with(|s| {
        s.set(SetOrder {
            order,
            paused: false,
            used: false,
        })
    });
}

/// Whether a run depended on the order since [`begin_set_order`].
pub fn set_order_used() -> bool {
    SET_ORDER.with(|s| s.get().used)
}

/// What a module computes at import is kept for the whole run and named by
/// its code: no order is taken for it. Gives whether that was so before.
pub fn pause_set_order(paused: bool) -> bool {
    SET_ORDER.with(|s| s.replace(SetOrder { paused, ..s.get() }).paused)
}

/// The items of a set in the order `for x in s` visits them.
///
/// Small numbers stand at their own places of the table: ascending. The
/// hashes of texts, dates, enum members and objects change from process to
/// process, and so does the order: the run takes one ([`begin_set_order`]).
pub fn set_items(items: &[Value]) -> Result<Vec<Value>, Flow> {
    if items.len() <= 1 {
        return Ok(items.to_vec());
    }
    // The smallest table that holds so many items.
    let mut table = 8;
    while items.len() * 5 >= (table - 1) * 3 {
        table *= 2;
    }
    let small = |v: &Value| match v {
        Value::Int(i) => usize::try_from(*i).ok().filter(|i| *i < table),
        Value::Bool(b) => Some(usize::from(*b)),
        _ => None,
    };
    if let Some(places) = items.iter().map(small).collect::<Option<Vec<_>>>() {
        let mut placed: Vec<_> = places.into_iter().zip(items.iter().cloned()).collect();
        placed.sort_by_key(|(at, _)| *at);
        return Ok(placed.into_iter().map(|(_, v)| v).collect());
    }
    let now = SET_ORDER.with(std::cell::Cell::get);
    let Some(order) = now.order.filter(|_| !now.paused) else {
        return Err(set_order_unknown());
    };
    if !items.iter().any(drawn_hash) {
        return Err(set_order_unknown());
    }
    SET_ORDER.with(|s| s.set(SetOrder { used: true, ..now }));
    let mut sorted = items.to_vec();
    sorted.sort_by_cached_key(Value::to_string);
    match order {
        0 => {}
        1 => sorted.reverse(),
        _ => sorted.rotate_left(1),
    }
    Ok(sorted)
}

fn set_order_unknown() -> Flow {
    unknown("the iteration order of a set follows hashes, which is not modeled")
}

/// Whether the hash of `v` changes from process to process.
fn drawn_hash(v: &Value) -> bool {
    match v {
        Value::Int(_)
        | Value::Bool(_)
        | Value::Float(_)
        | Value::BigInt(_)
        | Value::Decimal(_)
        | Value::None
        | Value::Range(..) => false,
        Value::Tuple(t) => t.iter().any(drawn_hash),
        _ => true,
    }
}

/// The items `for x in v` visits (a snapshot).
pub fn iterate(v: &Value) -> Result<Vec<Value>, Flow> {
    let v = v.underlying()?;
    if let Some(items) = named_tuple_items(v) {
        return Ok(items);
    }
    match v {
        Value::List(l) => Ok(l.borrow().clone()),
        Value::Tuple(items) => Ok(items.to_vec()),
        Value::View(k, d) => Ok(view_items(*k, d)),
        Value::Dict(d) => Ok(d.borrow().iter().map(|(k, _)| k.clone()).collect()),
        Value::Str(s) => {
            if s.chars().count() > MAX_ITEMS {
                return Err(too_long());
            }
            Ok(s.chars().map(|c| Value::str(&c.to_string())).collect())
        }
        Value::Bytes(b) => Ok(b.iter().map(|c| Value::Int(*c as i64)).collect()),
        Value::Range(..) => {
            let items = range_items(v)?;
            if items.len() > MAX_ITEMS {
                return Err(too_long());
            }
            Ok(items.into_iter().map(Value::Int).collect())
        }
        Value::Set(items, _) => set_items(&items.borrow()),
        // The remaining items; the generator is then exhausted.
        Value::Gen(g) => {
            let mut g = g.borrow_mut();
            let items = g.take_rest();
            match g.end.clone() {
                GenEnd::Done => Ok(items),
                GenEnd::Raise(exc, msg) => Err(raise(&exc, &msg)),
                GenEnd::Unknown(r) => Err(unknown(r)),
            }
        }
        other => Err(raise(
            "TypeError",
            &format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

/// Items of an iterable for a consumer whose result does not depend on
/// their order (`sorted`, `min`, `set(...)`, `x in ...`): sets included.
pub fn iterate_unordered(v: &Value) -> Result<Vec<Value>, Flow> {
    match v {
        Value::Set(items, _) => Ok(items.borrow().clone()),
        _ => iterate(v),
    }
}

/// `len(v)`.
pub fn length(v: &Value) -> Flow {
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    if let Some(items) = named_tuple_items(v) {
        return Flow::Value(Value::Int(items.len() as i64));
    }
    let n = match v {
        Value::Str(s) => s.chars().count() as i64,
        Value::Bytes(b) => b.len() as i64,
        Value::List(l) => l.borrow().len() as i64,
        Value::Tuple(items) => items.len() as i64,
        Value::Dict(d) => d.borrow().len() as i64,
        Value::Set(items, _) => items.borrow().len() as i64,
        Value::Range(..) => match i64::try_from(range_len(v)) {
            Ok(n) => n,
            Err(_) => {
                return raise(
                    "OverflowError",
                    "Python int too large to convert to C ssize_t",
                );
            }
        },
        Value::View(_, d) => d.borrow().len() as i64,
        other => {
            return raise(
                "TypeError",
                &format!("object of type '{}' has no len()", other.type_name()),
            );
        }
    };
    Flow::Value(Value::Int(n))
}

/// `x in container` for lists, tuples, dicts, ranges, views and strs.
pub fn contains(x: &Value, container: &Value) -> Flow {
    if let Some(b) = byte_view(container) {
        return contains(x, &Value::Bytes(b));
    }
    let c = match container.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    if let Value::Str(h) = c {
        return contains_str(x, h);
    }
    if let Value::Bytes(h) = c {
        return super::bytes::contains(x, h);
    }
    if let Value::Set(items, _) = c {
        return match set_find(&items.borrow(), x) {
            Ok(found) => Flow::Value(Value::Bool(found.is_some())),
            Err(e) => e,
        };
    }
    if let Value::Dict(d) = c {
        return match dict_find(&d.borrow(), x) {
            Ok(found) => Flow::Value(Value::Bool(found.is_some())),
            Err(e) => e,
        };
    }
    if let (Value::Range(..), Some(i)) = (c, as_int(x))
        && !matches!(x, Value::Float(_))
    {
        let Value::Range(a, b, s) = c else {
            unreachable!()
        };
        let inside = if *s > 0 {
            i >= *a && i < *b
        } else {
            i <= *a && i > *b
        };
        // The distance from the start does not always fit an i64.
        let on_step = (i as i128 - *a as i128) % *s as i128 == 0;
        return Flow::Value(Value::Bool(inside && on_step));
    }
    // An iterator is read up to the item found.
    if let Value::Gen(g) = c {
        for _ in 0..MAX_ITEMS {
            let item = match g.borrow_mut().pull() {
                Ok(Some(item)) => item,
                Ok(None) => return Flow::Value(Value::Bool(false)),
                Err(e) => return e,
            };
            if let Flow::Value(Value::Bool(true)) = identical(x, &item) {
                return Flow::Value(Value::Bool(true));
            }
            match equals(x, &item) {
                Ok(true) => return Flow::Value(Value::Bool(true)),
                Ok(false) => {}
                Err(e) => return e,
            }
        }
        // `"x" in itertools.count()` has no end.
        return too_long();
    }
    let items = match iterate(c) {
        Ok(items) => items,
        // CPython words `in` on a number or None its own way.
        Err(_)
            if matches!(
                c,
                Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::None
            ) =>
        {
            return raise(
                "TypeError",
                &format!("argument of type '{}' is not iterable", c.type_name()),
            );
        }
        Err(e) => return e,
    };
    for item in &items {
        if let Flow::Value(Value::Bool(true)) = identical(x, item) {
            return Flow::Value(Value::Bool(true));
        }
        match equals(x, item) {
            Ok(true) => return Flow::Value(Value::Bool(true)),
            Ok(false) => {}
            Err(e) => return e,
        }
    }
    Flow::Value(Value::Bool(false))
}

fn norm_index(i: i64, len: usize) -> Option<usize> {
    let len = len as i64;
    let j = if i < 0 { i + len } else { i };
    (0..len).contains(&j).then_some(j as usize)
}

/// `v[key]`.
pub fn index(v: &Value, key: &Value) -> Flow {
    if let Some(b) = byte_view(v) {
        return match on_bytes(true, || index(&Value::Bytes(b), key)) {
            Flow::Raise { exc, msg } => Flow::Raise {
                exc,
                msg: match msg.strip_prefix("byte") {
                    // `bytes` says `index out of range`, `bytearray` its name.
                    Some(rest) => format!("bytearray{}", rest.strip_prefix('s').unwrap_or(rest)),
                    None if msg == "index out of range" => format!("bytearray {msg}"),
                    None => msg,
                },
            },
            other => other,
        };
    }
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    if let Some(items) = named_tuple_items(v) {
        return index(&Value::tuple(items), key);
    }
    if let Value::Slice(s) = key {
        return slice(v, &s[0], &s[1], &s[2]);
    }
    let seq_index = |len: usize, what: &str| -> Result<usize, Flow> {
        // A member of an `IntEnum` is an index.
        let at = match key {
            Value::Enum(_) => key.underlying()?,
            _ => key,
        };
        match as_int(at) {
            Some(i) => norm_index(i, len)
                .ok_or_else(|| raise("IndexError", &format!("{what} index out of range"))),
            None => Err(raise(
                "TypeError",
                &match what {
                    "string" => {
                        format!("string indices must be integers, not '{}'", key.type_name())
                    }
                    _ => format!(
                        "{what} indices must be integers or slices, not {}",
                        key.type_name()
                    ),
                },
            )),
        }
    };
    match v {
        Value::List(l) => {
            let l = l.borrow();
            match seq_index(l.len(), "list") {
                Ok(i) => Flow::Value(l[i].clone()),
                Err(e) => e,
            }
        }
        Value::Tuple(items) => match seq_index(items.len(), "tuple") {
            Ok(i) => Flow::Value(items[i].clone()),
            Err(e) => e,
        },
        Value::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            match seq_index(chars.len(), "string") {
                Ok(i) => Flow::Value(Value::str(&chars[i].to_string())),
                Err(e) => e,
            }
        }
        Value::Bytes(b) => match seq_index(b.len(), "index") {
            Ok(i) => Flow::Value(Value::Int(b[i] as i64)),
            Err(Flow::Raise { exc, .. }) if exc == "IndexError" => {
                raise("IndexError", "index out of range")
            }
            Err(Flow::Raise { exc, .. }) => raise(
                &exc,
                &format!(
                    "byte indices must be integers or slices, not {}",
                    key.type_name()
                ),
            ),
            Err(e) => e,
        },
        Value::Range(..) => {
            // A range can be longer than any list: index it in i128.
            let n = range_len(v);
            match as_int(key) {
                Some(i) => {
                    let j = if i < 0 { i as i128 + n } else { i as i128 };
                    if (0..n).contains(&j) {
                        Flow::Value(Value::Int(range_item(v, j)))
                    } else {
                        raise("IndexError", "range object index out of range")
                    }
                }
                None => match seq_index(0, "range object") {
                    Ok(_) => unreachable!(),
                    Err(e) => e,
                },
            }
        }
        Value::Dict(d) => {
            let d = d.borrow();
            match dict_find(&d, key) {
                Ok(Some(i)) => Flow::Value(d[i].1.clone()),
                Ok(None) => raise("KeyError", &key.to_string()),
                Err(e) => e,
            }
        }
        other => raise(
            "TypeError",
            &format!("'{}' object is not subscriptable", other.type_name()),
        ),
    }
}

/// `v[lo:hi:step]` for lists, tuples and strs (`None` bounds allowed).
pub fn slice(v: &Value, lo: &Value, hi: &Value, step: &Value) -> Flow {
    if let Some(b) = byte_view(v) {
        return on_bytes(true, || slice(&Value::Bytes(b), lo, hi, step));
    }
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    let bound = |b: &Value| -> Result<Option<i64>, Flow> {
        match b {
            Value::None => Ok(None),
            other => slice_int(other)
                .map(Some)
                .ok_or_else(|| refused(other, SLICE_BOUND)),
        }
    };
    let (lo, hi, step) = match (bound(lo), bound(hi), bound(step)) {
        (Ok(a), Ok(b), Ok(c)) => (a, b, c.unwrap_or(1)),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return e,
    };
    if step == 0 {
        return raise("ValueError", "slice step cannot be zero");
    }
    let pick = |len: usize| -> Vec<usize> {
        let len = len as i64;
        let clamp = |x: i64, low: i64, high: i64| x.max(low).min(high);
        let fix = |b: Option<i64>, default: i64, low: i64, high: i64| match b {
            None => default,
            Some(x) if x < 0 => clamp(x + len, low, high),
            Some(x) => clamp(x, low, high),
        };
        let mut out = Vec::new();
        if step > 0 {
            let (a, b) = (fix(lo, 0, 0, len), fix(hi, len, 0, len));
            let mut i = a;
            while i < b {
                out.push(i as usize);
                i = i.saturating_add(step);
            }
        } else {
            let (a, b) = (fix(lo, len - 1, -1, len - 1), fix(hi, -1, -1, len - 1));
            let mut i = a;
            while i > b {
                out.push(i as usize);
                i = i.saturating_add(step);
            }
        }
        out
    };
    match v {
        // range(a, b, s)[i:j:k] is a range: CPython's slice.indices rule.
        Value::Range(start, _, rstep) => {
            let len = range_len(v);
            let fix = |b: Option<i64>, default: i128, low: i128, high: i128| match b {
                None => default,
                Some(x) if x < 0 => (x as i128 + len).max(low).min(high),
                Some(x) => (x as i128).max(low).min(high),
            };
            let (a, b) = if step > 0 {
                (fix(lo, 0, 0, len), fix(hi, len, 0, len))
            } else {
                (fix(lo, len - 1, -1, len - 1), fix(hi, -1, -1, len - 1))
            };
            // The new bounds are ints of any size in Python; here they
            // have to fit an i64.
            let at = |i: i128| {
                (*rstep as i128)
                    .checked_mul(i)
                    .and_then(|o| o.checked_add(*start as i128))
                    .and_then(|x| i64::try_from(x).ok())
            };
            let (Some(x), Some(y), Some(z)) = (at(a), at(b), rstep.checked_mul(step)) else {
                return unknown("range slice beyond i64");
            };
            Flow::Value(Value::Range(x, y, z))
        }
        Value::List(l) => {
            let l = l.borrow();
            Flow::Value(Value::list(
                pick(l.len()).into_iter().map(|i| l[i].clone()).collect(),
            ))
        }
        Value::Tuple(items) => Flow::Value(Value::tuple(
            pick(items.len())
                .into_iter()
                .map(|i| items[i].clone())
                .collect(),
        )),
        Value::Bytes(b) => Flow::Value(Value::Bytes(Rc::from(
            pick(b.len()).into_iter().map(|i| b[i]).collect::<Vec<u8>>(),
        ))),
        Value::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            Flow::Value(Value::str(
                &pick(chars.len())
                    .into_iter()
                    .map(|i| chars[i])
                    .collect::<String>(),
            ))
        }
        other => raise(
            "TypeError",
            &format!("'{}' object is not subscriptable", other.type_name()),
        ),
    }
}

/// `sum(items, start)` with CPython 3.12+ compensated float summation.
pub fn sum(items: &[Value], start: &Value) -> Flow {
    if matches!(start, Value::Str(_)) {
        return raise(
            "TypeError",
            "sum() can't sum strings [use ''.join(seq) instead]",
        );
    }
    let mut result = start.clone();
    let mut i = 0;
    // Integer fast path.
    if let Some(mut acc) = as_int(&result).filter(|_| !matches!(result, Value::Float(_))) {
        while i < items.len() {
            let Some(x) = as_int(&items[i]).filter(|_| !matches!(items[i], Value::Float(_))) else {
                break;
            };
            acc = match acc.checked_add(x) {
                Some(a) => a,
                // Beyond i64: the generic loop below continues with big ints.
                None => break,
            };
            i += 1;
        }
        result = Value::Int(acc);
        if i < items.len() {
            result = match binop(BinOp::Add, &result, &items[i]) {
                Flow::Value(v) => v,
                other => return other,
            };
            i += 1;
        }
    }
    // Float path (Neumaier compensation, as in CPython 3.12+).
    if let Value::Float(mut f) = result {
        let mut c = 0.0f64;
        while i < items.len() {
            let x = match &items[i] {
                Value::Float(x) => *x,
                v @ (Value::Int(_) | Value::Bool(_)) => {
                    // CPython 3.12/3.13 add ints without compensation.
                    match as_float(v) {
                        Ok(x) => f += x,
                        Err(e) => return e,
                    }
                    i += 1;
                    continue;
                }
                _ => break,
            };
            let t = f + x;
            if f.abs() >= x.abs() {
                c += (f - t) + x;
            } else {
                c += (x - t) + f;
            }
            f = t;
            i += 1;
        }
        if c != 0.0 && c.is_finite() {
            f += c;
        }
        result = Value::Float(f);
    }
    for item in &items[i..] {
        result = match binop(BinOp::Add, &result, item) {
            Flow::Value(v) => v,
            other => return other,
        };
    }
    Flow::Value(result)
}

/// `int(s, base)`: Python's rules for strings (sign, whitespace, `_`
/// between digits, `0x`/`0o`/`0b` prefixes matching the base, base 0).
pub fn int_with_base(s: &str, base: i64) -> Flow {
    let bad = || {
        raise(
            "ValueError",
            &format!(
                "invalid literal for int() with base {base}: {}",
                str_repr(s)
            ),
        )
    };
    if base != 0 && !(2..=36).contains(&base) {
        return raise("ValueError", "int() base must be >= 2 and <= 36, or 0");
    }
    let t = s.trim_matches(|c: char| c.is_ascii_whitespace());
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let lower = t.to_ascii_lowercase();
    let prefixed = |p: &str| lower.starts_with(p);
    let (base, digits) = match base {
        0 if prefixed("0x") => (16, &t[2..]),
        0 if prefixed("0o") => (8, &t[2..]),
        0 if prefixed("0b") => (2, &t[2..]),
        0 => {
            // Base 0: a decimal literal may not have leading zeros.
            if t.len() > 1 && t.starts_with('0') && !t.trim_start_matches(['0', '_']).is_empty() {
                return bad();
            }
            (10, t)
        }
        16 if prefixed("0x") => (16, &t[2..]),
        8 if prefixed("0o") => (8, &t[2..]),
        2 if prefixed("0b") => (2, &t[2..]),
        b => (b, t),
    };
    let digits = digits
        .strip_prefix('_')
        .filter(|_| t.len() != digits.len())
        .unwrap_or(digits);
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
    {
        return bad();
    }
    let clean: String = digits.chars().filter(|c| *c != '_').collect();
    if !clean.chars().all(|c| c.is_digit(base as u32)) {
        return bad();
    }
    match BigInt::parse_bytes(clean.as_bytes(), base as u32) {
        Some(n) => Flow::Value(int_value(if neg { -n } else { n })),
        None => bad(),
    }
}

/// `sorted(items)` (stable, Python `<`).
pub fn sorted(mut items: Vec<Value>) -> Flow {
    // Insertion sort keeps it simple and stable; MAX_ITEMS bounds the cost.
    if items.len() > 2_000 {
        return unknown("sorting more than 2000 items is outside the subset");
    }
    for i in 1..items.len() {
        let mut j = i;
        while j > 0 {
            match compare(CmpOp::Lt, &items[j], &items[j - 1]) {
                Flow::Value(Value::Bool(true)) => {
                    items.swap(j, j - 1);
                    j -= 1;
                }
                Flow::Value(_) => break,
                other => return other,
            }
        }
    }
    Flow::Value(Value::list(items))
}

/// `sep.join(items)`.
pub fn join(sep: &str, items: &[Value]) -> Flow {
    let mut parts: Vec<&str> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        match as_str(item) {
            Some(s) => parts.push(s),
            None => {
                return raise(
                    "TypeError",
                    &format!(
                        "sequence item {i}: expected str instance, {} found",
                        item.type_name()
                    ),
                );
            }
        }
    }
    // The length is known before the string is built.
    let len = parts.iter().map(|p| p.len()).fold(
        sep.len().saturating_mul(parts.len().saturating_sub(1)),
        |n, l| n.saturating_add(l),
    );
    if len > MAX_STR_LEN {
        return str_too_long();
    }
    Flow::Value(Value::str(&parts.join(sep)))
}

/// Fields of a NamedTuple instance, which behaves as a tuple.
fn named_tuple_items(v: &Value) -> Option<Vec<Value>> {
    match v {
        Value::Object(o) if o.kind == ObjectKind::NamedTuple => o.field_values(),
        _ => None,
    }
}

fn compare_objects(op: CmpOp, a: &Value, b: &Value, depth: usize) -> Flow {
    // The class of a synthesized or opaque object is not known: it may
    // define comparison methods.
    if matches!(op, CmpOp::Eq | CmpOp::NotEq) && distinct_names(a, b, true) {
        return Flow::Value(Value::Bool(op == CmpOp::NotEq));
    }
    if matches!(a, Value::Object(o) if is_external(&o.class))
        || matches!(b, Value::Object(o) if is_external(&o.class))
    {
        // A comparison written in the code is a question (see
        // `Interp::external_compare`); this one is made by a container.
        return unknown(
            "comparing a value from outside the analyzed code as a dict key, a set item or an item of a container is not known",
        );
    }
    if matches!(a, Value::Object(o) if is_placeholder(&o.class))
        || matches!(b, Value::Object(o) if is_placeholder(&o.class))
    {
        return unknown("comparing an object whose class is not known");
    }
    let custom = |v: &Value| {
        matches!(v, Value::Object(o) if o.custom) || matches!(v, Value::Enum(m) if m.custom)
    };
    if custom(a) || custom(b) {
        return unknown(
            "comparing objects with custom comparison methods here is outside the subset",
        );
    }
    let ordering = matches!(op, CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE);
    let result =
        |eq: bool| Flow::Value(Value::Bool(if matches!(op, CmpOp::Eq) { eq } else { !eq }));
    // A NamedTuple compares as a tuple, also with plain tuples.
    if let (Some(x), Some(y)) = (
        named_tuple_items(a).or_else(|| match a {
            Value::Tuple(t) => Some(t.to_vec()),
            _ => None,
        }),
        named_tuple_items(b).or_else(|| match b {
            Value::Tuple(t) => Some(t.to_vec()),
            _ => None,
        }),
    ) {
        return compare_containers(op, &Value::tuple(x), &Value::tuple(y), depth + 1);
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y))
            if x.kind == ObjectKind::Dataclass && x.class == y.class && (x.eq || x.order) =>
        {
            if ordering && !x.order {
                return compare_objects_unsupported(op, a, b);
            }
            if !ordering && !x.eq {
                return result(Rc::ptr_eq(x, y));
            }
            match (x.field_values(), y.field_values()) {
                (Some(fx), Some(fy)) => {
                    compare_containers(op, &Value::tuple(fx), &Value::tuple(fy), depth + 1)
                }
                // Python compares field by field, up to a difference.
                _ if matches!(op, CmpOp::Eq | CmpOp::NotEq) => {
                    for f in x.fields.iter().filter(|f| !x.uncompared.contains(f)) {
                        let (a, b) = match (x.get(f), y.get(f)) {
                            (Some(a), Some(b)) => (a, b),
                            (a, _) => {
                                let of = if a.is_none() { x } else { y };
                                return match of.unknown_reason(f) {
                                    Some(why) => unknown(why),
                                    None if of.left.get() => unknown(format!(
                                        "field '{f}' of {} has no value of its own",
                                        of.class_name()
                                    )),
                                    None => raise("AttributeError", &no_attribute(of, f)),
                                };
                            }
                        };
                        match equals_at(&a, &b, depth + 1) {
                            Ok(true) => {}
                            Ok(false) => return result(false),
                            Err(e) => return e,
                        }
                    }
                    result(true)
                }
                _ => unknown("an instance has unset fields"),
            }
        }
        (Value::Object(x), Value::Object(y)) if !ordering => result(Rc::ptr_eq(x, y)),
        _ if ordering => compare_objects_unsupported(op, a, b),
        _ => result(false),
    }
}

/// The text of the error for an attribute an object does not have.
pub fn no_attribute(o: &Object, name: &str) -> String {
    format!("'{}' object has no attribute '{name}'", o.class_name())
}

fn compare_objects_unsupported(op: CmpOp, a: &Value, b: &Value) -> Flow {
    let sym = match op {
        CmpOp::Lt => "<",
        CmpOp::LtE => "<=",
        CmpOp::Gt => ">",
        _ => ">=",
    };
    raise(
        "TypeError",
        &format!(
            "'{sym}' not supported between instances of '{}' and '{}'",
            a.type_name(),
            b.type_name()
        ),
    )
}

/// A Decimal result as a flow.
pub fn dec_flow(r: Result<Dec, DecError>) -> Flow {
    match r {
        Ok(d) => Flow::Value(Value::Decimal(Rc::new(d))),
        Err(DecError::Raise(exc, msg)) => raise(exc, &msg),
        Err(DecError::Unknown(why)) => unknown(why),
    }
}

/// `int()` of a Decimal without digits.
fn not_an_int(d: &Dec) -> Flow {
    match d.is_nan() {
        true => raise("ValueError", "cannot convert NaN to integer"),
        false => raise("OverflowError", "cannot convert Infinity to integer"),
    }
}

/// An int or Decimal as a Decimal (`None` for other values).
pub fn as_dec(v: &Value) -> Option<Dec> {
    match v {
        Value::Decimal(d) => Some((**d).clone()),
        Value::Int(_) | Value::Bool(_) => as_int(v).map(Dec::from_i64),
        Value::BigInt(b) => {
            let neg = b.is_negative();
            Some(Dec {
                neg,
                coef: b.magnitude().clone(),
                exp: 0,
                special: None,
            })
        }
        _ => None,
    }
}

fn is_special(v: &Value) -> bool {
    matches!(
        v,
        Value::Decimal(_) | Value::Date(_) | Value::DateTime(_) | Value::TimeDelta(_)
    )
}

fn td_flow(us: i128) -> Flow {
    match TimeDelta::from_us(us) {
        Some(td) => Flow::Value(Value::TimeDelta(td)),
        None => raise(
            "OverflowError",
            "days=1000000000; must have magnitude <= 999999999",
        ),
    }
}

fn special_binop(op: BinOp, a: &Value, b: &Value) -> Option<Flow> {
    if !is_special(a) && !is_special(b) {
        return None;
    }
    let out_of_range = || raise("OverflowError", "date value out of range");
    Some(match (op, a, b) {
        (_, Value::Decimal(_), _) | (_, _, Value::Decimal(_)) => match (as_dec(a), as_dec(b)) {
            (Some(x), Some(y)) => match op {
                BinOp::Add => dec_flow(x.add(&y)),
                BinOp::Sub => dec_flow(x.sub(&y)),
                BinOp::Mul => dec_flow(x.mul(&y)),
                BinOp::Div => dec_flow(x.div(&y)),
                BinOp::FloorDiv => dec_flow(x.divmod(&y).map(|r| r.0)),
                BinOp::Mod => dec_flow(x.divmod(&y).map(|r| r.1)),
                BinOp::Pow => match (b, y.to_i64(super::decimal::Rounding::Down)) {
                    // An integral exponent (an int, or a Decimal with no fraction).
                    (Value::Int(n), _) => dec_flow(x.pow_int(*n)),
                    (Value::Decimal(d), Some(n))
                        if d.exp >= 0 || d.normalize().is_ok_and(|z| z.exp >= 0) =>
                    {
                        dec_flow(x.pow_int(n))
                    }
                    _ => unknown(
                        "Decimal powers with a fractional exponent are outside the simulation subset",
                    ),
                },
            },
            _ => raise(
                "TypeError",
                &format!(
                    "unsupported operand type(s) for {}: '{}' and '{}'",
                    op.symbol(),
                    if matches!(a, Value::Decimal(_)) {
                        "decimal.Decimal"
                    } else {
                        a.type_name()
                    },
                    if matches!(b, Value::Decimal(_)) {
                        "decimal.Decimal"
                    } else {
                        b.type_name()
                    }
                ),
            ),
        },
        (BinOp::Add, Value::Date(d), Value::TimeDelta(td))
        | (BinOp::Add, Value::TimeDelta(td), Value::Date(d)) => match d.add_days(td.days) {
            Some(r) => Flow::Value(Value::Date(r)),
            None => out_of_range(),
        },
        (BinOp::Sub, Value::Date(d), Value::TimeDelta(td)) => match d.add_days(-td.days) {
            Some(r) => Flow::Value(Value::Date(r)),
            None => out_of_range(),
        },
        (BinOp::Sub, Value::Date(x), Value::Date(y)) => {
            td_flow((x.ordinal() - y.ordinal()) as i128 * 86_400_000_000)
        }
        (BinOp::Add, Value::DateTime(d), Value::TimeDelta(td))
        | (BinOp::Add, Value::TimeDelta(td), Value::DateTime(d)) => match d.checked_add(*td) {
            Some(r) => Flow::Value(Value::DateTime(r)),
            None => out_of_range(),
        },
        (BinOp::Sub, Value::DateTime(d), Value::TimeDelta(td)) => {
            match TimeDelta::from_us(-td.total_us()).and_then(|n| d.checked_add(n)) {
                Some(r) => Flow::Value(Value::DateTime(r)),
                None => out_of_range(),
            }
        }
        (BinOp::Sub, Value::DateTime(x), Value::DateTime(y)) => match x.diff(*y) {
            Some(td) => Flow::Value(Value::TimeDelta(td)),
            None => raise(
                "OverflowError",
                "days=1000000000; must have magnitude <= 999999999",
            ),
        },
        (BinOp::Add, Value::TimeDelta(x), Value::TimeDelta(y)) => {
            td_flow(x.total_us() + y.total_us())
        }
        (BinOp::Sub, Value::TimeDelta(x), Value::TimeDelta(y)) => {
            td_flow(x.total_us() - y.total_us())
        }
        (BinOp::Mul, Value::TimeDelta(x), n) | (BinOp::Mul, n, Value::TimeDelta(x))
            if as_int(n).is_some() =>
        {
            td_flow(x.total_us() * as_int(n).unwrap_or(0) as i128)
        }
        (BinOp::Mul, Value::TimeDelta(_), Value::Float(_))
        | (BinOp::Mul, Value::Float(_), Value::TimeDelta(_)) => {
            unknown("timedelta times float is outside the simulation subset")
        }
        (BinOp::Div, Value::TimeDelta(x), Value::TimeDelta(y)) => {
            let (p, q) = (x.total_us(), y.total_us());
            if q == 0 {
                raise("ZeroDivisionError", "division by zero")
            } else if p.abs() < (1 << 53) && q.abs() < (1 << 53) {
                Flow::Value(Value::Float(p as f64 / q as f64))
            } else {
                unknown("timedelta ratio beyond exact float division")
            }
        }
        (BinOp::Div, Value::TimeDelta(x), n) if as_int(n).is_some() => match as_int(n).unwrap_or(0)
        {
            0 => raise("ZeroDivisionError", "division by zero"),
            k => td_flow(dates::div_round_half_even(x.total_us(), k as i128)),
        },
        (BinOp::FloorDiv, Value::TimeDelta(x), n) if as_int(n).is_some() => {
            match as_int(n).unwrap_or(0) {
                0 => raise("ZeroDivisionError", "integer division or modulo by zero"),
                k => td_flow(floor_div(x.total_us(), k as i128)),
            }
        }
        (BinOp::FloorDiv, Value::TimeDelta(x), Value::TimeDelta(y)) => match y.total_us() {
            0 => raise("ZeroDivisionError", "integer division or modulo by zero"),
            q => match i64::try_from(floor_div(x.total_us(), q)) {
                Ok(v) => Flow::Value(Value::Int(v)),
                Err(_) => unknown("integer overflow beyond i64"),
            },
        },
        (BinOp::Mod, Value::TimeDelta(x), Value::TimeDelta(y)) => match y.total_us() {
            0 => raise("ZeroDivisionError", "integer division or modulo by zero"),
            q => td_flow(
                x.total_us().rem_euclid(q)
                    + if q < 0 && x.total_us().rem_euclid(q) != 0 {
                        q
                    } else {
                        0
                    },
            ),
        },
        _ => unsupported(op, a, b),
    })
}

fn special_compare(op: CmpOp, a: &Value, b: &Value) -> Option<Flow> {
    if !is_special(a) && !is_special(b) {
        return None;
    }
    let ordering = matches!(op, CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE);
    let result =
        |eq: bool| Flow::Value(Value::Bool(if matches!(op, CmpOp::Eq) { eq } else { !eq }));
    let by =
        |o: std::cmp::Ordering| Flow::Value(Value::Bool(ordered(op, o, std::cmp::Ordering::Equal)));
    Some(match (a, b) {
        (Value::Decimal(_), _) | (_, Value::Decimal(_)) => {
            let conv = |v: &Value| -> Option<Result<Dec, Flow>> {
                match v {
                    Value::Float(f) => Some(
                        Dec::from_f64(*f).map_err(|_| unknown("float outside the Decimal model")),
                    ),
                    other => as_dec(other).map(Ok),
                }
            };
            match (conv(a), conv(b)) {
                // Only `==` and `!=` take NaN, and no signaling one.
                (Some(Ok(x)), Some(Ok(y))) if x.is_nan() || y.is_nan() => {
                    match Dec::nan_of(&[&x, &y]) {
                        Some(Ok(_)) if !ordering => result(false),
                        _ => raise("InvalidOperation", "[<class 'decimal.InvalidOperation'>]"),
                    }
                }
                (Some(Ok(x)), Some(Ok(y))) => by(x.cmp_value(&y)),
                (Some(Err(e)), _) | (_, Some(Err(e))) => e,
                _ if ordering => compare_objects_unsupported(op, a, b),
                _ => result(false),
            }
        }
        (Value::Date(x), Value::Date(y)) => by(x.cmp(y)),
        (Value::DateTime(x), Value::DateTime(y)) => by(x.cmp(y)),
        (Value::TimeDelta(x), Value::TimeDelta(y)) => by(x.cmp(y)),
        _ if ordering => compare_objects_unsupported(op, a, b),
        _ => result(false),
    })
}

pub const UNSUPPORTED_CONVERSION: &str = "unsupported format character '";

/// `"%*d" % (width, n)`: the format with the sizes that `*` takes from the
/// arguments written in it, and the arguments that are left. `None`: it
/// takes none.
pub fn sizes_from_arguments(fmt: &str, args: &Value) -> Option<Result<(String, Value), Flow>> {
    if !fmt.contains('*') || fmt.contains("%(") {
        return None;
    }
    let given: Vec<Value> = match args {
        Value::Tuple(items) => items.to_vec(),
        other => vec![other.clone()],
    };
    let mut given = given.into_iter();
    let size = |v: Option<Value>| match v {
        None => Err(raise("TypeError", "not enough arguments for format string")),
        Some(v) => match as_int(&v) {
            Some(n) => Ok(n),
            None if matches!(&v, Value::Object(o) if is_placeholder(&o.class)) => Err(unknown(
                "a width from outside the analyzed code in %-formatting is not known",
            )),
            None => Err(raise("TypeError", "* wants int")),
        },
    };
    let mut out = String::new();
    let mut kept = Vec::new();
    let mut found = false;
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c != '%' {
            continue;
        }
        while let Some(f) = chars.next_if(|f| "-+ 0#".contains(*f)) {
            out.push(f);
        }
        if chars.next_if_eq(&'*').is_some() {
            found = true;
            match size(given.next()) {
                Ok(n) if n < 0 => out.push_str(&format!("-{}", n.unsigned_abs())),
                Ok(n) => out.push_str(&n.to_string()),
                Err(e) => return Some(Err(e)),
            }
        }
        while let Some(d) = chars.next_if(char::is_ascii_digit) {
            out.push(d);
        }
        if let Some(dot) = chars.next_if_eq(&'.') {
            out.push(dot);
            if chars.next_if_eq(&'*').is_some() {
                found = true;
                match size(given.next()) {
                    Ok(n) => out.push_str(&n.max(0).to_string()),
                    Err(e) => return Some(Err(e)),
                }
            }
        }
        while let Some(l) = chars.next_if(|l| "0123456789hlL".contains(*l)) {
            out.push(l);
        }
        if let Some(conv) = chars.next() {
            out.push(conv);
            if conv != '%' {
                match given.next() {
                    Some(v) => kept.push(v),
                    None => {
                        return Some(Err(raise(
                            "TypeError",
                            "not enough arguments for format string",
                        )));
                    }
                }
            }
        }
    }
    kept.extend(given);
    found.then(|| Ok((out, Value::tuple(kept))))
}

/// `fmt % args` (printf-style) for the conversions d i u s r f F x X o %,
/// with flags `-+ 0#`, width and precision.
pub fn percent_format(fmt: &str, args: &Value) -> Flow {
    fn in_ascii(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            match u32::from(c) {
                n @ 0..0x80 => out.push(n as u8 as char),
                n @ 0x80..0x100 => out.push_str(&format!("\\x{n:02x}")),
                n @ 0x100..0x10000 => out.push_str(&format!("\\u{n:04x}")),
                n => out.push_str(&format!("\\U{n:08x}")),
            }
        }
        out
    }
    match sizes_from_arguments(fmt, args) {
        Some(Ok((fmt, args))) => return percent_format(&fmt, &args),
        Some(Err(e)) => return e,
        None => {}
    }
    if fmt.contains("%(") {
        // `"%(name)s" % mapping`: look the keys up, then format positionally.
        let Value::Dict(d) = args else {
            return raise("TypeError", "format requires a mapping");
        };
        let mut plain = String::new();
        let mut values = Vec::new();
        let mut chars = fmt.chars().peekable();
        while let Some(c) = chars.next() {
            plain.push(c);
            if c != '%' {
                continue;
            }
            match chars.peek() {
                Some('%') => {
                    plain.push('%');
                    chars.next();
                }
                Some('(') => {
                    chars.next();
                    let key: String = chars.by_ref().take_while(|&c| c != ')').collect();
                    let found = match dict_find(&d.borrow(), &Value::str(&key)) {
                        Ok(found) => found,
                        Err(e) => return e,
                    };
                    match found {
                        Some(i) => values.push(d.borrow()[i].1.clone()),
                        None => return raise("KeyError", &str_repr(&key)),
                    }
                }
                _ => {
                    return unknown(
                        "mixing mapping and positional %-formatting is outside the subset",
                    );
                }
            }
        }
        return match percent_format(&plain, &Value::tuple(values)) {
            Flow::Raise { msg, .. } if msg.starts_with(UNSUPPORTED_CONVERSION) => {
                unknown("an unsupported conversion of a named value is outside the subset")
            }
            other => other,
        };
    }
    let items: Vec<Value> = match args {
        Value::Tuple(items) => items.to_vec(),
        other => vec![other.clone()],
    };
    let single_mapping = matches!(args, Value::Dict(_));
    let mut out = String::new();
    let mut used = 0;
    let mut chars = fmt.chars().peekable();
    let mut conversions = 0;
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut flags = String::new();
        while let Some(&f) = chars.peek() {
            if "-+ 0#".contains(f) {
                flags.push(f);
                chars.next();
            } else {
                break;
            }
        }
        let mut width = String::new();
        while let Some(&d) = chars.peek() {
            if d.is_ascii_digit() {
                width.push(d);
                chars.next();
            } else if d == '*' {
                return unknown("'*' width in %-formatting is outside the subset");
            } else {
                break;
            }
        }
        let mut precision: Option<usize> = None;
        if chars.peek() == Some(&'.') {
            chars.next();
            let mut p = String::new();
            while let Some(&d) = chars.peek() {
                if d.is_ascii_digit() {
                    p.push(d);
                    chars.next();
                } else {
                    break;
                }
            }
            // `%.f` is precision 0; digits that do not fit are too many.
            precision = Some(match p.parse() {
                Ok(n) => n,
                Err(_) if p.is_empty() => 0,
                Err(_) => return str_too_long(),
            });
        }
        while matches!(chars.peek(), Some('h' | 'l' | 'L')) {
            chars.next();
        }
        let Some(conv) = chars.next() else {
            return raise("ValueError", "incomplete format");
        };
        if conv == '%' {
            if !flags.is_empty() || !width.is_empty() || precision.is_some() {
                return unknown("'%%' with flags or a width is outside the subset");
            }
            out.push('%');
            continue;
        }
        conversions += 1;
        let Some(arg) = items.get(used) else {
            return raise("TypeError", "not enough arguments for format string");
        };
        used += 1;
        // The padding and the digits a precision asks for are built in
        // full: refuse sizes past the string limit before allocating.
        let width: usize = match width.parse() {
            Ok(n) => n,
            Err(_) if width.is_empty() => 0,
            Err(_) => return str_too_long(),
        };
        let truncates = matches!(conv, 's' | 'r' | 'a');
        if width > MAX_STR_LEN || (!truncates && precision.is_some_and(|p| p > MAX_STR_LEN)) {
            return str_too_long();
        }
        let left = flags.contains('-');
        let numeric = matches!(conv, 'd' | 'i' | 'u' | 'f' | 'F' | 'x' | 'X' | 'o');
        let (sign, body): (String, String) = match conv {
            'd' | 'i' | 'u' if matches!(arg, Value::BigInt(_)) => {
                let Value::BigInt(b) = arg else {
                    unreachable!()
                };
                let sign = if b.is_negative() {
                    "-"
                } else if flags.contains('+') {
                    "+"
                } else if flags.contains(' ') {
                    " "
                } else {
                    ""
                };
                (sign.to_owned(), b.magnitude().to_string())
            }
            'd' | 'i' | 'u' | 'x' | 'X' | 'o' => {
                let n = match arg {
                    Value::Int(i) => *i as i128,
                    Value::Bool(b) => *b as i128,
                    Value::Float(f) if f.is_nan() => {
                        return raise("ValueError", "cannot convert float NaN to integer");
                    }
                    Value::Float(f) if f.is_infinite() => {
                        return raise("OverflowError", "cannot convert float infinity to integer");
                    }
                    Value::Float(f) if f.abs() < 9.2e18 && matches!(conv, 'd' | 'i' | 'u') => {
                        f.trunc() as i128
                    }
                    Value::Decimal(d) if matches!(conv, 'd' | 'i' | 'u') => {
                        match d.to_i64(Rounding::Down) {
                            Some(i) => i as i128,
                            None => return unknown("integer overflow beyond i64"),
                        }
                    }
                    Value::Enum(m) if m.kind == EnumKind::Int => match &m.value {
                        Some(Value::Int(i)) => *i as i128,
                        _ => return unknown("value of the IntEnum member is not known"),
                    },
                    other => {
                        return raise(
                            "TypeError",
                            &format!(
                                "%{conv} format: {} is required, not {}",
                                if matches!(conv, 'd' | 'i' | 'u') {
                                    "a real number"
                                } else {
                                    "an integer"
                                },
                                other.type_name()
                            ),
                        );
                    }
                };
                let mag = n.unsigned_abs();
                let mut digits = match conv {
                    'x' => format!("{mag:x}"),
                    'X' => format!("{mag:X}"),
                    'o' => format!("{mag:o}"),
                    _ => mag.to_string(),
                };
                if let Some(p) = precision
                    && digits.len() < p
                {
                    digits = format!("{}{digits}", "0".repeat(p - digits.len()));
                }
                if flags.contains('#') {
                    digits = match conv {
                        'x' => format!("0x{digits}"),
                        'X' => format!("0X{digits}"),
                        'o' => format!("0o{digits}"),
                        _ => digits,
                    };
                }
                let sign = if n < 0 {
                    "-"
                } else if flags.contains('+') {
                    "+"
                } else if flags.contains(' ') {
                    " "
                } else {
                    ""
                };
                (sign.to_owned(), digits)
            }
            'f' | 'F' => {
                let x = match arg {
                    Value::Float(f) => *f,
                    Value::Int(_) | Value::Bool(_) => match as_float(arg) {
                        Ok(f) => f,
                        Err(e) => return e,
                    },
                    Value::Decimal(d) => d.to_f64(),
                    other => {
                        return raise(
                            "TypeError",
                            &format!("must be real number, not {}", other.type_name()),
                        );
                    }
                };
                let p = precision.unwrap_or(6);
                let body = if x.is_nan() {
                    "nan".to_owned()
                } else if x.is_infinite() {
                    "inf".to_owned()
                } else {
                    format!("{:.p$}", x.abs())
                };
                let body = if conv == 'F' {
                    body.to_uppercase()
                } else {
                    body
                };
                let body = if flags.contains('#') && p == 0 && x.is_finite() {
                    format!("{body}.")
                } else {
                    body
                };
                let neg = x.is_sign_negative() && !x.is_nan();
                let sign = if neg {
                    "-"
                } else if flags.contains('+') {
                    "+"
                } else if flags.contains(' ') {
                    " "
                } else {
                    ""
                };
                (sign.to_owned(), body)
            }
            's' | 'r' | 'a' => {
                let mut s = match conv {
                    's' => match to_str(arg) {
                        Some(s) => s,
                        None => {
                            return unknown(format!(
                                "str() of {arg} is outside the simulation subset"
                            ));
                        }
                    },
                    _ => {
                        let r = arg.to_string();
                        match conv {
                            'a' => in_ascii(&r),
                            _ => r,
                        }
                    }
                };
                if let Some(p) = precision {
                    s = s.chars().take(p).collect();
                }
                (String::new(), s)
            }
            'e' | 'E' | 'g' | 'G' => {
                let x = match arg {
                    Value::Float(f) => *f,
                    Value::Int(_) | Value::Bool(_) | Value::BigInt(_) => match as_float(arg) {
                        Ok(f) => f,
                        Err(e) => return e,
                    },
                    other => {
                        return raise(
                            "TypeError",
                            &format!("must be real number, not {}", other.type_name()),
                        );
                    }
                };
                let upper = conv.is_ascii_uppercase();
                let p = precision.unwrap_or(6);
                let a = x.abs();
                let body = if a.is_nan() {
                    "nan".to_owned()
                } else if a.is_infinite() {
                    "inf".to_owned()
                } else if matches!(conv, 'e' | 'E') {
                    sci(a, p, upper)
                } else {
                    general(a, if p == 0 { 1 } else { p }, flags.contains('#'), upper)
                };
                let body = if upper { body.to_uppercase() } else { body };
                let neg = x.is_sign_negative() && !x.is_nan();
                let sign = if neg {
                    "-"
                } else if flags.contains('+') {
                    "+"
                } else if flags.contains(' ') {
                    " "
                } else {
                    ""
                };
                (sign.to_owned(), body)
            }
            'c' => {
                let s = match arg {
                    Value::Int(i) => match u32::try_from(*i).ok().and_then(char::from_u32) {
                        Some(c) => c.to_string(),
                        None => return raise("OverflowError", "%c arg not in range(0x110000)"),
                    },
                    Value::Str(s) if s.chars().count() == 1 => s.to_string(),
                    _ => {
                        return raise(
                            "TypeError",
                            "%c requires an int or a unicode character, not str",
                        );
                    }
                };
                (String::new(), s)
            }
            other => {
                let shown = match other {
                    ' '..='~' => other,
                    _ => '?',
                };
                let at = fmt.chars().count() - chars.clone().count() - 1;
                return raise(
                    "ValueError",
                    &format!(
                        "{UNSUPPORTED_CONVERSION}{shown}' ({:#x}) at index {at}",
                        u32::from(other)
                    ),
                );
            }
        };
        let len = sign.chars().count() + body.chars().count();
        let pad = width.saturating_sub(len);
        if left {
            out.push_str(&sign);
            out.push_str(&body);
            out.push_str(&" ".repeat(pad));
        } else if flags.contains('0') && numeric && !body.starts_with(['n', 'i', 'N', 'I']) {
            out.push_str(&sign);
            out.push_str(&"0".repeat(pad));
            out.push_str(&body);
        } else {
            out.push_str(&" ".repeat(pad));
            out.push_str(&sign);
            out.push_str(&body);
        }
        if out.len() > MAX_STR_LEN {
            return unknown(format!(
                "strings longer than {MAX_STR_LEN} bytes are outside the subset"
            ));
        }
    }
    if used < items.len() && !(single_mapping && conversions == 0) {
        return raise(
            "TypeError",
            "not all arguments converted during string formatting",
        );
    }
    Flow::Value(Value::str(&out))
}

/// Exact comparison of an int with a float (`None` for NaN).
fn cmp_int_float(x: &BigInt, f: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if f.is_nan() {
        return None;
    }
    if f.is_infinite() {
        return Some(if f > 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    let fl = BigInt::from_f64(f.floor())?;
    Some(match x.cmp(&fl) {
        Ordering::Equal if f.fract() != 0.0 => Ordering::Less,
        o => o,
    })
}

/// Arithmetic on ints of any size, with CPython's floor semantics.
fn int_binop(op: BinOp, a: &Value, b: &Value) -> Flow {
    // Fast path on i64 without overflow.
    if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        let r = match op {
            BinOp::Add => x.checked_add(y),
            BinOp::Sub => x.checked_sub(y),
            BinOp::Mul => x.checked_mul(y),
            _ => None,
        };
        if let Some(r) = r {
            return Flow::Value(Value::Int(r));
        }
    }
    let (Some(x), Some(y)) = (as_bigint(a), as_bigint(b)) else {
        return unsupported(op, a, b);
    };
    let too_big = |v: &BigInt| v.bits() > MAX_INT_DIGITS * 10 / 3;
    let out = match op {
        BinOp::Add => x + y,
        BinOp::Sub => x - y,
        BinOp::Mul => {
            if x.bits() + y.bits() > MAX_INT_DIGITS * 10 / 3 {
                return unknown("ints longer than 20000 digits are outside the subset");
            }
            x * y
        }
        BinOp::FloorDiv | BinOp::Mod if y.is_zero() => return int_by_zero(op),
        BinOp::FloorDiv => x.div_floor(&y),
        BinOp::Mod => x.mod_floor(&y),
        BinOp::Div if y.is_zero() => return raise("ZeroDivisionError", "division by zero"),
        BinOp::Div => {
            // Exact when both convert exactly; otherwise outside the model.
            let exact = |v: &BigInt| v.abs() <= BigInt::from(1i64 << 53);
            return if exact(&x) && exact(&y) {
                Flow::Value(Value::Float(
                    x.to_f64().unwrap_or(0.0) / y.to_f64().unwrap_or(1.0),
                ))
            } else {
                unknown("true division of big ints is outside the subset")
            };
        }
        BinOp::Pow => {
            if y.is_negative() {
                return if x.is_zero() {
                    raise(
                        "ZeroDivisionError",
                        "0.0 cannot be raised to a negative power",
                    )
                } else if x.abs() == BigInt::from(1) {
                    let odd = y.is_odd();
                    Flow::Value(Value::Float(if x.is_negative() && odd {
                        -1.0
                    } else {
                        1.0
                    }))
                } else if let (Some(e), true) = (y.abs().to_i32(), x.magnitude().count_ones() == 1)
                {
                    // A power of two to a negative power is exact.
                    let bits = (x.magnitude().bits() - 1) as i32;
                    let mag = 2f64.powi(-(bits * e));
                    let neg = x.is_negative() && y.is_odd();
                    Flow::Value(Value::Float(if neg { -mag } else { mag }))
                } else if let (Some(xf), Some(yf)) = (x.to_f64(), y.to_f64())
                    && xf.abs() <= EXACT_F64_INT as f64
                    && yf.abs() <= EXACT_F64_INT as f64
                {
                    // CPython converts both ints to float and uses float pow.
                    float_pow(xf, yf)
                } else {
                    unknown("int to a negative power (a float) is outside the subset")
                };
            }
            let Some(e) = y.to_u32() else {
                return unknown("this power is outside the subset");
            };
            if (x.bits() as f64) * (e as f64) > (MAX_INT_DIGITS * 10 / 3) as f64 {
                return unknown("ints longer than 20000 digits are outside the subset");
            }
            num_traits::pow::Pow::pow(&x, e)
        }
    };
    if too_big(&out) {
        return unknown("ints longer than 20000 digits are outside the subset");
    }
    Flow::Value(int_value(out))
}

/// Whether `name` is a method of `str` in CPython (all of them take their
/// arguments by position except those `str_keywords` in the evaluator names).
pub fn is_str_method(name: &str) -> bool {
    matches!(
        name,
        "capitalize"
            | "casefold"
            | "center"
            | "count"
            | "endswith"
            | "find"
            | "index"
            | "isalnum"
            | "isalpha"
            | "isascii"
            | "isdecimal"
            | "isdigit"
            | "isidentifier"
            | "islower"
            | "isnumeric"
            | "isprintable"
            | "isspace"
            | "istitle"
            | "isupper"
            | "join"
            | "ljust"
            | "lower"
            | "lstrip"
            | "partition"
            | "removeprefix"
            | "removesuffix"
            | "rfind"
            | "rindex"
            | "rjust"
            | "rpartition"
            | "rstrip"
            | "startswith"
            | "strip"
            | "swapcase"
            | "title"
            | "upper"
            | "zfill"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_met_are_remembered_whether_few_or_many() {
        let mut seen = Seen::default();
        for p in 0..100 {
            assert!(seen.first(p));
            assert!(!seen.first(p) && !seen.first(p / 2));
        }
    }

    #[test]
    fn generators_end_alike_whatever_the_message() {
        let raise = |ty: &str, msg: &str| GenEnd::Raise(ty.into(), msg.into());
        assert!(raise("ValueError", "a").is_like(&raise("ValueError", "b")));
        assert!(!raise("ValueError", "a").is_like(&raise("KeyError", "a")));
        assert!(!raise("ValueError", "a").is_like(&GenEnd::Done));
        assert!(GenEnd::Done.is_like(&GenEnd::Done));
        assert!(!GenEnd::Unknown("a".into()).is_like(&GenEnd::Unknown("b".into())));
    }

    #[test]
    fn a_shared_container_is_measured_once_where_pairs_are_remembered() {
        let mut v = Value::list(vec![Value::Int(1)]);
        for _ in 0..30 {
            v = Value::list(vec![v.clone(), v.clone()]);
        }
        assert!(measure(&v, 10_000).is_err());
        assert!(measure_shared(&v, 10_000).is_ok_and(|n| n < 200));
        // Not one level more than comparisons follow.
        let mut deep = Value::Int(1);
        for _ in 0..=MAX_DEPTH + 1 {
            deep = Value::list(vec![deep]);
        }
        assert!(measure_shared(&deep, 10_000).is_err());
    }

    #[test]
    fn only_values_without_places_to_write_to_are_unchanging() {
        let one = Value::Int(1);
        assert!(unchanging(&Value::tuple(vec![
            one.clone(),
            Value::str("a")
        ])));
        assert!(!unchanging(&Value::list(vec![one.clone()])));
        assert!(!unchanging(&Value::tuple(vec![
            one,
            Value::list(Vec::new())
        ])));
        assert!(!unchanging(&external_named("load()#1", "load()#1")));
    }

    #[test]
    fn cyclic_values_compare_structurally() {
        // a = [1]; a.append(a) in two independent runs.
        let make = |last: i64| {
            let a = Value::list(vec![Value::Int(1)]);
            if let Value::List(cell) = &a {
                cell.borrow_mut().push(a.clone());
                cell.borrow_mut().push(Value::Int(last));
            }
            a
        };
        assert!(make(2).same(&make(2)));
        assert!(!make(2).same(&make(3)));
        // Break the cycles so the test does not leak.
        for v in [make(2), make(3)] {
            if let Value::List(cell) = &v {
                cell.borrow_mut().clear();
            }
        }
    }
}
