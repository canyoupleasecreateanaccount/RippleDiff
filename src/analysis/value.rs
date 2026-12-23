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

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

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
    by_function: std::sync::OnceLock<std::collections::HashMap<String, Vec<String>>>,
    /// Resolved argument links (indexes into `links`) by the function of
    /// the call site, built on first use once the graph is complete.
    #[serde(skip)]
    args_by_function: std::sync::OnceLock<std::collections::HashMap<String, Vec<usize>>>,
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
            let mut m: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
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
            let mut m: std::collections::HashMap<String, Vec<usize>> =
                std::collections::HashMap::new();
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
    Walker::new(g).walk(seeds, max_nodes, &mut |_| Vec::new())
}

/// A graph with its links by the node they leave.
pub struct Walker<'g> {
    g: &'g FlowGraph,
    names: Names,
    /// Links by the number of the node they start at.
    out: Vec<Vec<Link>>,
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
    /// The links it goes back to callers by.
    outs: Vec<Out>,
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
        let key = |o: &Out| (o.link.to, o.link.slot, o.link.call);
        let new = !self.outs.iter().any(|o| key(o) == key(&out));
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
    ids: HashMap<String, u32>,
    list: Vec<String>,
    slots: HashMap<String, u32>,
}

impl Names {
    fn node(&mut self, id: &str) -> u32 {
        if let Some(n) = self.ids.get(id) {
            return *n;
        }
        let n = self.list.len() as u32;
        self.list.push(id.to_owned());
        self.ids.insert(id.to_owned(), n);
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

#[derive(Clone, Copy)]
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
            self.out.resize_with(from + 1, Vec::new);
        }
        &mut self.out[from]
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
            let (function, returns) = self.function_of[from as usize];
            match l.kind {
                EdgeKind::ReturnToCall if returns => {
                    self.returns_to.insert((function, link.to));
                    self.returning.insert(function);
                }
                EdgeKind::ArgToParam => {
                    self.gives.insert((link.to, from));
                }
                _ => {}
            }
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

