//! Long lists that are mostly the same, divided into parts with numbers.

use std::hash::{Hash, Hasher};

use rustc_hash::FxHashMap as HashMap;

/// The length from which a list has parts, and how long these are (a power
/// of two).
const LONG_LIST: usize = 128;
const PART_LENGTH: u64 = 32;

/// Numbers of the parts of lists: equal parts have one number. What is
/// written into an object nothing is known of is read at thousands of
/// places, mostly the same ones for every such write: who goes over many of
/// these lists needs to look at each part once.
pub struct Parts<K> {
    known: HashMap<Box<[K]>, u32>,
}

impl<K> Default for Parts<K> {
    fn default() -> Parts<K> {
        Parts {
            known: HashMap::default(),
        }
    }
}

/// Where the parts of a list end, and their numbers; empty for a short list.
#[derive(Clone, Debug, Default)]
pub struct Divided(Vec<(u32, Option<u32>)>);

impl<K: Hash + Eq + Clone> Parts<K> {
    /// Divides a list where its items say so, not after a fixed number: two
    /// lists that differ in a few items have most parts in common. Parts
    /// that are not `shared` get no number.
    pub fn divide(&mut self, list: &[K], shared: impl Fn(&K) -> bool) -> Divided {
        let mut parts = Vec::new();
        if !is_long(list.len()) {
            return Divided(parts);
        }
        let mut start = 0;
        for (i, item) in list.iter().enumerate() {
            let mut hash = rustc_hash::FxHasher::default();
            item.hash(&mut hash);
            let last = i + 1 == list.len();
            if !last && !(hash.finish() >> 20).is_multiple_of(PART_LENGTH) {
                continue;
            }
            let part = &list[start..=i];
            let number = part.iter().all(&shared).then(|| {
                let next = self.known.len() as u32;
                match self.known.get(part) {
                    Some(n) => *n,
                    None => {
                        self.known.insert(part.into(), next);
                        next
                    }
                }
            });
            start = i + 1;
            parts.push((start as u32, number));
        }
        Divided(parts)
    }
}

/// Whether a list of this length has parts.
pub fn is_long(len: usize) -> bool {
    len >= LONG_LIST
}

impl Divided {
    /// The parts of the list it was made for, with their numbers.
    pub fn of<'l, T>(&'l self, list: &'l [T]) -> impl Iterator<Item = (&'l [T], Option<u32>)> {
        let whole = self.0.is_empty().then_some((list, None));
        let mut start = 0;
        let parts = self.0.iter().map(move |(end, number)| {
            let part = &list[start..*end as usize];
            start = *end as usize;
            (part, *number)
        });
        whole.into_iter().chain(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_that_differ_in_few_items_have_most_parts_in_common() {
        let mut parts = Parts::default();
        let all: Vec<u32> = (0..5_000).collect();
        let less: Vec<u32> = all.iter().copied().filter(|n| *n != 2_345).collect();
        let (a, b) = (parts.divide(&all, |_| true), parts.divide(&less, |_| true));
        for (list, divided) in [(&all, &a), (&less, &b)] {
            let joined: Vec<u32> = divided.of(list).flat_map(|p| p.0).copied().collect();
            assert_eq!(&joined, list);
        }
        let numbers = |d: &Divided| d.0.iter().map(|p| p.1.unwrap()).collect::<Vec<u32>>();
        let (a, b) = (numbers(&a), numbers(&b));
        assert!(a.len() > 50);
        let other = b.iter().filter(|n| !a.contains(n)).count();
        assert!((1..=2).contains(&other), "{other} other parts");
    }

    #[test]
    fn a_short_list_is_one_part_without_a_number() {
        let mut parts = Parts::default();
        let list = [1, 2, 3];
        let divided = parts.divide(&list, |_| true);
        let all: Vec<_> = divided.of(&list).collect();
        assert_eq!(all, [(&list[..], None)]);
    }

    #[test]
    fn a_part_with_an_item_of_its_own_has_no_number() {
        let mut parts = Parts::default();
        let list: Vec<u32> = (0..1_000).collect();
        let divided = parts.divide(&list, |n| *n != 500);
        let none = divided.of(&list).filter(|p| p.1.is_none());
        assert!(
            none.map(|p| p.0)
                .eq([divided.of(&list).find(|p| p.0.contains(&500)).unwrap().0])
        );
    }
}
