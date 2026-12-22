//! Value and control impact (SDD §7.3, steps 3-4): forward traversal from
//! the returns of a changed function over DEF_USE, CONTROL_DEP,
//! RETURN_TO_CALL and ARG_TO_PARAM edges.
//!
//! Argument binding is slot-aware: a value that enters a call as `args[1]`
//! continues only into the parameter bound to `args[1]`, and comes back to
//! the call's consumers only through the callee's returns. When the callee
//! is outside the modeled code, the call's result is assumed to possibly
//! depend on its arguments (POSSIBLE) and the call is marked as a boundary.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
}

/// `inner` lies within `outer` (same file assumed).
pub fn span_contains(outer: &Span, inner: &Span) -> bool {
    (outer.start_line, outer.start_column) <= (inner.start_line, inner.start_column)
        && (inner.end_line, inner.end_column) <= (outer.end_line, outer.end_column)
}

impl FlowGraph {
    /// Adds `node` to `escapes`, for the first reason given.
    pub fn escape(&mut self, node: String, kind: WriteGap) {
        self.escape_kinds.entry(node.clone()).or_insert(kind);
        self.escapes.insert(node);
    }

    /// Adds links to a complete graph.
    pub fn add_links(&mut self, links: impl IntoIterator<Item = FlowLink>) {
        self.links.extend(links);
        self.links.sort();
        self.links.dedup();
        // Indexes into `links`.
        self.args_by_function = std::sync::OnceLock::new();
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
        }
    }
}

#[derive(Clone, Copy)]
struct Link {
    to: u32,
    slot: u32,
    kind: EdgeKind,
    resolution: Resolution,
}

impl<'g> Walker<'g> {
    pub fn new(g: &'g FlowGraph) -> Walker<'g> {
        let mut w = Walker {
            g,
            names: Names::default(),
            out: Vec::new(),
        };
        w.add(&g.links);
        w
    }

    /// Adds links to those of the graph.
    pub fn add<'l>(&mut self, links: impl IntoIterator<Item = &'l FlowLink>) {
        for l in links {
            let from = self.names.node(&l.from) as usize;
            let link = self.names.link(l);
            if self.out.len() <= from {
                self.out.resize_with(from + 1, Vec::new);
            }
            self.out[from].push(link);
        }
    }

    /// Everything reached from the seeds; `more` gives further links from a
    /// node, asked once when it is reached first.
    pub fn walk(
        &self,
        seeds: &[String],
        max_nodes: usize,
        more: &mut dyn FnMut(&str) -> Vec<FlowLink>,
    ) -> Traversal {
        struct Node {
            hub: bool,
            call: bool,
            opaque: bool,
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
        let mut nodes: HashMap<u32, Node> = HashMap::default();
        // State: (node, slot it was entered through). A call entered through an
        // argument slot follows ARG_TO_PARAM for that slot only.
        let mut seen: HashSet<(u32, u32)> = HashSet::default();
        let mut count = 0;
        let mut queue: VecDeque<(u32, u32, u32, Resolution)> = seeds
            .iter()
            .map(|s| (node_of(&mut added, s), 0, 0, Resolution::Resolved))
            .collect();
        let mut truncated = false;
        while let Some((at, slot, dist, res)) = queue.pop_front() {
            if !seen.insert((at, slot)) {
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
                    call: g
                        .nodes
                        .get(id)
                        .is_some_and(|n| n.kind == NodeKind::Callsite),
                    opaque: g.opaque_calls.contains(id),
                    further: Vec::new(),
                    reached: None,
                }
            });
            if node.hub {
                for l in out {
                    if l.kind == EdgeKind::DefUse {
                        let next = res.max(l.resolution).max(Resolution::Possible);
                        queue.push_back((l.to, l.slot, dist, next));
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

            if first {
                count += 1;
                let id = match at.checked_sub(own) {
                    None => &self.names.list[at as usize],
                    Some(n) => &added.list[n as usize],
                };
                for l in more(id) {
                    node.further.push(Link {
                        to: node_of(&mut added, &l.to),
                        slot: slot_of(&mut added, l.slot.as_deref()),
                        kind: l.kind,
                        resolution: l.resolution,
                    });
                }
            }
            for l in out.iter().chain(&node.further) {
                let next = res.max(l.resolution);
                match l.kind {
                    EdgeKind::DefUse => {
                        if is_call && slotted {
                            // A call entered through an argument: its own result
                            // consumers only if the callee is opaque.
                            if opaque {
                                let next = next.max(Resolution::Possible);
                                queue.push_back((l.to, l.slot, dist + 1, next));
                            }
                        } else {
                            queue.push_back((l.to, l.slot, dist + 1, next));
                        }
                    }
                    EdgeKind::ControlDep | EdgeKind::ReturnToCall => {
                        if !(is_call && slotted) {
                            // A RETURN_TO_CALL with a slot comes from an implicit
                            // call inside an argument of `to`.
                            let slot = if l.kind == EdgeKind::ReturnToCall {
                                l.slot
                            } else {
                                0
                            };
                            queue.push_back((l.to, slot, dist + 1, next));
                        }
                    }
                    EdgeKind::ArgToParam => {
                        if slotted && l.slot == slot {
                            queue.push_back((l.to, 0, dist + 1, next));
                        }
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
        Traversal { reached, truncated }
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
