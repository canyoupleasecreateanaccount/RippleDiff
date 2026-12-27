//! Value and control impact (SDD §7.3, steps 3-4): forward traversal from
//! the returns of a changed function over DEF_USE, CONTROL_DEP,
//! RETURN_TO_CALL and ARG_TO_PARAM edges.
//!
//! Argument binding is slot-aware: a value that enters a call as `args[1]`
//! continues only into the parameter bound to `args[1]`, and comes back to
//! the call's consumers only through the callee's returns. When the callee
//! is outside the modeled code, the call's result is assumed to possibly
//! depend on its arguments (POSSIBLE) and the call is marked as a boundary.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use super::parts::{Divided, Parts, is_long};
use crate::model::{EdgeKind, NodeKind, Resolution, Span};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FlowNodeInfo {
    /// Symbol of the owning function.
    pub function: String,
    pub kind: NodeKind,
    pub label: String,
    pub expression: String,
    pub span: Span,
    pub path: String,
    pub key: u64,
    /// Call nodes only: (slot, span) of each argument.
    pub args: Vec<(String, Span)>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FlowLink {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    pub slot: Option<String>,
    pub resolution: Resolution,
}

/// Why the flow does not follow a write of a value (see
/// `FlowGraph::escapes`): what its readers may be that the flow cannot see.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WriteGap {
    /// Into an object the code got some other way (`f()[k] = v`,
    /// `rows[i][k] = v` on an object from elsewhere).
    OtherObject,
    /// Into what a call returned, which may be an object other code holds.
    CallResult,
    /// Into the object a parameter gives, when a caller passes an object
    /// from elsewhere or not every caller is known.
    Parameter,
    /// Into a module-level name read in a way the flow does not see
    /// (through the module, `globals()`, at module level) or that may hold
    /// an object from elsewhere.
    ModuleName,
    /// Into a name of an enclosing function read in a way the flow does
    /// not see.
    Enclosing,
    /// An attribute also read outside functions (at module level, in a
    /// class body) or where the flow does not record reads.
    ReadElsewhere,
    /// An attribute read through other objects more often than the flow
    /// follows (by its name alone, more than 20 times).
    ManyReaders,
    /// An attribute in code that reads attributes by a computed name
    /// (`getattr(obj, name)`) the flow does not follow.
    ComputedName,
    /// A dunder attribute (`__dict__`, `__class__`).
    Dunder,
    /// The object an attribute holds, or an object in it, which other code
    /// may hold too.
    SharedObject,
    /// A property, whose setter or getter may run code.
    Property,
    /// An attribute of a class with attribute hooks (`__getattr__`,
    /// `__setattr__`) or one read by computed name.
    AttributeHooks,
}

impl WriteGap {
    /// What the writes of this kind are, in a sentence's middle.
    pub fn describe(self) -> &'static str {
        match self {
            WriteGap::OtherObject => "into objects the code got from elsewhere",
            WriteGap::CallResult => "into what a call returned",
            WriteGap::Parameter => "into a parameter's object a caller got from elsewhere",
            WriteGap::ModuleName => "into module-level names read in ways the flow does not see",
            WriteGap::Enclosing => "into names of an enclosing function",
            WriteGap::ReadElsewhere => "to attributes also read outside functions",
            WriteGap::ManyReaders => "to attributes read through many other objects",
            WriteGap::ComputedName => "to attributes where code reads attributes by computed name",
            WriteGap::Dunder => "to dunder attributes",
            WriteGap::SharedObject => "into objects attributes hold that other code may hold too",
            WriteGap::Property => "to properties",
            WriteGap::AttributeHooks => "to attributes of classes with attribute hooks",
        }
    }
}

/// An item store into what calls returned (`d = f(x)`, `d[k] = v`).
#[derive(Debug, Clone, Default)]
pub struct HeldWrite {
    /// The write node.
    pub write: String,
    /// The nodes of the values written.
    pub values: Vec<String>,
    /// The call nodes whose results the object may be.
    pub calls: BTreeSet<String>,
}

