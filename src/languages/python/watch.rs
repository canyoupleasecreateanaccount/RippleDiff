//! Laziness checks for generators run ahead of time.
//!
//! The evaluator runs a generator's body when the generator is created,
//! while Python runs it a step at a time as the consumer asks for items.
//! The two agree unless the consumer and the generator share state between
//! steps. Containers and objects are [`Tracked`]: while a generator runs,
//! the state it reads and changes that existed before it started is logged;
//! afterwards (until it is exhausted) a change to state it read makes its
//! remaining items unknown, and attributes and containers it changed read
//! as unknown, since Python would not have changed them yet. Variables of
//! the functions around it (closure cells) count as attributes.

use crate::fast::{HashMap, HashSet};
use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::BTreeSet;
use std::fmt;
use std::rc::{Rc, Weak};

use super::value::{GenEnd, GenState};

thread_local! {
    /// The last serial given to a tracked container.
    static SERIAL: Cell<u64> = const { Cell::new(0) };
    /// The number of the last write to one (see [`Tracked::version`]).
    static WRITES: Cell<u64> = const { Cell::new(0) };
    /// Whether any watch exists (fast path for every access).
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static WATCHES: RefCell<Watches> = RefCell::new(Watches::default());
    /// Why the state of each poisoned container is unknown (by serial).
    static POISON: RefCell<HashMap<u64, Rc<str>>> = RefCell::new(HashMap::default());
    /// The first read of a poisoned container in this run, if any.
    static HIT: RefCell<Option<Rc<str>>> = const { RefCell::new(None) };
    static HIT_ANY: Cell<bool> = const { Cell::new(false) };
    /// The attributes read of values from outside, while that is noted
    /// (see [`note_names`]).
    static NAMES: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
}

/// Why a container's state is unknown when no reason was kept.
const POISON_WHY: &str = "a function that stopped before finishing may have changed it";

/// A `RefCell` with a serial number whose reads and writes are logged
/// for the generators being watched.
pub struct Tracked<T> {
    serial: u64,
    /// Its state is not known (see [`Tracked::poison`]).
    poisoned: Cell<bool>,
    /// It may hold values an outside object gave for reads (see
    /// `value::forget_reads`, which looks for them): set by every change
    /// that does not say otherwise.
    reads: Cell<bool>,
    /// The number of the last write to it.
    version: Cell<u64>,
    cell: RefCell<T>,
}

/// From here on this run notes the attributes it reads of values from
/// outside: one that stands for what a function of the analyzed code gives
/// may be an object of the analyzed code.
pub fn note_names() {
    NAMES.with(|n| {
        n.borrow_mut().get_or_insert_default();
    });
}

/// Notes that the attribute `suffix` names (`.a`, `.a(1)`) is read.
pub fn note_read(suffix: &str) {
    let Some(rest) = suffix.strip_prefix('.') else {
        return;
    };
    NAMES.with(|n| {
        if let Some(names) = n.borrow_mut().as_mut() {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_');
            let name = &rest[..end.unwrap_or(rest.len())];
            if !name.is_empty() && !names.contains(name) {
                names.insert(name.to_owned());
            }
        }
    });
}

/// The attributes noted so far (see [`note_names`]).
pub fn names_read() -> BTreeSet<String> {
    NAMES.with(|n| n.borrow().clone().unwrap_or_default())
}

/// How many writes to containers and objects there were so far.
pub fn writes() -> u64 {
    WRITES.with(Cell::get)
}

/// A serial number for state that is not in a [`Tracked`] (a closure
/// variable, an iterator).
pub fn new_serial() -> u64 {
    SERIAL.with(|s| {
        let n = s.get() + 1;
        s.set(n);
        n
    })
}

/// A read of the closure variable with `serial`: why its value is unknown,
/// when a generator run ahead of time changed it.
pub fn read_variable(serial: u64) -> Option<String> {
    read(serial);
    pending(serial, "")
}

/// The iterator with `serial` moves on: whoever reads it next gets other
/// items.
pub fn advance(serial: u64) {
    if !active() {
        return;
    }
    read(serial);
    write(serial, None);
}

/// A new value of the closure variable with `serial`.
pub fn write_variable(serial: u64) {
    write(serial, Some(""));
}

impl<T> Tracked<T> {
    pub fn new(v: T) -> Self {
        Tracked {
            serial: new_serial(),
            poisoned: Cell::new(false),
            reads: Cell::new(true),
            version: Cell::new(0),
            cell: RefCell::new(v),
        }
    }

    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// The number of the last write to it, counted over all containers
    /// (0: none yet), so a later write has a larger one.
    pub fn version(&self) -> u64 {
        self.version.get()
    }

