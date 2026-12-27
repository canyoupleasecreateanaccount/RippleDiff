//! Where objects go: the moves between places, and those from or to one.
//!
//! A large repository has tens of millions of them, so each takes 16 bytes
//! and is kept once: paths are numbers, and the table that finds a move
//! that is known already holds only its index.

use rustc_hash::FxHashMap as HashMap;

use super::{ANY, ATTR, DEEP, Path, PathNumbers, SAME, same_key};

/// The object at `from_path` in one place may be the one at `to_path` in
/// another.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Move {
    pub from: u32,
    pub from_path: Path,
    pub to: u32,
    pub to_path: Path,
    /// Put into the object the place holds (`d[k] = x`, `d.append(x)`),
    /// which other places may hold too.
    pub into: bool,
    /// Made by the code of a function: the flow of the function follows
    /// what the read gives (see `Sought::Value`).
    pub flows: bool,
}

/// A move with the numbers of its paths; the highest bits of those are
/// `into` and `flows`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Packed {
    from: u32,
    from_path: u32,
    to: u32,
    to_path: u32,
}

const FLAG: u32 = 1 << 31;

impl Packed {
    fn hash(&self) -> u64 {
        // Each half times an odd number, the high bits of the product.
        let a = u64::from(self.from) << 32 | u64::from(self.from_path);
        let b = u64::from(self.to) << 32 | u64::from(self.to_path);
        let h = (a.wrapping_mul(0x9e37_79b9_7f4a_7c15)).rotate_left(29) ^ b;
        let h = h.wrapping_mul(0xf135_7aea_2e62_a9c5);
        h ^ (h >> 32)
    }
}

/// All moves, each once, by number.
#[derive(Default)]
pub(super) struct AllMoves {
    paths: PathNumbers,
    list: Vec<Packed>,
    /// The numbers of the moves by their hash, plus one (0: none); the
    /// length is a power of two.
    known: Vec<u32>,
}

impl AllMoves {
    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn get(&self, i: u32) -> Move {
        let m = self.list[i as usize];
        let path = |n: u32| self.paths.list[(n & !FLAG) as usize];
        Move {
            from: m.from,
            from_path: path(m.from_path),
            to: m.to,
            to_path: path(m.to_path),
            into: m.from_path & FLAG != 0,
            flows: m.to_path & FLAG != 0,
        }
    }

    /// Adds a move and gives its number, unless it is known.
    pub fn add(&mut self, m: &Move) -> Option<u32> {
        if (self.list.len() + 1) * 4 > self.known.len() * 3 {
            self.grow();
        }
        let flag = |f: bool| if f { FLAG } else { 0 };
        let one = Packed {
            from: m.from,
            from_path: self.paths.number(&m.from_path) | flag(m.into),
            to: m.to,
            to_path: self.paths.number(&m.to_path) | flag(m.flows),
        };
        let at = self.slot(&one);
        if self.known[at] != 0 {
            return None;
        }
        let i = self.list.len() as u32;
        self.list.push(one);
        self.known[at] = i + 1;
        Some(i)
    }

    /// Where the move is in `known`, or the free place for it.
    fn slot(&self, m: &Packed) -> usize {
        let mask = self.known.len() - 1;
        let mut at = m.hash() as usize & mask;
        loop {
            match self.known[at] {
                0 => return at,
                i if self.list[i as usize - 1] == *m => return at,
                _ => at = (at + 1) & mask,
            }
        }
    }

    fn grow(&mut self) {
        let mask = (self.known.len() * 2).max(1024) - 1;
        // The old table is given back first: both together are the most
        // memory it ever takes.
        self.known = Vec::new();
        self.known = vec![0; mask + 1];
        for (i, m) in self.list.iter().enumerate() {
            let mut at = m.hash() as usize & mask;
            while self.known[at] != 0 {
                at = (at + 1) & mask;
            }
            self.known[at] = i as u32 + 1;
        }
    }
}

/// The moves from or to a place, by the first key of the path there
/// (`HERE_KEY`: the path has none).
#[derive(Default)]
pub(super) struct Moves {
    /// While they are few: all, with that key.
    few: Vec<(u32, u32)>,
    /// When they are many: all, those for any path with the key, and the
    /// others by it.
    all: Vec<u32>,
    open: Vec<(u32, u32)>,
    by_key: HashMap<u32, Vec<u32>>,
}