/// Serialized (in a slice bundle) without links: simulation needs nodes,
/// functions and incompleteness only.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct FlowGraph {
    pub nodes: BTreeMap<String, FlowNodeInfo>,
    #[serde(skip)]
    pub links: Vec<FlowLink>,
    /// Function symbol -> reasons its flow is not fully modeled.
    pub incomplete: BTreeMap<String, BTreeSet<String>>,
    /// Functions with a flow model.
    pub functions: BTreeSet<String>,
    /// Call nodes with no modeled callee (external, class, unresolved).
    pub opaque_calls: BTreeSet<String>,
    /// Value nodes written to an attribute or item (see `FunctionFlow`).
    #[serde(skip)]
    pub escapes: BTreeSet<String>,
    /// Why the flow does not follow each of `escapes`, where known.
    #[serde(skip)]
    pub escape_kinds: BTreeMap<String, WriteGap>,
    /// Values a method adds to an object (`rows.append(v)`) the flow does
    /// not follow otherwise: a write when the analyzed code holds the
    /// object, a call of other code when it came from there.
    #[serde(skip)]
    pub added_escapes: BTreeSet<String>,
    /// Value nodes written to an attribute that are followed to every read
    /// of an attribute of that name: the object's class is not known, or
    /// code outside the analyzed code may read the attribute too.
    #[serde(skip)]
    pub by_name: BTreeSet<String>,
    /// Value nodes the flow builder stopped at, followed to the reads of
    /// the written object through the analyzed code's references to it.
    #[serde(skip)]
    pub by_reference: BTreeSet<String>,
    /// Exceptions raised with the values they are made of: where they are
    /// caught is not followed.
    #[serde(skip)]
    pub raised: BTreeSet<String>,
    /// Functions and classes handed around as values whose calls were not
    /// all found while `by_reference` was followed.
    #[serde(skip)]
    pub calls_missing: BTreeSet<String>,
    /// Nodes that only pass a value on: links through them stand for links
    /// from each of their sources to each of their targets (writes into
    /// attributes to reads of attributes by computed name). Not reached.
    #[serde(skip)]
    pub hubs: BTreeSet<String>,
    /// Writes into the object a parameter gives (write node, parameter
    /// node), to follow back to the callers' arguments.
    #[serde(skip)]
    pub param_writes: Vec<(String, String)>,
    /// Those of `param_writes` followed back: into the objects of the
    /// callers' arguments (see `Walker`).
    #[serde(skip)]
    pub given_back: GivenBack,
    /// Those of `param_writes` made by a method that adds items
    /// (`d.append(v)`): not escapes when they cannot be followed back.
    #[serde(skip)]
    pub added_writes: BTreeSet<String>,
    /// Item stores into what calls returned: escapes unless each call
    /// returns a new container.
    #[serde(skip)]
    pub held_writes: Vec<HeldWrite>,
    /// Arguments (call node, slot) that are the name of an object no other
    /// code holds before the call, with the parameter that gave it.
    #[serde(skip)]
    pub owned_args: BTreeMap<(String, String), Option<String>>,
    /// Node ids by function, built on first use once the graph is complete.
    #[serde(skip)]
    by_function: std::sync::OnceLock<crate::fast::HashMap<String, Vec<String>>>,
    /// Resolved argument links (indexes into `links`) by the function of
    /// the call site, built on first use once the graph is complete.
    #[serde(skip)]
    args_by_function: std::sync::OnceLock<crate::fast::HashMap<String, Vec<usize>>>,
    /// A number of its own, given on first use once the graph is complete
    /// (see `serial`).
    #[serde(skip)]
    serial: std::sync::OnceLock<u64>,
}

/// `inner` lies within `outer` (same file assumed).
pub fn span_contains(outer: &Span, inner: &Span) -> bool {
    (outer.start_line, outer.start_column) <= (inner.start_line, inner.start_column)
        && (inner.end_line, inner.end_column) <= (outer.end_line, outer.end_column)
}

/// What functions put into the objects their parameters give.
#[derive(Debug, Default)]
pub struct GivenBack {
    /// (write node, parameter node)
    pub writes: BTreeSet<(String, String)>,
    /// By parameter node: a call that gives it an object of its own, and
    /// the node that made the object or the parameter it came by.
    pub calls: BTreeMap<String, BTreeSet<(String, Object)>>,
    /// Parameters with an object as their default: the same one at every
    /// call that does not give another.
    pub defaults: BTreeSet<String>,
    /// The links from the writes to the callers' objects these stand for.
    pub links: BTreeSet<FlowLink>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Object {
    Made(String),
    Given(String),
}

impl FlowGraph {
    /// Adds `node` to `escapes`, for the first reason given.
    pub fn escape(&mut self, node: String, kind: WriteGap) {
        self.escape_kinds.entry(node.clone()).or_insert(kind);
        self.escapes.insert(node);
    }

    /// Adds links to a complete graph.
    pub fn add_links(&mut self, links: impl IntoIterator<Item = FlowLink>) {
        for l in links {
            self.given_back.links.remove(&l);
            self.links.push(l);
        }
        self.links.sort();
        self.links.dedup();
        // Indexes into `links`.
        self.args_by_function = std::sync::OnceLock::new();
    }

    /// A number no other complete graph of the process has: what is computed
    /// from two graphs is kept under theirs.
    pub fn serial(&self) -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        *self
            .serial
            .get_or_init(|| NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    /// The nodes of one function, in id order. Simulation asks this for
    /// every run, so the grouping is computed once.
    pub fn nodes_of<'g>(
        &'g self,
        function: &str,
    ) -> impl Iterator<Item = (&'g String, &'g FlowNodeInfo)> + 'g {
        let index = self.by_function.get_or_init(|| {
            let mut m: crate::fast::HashMap<String, Vec<String>> = crate::fast::HashMap::default();
            for (id, n) in &self.nodes {
                m.entry(n.function.clone()).or_default().push(id.clone());
            }
            m
        });
        index
            .get(function)
            .into_iter()
            .flatten()
            .filter_map(move |id| self.nodes.get_key_value(id))
    }