    /// Everything reached from the seeds; `more` gives further links from a
    /// node, asked once when it is reached first.
    ///
    /// A value a call gives to a parameter comes back from the function to
    /// that call only. One that goes on through an object, a name or a
    /// closure is a value of any call of the function that reads it.
    pub fn walk(
        &self,
        seeds: &[String],
        max_nodes: usize,
        more: &mut dyn FnMut(&str) -> Vec<FlowLink>,
    ) -> Traversal {
        struct Node {
            hub: bool,
            /// The parameter into whose object the function put the value.
            object: Option<u32>,
            call: bool,
            opaque: bool,
            /// Its function, and whether it is a return.
            of: (u32, bool),
            further: Vec<Link>,
            reached: Option<Reached>,
        }
        let g = self.g;
        // Names the graph does not have get numbers after its own.
        let mut added = Names::default();
        let own = self.names.list.len() as u32;
        let own_slots = self.names.slots.len() as u32;
        let node_of = |added: &mut Names, id: &str| match self.names.ids.get(id) {
            Some(n) => *n,
            None => own + added.node(id),
        };
        let slot_of = |added: &mut Names, slot: Option<&str>| match slot {
            None => 0,
            Some(s) => match self.names.slots.get(s) {
                Some(n) => *n,
                None => own_slots + added.slot(slot),
            },
        };
        let function_of = |added: &Names, at: u32| match self.function_of.get(at as usize) {
            Some(of) => *of,
            None => added
                .list
                .get((at - own) as usize)
                .and_then(|id| g.nodes.get(id))
                .map_or((NOWHERE, false), |n| {
                    let f = self.functions.get(n.function.as_str());
                    (f.copied().unwrap_or(NOWHERE), n.kind == NodeKind::Return)
                }),
        };
        let mut nodes: HashMap<u32, Node> = HashMap::default();
        // A call entered through an argument slot follows ARG_TO_PARAM for
        // that slot only.
        let mut seen: HashSet<(u32, u32, u32)> = HashSet::default();
        let mut entered: HashMap<u32, Entered> = HashMap::default();
        let mut to_callers: BTreeSet<String> = BTreeSet::new();
        let mut count = 0;
        // Places by their distance.
        let mut queue: Vec<Vec<Place>> = vec![
            seeds
                .iter()
                .map(|s| Place {
                    at: node_of(&mut added, s),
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
            let out = self.out.get(at as usize).map_or(&[][..], Vec::as_slice);
            let node = nodes.entry(at).or_insert_with(|| {
                let id = match at.checked_sub(own) {
                    None => &self.names.list[at as usize],
                    Some(n) => &added.list[n as usize],
                };
                Node {
                    hub: g.hubs.contains(id),
                    object: id
                        .strip_prefix(PUT)
                        .map(|p| self.names.ids.get(p).copied().unwrap_or(NOWHERE)),
                    call: g
                        .nodes
                        .get(id)
                        .is_some_and(|n| n.kind == NodeKind::Callsite),
                    opaque: g.opaque_calls.contains(id) && !self.found.contains(&at),
                    of: function_of(&added, at),
                    further: Vec::new(),
                    reached: None,
                }
            });
            // Past a link: any caller's, or as before it.
            let any = |to: u32, slot: u32, resolution: Resolution| Place {
                at: to,
                slot,
                way: 0,
                resolution,
                inner: (0, Resolution::Resolved),
            };
            if node.hub {
                for l in out {
                    if l.kind == EdgeKind::DefUse {
                        let known = res.max(l.resolution).max(Resolution::Possible);
                        push(&mut queue, dist, any(l.to, l.slot, known));
                    }
                }
                continue;
            }
            if node.object.is_some() {
                for l in out {
                    if way == 0 {
                        push(&mut queue, dist, any(l.to, 0, res.max(l.resolution)));
                        continue;
                    }
                    let out = Out {
                        link: *l,
                        inner: (inner.0, inner.1.max(l.resolution)),
                        object: node.object,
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
            let first = node.reached.is_none();
            if first && count >= max_nodes {
                truncated = true;
                continue;
            }
            let (is_call, opaque, slotted) = (node.call, node.opaque, slot != 0);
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

            let id = || match at.checked_sub(own) {
                None => self.names.list[at as usize].clone(),
                Some(n) => added.list[n as usize].clone(),
            };
            if node.of.1 && way == 0 {
                to_callers.insert(id());
            }
            if first {
                count += 1;
                for l in more(&id()) {
                    node.further.push(Link {
                        to: node_of(&mut added, &l.to),
                        slot: slot_of(&mut added, l.slot.as_deref()),
                        kind: l.kind,
                        resolution: l.resolution,
                        call: 0,
                    });
                }
            }
            let (function, returns) = node.of;
            for l in out.iter().chain(&node.further) {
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
                            && function_of(&added, l.to).0 == function;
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
                            let to = match function_of(&added, l.to).0 == function {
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
                        let callee = function_of(&added, l.to).0;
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
                        let same = |c: &(Place, u32)| (c.0.at, c.0.way) == (at, way);
                        if into.calls.iter().any(same) {
                            continue;
                        }
                        let call = Place {
                            resolution: known,
                            inner: (inner.0 + 1, inner.1.max(l.resolution)),
                            ..place
                        };
                        into.calls.push((call, dist + 1));
                        let calls = (call, dist + 1);
                        for (d, p) in into.outs.iter().filter_map(|o| o.after(calls, &self.gives)) {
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
        let reached = nodes
            .into_iter()
            .filter_map(|(at, n)| {
                let id = match at.checked_sub(own) {
                    None => &self.names.list[at as usize],
                    Some(n) => &added.list[n as usize],
                };
                n.reached.map(|r| (id.clone(), r))
            })
            .collect();
        Traversal {
            reached,
            to_callers,
            truncated,
        }
    }
}

/// Functions where the value was found in code, not only as an unused call result.
pub fn proven_functions(g: &FlowGraph, t: &Traversal) -> BTreeSet<String> {
    t.reached
        .iter()
        .filter(|(_, r)| r.via_value)
        .filter_map(|(id, _)| g.nodes.get(id).map(|n| n.function.clone()))
        .collect()
}
