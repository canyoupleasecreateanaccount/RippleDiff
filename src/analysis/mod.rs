//! Caller impact (SDD §7.2): reverse traversal of CALLS edges from a changed
//! symbol, in each snapshot, merged by caller symbol.
//!
//! Breadth-first, so distances are shortest and recursion terminates through
//! the visited set. Only one representative path per caller is kept; paths
//! are never enumerated. External nodes are never callers.

pub mod change_sets;
pub mod parts;
pub mod value;

use crate::fast::HashMap;
use crate::fast::Id;
use std::collections::{BTreeMap, VecDeque};

use crate::model::{Caller, Impact, ImpactKind, NodeKind, Resolution, SnapshotGraph};

struct Reached {
    distance: u32,
    resolution: Resolution,
    parent: Option<Id>,
}

struct Traversal {
    /// node id -> (symbol, distance, weakest resolution, path to target)
    callers: BTreeMap<Id, (String, u32, Resolution, Vec<Id>)>,
    truncated: bool,
}

/// The call edges of a graph by what they call: found once, and asked for
/// every changed symbol.
pub struct Calls<'g> {
    symbols: HashMap<&'g str, (&'g str, NodeKind)>,
    incoming: HashMap<&'g str, Vec<(&'g Id, Resolution)>>,
}

impl<'g> Calls<'g> {
    pub fn of(graph: &'g SnapshotGraph) -> Self {
        let symbols = graph
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), (n.symbol.as_str(), n.kind)))
            .collect();
        let mut incoming: HashMap<&str, Vec<(&Id, Resolution)>> = HashMap::default();
        for e in graph
            .edges
            .iter()
            .filter(|e| e.kind == crate::model::EdgeKind::Calls)
        {
            incoming
                .entry(e.to.as_str())
                .or_default()
                .push((&e.from, e.resolution));
        }
        for list in incoming.values_mut() {
            // Sorted by (caller, resolution): the first entry per caller is its strongest edge.
            list.sort();
            list.dedup_by(|later, first| later.0 == first.0);
        }
        Calls { symbols, incoming }
    }
}

/// The longest path listed in full. A longer one ends at the first caller
/// whose distance is a multiple of this: the path of that one goes on.
const PATH: u32 = 10;

/// `other`: whether a caller is listed with a path of its own that is
/// another one than here.
fn callers_in(
    calls: &Calls,
    targets: &[&str],
    max_nodes: usize,
    other: &dyn Fn(&str) -> bool,
) -> Traversal {
    let Calls { symbols, incoming } = calls;
    let mut reached: HashMap<Id, Reached> = HashMap::default();
    let mut queue = VecDeque::new();
    for target in targets {
        reached.insert(
            (*target).into(),
            Reached {
                distance: 0,
                resolution: Resolution::Resolved,
                parent: None,
            },
        );
        queue.push_back(Id::from(*target));
    }
    let mut truncated = false;
    while let Some(current) = queue.pop_front() {
        let (dist, res) = {
            let r = &reached[&current];
            (r.distance, r.resolution)
        };
        for (from, edge_res) in incoming.get(current.as_str()).into_iter().flatten() {
            if reached.contains_key(from.as_str())
                || symbols
                    .get(from.as_str())
                    .is_some_and(|(_, k)| *k == NodeKind::External)
            {
                continue;
            }
            if reached.len() > max_nodes {
                truncated = true;
                break;
            }
            reached.insert(
                (*from).clone(),
                Reached {
                    distance: dist + 1,
                    resolution: res.max(*edge_res),
                    parent: Some(current.clone()),
                },
            );
            queue.push_back((*from).clone());
        }
    }
    let mut callers = BTreeMap::new();
    for (id, r) in &reached {
        if r.distance == 0 {
            continue;
        }
        let mut path = vec![id.clone()];
        let mut cursor = r.parent.clone();
        while let Some(p) = cursor {
            let at = &reached[&p];
            // In a large repository a change may have thousands of callers
            // at the end of paths of a hundred calls.
            let goes_on = at.distance > 0
                && at.distance.is_multiple_of(PATH)
                && !other(symbols.get(p.as_str()).map_or(p.as_str(), |(s, _)| s));
            cursor = at.parent.clone().filter(|_| !goes_on);
            path.push(p);
        }
        let symbol = symbols
            .get(id.as_str())
            .map_or(id.as_str(), |(s, _)| s)
            .to_owned();
        callers.insert(id.clone(), (symbol, r.distance, r.resolution, path));
    }
    Traversal { callers, truncated }
}

/// The functions that call one of the nodes `targets`, directly or not,
/// with the distance to the nearest.
pub fn callers_of(calls: &Calls, targets: &[&str], max_nodes: usize) -> BTreeMap<String, u32> {
    let mut out: BTreeMap<String, u32> = BTreeMap::new();
    for (symbol, distance, _, _) in callers_in(calls, targets, max_nodes, &|_| false)
        .callers
        .into_values()
    {
        let at = out.entry(symbol).or_insert(distance);
        *at = distance.min(*at);
    }
    out
}

pub fn impact(
    changed_symbol: &str,
    before: Option<(&Calls, &str)>,
    after: Option<(&Calls, &str)>,
    max_nodes: usize,
) -> Impact {
    let mut merged: BTreeMap<String, Caller> = BTreeMap::new();
    let mut truncated = false;
    // After first, so its path is kept when a caller exists in both.
    for (name, side) in [("after", after), ("before", before)] {
        let Some((calls, target)) = side else {
            continue;
        };
        let t = callers_in(calls, &[target], max_nodes, &|s| merged.contains_key(s));
        truncated |= t.truncated;
        for (_, (symbol, distance, resolution, path)) in t.callers {
            let entry = merged.entry(symbol.clone()).or_insert_with(|| Caller {
                symbol,
                kind: ImpactKind::Transitive,
                distance,
                resolution,
                snapshots: Vec::new(),
                path,
                // Set by the caller of `impact` once value flow is known.
                value_flow: crate::model::ValueFlow::Unknown,
            });
            if distance < entry.distance {
                entry.distance = distance;
                entry.resolution = resolution;
            }
            entry.kind = if entry.distance == 1 {
                ImpactKind::Direct
            } else {
                ImpactKind::Transitive
            };
            entry.snapshots.insert(0, name);
        }
    }
    let mut callers: Vec<Caller> = merged.into_values().collect();
    callers.sort_by(|a, b| a.distance.cmp(&b.distance).then(a.symbol.cmp(&b.symbol)));
    Impact {
        changed_symbol: changed_symbol.to_owned(),
        callers,
        callees: Vec::new(),
        truncated,
    }
}