    /// The resolved links from arguments of calls made in `function` to
    /// the parameters that receive them. Simulation asks this for many
    /// parameters, so the grouping is computed once.
    pub fn arg_links_of<'g>(&'g self, function: &str) -> impl Iterator<Item = &'g FlowLink> + 'g {
        let index = self.args_by_function.get_or_init(|| {
            let mut m: crate::fast::HashMap<String, Vec<usize>> = crate::fast::HashMap::default();
            for (i, link) in self.links.iter().enumerate() {
                if link.kind != EdgeKind::ArgToParam || link.resolution != Resolution::Resolved {
                    continue;
                }
                if let Some(site) = self.nodes.get(&link.from) {
                    m.entry(site.function.clone()).or_default().push(i);
                }
            }
            m
        });
        index
            .get(function)
            .into_iter()
            .flatten()
            .filter_map(move |&i| self.links.get(i))
    }

    pub fn returns_of(&self, function: &str) -> Vec<String> {
        self.nodes_of(function)
            .filter(|(_, n)| n.kind == NodeKind::Return)
            .map(|(id, _)| id.clone())
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct Reached {
    pub distance: u32,
    pub resolution: Resolution,
    pub boundary: bool,
    /// Reached as a value (not only as the result slot of a call whose
    /// result nobody uses).
    pub via_value: bool,
}

pub struct Traversal {
    pub reached: BTreeMap<String, Reached>,
    /// The returns that give the value to any caller of their function: it
    /// did not come through a parameter from a call the graph has.
    pub to_callers: BTreeSet<String>,
    pub truncated: bool,
}

pub fn traverse(g: &FlowGraph, seeds: &[String], max_nodes: usize) -> Traversal {
    Walker::new(g).walk(seeds, max_nodes, &mut |_| None)
}

/// A graph with its links by the node they leave.
pub struct Walker<'g> {
    g: &'g FlowGraph,
    names: Names,
    /// Links by the number of the node they start at.
    out: Vec<Links>,
    /// Nodes whose links are not divided into parts yet.
    changed: Vec<u32>,
    /// Links added to those of the graph, and the lists `walk` was given.
    more: HashMap<u32, Rc<Links>>,
    lists: HashMap<usize, (LinkList, Rc<Links>)>,
    parts: Parts<Link>,
    info: Vec<Option<Info>>,
    /// Numbers of the functions of the nodes, and which are returns.
    functions: HashMap<&'g str, u32>,
    function_of: Vec<(u32, bool)>,
    /// The calls (nodes) each function returns to, and those functions.
    returns_to: HashSet<(u32, u32)>,
    returning: HashSet<u32>,
    /// The calls that give each parameter (node) its value.
    gives: HashSet<(u32, u32)>,
    /// Calls the graph has no function for that got one since.
    found: HashSet<u32>,
}

/// No function of the graph.
const NOWHERE: u32 = u32::MAX;

/// A place a value gets to: a node, the slot it was entered through, and
/// the parameter it came into the function by (its number and 1), or 0 when
/// it came another way, and goes back to any caller.
#[derive(Clone, Copy)]
struct Place {
    at: u32,
    slot: u32,
    way: u32,
    resolution: Resolution,
    /// How far from the parameter, and how well known the links from there.
    inner: (u32, Resolution),
}

/// What is known of a value that comes in by a parameter.
#[derive(Default)]
struct Entered {
    /// The calls it came from, and where they were reached.
    calls: Vec<(Place, u32)>,
    came: Met<(u32, u32)>,
    /// The links it goes back to callers by.
    outs: Vec<Out>,
    goes: Met<(u32, u32, u32)>,
}

/// Keys met so far: a few are looked through, more are hashed.
struct Met<K> {
    few: Vec<K>,
    many: HashSet<K>,
}

impl<K> Default for Met<K> {
    fn default() -> Self {
        Met {
            few: Vec::new(),
            many: HashSet::default(),
        }
    }
}

impl<K: Copy + Eq + std::hash::Hash> Met<K> {
    const FEW: usize = 16;