const FEW_MOVES: usize = 16;
const HERE_KEY: u32 = SAME - 1;

impl Moves {
    pub fn add(&mut self, i: u32, path: &Path) {
        let one = (i, path.keys().first().copied().unwrap_or(HERE_KEY));
        if self.all.is_empty() && self.few.len() < FEW_MOVES {
            self.few.push(one);
            return;
        }
        for one in std::mem::take(&mut self.few).into_iter().chain([one]) {
            self.sort_in(one);
        }
    }

    fn sort_in(&mut self, (i, key): (u32, u32)) {
        self.all.push(i);
        match key {
            HERE_KEY | ANY | DEEP | SAME => self.open.push((i, key)),
            k => self.by_key.entry(k).or_default().push(i),
        }
    }

    /// Those that may be for a path, in their order. Gives how many it
    /// looked at.
    pub fn matching(&self, path: &Path, out: &mut Vec<u32>) -> usize {
        let few = self.all.is_empty();
        let of = if few { &self.few } else { &self.open };
        match path.keys().first() {
            // It ends inside the longer ones.
            None => {
                let here = of.iter().filter(|m| matches!(m.1, HERE_KEY | DEEP));
                out.extend(here.map(|m| m.0));
                of.len()
            }
            Some(&(ANY | DEEP | SAME)) => {
                out.extend(self.few.iter().map(|m| m.0).chain(self.all.iter().copied()));
                self.few.len() + self.all.len()
            }
            Some(k) if few => {
                let may_be = |m: &&(u32, u32)| m.1 == HERE_KEY || same_key(*k, m.1) || m.1 == DEEP;
                out.extend(of.iter().filter(may_be).map(|m| m.0));
                of.len()
            }
            Some(k) => {
                let start = out.len();
                out.extend(of.iter().map(|m| m.0));
                let open = out.len();
                for k in [*k, k ^ ATTR] {
                    out.extend(self.by_key.get(&k).into_iter().flatten());
                }
                if out.len() > open {
                    out[start..].sort_unstable();
                }
                out.len() - start
            }
        }
    }
}

/// Moves by place.
#[derive(Default)]
pub(super) struct MovesAt(Vec<Option<Box<Moves>>>);

impl MovesAt {
    pub fn add(&mut self, at: u32, i: u32, path: &Path) {
        let at = at as usize;
        if self.0.len() <= at {
            self.0.resize_with(at + 1, || None);
        }
        self.0[at].get_or_insert_default().add(i, path);
    }

    pub fn get(&self, at: u32) -> Option<&Moves> {
        self.0.get(at as usize)?.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::paths;
    use super::*;

    #[test]
    fn moves_found_by_key_are_those_a_look_at_all_finds() {
        let all = paths();
        for many in [FEW_MOVES - 1, FEW_MOVES, FEW_MOVES + 1, all.len()] {
            let all = &all[..many];
            let mut moves = Moves::default();
            for (i, p) in all.iter().enumerate() {
                moves.add(i as u32, p);
            }
            for p in paths() {
                let fits = |i: &u32| p.past(&all[*i as usize]).is_some();
                let mut found = Vec::new();
                moves.matching(&p, &mut found);
                assert!(found.is_sorted_by(|a, b| a < b), "{p:?}: {found:?}");
                found.retain(fits);
                let want: Vec<u32> = (0..many as u32).filter(fits).collect();
                assert_eq!(found, want, "{p:?}");
            }
        }
    }

    #[test]
    fn a_move_is_kept_once_and_read_back_as_it_was() {
        let mut all = AllMoves::default();
        let mut made = Vec::new();
        for from in 0..40 {
            for (i, from_path) in paths().into_iter().enumerate() {
                for (into, flows) in [(false, false), (true, false), (false, true), (true, true)] {
                    made.push(Move {
                        from,
                        from_path,
                        to: from + i as u32 % 3,
                        to_path: Path::one(i as u32),
                        into,
                        flows,
                    });
                }
            }
        }
        for m in &made {
            assert_eq!(all.add(m), Some(all.len() as u32 - 1));
        }
        assert!(made.iter().all(|m| all.add(m).is_none()));
        assert_eq!(all.len(), made.len());
        for (i, m) in made.iter().enumerate() {
            assert_eq!(all.get(i as u32), *m);
        }
    }
}
