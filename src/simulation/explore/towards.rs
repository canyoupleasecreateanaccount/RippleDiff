//! Cases that follow a way to one changed statement.
//!
//! The rounds answer the questions about values from outside the analyzed
//! code in many combinations. A statement behind a dozen of them (`if not
//! reply.ok: raise`, `if kind == "port":`, `if row is None: return`) needs
//! one combination of thousands. Here a run answers all its questions
//! itself; how far it came on its way to the statement says which answers
//! turned it away, and the next run gives another one there.

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use anyhow::Result;

use super::{SPENT, SimEnv, answers_itself, incomparable, json, typed};
use crate::fast::HashSet;
use crate::languages::python::eval::{family_of, is_late};
use crate::languages::python::value::Value;
use crate::languages::python::way::Way;
use crate::model::{RunStatus, SideRun, TypedValue};
use crate::simulation::{ScenarioRun, ScenarioSpec, run_summary};

/// Runs that look for the way for one case, and how many of them may bring
/// nothing new.
const RUNS: usize = 60;
/// Work left for the next step, once a run came further than all before.
const FOR_A_STEP: u64 = 30_000;
const IDLE: usize = 12;
/// Cases of a round, once one came to the statement.
const CASES: usize = 8;
/// Inputs tried until then.
const INPUTS: usize = 24;

pub(super) type Answers = BTreeMap<String, bool>;

pub(super) struct Towards {
    way: Rc<Way>,
    /// The version the statement is in: 0, the old one, or 1.
    version: usize,
    /// The answers that led to the statement in an earlier case.
    found: RefCell<Answers>,
    /// The inputs of the last case, by their number, and those that led
    /// there.
    inputs: Cell<Option<usize>>,
    led: RefCell<BTreeSet<usize>>,
    /// Cases that came there and failed alike.
    failed: Cell<usize>,
    cases: Cell<usize>,
    /// The most steps a run came to.
    furthest: Cell<usize>,
    /// Whether inputs of the analyzed classes are built, and whether there
    /// are any.
    build: bool,
    objects: Cell<bool>,
    /// The questions the runs used so far.
    met: RefCell<BTreeSet<String>>,
}

/// How far the run came, how far away the answer is, which of the questions
/// it is and how many answers were changed so far.
type Order = (usize, Reverse<usize>, usize, Reverse<usize>);

/// Answers to try, and how promising they are.
struct Next {
    /// The answers of the run it goes on from, and those that are others.
    of_run: Rc<Answers>,
    turned: Vec<(String, bool)>,
    /// The questions that turned a run away with the other answer.
    settled: BTreeSet<String>,
    order: Order,
    /// How many answers earlier runs knew were changed for it.
    cost: usize,
}

impl Next {
    fn answers(&self) -> Answers {
        let mut all = (*self.of_run).clone();
        all.extend(self.turned.iter().cloned());
        all
    }
}

/// A number for an answer: those of a set, added up, stand for the set.
fn number_of(key: &str, answer: bool) -> u64 {
    let mut hash = std::hash::DefaultHasher::new();
    (key, answer).hash(&mut hash);
    hash.finish()
}

/// Whether a question asks if a value is a given one (`?kind == 'port'`),
/// with the value it is about.
fn equality(question: &str) -> Option<&str> {
    Some(question.split_once(" == ")?.0)
}

/// The inputs in the order they are tried: the first two of the round, then
/// the first one with another value of one of its parts, then the others.
pub(super) fn inputs_to_try(
    round: Vec<(usize, Vec<usize>)>,
    sizes: &[usize],
) -> Vec<(usize, Vec<usize>)> {
    let Some((_, first)) = round.first() else {
        return round;
    };
    let most = sizes.iter().copied().max().unwrap_or(0);
    let varied = (1..most).flat_map(|by| {
        let parts = (0..sizes.len()).filter(move |&d| by < sizes[d]);
        parts.map(move |d| {
            let mut v = first.clone();
            v[d] = (v[d] + by) % sizes[d];
            v
        })
    });
    let new = round.iter().map(|(k, _)| k + 1).max().unwrap_or(0);
    let mut all: Vec<(usize, Vec<usize>)> = round.iter().take(2).cloned().collect();
    for (i, v) in varied.take(2 * INPUTS).enumerate() {
        if !all.iter().any(|(_, a)| *a == v) {
            all.push((new + i, v));
        }
    }
    for (k, v) in &round {
        if !all.iter().any(|(_, a)| a == v) {
            all.push((*k, v.clone()));
        }
    }
    all
}