    /// Notes a write to it.
    pub fn touch(&self) {
        let n = writes() + 1;
        WRITES.with(|w| w.set(n));
        self.version.set(n);
    }

    pub fn may_hold_reads(&self) -> bool {
        self.reads.get()
    }

    pub fn set_may_hold_reads(&self, may: bool) {
        self.reads.set(may);
    }

    pub fn borrow(&self) -> Ref<'_, T> {
        if self.poisoned.get() {
            hit(self.serial);
        }
        read(self.serial);
        self.cell.borrow()
    }

    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        // A change may read the state too (`pop`): only a read is logged.
        if self.poisoned.get() {
            hit(self.serial);
        }
        write(self.serial, None);
        self.reads.set(true);
        self.touch();
        self.cell.borrow_mut()
    }

    /// Its state is not known from now on, for reason `why` (a function
    /// that stopped before finishing received it and may have changed it).
    /// The run goes on; once something reads it, the run stops (see
    /// [`poison_hit`]).
    pub fn poison(&self, why: &str) {
        // Generators that read it ahead of time are out of date.
        write(self.serial, None);
        if !self.poisoned.replace(true) {
            POISON.with(|p| p.borrow_mut().insert(self.serial, Rc::from(why)));
        }
    }

    /// Whether its state is not known.
    pub fn poisoned(&self) -> bool {
        self.poisoned.get()
    }

    /// A read the caller logs itself (or that is not a read of the value).
    pub fn quiet(&self) -> Ref<'_, T> {
        self.cell.borrow()
    }

    /// A write the caller logs itself.
    pub fn quiet_mut(&self) -> RefMut<'_, T> {
        self.reads.set(true);
        self.cell.borrow_mut()
    }
}

impl<T: Default> Default for Tracked<T> {
    fn default() -> Self {
        Tracked::new(T::default())
    }
}

impl<T: Clone> Clone for Tracked<T> {
    fn clone(&self) -> Self {
        let copy = Tracked::new(self.cell.borrow().clone());
        // A copy of what is not known is not known either.
        if self.poisoned.get() {
            copy.poison(&poison_reason(self.serial));
        }
        copy
    }
}

fn poison_reason(serial: u64) -> Rc<str> {
    POISON
        .with(|p| p.borrow().get(&serial).cloned())
        .unwrap_or_else(|| Rc::from(POISON_WHY))
}

/// A read of the poisoned container with `serial`.
fn hit(serial: u64) {
    if HIT_ANY.with(Cell::get) {
        return;
    }
    hit_for(&poison_reason(serial));
}

fn hit_for(why: &str) {
    if HIT_ANY.with(Cell::get) {
        return;
    }
    HIT.with(|h| *h.borrow_mut() = Some(Rc::from(why)));
    HIT_ANY.with(|a| a.set(true));
}

/// Why the run read a container whose state is not known, once it has:
/// values computed after that are not to be used, and the run stops.
pub fn poison_hit() -> Option<String> {
    if !HIT_ANY.with(Cell::get) {
        return None;
    }
    HIT.with(|h| h.borrow().as_ref().map(|r| r.to_string()))
}

/// Whether this run poisoned any container (see [`Tracked::poison`]).
pub fn any_poisoned() -> bool {
    POISON.with(|p| !p.borrow().is_empty())
}

/// Why `serial` is poisoned, when it is.
pub fn poisoned_reason(serial: u64) -> String {
    poison_reason(serial).to_string()
}

impl<T: fmt::Debug> fmt::Debug for Tracked<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.cell.fmt(f)
    }
}

impl<T: PartialEq> PartialEq for Tracked<T> {
    fn eq(&self, other: &Self) -> bool {
        *self.borrow() == *other.borrow()
    }
}

#[derive(Default)]
struct Watches {
    next: u64,
    list: Vec<Watch>,
    /// Attributes a generator changed before Python would have (object
    /// serial -> attribute -> reason): unknown until it is exhausted, and
    /// for good when it is not. A container it changed is there as
    /// [`WHOLE`], a closure variable as `""`.
    pending: HashMap<u64, Vec<(String, String)>>,
    /// The entries of `pending` a generator that was not exhausted left.
    lost: HashSet<(u64, String)>,
}

/// The attribute that stands for the whole state of a container.
const WHOLE: &str = "*";

struct Watch {
    id: u64,
    /// Containers with a larger serial were made by the generator.
    start: u64,
    running: bool,
    symbol: String,
    reads: HashSet<u64>,
    /// Attributes of earlier objects the generator assigned.
    attrs: Vec<(u64, String)>,
    /// Why running it ahead of time may differ from Python.
    conflict: Option<String>,
    /// Containers it yielded (a later change to one is a conflict).
    yielded: HashSet<u64>,
    generator: Option<Weak<RefCell<GenState>>>,
}