    /// Whether the key is a new one.
    fn add(&mut self, key: K) -> bool {
        if !self.many.is_empty() {
            return self.many.insert(key);
        }
        if self.few.contains(&key) {
            return false;
        }
        self.few.push(key);
        if self.few.len() > Self::FEW {
            self.many.extend(self.few.drain(..));
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Out {
    link: Link,
    /// How far from the parameter, and how well known the links from there.
    inner: (u32, Resolution),
    /// The parameter in whose object it goes; none: it is returned.
    object: Option<u32>,
}

impl Out {
    /// The place after it for a value that came in from a call (and the
    /// distance), when it may go there.
    fn after(
        &self,
        (call, dist): (Place, u32),
        gives: &HashSet<(u32, u32)>,
    ) -> Option<(u32, Place)> {
        let l = &self.link;
        let through = match l.call {
            0 => l.to,
            c => c - 1,
        };
        let known = call.resolution.max(self.inner.1);
        let place = Place {
            at: l.to,
            slot: l.slot,
            way: call.way,
            resolution: known,
            inner: (call.inner.0 + self.inner.0, call.inner.1.max(self.inner.1)),
        };
        let dist = dist + self.inner.0;
        if through == call.at {
            return Some((dist, place));
        }
        // Another call gave the object (`partial(fill, rows)(x)`).
        let other = self.object.is_some_and(|p| !gives.contains(&(p, call.at)));
        other.then_some((dist, Place { way: 0, ..place }))
    }
}

/// Before the id of a parameter: what the function put into its object.
const PUT: &str = "put:";
/// In place of a call: none of those that give the parameter an object.
const NO_CALL: &str = "";

impl Entered {
    /// Whether the link is another one than those known.
    fn add(&mut self, out: Out) -> bool {
        let new = self.goes.add((out.link.to, out.link.slot, out.link.call));
        if new {
            self.outs.push(out);
        }
        new
    }
}

/// Numbers for node ids and argument slots: comparing the texts takes most
/// of the time of a traversal. Slot 0 is none.
#[derive(Clone, Default)]
struct Names {
    ids: HashMap<Rc<str>, u32>,
    list: Vec<Rc<str>>,
    slots: HashMap<String, u32>,
}

impl Names {
    fn node(&mut self, id: &str) -> u32 {
        if let Some(n) = self.ids.get(id) {
            return *n;
        }
        let n = self.list.len() as u32;
        let id: Rc<str> = id.into();
        self.list.push(id.clone());
        self.ids.insert(id, n);
        n
    }

    fn slot(&mut self, slot: Option<&str>) -> u32 {
        let Some(slot) = slot else {
            return 0;
        };
        if let Some(n) = self.slots.get(slot) {
            return *n;
        }
        let n = self.slots.len() as u32 + 1;
        self.slots.insert(slot.to_owned(), n);
        n
    }

    fn link(&mut self, l: &FlowLink) -> Link {
        Link {
            to: self.node(&l.to),
            slot: self.slot(l.slot.as_deref()),
            kind: l.kind,
            resolution: l.resolution,
            call: 0,
        }
    }
}

/// Links that several nodes may share.
pub type LinkList = Rc<Vec<FlowLink>>;

/// What the nodes that stand for a part of long lists are called, after the
/// prefix of the side.
const SHARED_READS: &str = ":hub:shared-reads:";

/// What is written into an object nothing is known of is read at thousands
/// of places, mostly the same ones for every such write: hundreds of writes
/// with links to each of them are millions of links. The parts that long
/// lists have in common are kept once, each behind a hub (see
/// `FlowGraph::hubs`).
#[derive(Default)]
pub struct SharedLinks {
    parts: Parts<(String, Option<String>)>,
    /// By the numbers of the parts.
    lists: Vec<(String, LinkList)>,
}

impl SharedLinks {
    /// The links of a node, the parts of a long list through hubs.
    pub fn share(&mut self, links: Vec<FlowLink>) -> LinkList {
        let Some(from) = links.first().map(|l| l.from.clone()) else {
            return LinkList::default();
        };
        let of_any = |l: &FlowLink| {
            l.from == from && l.kind == EdgeKind::DefUse && l.resolution == Resolution::Possible
        };
        if !is_long(links.iter().filter(|l| of_any(l)).count()) {
            return Rc::new(links);
        }
        let side = from.split(':').next().unwrap_or_default();
        let (reads, mut out): (Vec<_>, Vec<_>) = links.into_iter().partition(of_any);
        let places: Vec<_> = reads.into_iter().map(|l| (l.to, l.slot)).collect();
        let link = |from: &str, to: &str, slot: &Option<String>| FlowLink {
            from: from.to_owned(),
            to: to.to_owned(),
            kind: EdgeKind::DefUse,
            slot: slot.clone(),
            resolution: Resolution::Possible,
        };
        for (part, number) in self.parts.divide(&places, |_| true).of(&places) {
            let Some(number) = number.map(|n| n as usize) else {
                out.extend(part.iter().map(|(to, slot)| link(&from, to, slot)));
                continue;
            };
            if number == self.lists.len() {
                let hub = format!("{side}{SHARED_READS}{number}");
                let of_hub = part.iter().map(|(to, slot)| link(&hub, to, slot));
                let of_hub = Rc::new(of_hub.collect());
                self.lists.push((hub, of_hub));
            }
            out.push(link(&from, &self.lists[number].0, &None));
        }
        out.sort();
        Rc::new(out)
    }

    /// The links of a hub made here.
    pub fn of(&self, id: &str) -> Option<&LinkList> {
        let (_, number) = id.split_once(SHARED_READS)?;
        let (hub, links) = self.lists.get(number.parse::<usize>().ok()?)?;
        (hub == id).then_some(links)
    }
}

/// Whether a node is a hub of `SharedLinks`.
fn is_shared(id: &str) -> bool {
    let at = id.find(':').unwrap_or_default();
    id[at..].starts_with(SHARED_READS)
}

/// The links that leave a node.
#[derive(Default)]
struct Links {
    list: Vec<Link>,
    parts: Divided,
}

impl Links {
    fn divide(&mut self, parts: &mut Parts<Link>) {
        // Links that lead to the same places from wherever they start.
        let shared = |l: &Link| l.kind == EdgeKind::DefUse && l.resolution != Resolution::Resolved;
        self.parts = parts.divide(&self.list, shared);
    }

    fn parts(&self) -> impl Iterator<Item = (&[Link], Option<u32>)> {
        self.parts.of(&self.list)
    }
}

/// What a walk asks of a node.
#[derive(Clone, Copy)]
struct Info {
    hub: bool,
    /// The parameter into whose object the function put the value.
    object: Option<u32>,
    call: bool,
    opaque: bool,
}

/// Where a walk came to, by the numbers of the nodes.
pub struct Walked {
    pub reached: Vec<(u32, Reached)>,
    to_callers: BTreeSet<u32>,
    pub truncated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Link {
    to: u32,
    slot: u32,
    kind: EdgeKind,
    resolution: Resolution,
    /// The call a value goes back through, when it is not `to`: its number
    /// and 1.
    call: u32,
}

impl<'g> Walker<'g> {
    pub fn new(g: &'g FlowGraph) -> Walker<'g> {
        let mut w = Walker {
            g,
            names: Names::default(),
            out: Vec::new(),
            changed: Vec::new(),
            more: HashMap::default(),
            lists: HashMap::default(),
            parts: Parts::default(),
            info: Vec::new(),
            functions: HashMap::default(),
            function_of: Vec::new(),
            returns_to: HashSet::default(),
            returning: HashSet::default(),
            gives: HashSet::default(),
            found: HashSet::default(),
        };
        let back = &g.given_back;
        w.add(g.links.iter().filter(|l| !back.links.contains(*l)));
        for (write, param) in &back.writes {
            w.put(write, &format!("{PUT}{param}"), None);
        }
        for param in &back.defaults {
            w.put(&format!("{PUT}{param}"), param, Some(NO_CALL));
        }
        for (param, calls) in &back.calls {
            let from = format!("{PUT}{param}");
            for (call, object) in calls {
                match object {
                    Object::Made(node) => w.put(&from, node, Some(call)),
                    Object::Given(param) => w.put(&from, &format!("{PUT}{param}"), Some(call)),
                }
            }
        }
        w
    }

    /// A step of what a function puts into an object it was given; with
    /// `call`, to the caller that gave it.
    fn put(&mut self, from: &str, to: &str, call: Option<&str>) {
        let (from, to) = (self.names.node(from), self.names.node(to));
        let call = call.map_or(0, |c| self.names.node(c) + 1);
        let (kind, resolution) = match call {
            0 => (EdgeKind::DefUse, Resolution::Resolved),
            _ => (EdgeKind::ReturnToCall, Resolution::Possible),
        };
        self.leaving(from).push(Link {
            to,
            slot: 0,
            kind,
            resolution,
            call,
        });
        self.place_nodes();
    }

    fn leaving(&mut self, from: u32) -> &mut Vec<Link> {
        let from = from as usize;
        if self.out.len() <= from {
            self.out.resize_with(from + 1, Links::default);
        }
        let long = is_long(self.out[from].list.len() + 1);
        if long && self.changed.last() != Some(&(from as u32)) {
            self.changed.push(from as u32);
        }
        &mut self.out[from].list
    }

    /// Adds links to those of a node.
    pub fn add_list(&mut self, from: &str, links: &LinkList) {
        let from = self.names.node(from);
        let list = self.numbered(links);
        self.returned_by(from, &list.list);
        self.more.insert(from, list);
    }

    /// A list with the numbers of its nodes and slots.
    fn numbered(&mut self, links: &LinkList) -> Rc<Links> {
        let key = Rc::as_ptr(links) as usize;
        if let Some((_, known)) = self.lists.get(&key) {
            return known.clone();
        }
        let mut list = Links {
            list: links.iter().map(|l| self.names.link(l)).collect(),
            parts: Divided::default(),
        };
        self.place_nodes();
        list.divide(&mut self.parts);
        let list = Rc::new(list);
        // The list is kept: another one can't get its address.
        self.lists.insert(key, (links.clone(), list.clone()));
        list
    }

    /// Notes the calls a function returns to by these links of a node.
    fn returned_by(&mut self, from: u32, links: &[Link]) {
        let (function, returns) = self.function_of[from as usize];
        for l in links {
            match l.kind {
                EdgeKind::ReturnToCall if returns => {
                    self.returns_to.insert((function, l.to));
                    self.returning.insert(function);
                }
                EdgeKind::ArgToParam => {
                    self.gives.insert((l.to, from));
                }
                _ => {}
            }
        }
    }

    /// The functions of the nodes added since.
    fn place_nodes(&mut self) {
        while self.function_of.len() < self.names.list.len() {
            let id = &self.names.list[self.function_of.len()];
            let node = self.g.nodes.get(id.strip_prefix(PUT).unwrap_or(id));
            let of = match node {
                Some(n) => {
                    let next = self.functions.len() as u32;
                    let f = *self.functions.entry(n.function.as_str()).or_insert(next);
                    (f, n.kind == NodeKind::Return)
                }
                None => (NOWHERE, false),
            };
            self.function_of.push(of);
        }
    }

    /// Adds links to those of the graph.
    pub fn add<'l>(&mut self, links: impl IntoIterator<Item = &'l FlowLink>) {
        for l in links {
            let from = self.names.node(&l.from);
            let link = self.names.link(l);
            self.leaving(from).push(link);
            self.place_nodes();
            self.returned_by(from, &[link]);
        }
    }

    /// Adds the links of a call the graph has no function for.
    pub fn add_call(&mut self, call: &str, links: &[FlowLink]) {
        if !links.is_empty() {
            let call = self.names.node(call);
            self.found.insert(call);
            self.add(links);
        }
    }

    /// The number of a node.
    pub fn number(&mut self, id: &str) -> u32 {
        let n = self.names.node(id);
        self.place_nodes();
        n
    }

    /// The number of the function a node is in.
    pub fn function_at(&self, node: u32) -> Option<u32> {
        let f = self.function_of[node as usize].0;
        (f != NOWHERE).then_some(f)
    }

    fn info(&mut self, at: u32) -> Info {
        let at = at as usize;
        if self.info.len() <= at {
            self.info.resize(self.names.list.len(), None);
        }
        if let Some(known) = self.info[at] {
            return known;
        }
        let id = &*self.names.list[at];
        let kind = self.g.nodes.get(id).map(|n| n.kind);
        let info = Info {
            hub: self.g.hubs.contains(id) || is_shared(id),
            object: id
                .strip_prefix(PUT)
                .map(|p| self.names.ids.get(p).copied().unwrap_or(NOWHERE)),
            call: kind == Some(NodeKind::Callsite),
            opaque: self.g.opaque_calls.contains(id),
        };
        self.info[at] = Some(info);
        info
    }

    /// Where the links of a list lead to. The walk ends where `enough` says
    /// so of a node, by the number of its function.
    pub fn walk_from(
        &mut self,
        links: &LinkList,
        max_nodes: usize,
        enough: &mut dyn FnMut(u32, Option<u32>) -> bool,
    ) -> Walked {
        let seeds = self.targets(links);
        self.go(seeds, max_nodes, &mut |_| None, enough)
    }

    /// The nodes the links of a list lead to.
    pub fn targets(&mut self, links: &LinkList) -> Vec<u32> {
        self.numbered(links).list.iter().map(|l| l.to).collect()
    }

    /// Everything reached from the seeds; `more` gives further links from a
    /// node, asked once when it is reached first.
    ///
    /// A value a call gives to a parameter comes back from the function to
    /// that call only. One that goes on through an object, a name or a
    /// closure is a value of any call of the function that reads it.
    pub fn walk(
        &mut self,
        seeds: &[String],
        max_nodes: usize,
        more: &mut dyn FnMut(&str) -> Option<LinkList>,
    ) -> Traversal {
        let seeds: Vec<u32> = seeds.iter().map(|s| self.names.node(s)).collect();
        self.place_nodes();
        let Walked {
            reached,
            to_callers,
            truncated,
        } = self.go(seeds, max_nodes, more, &mut |_, _| false);
        let id = |at: u32| self.names.list[at as usize].to_string();
        Traversal {
            reached: reached.into_iter().map(|(at, r)| (id(at), r)).collect(),
            to_callers: to_callers.into_iter().map(id).collect(),
            truncated,
        }
    }

    fn go(
        &mut self,
        seeds: Vec<u32>,
        max_nodes: usize,
        more: &mut dyn FnMut(&str) -> Option<LinkList>,
        enough: &mut dyn FnMut(u32, Option<u32>) -> bool,
    ) -> Walked {
        #[derive(Default)]
        struct Node {
            further: Option<Rc<Links>>,
            reached: Option<Reached>,
        }
        self.changed.sort_unstable();
        self.changed.dedup();
        for from in std::mem::take(&mut self.changed) {
            self.out[from as usize].divide(&mut self.parts);
        }
        let mut nodes: HashMap<u32, Node> = HashMap::default();
        // A call entered through an argument slot follows ARG_TO_PARAM for
        // that slot only.
        let mut seen: HashSet<(u32, u32, u32)> = HashSet::default();
        // The parts of lists whose links were followed: another node with
        // them leads to the same places, later and as a value of any caller
        // too.
        let mut followed: HashSet<u32> = HashSet::default();
        let mut entered: HashMap<u32, Entered> = HashMap::default();
        let mut to_callers: BTreeSet<u32> = BTreeSet::new();
        let mut count = 0;
        // Places by their distance.
        let mut queue: Vec<Vec<Place>> = vec![
            seeds
                .iter()
                .map(|at| Place {
                    at: *at,
                    slot: 0,
                    way: 0,
                    resolution: Resolution::Resolved,
                    inner: (0, Resolution::Resolved),
                })
                .collect(),
        ];
        let push = |queue: &mut Vec<Vec<Place>>, dist: u32, place: Place| {
            if queue.len() <= dist as usize {
                queue.resize_with(dist as usize + 1, Vec::new);
            }
            queue[dist as usize].push(place);
        };
        let mut truncated = false;
        let (mut dist, mut next) = (0u32, 0usize);
        while (dist as usize) < queue.len() {
            let Some(place) = queue[dist as usize].get(next).copied() else {
                queue[dist as usize] = Vec::new();
                (dist, next) = (dist + 1, 0);
                continue;
            };
            next += 1;
            let Place {
                at,
                slot,
                way,
                resolution: res,
                inner,
            } = place;
            if !seen.insert((at, slot, way)) {
                continue;
            }
            // A value of any caller is one of this one.
            if way != 0 && seen.contains(&(at, slot, 0)) {
                continue;
            }
            let info = self.info(at);
            let out = self.out.get(at as usize).map_or(&[][..], |l| &l.list);
            // Past a link: any caller's, or as before it.
            let any = |to: u32, slot: u32, resolution: Resolution| Place {
                at: to,
                slot,
                way: 0,
                resolution,
                inner: (0, Resolution::Resolved),
            };
            if info.hub {
                let own = self.more.get(&at).cloned();
                let own = match own {
                    None if out.is_empty() => {
                        more(&self.names.list[at as usize]).map(|l| self.numbered(&l))
                    }
                    own => own,
                };
                let out = self.out.get(at as usize).map_or(&[][..], |l| &l.list);
                for l in out.iter().chain(own.iter().flat_map(|l| &l.list)) {
                    if l.kind == EdgeKind::DefUse {
                        let known = res.max(l.resolution).max(Resolution::Possible);
                        push(&mut queue, dist, any(l.to, l.slot, known));
                    }
                }
                continue;
            }
            if info.object.is_some() {
                for l in out {
                    if way == 0 {
                        push(&mut queue, dist, any(l.to, 0, res.max(l.resolution)));
                        continue;
                    }
                    let out = Out {
                        link: *l,
                        inner: (inner.0, inner.1.max(l.resolution)),
                        object: info.object,
                    };
                    let from = entered.entry(way - 1).or_default();
                    if from.add(out) {
                        for (d, p) in from.calls.iter().filter_map(|c| out.after(*c, &self.gives)) {
                            debug_assert!(d >= dist);
                            push(&mut queue, d.max(dist), p);
                        }
                    }
                }
                continue;
            }
            let node = nodes.entry(at).or_default();
            let first = node.reached.is_none();
            if first && count >= max_nodes {
                truncated = true;
                continue;
            }
            let opaque = info.opaque && !self.found.contains(&at);
            let (is_call, slotted) = (info.call, slot != 0);
            let entry = node.reached.get_or_insert(Reached {
                distance: dist,
                resolution: res,
                boundary: false,
                via_value: false,
            });
            if dist < entry.distance || (dist == entry.distance && res < entry.resolution) {
                entry.distance = dist;
                entry.resolution = res;
            }
            entry.via_value |= !is_call || slotted;
            entry.boundary |= is_call && opaque && slotted;

            let (function, returns) = self.function_of[at as usize];
            if returns && way == 0 {
                to_callers.insert(at);
            }
            if first {
                if enough(at, (function != NOWHERE).then_some(function)) {
                    truncated = true;
                    break;
                }
                count += 1;
                node.further = more(&self.names.list[at as usize]).map(|l| self.numbered(&l));
            }
            let lists = [
                self.out.get(at as usize),
                self.more.get(&at).map(Rc::as_ref),
            ];
            let lists = lists.into_iter().chain([node.further.as_deref()]).flatten();
            for (links, number) in lists.flat_map(Links::parts) {
                if let Some(number) = number {
                    // Of a call entered through an argument, see below.
                    if is_call && slotted && !opaque || !followed.insert(number) {
                        continue;
                    }
                    for l in links {
                        push(
                            &mut queue,
                            dist + 1,
                            any(l.to, l.slot, res.max(l.resolution)),
                        );
                    }
                    continue;
                }
                for l in links {
                    let along = |known: Resolution| Place {
                        at: l.to,
                        slot: l.slot,
                        way,
                        resolution: res.max(known),
                        inner: (inner.0 + 1, inner.1.max(known)),
                    };
                    match l.kind {
                        EdgeKind::DefUse => {
                            // A call entered through an argument: its own result
                            // consumers only if the callee is opaque.
                            let inside = is_call && slotted;
                            if inside && !opaque {
                                continue;
                            }
                            let known = match inside {
                                true => l.resolution.max(Resolution::Possible),
                                false => l.resolution,
                            };
                            // Links the code of a function makes are RESOLVED;
                            // through objects and names they are POSSIBLE.
                            let same = l.resolution == Resolution::Resolved
                                && function != NOWHERE
                                && self.function_of[l.to as usize].0 == function;
                            let to = match same {
                                true => along(known),
                                false => any(l.to, l.slot, res.max(known)),
                            };
                            push(&mut queue, dist + 1, to);
                        }
                        EdgeKind::ControlDep => {
                            if !(is_call && slotted) {
                                let to = Place {
                                    slot: 0,
                                    ..along(l.resolution)
                                };
                                push(&mut queue, dist + 1, to);
                            }
                        }
                        EdgeKind::ReturnToCall => {
                            if is_call && slotted {
                                continue;
                            }
                            // A RETURN_TO_CALL with a slot comes from an implicit
                            // call inside an argument of `to`.
                            if way == 0 {
                                let to = any(l.to, l.slot, res.max(l.resolution));
                                push(&mut queue, dist + 1, to);
                            } else if !returns {
                                // The body of a lambda.
                                let to = match self.function_of[l.to as usize].0 == function {
                                    true => along(l.resolution),
                                    false => any(l.to, l.slot, res.max(l.resolution)),
                                };
                                push(&mut queue, dist + 1, to);
                            } else {
                                let out = Out {
                                    link: *l,
                                    inner: (inner.0 + 1, inner.1.max(l.resolution)),
                                    object: None,
                                };
                                let from = entered.entry(way - 1).or_default();
                                if from.add(out) {
                                    for (d, p) in
                                        from.calls.iter().filter_map(|c| out.after(*c, &self.gives))
                                    {
                                        debug_assert!(d >= dist);
                                        push(&mut queue, d.max(dist), p);
                                    }
                                }
                            }
                        }
                        EdgeKind::ArgToParam => {
                            if !slotted || l.slot != slot {
                                continue;
                            }
                            let callee = self.function_of[l.to as usize].0;
                            let known = res.max(l.resolution);
                            if callee == NOWHERE
                                || self.returning.contains(&callee)
                                    && !self.returns_to.contains(&(callee, at))
                            {
                                // What the function gives goes elsewhere
                                // (`partial(f, x)`), or it is a lambda.
                                let to = match callee == function {
                                    true => Place {
                                        slot: 0,
                                        ..along(l.resolution)
                                    },
                                    false => any(l.to, 0, known),
                                };
                                push(&mut queue, dist + 1, to);
                                continue;
                            }
                            let into = entered.entry(l.to).or_default();
                            if !into.came.add((at, way)) {
                                continue;
                            }
                            let call = Place {
                                resolution: known,
                                inner: (inner.0 + 1, inner.1.max(l.resolution)),
                                ..place
                            };
                            into.calls.push((call, dist + 1));
                            let calls = (call, dist + 1);
                            for (d, p) in
                                into.outs.iter().filter_map(|o| o.after(calls, &self.gives))
                            {
                                debug_assert!(d >= dist);
                                push(&mut queue, d.max(dist), p);
                            }
                            let to = Place {
                                at: l.to,
                                slot: 0,
                                way: l.to + 1,
                                resolution: known,
                                inner: (0, Resolution::Resolved),
                            };
                            push(&mut queue, dist + 1, to);
                        }
                        EdgeKind::Calls => {}
                    }
                }
            }
        }
        let reached = nodes
            .into_iter()
            .filter_map(|(at, n)| Some((at, n.reached?)));
        Walked {
            reached: reached.collect(),
            to_callers,
            truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(from: &str, to: &str, slot: Option<&str>, kind: EdgeKind) -> FlowLink {
        FlowLink {
            from: from.to_owned(),
            to: to.to_owned(),
            kind,
            slot: slot.map(str::to_owned),
            resolution: Resolution::Possible,
        }
    }

    /// Three writes read at the same places but for a few, one of which is
    /// written on.
    fn lists() -> Vec<Vec<FlowLink>> {
        let reads = |write: usize| {
            let from = format!("h:expr:m.w{write}");
            let own = (0..600).filter(move |i| i % 200 != write);
            let mut all: Vec<FlowLink> = own
                .map(|i| {
                    let slot = (i % 3 == 0).then_some("args[0]");
                    link(&from, &format!("h:call:m.r{i:03}"), slot, EdgeKind::DefUse)
                })
                .collect();
            all.push(link(&from, "h:call:m.back", None, EdgeKind::ReturnToCall));
            all.sort();
            all
        };
        (0..3).map(reads).collect()
    }

    #[test]
    fn shared_links_lead_to_the_same_places() {
        let lists = lists();
        let mut shared = SharedLinks::default();
        let through: Vec<LinkList> = lists.iter().map(|l| shared.share(l.clone())).collect();
        let kept = through.iter().chain(shared.lists.iter().map(|l| &l.1));
        let kept: usize = kept.map(|l| l.len()).sum();
        assert!(kept < 1_000, "{kept} links instead of 1800");
        let mut graph = FlowGraph::default();
        let on = link("h:call:m.r100", "h:expr:m.w1", None, EdgeKind::DefUse);
        graph.add_links([on]);
        let seeds = ["h:expr:m.w0".to_owned()];
        let of = |lists: &[LinkList], node: &str| {
            let n = node.strip_prefix("h:expr:m.w")?.parse::<usize>().ok()?;
            Some(lists[n].clone())
        };
        let direct: Vec<LinkList> = lists.into_iter().map(Rc::new).collect();
        let expected = Walker::new(&graph).walk(&seeds, 10_000, &mut |n| of(&direct, n));
        let found = Walker::new(&graph).walk(&seeds, 10_000, &mut |n| {
            shared.of(n).cloned().or_else(|| of(&through, n))
        });
        // The write, what both writes reach, and the second write.
        assert_eq!(expected.reached.len(), 603);
        assert_eq!(
            format!("{:?}", found.reached),
            format!("{:?}", expected.reached)
        );

        // The same as links of the graph.
        for l in through.iter().chain(shared.lists.iter().map(|l| &l.1)) {
            graph.add_links(l.iter().cloned());
        }
        graph.hubs.extend(shared.lists.iter().map(|l| l.0.clone()));
        let in_graph = value_walk(&graph, &seeds);
        assert_eq!(
            format!("{:?}", in_graph.reached),
            format!("{:?}", expected.reached)
        );
    }

    fn value_walk(graph: &FlowGraph, seeds: &[String]) -> Traversal {
        Walker::new(graph).walk(seeds, 10_000, &mut |_| None)
    }

    #[test]
    fn short_lists_have_no_hubs() {
        let mut shared = SharedLinks::default();
        let few: Vec<FlowLink> = lists().remove(0).into_iter().take(100).collect();
        assert_eq!(*shared.share(few.clone()), few);
        assert!(shared.lists.is_empty());
    }
}