impl Towards {
    /// `known`: the answers that led to another statement of the function.
    /// `build`: whether inputs of classes of the analyzed code are objects of
    /// them; else they stand for any value.
    pub(super) fn new(way: Rc<Way>, version: usize, known: Answers, build: bool) -> Towards {
        Towards {
            way,
            version,
            build,
            objects: Cell::new(false),
            met: RefCell::default(),
            found: RefCell::new(known),
            inputs: Cell::new(None),
            led: RefCell::default(),
            failed: Cell::new(0),
            cases: Cell::new(0),
            furthest: Cell::new(0),
        }
    }

    /// The number of the inputs the next case is run with: new ones until
    /// some led to the statement, then in turn those that did and new ones.
    pub(super) fn next_inputs(&self) -> Option<usize> {
        let led = self.led.borrow();
        let new = self.inputs.get().map_or(0, |i| i + 1);
        let next = if led.is_empty() {
            let over = super::past_deadline() || super::share_used_up();
            (new < INPUTS && self.failed.get() < CASES && !over).then_some(new)
        } else {
            let turn = self.cases.get();
            self.cases.set(turn + 1);
            if turn + 1 >= CASES {
                None
            } else if turn.is_multiple_of(2) {
                return led.iter().nth(turn / 2 % led.len()).copied();
            } else {
                Some(new)
            }
        };
        if next.is_some() {
            self.inputs.set(next);
        }
        next
    }

    /// Asked about an input of a class of the analyzed code.
    pub(super) fn builds_objects(&self) -> bool {
        self.objects.set(true);
        self.build
    }

    pub(super) fn has_objects(&self) -> bool {
        self.objects.get()
    }

    pub(super) fn found(&self) -> Answers {
        self.found.borrow().clone()
    }

    pub(super) fn furthest(&self) -> usize {
        self.furthest.get()
    }

    /// The step no run came to.
    pub(super) fn stuck_at(&self) -> Option<usize> {
        self.way.step(self.furthest.get())
    }

    /// Runs `current` with answers that lead to the statement, and makes
    /// them stubs of the case. A run that does not get there stays as it is.
    pub(super) fn find(
        &self,
        run: &mut ScenarioRun,
        current: &mut ScenarioSpec,
        stub_values: &mut BTreeMap<String, TypedValue>,
        stub_raw: &mut BTreeMap<String, Value>,
        (before, after): (&dyn SimEnv, &dyn SimEnv),
        case: u64,
    ) -> Result<()> {
        let Some(stubs) = self.search(current, stub_raw, (before, after), case)? else {
            return Ok(());
        };
        for (key, v) in stubs {
            current.stubs.insert(key.clone(), json(&v));
            stub_values.insert(key.clone(), typed(&v));
            stub_raw.insert(key, v);
        }
        *run = run_summary(current, before, after)?;
        SPENT.with(|s| s.set(s.get() + run.before.steps + run.after.steps));
        Ok(())
    }