fn active() -> bool {
    ACTIVE.with(Cell::get)
}

fn read(serial: u64) {
    if !active() {
        return;
    }
    let ahead = WATCHES.with(|w| {
        let Ok(mut w) = w.try_borrow_mut() else {
            return None;
        };
        for watch in w.list.iter_mut().filter(|x| x.running) {
            if serial <= watch.start {
                watch.reads.insert(serial);
            }
        }
        w.whole_pending(serial)
    });
    if let Some(why) = ahead {
        hit_for(&why);
    }
}

impl Watches {
    /// Why the state of the container with `serial` is unknown because a
    /// generator changed it ahead of Python.
    fn whole_pending(&self, serial: u64) -> Option<String> {
        self.pending
            .get(&serial)?
            .iter()
            .find(|(n, _)| n == WHOLE)
            .map(|(_, why)| why.clone())
    }
}

/// A change to the container with `serial` (to attribute `attr` of an
/// object, or to its contents as a whole).
pub fn write(serial: u64, attr: Option<&str>) {
    if !active() {
        return;
    }
    let mut cut = Vec::new();
    let ahead = WATCHES.with(|w| {
        let Ok(mut w) = w.try_borrow_mut() else {
            return None;
        };
        let w = &mut *w;
        // `rows.append(x)` adds to a state that is not known.
        let ahead = attr.is_none().then(|| w.whole_pending(serial)).flatten();
        for watch in w.list.iter_mut() {
            if watch.running {
                if watch.yielded.contains(&serial) && watch.conflict.is_none() {
                    watch.conflict = Some("it changes an item after yielding it".into());
                }
                let a = attr.unwrap_or(WHOLE);
                if serial <= watch.start && !watch.attrs.iter().any(|(s, n)| *s == serial && n == a)
                {
                    watch.attrs.push((serial, a.to_owned()));
                }
            } else if watch.reads.contains(&serial) || watch.attrs.iter().any(|(s, _)| *s == serial)
            {
                cut.push(watch.id);
            }
        }
        // The new value is known again.
        if let Some(list) = w.pending.get_mut(&serial) {
            match attr {
                Some(a) => list.retain(|(n, _)| n != a),
                None => list.retain(|(n, _)| n == WHOLE),
            }
            if list.is_empty() {
                w.pending.remove(&serial);
            }
        }
        ahead
    });
    if let Some(why) = ahead {
        hit_for(&why);
    }
    for id in cut {
        invalidate(id, "the code reading it changed state it reads");
    }
}

/// A change to module state (a global rebound): generators being read
/// may depend on it.
pub fn global_write() {
    WRITES.with(|w| w.set(w.get() + 1));
    if !active() {
        return;
    }
    let mut cut = Vec::new();
    WATCHES.with(|w| {
        if let Ok(mut w) = w.try_borrow_mut() {
            for watch in w.list.iter_mut() {
                if watch.running {
                    watch
                        .conflict
                        .get_or_insert_with(|| "it changes module state".into());
                } else {
                    cut.push(watch.id);
                }
            }
        }
    });
    for id in cut {
        invalidate(id, "the code reading it changed module state");
    }
}

/// Start watching a generator body about to run.
pub fn start(symbol: &str) -> u64 {
    let start = SERIAL.with(Cell::get);
    ACTIVE.with(|a| a.set(true));
    WATCHES.with(|w| {
        let mut w = w.borrow_mut();
        w.next += 1;
        let id = w.next;
        w.list.push(Watch {
            id,
            start,
            running: true,
            symbol: symbol.to_owned(),
            reads: HashSet::default(),
            attrs: Vec::new(),
            conflict: None,
            yielded: HashSet::default(),
            generator: None,
        });
        id
    })
}

/// A value the watched generator yields: containers in it must not change
/// afterwards.
pub fn yielded(id: u64, serials: impl IntoIterator<Item = u64>) {
    WATCHES.with(|w| {
        if let Some(watch) = w.borrow_mut().list.iter_mut().find(|x| x.id == id) {
            watch.yielded.extend(serials);
        }
    });
}

/// The body finished: why running it ahead of time may differ from Python
/// (the watch is then dropped), or `None` when the watch goes on until the
/// generator is exhausted.
pub fn stop(id: u64) -> Option<String> {
    let conflict = WATCHES.with(|w| {
        let mut w = w.borrow_mut();
        let i = w.list.iter().position(|x| x.id == id)?;
        let watch = &mut w.list[i];
        watch.running = false;
        watch.yielded.clear();
        match watch.conflict.take() {
            Some(c) => {
                w.list.remove(i);
                Some(c)
            }
            None => None,
        }
    });
    refresh_active();
    conflict
}

