//! Value and control impact (SDD §7.3, steps 3-4): forward traversal from
//! the returns of a changed function over DEF_USE, CONTROL_DEP,
//! RETURN_TO_CALL and ARG_TO_PARAM edges.
//!
//! Argument binding is slot-aware: a value that enters a call as `args[1]`
//! continues only into the parameter bound to `args[1]`, and comes back to
//! the call's consumers only through the callee's returns. When the callee
//! is outside the modeled code, the call's result is assumed to possibly
//! depend on its arguments (POSSIBLE) and the call is marked as a boundary.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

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
    /// Value nodes written to an attribute that are followed to every read
    /// of an attribute of that name: the object's class is not known, or
    /// code outside the analyzed code may read the attribute too.
    #[serde(skip)]
    pub by_name: BTreeSet<String>,
    /// Value nodes the flow builder stopped at, followed to the reads of
    /// the written object through the analyzed code's references to it.
    #[serde(skip)]
    pub by_reference: BTreeSet<String>,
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
    out_edges: HashMap<&'g str, Vec<&'g FlowLink>>,
}

impl<'g> Walker<'g> {
    pub fn new(g: &'g FlowGraph) -> Walker<'g> {
        let mut out_edges: HashMap<&str, Vec<&FlowLink>> = HashMap::new();
        for l in &g.links {
            out_edges.entry(l.from.as_str()).or_default().push(l);
        }
        Walker { g, out_edges }
    }

    /// Everything reached from the seeds; `more` gives further links from a
    /// node, asked once when it is reached first.
    pub fn walk(
        &self,
        seeds: &[String],
        max_nodes: usize,
        more: &mut dyn FnMut(&str) -> Vec<FlowLink>,
    ) -> Traversal {
        let (g, out_edges) = (self.g, &self.out_edges);
        let mut further: HashMap<String, Vec<FlowLink>> = HashMap::new();
        // State: (node, slot it was entered through). A call entered through an
        // argument slot follows ARG_TO_PARAM for that slot only.
        let mut seen: BTreeSet<(String, Option<String>)> = BTreeSet::new();
        let mut reached: BTreeMap<String, Reached> = BTreeMap::new();
        let mut queue: VecDeque<(String, Option<String>, u32, Resolution)> = VecDeque::new();
        for s in seeds {
            queue.push_back((s.clone(), None, 0, Resolution::Resolved));
        }
        let mut truncated = false;
        while let Some((node, slot, dist, res)) = queue.pop_front() {
            if !seen.insert((node.clone(), slot.clone())) {
                continue;
            }
            if g.hubs.contains(&node) {
                for l in out_edges.get(node.as_str()).into_iter().flatten() {
                    if l.kind == EdgeKind::DefUse {
                        let next = res.max(l.resolution).max(Resolution::Possible);
                        queue.push_back((l.to.clone(), l.slot.clone(), dist, next));
                    }
                }
                continue;
            }
            if reached.len() >= max_nodes && !reached.contains_key(&node) {
                truncated = true;
                continue;
            }
            let is_call = g
                .nodes
                .get(&node)
                .is_some_and(|n| n.kind == NodeKind::Callsite);
            let opaque = g.opaque_calls.contains(&node);
            let entry = reached.entry(node.clone()).or_insert(Reached {
                distance: dist,
                resolution: res,
                boundary: false,
                via_value: false,
            });
            if dist < entry.distance || (dist == entry.distance && res < entry.resolution) {
                entry.distance = dist;
                entry.resolution = res;
            }
            entry.via_value |= !is_call || slot.is_some();
            entry.boundary |= is_call && opaque && slot.is_some();

            if !further.contains_key(&node) {
                further.insert(node.clone(), more(&node));
            }
            let own = out_edges.get(node.as_str()).into_iter().flatten().copied();
            for l in own.chain(&further[&node]) {
                let next_res = res.max(l.resolution);
                match l.kind {
                    EdgeKind::DefUse => {
                        if is_call && slot.is_some() {
                            // A call entered through an argument: its own result
                            // consumers only if the callee is opaque.
                            if opaque {
                                queue.push_back((
                                    l.to.clone(),
                                    l.slot.clone(),
                                    dist + 1,
                                    next_res.max(Resolution::Possible),
                                ));
                            }
                        } else {
                            queue.push_back((l.to.clone(), l.slot.clone(), dist + 1, next_res));
                        }
                    }
                    EdgeKind::ControlDep | EdgeKind::ReturnToCall => {
                        if !(is_call && slot.is_some()) {
                            // A RETURN_TO_CALL with a slot comes from an implicit
                            // call inside an argument of `to`.
                            let slot = if l.kind == EdgeKind::ReturnToCall {
                                l.slot.clone()
                            } else {
                                None
                            };
                            queue.push_back((l.to.clone(), slot, dist + 1, next_res));
                        }
                    }
                    EdgeKind::ArgToParam => {
                        if slot.is_some() && l.slot == slot {
                            queue.push_back((l.to.clone(), None, dist + 1, next_res));
                        }
                    }
                    EdgeKind::Calls => {}
                }
            }
        }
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
