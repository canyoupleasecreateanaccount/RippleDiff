//! Bounded, deterministic coverage of value combinations.

use std::cmp::Reverse;
use std::collections::HashSet;

// The cost of scoring a row increases quadratically with the number of axes.
// Wider grids still visit every value when the budget allows it.
const MAX_PAIRWISE_AXES: usize = 24;

pub(super) fn combinations(sizes: &[usize], max: usize) -> Vec<Vec<usize>> {
    let sizes: Vec<_> = sizes.iter().map(|&size| size.max(1)).collect();
    let total = sizes
        .iter()
        .try_fold(1usize, |acc, &size| acc.checked_mul(size));
    if let Some(total) = total
        && total <= max
    {
        return (0..total)
            .map(|mut index| {
                sizes
                    .iter()
                    .map(|&size| {
                        let value = index % size;
                        index /= size;
                        value
                    })
                    .collect()
            })
            .collect();
    }
    if max == 0 {
        return Vec::new();
    }

    // The all-default case comes first. A diagonal sweep then covers every
    // individual value in at most max(sizes) rows, including untracked axes.
    let sweep = sizes.iter().copied().max().unwrap_or(1).min(max);
    let mut rows: Vec<Vec<usize>> = (0..sweep)
        .map(|index| sizes.iter().map(|&size| index % size).collect())
        .collect();
    if rows.len() == max {
        return rows;
    }

    let mut pairs = Pairwise::new(&sizes);
    for row in &rows {
        pairs.mark(row);
    }
    while rows.len() < max {
        let Some(row) = pairs.next_row(sizes.len()) else {
            break;
        };
        pairs.mark(&row);
        rows.push(row);
    }
    if rows.len() == max {
        return rows;
    }

    // Isolate individual perturbations and vary higher-order interactions
    // with any remaining budget after covering the pairs.
    let mut seen: HashSet<_> = rows.iter().cloned().collect();
    for (axis, &size) in sizes.iter().enumerate() {
        for value in 1..size {
            let mut row = vec![0; sizes.len()];
            row[axis] = value;
            if seen.insert(row.clone()) {
                rows.push(row);
                if rows.len() == max {
                    return rows;
                }
            }
        }
    }
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    for _ in 0..max.saturating_mul(20) {
        let row: Vec<_> = sizes
            .iter()
            .map(|&size| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ((state >> 33) as usize) % size
            })
            .collect();
        if seen.insert(row.clone()) {
            rows.push(row);
            if rows.len() == max {
                break;
            }
        }
    }
    rows
}

struct Pairwise<'a> {
    sizes: &'a [usize],
    /// Positions in the full row ordered by decreasing domain size.
    axes: Vec<usize>,
    /// Axis pairs in priority order.
    pairs: Vec<(usize, usize)>,
    offsets: Vec<Vec<usize>>,
    covered: Vec<bool>,
}

impl<'a> Pairwise<'a> {
    fn new(sizes: &'a [usize]) -> Self {
        let mut axes: Vec<_> = (0..sizes.len()).filter(|&axis| sizes[axis] > 1).collect();
        axes.sort_by_key(|&axis| Reverse(sizes[axis]));
        axes.truncate(MAX_PAIRWISE_AXES);
        let mut pairs = Vec::new();
        let mut offsets = vec![vec![0; axes.len()]; axes.len()];
        let mut capacity = 0;
        for (left, offsets_row) in offsets.iter_mut().enumerate() {
            for (right, offset) in offsets_row.iter_mut().enumerate().skip(left + 1) {
                pairs.push((left, right));
                *offset = capacity;
                capacity += sizes[axes[left]] * sizes[axes[right]];
            }
        }
        pairs.sort_by_key(|&(left, right)| Reverse(sizes[axes[left]] * sizes[axes[right]]));
        Self {
            sizes,
            axes,
            pairs,
            offsets,
            covered: vec![false; capacity],
        }
    }

    fn index(&self, left: usize, a: usize, right: usize, b: usize) -> usize {
        if left < right {
            self.offsets[left][right] + a * self.sizes[self.axes[right]] + b
        } else {
            self.offsets[right][left] + b * self.sizes[self.axes[left]] + a
        }
    }

    fn mark(&mut self, row: &[usize]) {
        for &(left, right) in &self.pairs {
            let index = self.index(left, row[self.axes[left]], right, row[self.axes[right]]);
            self.covered[index] = true;
        }
    }

    fn next_row(&self, dimensions: usize) -> Option<Vec<usize>> {
        // Force one uncovered pair, then choose the value on each remaining
        // tracked axis that covers the most pairs with assignments so far.
        let (left, right, a, b) = self.pairs.iter().find_map(|&(left, right)| {
            let width = self.sizes[self.axes[right]];
            let start = self.offsets[left][right];
            let end = start + self.sizes[self.axes[left]] * width;
            let offset = self.covered[start..end].iter().position(|&seen| !seen)?;
            Some((left, right, offset / width, offset % width))
        })?;
        let mut assigned = vec![(left, a), (right, b)];
        let mut row = vec![0; dimensions];
        row[self.axes[left]] = a;
        row[self.axes[right]] = b;
        for (axis, &position) in self.axes.iter().enumerate() {
            if axis == left || axis == right {
                continue;
            }
            let score = |value| {
                assigned
                    .iter()
                    .filter(|&&(other, v)| !self.covered[self.index(axis, value, other, v)])
                    .count()
            };
            let value = (0..self.sizes[position])
                .max_by_key(|&value| (score(value), Reverse(value)))
                .unwrap_or(0);
            row[position] = value;
            assigned.push((axis, value));
        }
        Some(row)
    }
}