/// Whether the finished body read and changed nothing other code may
/// change or read.
pub fn alone(id: u64) -> bool {
    WATCHES.with(|w| {
        w.borrow()
            .list
            .iter()
            .find(|x| x.id == id)
            .is_none_or(|x| x.reads.is_empty() && x.attrs.is_empty())
    })
}

/// The generator object of a watch that goes on; the attributes it changed
/// read as unknown until it is exhausted.
pub fn attach(id: u64, generator: Weak<RefCell<GenState>>) {
    WATCHES.with(|w| {
        let mut w = w.borrow_mut();
        let w = &mut *w;
        let Some(watch) = w.list.iter_mut().find(|x| x.id == id) else {
            return;
        };
        watch.generator = Some(generator);
        let why = format!(
            "{} is a generator that changes it; Python runs it lazily, and its value before the generator is exhausted is not modeled",
            watch.symbol
        );
        for (serial, attr) in &watch.attrs {
            let list = w.pending.entry(*serial).or_default();
            if !list.iter().any(|(n, _)| n == attr) {
                list.push((attr.clone(), why.clone()));
            }
        }
    });
}

/// The generator was read to its end: its changes are all made.
pub fn finish(id: u64) {
    WATCHES.with(|w| {
        let mut w = w.borrow_mut();
        let w = &mut *w;
        let Some(i) = w.list.iter().position(|x| x.id == id) else {
            return;
        };
        let watch = w.list.remove(i);
        for change in &watch.attrs {
            // Another generator changed it too, and is not at its end.
            if w.lost.contains(change) || w.list.iter().any(|x| x.attrs.contains(change)) {
                continue;
            }
            let (serial, attr) = change;
            if let Some(list) = w.pending.get_mut(serial) {
                list.retain(|(n, _)| n != attr);
                if list.is_empty() {
                    w.pending.remove(serial);
                }
            }
        }
    });
    refresh_active();
}

/// The generator is gone before its end: what it changed stays unknown.
pub fn abandon(id: u64) {
    let _ = WATCHES.try_with(|w| {
        if let Ok(mut w) = w.try_borrow_mut()
            && let Some(i) = w.list.iter().position(|x| x.id == id)
        {
            let watch = w.list.remove(i);
            w.lost.extend(watch.attrs);
        }
    });
    let _ = ACTIVE.try_with(|_| refresh_active());
}

fn invalidate(id: u64, why: &str) {
    let generator = WATCHES.with(|w| {
        let mut w = w.borrow_mut();
        let i = w.list.iter().position(|x| x.id == id)?;
        let watch = w.list.remove(i);
        w.lost.extend(watch.attrs);
        Some((watch.generator, watch.symbol))
    });
    refresh_active();
    let Some((Some(generator), symbol)) = generator else {
        return;
    };
    if let Some(g) = generator.upgrade()
        && let Ok(mut g) = g.try_borrow_mut()
    {
        let keep = g.pos.min(g.items.len());
        g.items.truncate(keep);
        g.end = GenEnd::Unknown(format!(
            "{symbol} is a generator Python runs lazily, and {why}"
        ));
        g.watch = None;
    }
}

fn refresh_active() {
    let any = WATCHES
        .try_with(|w| {
            w.try_borrow()
                .map(|w| !w.list.is_empty() || !w.pending.is_empty())
                .unwrap_or(true)
        })
        .unwrap_or(false);
    let _ = ACTIVE.try_with(|a| a.set(any));
}

/// Why attribute `attr` of the object with `serial` is unknown because a
/// generator changed it ahead of Python.
pub fn pending(serial: u64, attr: &str) -> Option<String> {
    if !active() {
        return None;
    }
    WATCHES.with(|w| {
        w.borrow()
            .pending
            .get(&serial)
            .and_then(|l| l.iter().find(|(n, _)| n == attr).map(|(_, r)| r.clone()))
    })
}

/// Attributes of the object with `serial` unknown that way.
pub fn pending_all(serial: u64) -> Vec<(String, String)> {
    if !active() {
        return Vec::new();
    }
    WATCHES.with(|w| w.borrow().pending.get(&serial).cloned().unwrap_or_default())
}

/// Forget the watches of generators still being read (a new run). Ids
/// stay unique, and attributes left unknown by generators that were not
/// exhausted stay unknown: results of earlier runs may hold them.
pub fn reset() {
    WATCHES.with(|w| w.borrow_mut().list.clear());
    refresh_active();
    // Containers poisoned by earlier runs keep their flag (and the
    // generic reason); only this run's reads stop this run.
    POISON.with(|p| p.borrow_mut().clear());
    HIT.with(|h| *h.borrow_mut() = None);
    HIT_ANY.with(|a| a.set(false));
    NAMES.with(|n| *n.borrow_mut() = None);
}