    /// Stubs that lead to the statement.
    fn search(
        &self,
        current: &ScenarioSpec,
        stub_raw: &BTreeMap<String, Value>,
        (before, after): (&dyn SimEnv, &dyn SimEnv),
        case: u64,
    ) -> Result<Option<BTreeMap<String, Value>>> {
        let ended = |r: &SideRun| matches!(r.status, RunStatus::Value | RunStatus::Error);
        let mut open = vec![Next {
            of_run: Rc::new(self.found.borrow().clone()),
            turned: Vec::new(),
            settled: BTreeSet::new(),
            order: Default::default(),
            cost: 0,
        }];
        let mut seen: HashSet<u64> = HashSet::default();
        let (mut furthest, mut idle) = (0, 0);
        // What led there, when both versions fail alike there: a value made
        // up for something else, as a rule. Something better is looked for.
        let mut failing: Option<BTreeMap<String, Value>> = None;
        for _ in 0..RUNS {
            // The most promising one, the earliest of equals.
            let Some(i) = (0..open.len()).max_by_key(|&i| (open[i].order, Reverse(i))) else {
                break;
            };
            let next = open.swap_remove(i);
            let (reached, .., Reverse(changed)) = next.order;
            let given = next.answers();
            let mut asked = current.clone();
            for (key, answer) in &given {
                asked.stubs.insert(key.clone(), json(&Value::Bool(*answer)));
            }
            let mut machine = BTreeMap::new();
            let r = answers_itself(&mut asked, &mut machine, (before, after), case)?;
            let side = [&r.before, &r.after][self.version];
            let progress = &side.on_way;
            // Every answer the runs used, in the order they were asked.
            let made: BTreeMap<&String, bool> = [&r.before, &r.after]
                .iter()
                .flat_map(|r| &r.made_answers)
                .map(|(k, a)| (k, *a))
                .collect();
            let answer_to = |key: &String| {
                (given.get(key).copied())
                    .or_else(|| made.get(key).copied())
                    .or_else(|| match stub_raw.get(key) {
                        Some(Value::Bool(b)) => Some(*b),
                        _ => None,
                    })
                    // What is one value is not another one.
                    .or_else(|| {
                        let about = Some(equality(key)?);
                        let given = given.iter().map(|(k, a)| (k, *a));
                        let mut all = given.chain(made.iter().map(|(k, a)| (*k, *a)));
                        all.any(|(k, a)| a && equality(k) == about).then_some(false)
                    })
            };
            // The answers that led as far as this run came.
            let led = side.questions.iter().take(progress.answered);
            let mut so_far = given.clone();
            so_far.retain(|k, _| !k.starts_with('?'));
            so_far.extend(led.filter_map(|(k, _)| Some((k.clone(), answer_to(k)?))));
            let there = progress.steps == self.way.len()
                && ended(&r.before)
                && ended(&r.after)
                && !incomparable(&r);
            if there || progress.steps > self.furthest.get() {
                super::extend_share(FOR_A_STEP);
                self.furthest.set(progress.steps);
                *self.found.borrow_mut() = so_far;
            }
            if there {
                let questions = [&r.before, &r.after];
                let questions = questions.iter().flat_map(|r| &r.questions);
                let mut stubs: BTreeMap<String, Value> = questions
                    .filter_map(|(k, _)| Some((k.clone(), Value::Bool(answer_to(k)?))))
                    .collect();
                let given = given.iter().filter(|(k, _)| !k.starts_with('?'));
                stubs.extend(given.map(|(k, a)| (k.clone(), Value::Bool(*a))));
                stubs.extend(machine);
                if !fail_alike(&r) {
                    self.led.borrow_mut().extend(self.inputs.get());
                    return Ok(Some(stubs));
                }
                failing.get_or_insert(stubs);
            }
            let mut ever = self.met.borrow_mut();
            let known = ever.len();
            // An endless loop asks something new in each pass.
            let used = || progress.used.iter().filter(|k| !is_late(k));
            ever.extend(used().cloned());
            let asked = side.questions.iter().map(|(k, _)| k);
            ever.extend(asked.filter(|k| !is_late(k)).cloned());
            if progress.steps > furthest || ever.len() > known {
                furthest = furthest.max(progress.steps);
                idle = 0;
            } else {
                idle += 1;
            }
            if idle > IDLE || super::past_deadline() || super::share_used_up() {
                break;
            }
            // What the run used since its last step turned it away; if none
            // of that did, what it knew before.
            let earlier = side.questions.iter().take(progress.answered);
            let earlier = earlier
                .map(|(k, _)| k)
                .filter(|k| !progress.used.contains(k) && !is_late(k));
            let turns = (used().map(|k| (k, true))).chain(earlier.map(|k| (k, false)));
            let mut all: Answers = given.clone();
            for (key, _) in [&r.before, &r.after].iter().flat_map(|r| &r.questions) {
                if let Some(a) = answer_to(key).filter(|_| !is_late(key)) {
                    all.insert(key.clone(), a);
                }
            }
            let number = (all.iter()).fold(0u64, |n, (k, a)| n.wrapping_add(number_of(k, *a)));
            let all = Rc::new(all);
            // The values the run said to be a given one.
            let mut are: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
            for (key, _) in all.iter().filter(|(_, a)| **a) {
                if let Some(about) = equality(key) {
                    are.entry(about).or_default().push(key);
                }
            }
            // An answer that lets the run pass one step may need other ones
            // before it: the run that gives it counts as having come as far.
            let reached_before = reached;
            let reached = reached.max(progress.steps);
            // The questions about the calls at one place (`row.get()#7`) with
            // the same answer.
            let mut families: BTreeMap<(String, bool), Vec<&String>> = BTreeMap::new();
            for (key, _) in side.questions.iter().filter(|(k, _)| k.contains('#')) {
                if let Some(answer) = answer_to(key) {
                    families
                        .entry((family_of(key), answer))
                        .or_default()
                        .push(key);
                }
            }
            families.retain(|_, keys| keys.len() > 1);
            for (at, (key, since)) in turns.enumerate() {
                if next.settled.contains(key) || next.turned.iter().any(|(k, _)| k == key) {
                    continue;
                }
                let Some(answer) = answer_to(key) else {
                    continue;
                };
                let mut turned = vec![(key.clone(), !answer)];
                // One value is one thing.
                if !answer && let Some(about) = equality(key) {
                    let others = are.get(about).into_iter().flatten();
                    let others = others.filter(|other| **other != key);
                    turned.extend(others.map(|other| ((*other).clone(), false)));
                }
                let family = families.get(&(family_of(key), answer));
                let together: Option<Vec<(String, bool)>> =
                    family.map(|keys| keys.iter().map(|k| ((*k).clone(), !answer)).collect());
                let alone = usize::from(together.is_some());
                for (one, turned) in together
                    .into_iter()
                    .map(|t| (0, t))
                    .chain([(alone, turned)])
                {
                    let mut which = number;
                    for (key, answer) in &turned {
                        if let Some(was) = all.get(key) {
                            which = which.wrapping_sub(number_of(key, *was));
                        }
                        which = which.wrapping_add(number_of(key, *answer));
                    }
                    if !seen.insert(which) {
                        continue;
                    }
                    let mut settled = next.settled.clone();
                    if since {
                        settled.insert(key.clone());
                    }
                    // Nearer questions first, in the steps since and in the
                    // calls that are open there; then those earlier runs knew.
                    let known = one + usize::from(given.contains_key(key));
                    let cost = known
                        + if progress.steps > reached_before {
                            0
                        } else {
                            next.cost
                        };
                    let far = (progress.asked.get(key))
                        .map_or(0, |(step, depth)| progress.steps - step + depth);
                    open.push(Next {
                        of_run: all.clone(),
                        turned,
                        settled,
                        cost,
                        order: (reached, Reverse(3 * cost + far), at, Reverse(changed + 1)),
                    });
                }
            }
        }
        self.failed
            .set(self.failed.get() + usize::from(failing.is_some()));
        Ok(failing)
    }
}

/// Whether both versions end with the same error.
fn fail_alike(r: &ScenarioRun) -> bool {
    let failed = |r: &SideRun| r.status == RunStatus::Error;
    failed(&r.before) && failed(&r.after) && r.before.reason == r.after.reason
}
