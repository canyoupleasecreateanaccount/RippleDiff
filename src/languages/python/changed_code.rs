//! Which statements of the changed functions differ between two versions,
//! so that Explore can say which of them its cases ran.
//!
//! The bodies are compared statement by statement, as a call executes them:
//! docstrings, comments, formatting and annotations of local variables do
//! not count. Of a compound statement only what differs counts: its first
//! line, or statements in its blocks. Code put into a new block (`if`,
//! `with`, `try`) or taken out of one is matched with where it was.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use ruff_python_ast::comparable::{ComparableExpr, ComparablePattern, ComparableStmt};
use ruff_python_ast::visitor::{Visitor, walk_except_handler, walk_stmt};
use ruff_python_ast::{ExceptHandler, Expr, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use super::eval::SimEnv;
use crate::fast::{HashMap, HashSet};

/// Statements compared with each other in one pair of blocks; longer ones
/// count as changed as a whole but for their equal ends.
const MAX_PAIRS: usize = 1_000_000;

/// The changed statements of one version.
#[derive(Debug, Default)]
pub struct ChangedCode {
    /// By the address of the statement (or `elif`, `except`, `case` clause)
    /// in the parsed module, which outlives every run on it.
    at: HashMap<usize, u32>,
    /// Where each one is: up to the end of the first line of a compound
    /// statement, not of its blocks.
    pub places: Vec<TextRange>,
    /// Those of each changed function, those of functions defined in it
    /// among them.
    pub of: BTreeMap<String, Vec<u32>>,
    /// The `except` clauses that changed or hold changed statements, by
    /// their address.
    handlers: HashSet<usize>,
    /// The changed statements in them, themselves among them.
    pub handled: BTreeSet<u32>,
}

pub(super) fn address<T>(node: &T) -> usize {
    std::ptr::from_ref(node) as usize
}

impl ChangedCode {
    /// The number of `node` (a statement or a clause) if it changed.
    pub fn number<T>(&self, node: &T) -> Option<u32> {
        self.number_at(address(node))
    }

    pub fn number_at(&self, address: usize) -> Option<u32> {
        self.at.get(&address).copied()
    }

    pub fn is_empty(&self) -> bool {
        self.at.is_empty()
    }

    /// Whether `handler` changed or holds changed statements.
    pub fn in_handler(&self, handler: &ExceptHandler) -> bool {
        self.handlers.contains(&address(handler))
    }

    /// Finds the changed `except` clauses of `def`.
    fn find_handlers(&mut self, def: &StmtFunctionDef) {
        struct Find<'c> {
            code: &'c mut ChangedCode,
            /// The clauses around the node visited.
            around: Vec<usize>,
        }
        impl Find<'_> {
            fn at<T>(&mut self, node: &T) {
                if let Some(n) = self.code.number(node)
                    && !self.around.is_empty()
                {
                    self.code.handled.insert(n);
                    self.code.handlers.extend(&self.around);
                }
            }
        }
        impl<'a> Visitor<'a> for Find<'_> {
            fn visit_stmt(&mut self, stmt: &'a Stmt) {
                self.at(stmt);
                walk_stmt(self, stmt);
            }
            fn visit_except_handler(&mut self, h: &'a ExceptHandler) {
                self.around.push(address(h));
                self.at(h);
                walk_except_handler(self, h);
                self.around.pop();
            }
            fn visit_expr(&mut self, _: &'a Expr) {}
        }
        let mut find = Find {
            code: self,
            around: Vec::new(),
        };
        for stmt in &def.body {
            find.visit_stmt(stmt);
        }
    }

    fn add(&mut self, symbol: &str, found: Vec<(usize, TextRange)>) {
        let mut own = BTreeSet::new();
        for (address, place) in found {
            let next = self.places.len() as u32;
            let n = *self.at.entry(address).or_insert(next);
            if n == next {
                self.places.push(place);
            }
            own.insert(n);
        }
        self.of.insert(symbol.to_owned(), own.into_iter().collect());
    }

    /// The changed statements of `functions` in both versions. A function
    /// only one version has is changed as a whole.
    pub fn of_versions<'a>(
        before: &dyn SimEnv,
        after: &dyn SimEnv,
        functions: impl Iterator<Item = &'a str>,
    ) -> [ChangedCode; 2] {
        let mut out = [ChangedCode::default(), ChangedCode::default()];
        for symbol in functions {
            let old = before.function(symbol).map(|(def, ..)| def);
            let new = after.function(symbol).map(|(def, ..)| def);
            let [b, a] = changed_statements(old, new);
            for ((code, def), found) in out.iter_mut().zip([old, new]).zip([b, a]) {
                if let Some(def) = def {
                    code.add(symbol, found);
                    code.find_handlers(def);
                }
            }
        }
        out
    }
}

/// The changed statements of two versions of a function: the address and
/// the place of each.
fn changed_statements(
    before: Option<&StmtFunctionDef>,
    after: Option<&StmtFunctionDef>,
) -> [Vec<(usize, TextRange)>; 2] {
    let mut found = Found::default();
    fn steps(def: Option<&StmtFunctionDef>) -> Vec<&Stmt> {
        let body = def.into_iter().flat_map(|d| &d.body);
        body.filter(|s| executes(s)).collect()
    }
    found.blocks(&steps(before), &steps(after));
    found.0
}

/// Whether running `stmt` does anything: not a docstring, `pass`, `...` or
/// a bare annotation.
fn executes(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Pass(_) | Stmt::Global(_) | Stmt::Nonlocal(_) => false,
        Stmt::Expr(e) => !e.value.is_literal_expr(),
        Stmt::AnnAssign(a) => a.value.is_some() || !a.target.is_name_expr(),
        _ => true,
    }
}

fn hash(each: impl FnOnce(&mut std::collections::hash_map::DefaultHasher)) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    each(&mut h);
    h.finish()
}

fn hash_expr(e: Option<&Expr>, h: &mut impl Hasher) {
    e.map(ComparableExpr::from).hash(h);
}

/// What kind of part of a compound statement a block belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    /// The statement's first line and its block.
    Main,
    /// An `elif`, `except` or `case` clause.
    Clause,
    /// `else` and `finally`: they have no code of their own.
    Else,
    Finally,
}

/// A first line with its block.
struct Block<'a> {
    part: Part,
    /// What the first line runs; `None` when it runs nothing (`try:`,
    /// `else:`).
    head: Option<Head>,
    body: Vec<&'a Stmt>,
}

#[derive(Clone, Copy)]
struct Head {
    address: usize,
    place: TextRange,
    key: u64,
}

/// The blocks of a compound statement; empty for a simple one.
fn blocks_of(stmt: &Stmt) -> Vec<Block<'_>> {
    fn block<'a>(part: Part, head: Option<Head>, body: &'a [Stmt]) -> Block<'a> {
        Block {
            part,
            head,
            body: body.iter().filter(|s| executes(s)).collect(),
        }
    }
    let main = |end: ruff_text_size::TextSize, key: u64| {
        Some(Head {
            address: address(stmt),
            place: TextRange::new(stmt.start(), end.max(stmt.start())),
            key,
        })
    };
    match stmt {
        Stmt::If(s) => {
            let key = hash(|h| hash_expr(Some(&s.test), h));
            let mut out = vec![block(Part::Main, main(s.test.end(), key), &s.body)];
            for c in &s.elif_else_clauses {
                out.push(match &c.test {
                    Some(test) => {
                        let head = Head {
                            address: address(c),
                            place: TextRange::new(c.start(), test.end()),
                            key: hash(|h| hash_expr(Some(test), h)),
                        };
                        block(Part::Clause, Some(head), &c.body)
                    }
                    None => block(Part::Else, None, &c.body),
                });
            }
            out
        }
        Stmt::For(s) => {
            let key = hash(|h| {
                s.is_async.hash(h);
                hash_expr(Some(&s.target), h);
                hash_expr(Some(&s.iter), h);
            });
            vec![
                block(Part::Main, main(s.iter.end(), key), &s.body),
                block(Part::Else, None, &s.orelse),
            ]
        }
        Stmt::While(s) => {
            let key = hash(|h| hash_expr(Some(&s.test), h));
            vec![
                block(Part::Main, main(s.test.end(), key), &s.body),
                block(Part::Else, None, &s.orelse),
            ]
        }
        Stmt::With(s) => {
            let key = hash(|h| {
                s.is_async.hash(h);
                for i in &s.items {
                    hash_expr(Some(&i.context_expr), h);
                    hash_expr(i.optional_vars.as_deref(), h);
                }
            });
            let end = s.items.last().map_or(stmt.start(), Ranged::end);
            vec![block(Part::Main, main(end, key), &s.body)]
        }
        Stmt::Try(s) => {
            let mut out = vec![block(Part::Main, None, &s.body)];
            for handler in &s.handlers {
                let ExceptHandler::ExceptHandler(h) = handler;
                let end = (h.name.as_ref().map(Ranged::end))
                    .or(h.type_.as_ref().map(|t| t.end()))
                    .unwrap_or(h.start());
                let head = Head {
                    address: address(handler),
                    place: TextRange::new(h.start(), end),
                    key: hash(|s| {
                        hash_expr(h.type_.as_deref(), s);
                        h.name.as_ref().map(|n| n.as_str()).hash(s);
                    }),
                };
                out.push(block(Part::Clause, Some(head), &h.body));
            }
            out.push(block(Part::Else, None, &s.orelse));
            out.push(block(Part::Finally, None, &s.finalbody));
            out
        }
        Stmt::Match(s) => {
            let key = hash(|h| hash_expr(Some(&s.subject), h));
            let mut out = vec![block(Part::Main, main(s.subject.end(), key), &[])];
            for c in &s.cases {
                let end = c.guard.as_ref().map_or(c.pattern.end(), |g| g.end());
                let head = Head {
                    address: address(c),
                    place: TextRange::new(c.start(), end),
                    key: hash(|h| {
                        ComparablePattern::from(&c.pattern).hash(h);
                        hash_expr(c.guard.as_deref(), h);
                    }),
                };
                out.push(block(Part::Clause, Some(head), &c.body));
            }
            out
        }
        Stmt::FunctionDef(s) => {
            let key = hash(|h| {
                s.is_async.hash(h);
                s.name.as_str().hash(h);
                for d in &s.decorator_list {
                    hash_expr(Some(&d.expression), h);
                }
                for p in s.parameters.iter() {
                    p.name().as_str().hash(h);
                    p.is_variadic().hash(h);
                    hash_expr(p.default(), h);
                }
                (s.parameters.posonlyargs.len(), s.parameters.args.len()).hash(h);
            });
            vec![block(Part::Main, main(s.parameters.end(), key), &s.body)]
        }
        Stmt::ClassDef(s) => {
            let key = hash(|h| {
                s.name.as_str().hash(h);
                for d in &s.decorator_list {
                    hash_expr(Some(&d.expression), h);
                }
                if let Some(a) = &s.arguments {
                    for base in &a.args {
                        hash_expr(Some(base), h);
                    }
                    for k in &a.keywords {
                        hash_expr(Some(&k.value), h);
                    }
                }
            });
            let end = (s.arguments.as_ref()).map_or(s.name.end(), |a| a.end());
            vec![block(Part::Main, main(end, key), &s.body)]
        }
        _ => Vec::new(),
    }
}

/// The same for two statements that execute the same code.
fn key(stmt: &Stmt) -> u64 {
    let blocks = blocks_of(stmt);
    hash(|h| {
        if blocks.is_empty() {
            match stmt {
                // `x: int = 1` runs what `x = 1` runs.
                Stmt::AnnAssign(a) if a.target.is_name_expr() => {
                    1_u8.hash(h);
                    [ComparableExpr::from(a.target.as_ref())].hash(h);
                    hash_expr(a.value.as_deref(), h);
                }
                Stmt::Assign(a) => {
                    1_u8.hash(h);
                    Vec::from_iter(a.targets.iter().map(ComparableExpr::from)).hash(h);
                    hash_expr(Some(&a.value), h);
                }
                _ => {
                    2_u8.hash(h);
                    ComparableStmt::from(stmt).hash(h);
                }
            }
            return;
        }
        std::mem::discriminant(stmt).hash(h);
        for b in &blocks {
            if b.head.is_none() && b.body.is_empty() {
                continue;
            }
            b.part.hash(h);
            b.head.map(|x| x.key).hash(h);
            b.body.len().hash(h);
            for s in &b.body {
                key(s).hash(h);
            }
        }
    })
}

/// The pairs of equal items of `x` and `y`, in order, as many as there can
/// be.
fn common(x: &[u64], y: &[u64]) -> Vec<(usize, usize)> {
    let start = x.iter().zip(y).take_while(|(a, b)| a == b).count();
    let (x_rest, y_rest) = (&x[start..], &y[start..]);
    let end = (x_rest.iter().rev().zip(y_rest.iter().rev()))
        .take_while(|(a, b)| a == b)
        .count();
    let (n, m) = (x_rest.len() - end, y_rest.len() - end);
    let mut out = Vec::from_iter((0..start).map(|i| (i, i)));
    if n > 0 && m > 0 && n * m <= MAX_PAIRS {
        // The longest common run of the ends from `i` and `j` on.
        let mut longest = vec![0_u32; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                longest[at(i, j)] = if x_rest[i] == y_rest[j] {
                    longest[at(i + 1, j + 1)] + 1
                } else {
                    longest[at(i + 1, j)].max(longest[at(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if x_rest[i] == y_rest[j] {
                out.push((start + i, start + j));
                (i, j) = (i + 1, j + 1);
            } else if longest[at(i + 1, j)] >= longest[at(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    out.extend((0..end).rev().map(|i| (x.len() - 1 - i, y.len() - 1 - i)));
    out
}

/// The changed statements found so far, by version.
#[derive(Default)]
struct Found([Vec<(usize, TextRange)>; 2]);

impl Found {
    fn head(&mut self, version: usize, head: Option<Head>) {
        self.0[version].extend(head.map(|h| (h.address, h.place)));
    }

    /// Compares two lists of statements.
    fn blocks(&mut self, before: &[&Stmt], after: &[&Stmt]) {
        let keys = |list: &[&Stmt]| Vec::from_iter(list.iter().map(|s| key(s)));
        let same = common(&keys(before), &keys(after));
        let (mut i, mut j) = (0, 0);
        for (x, y) in same.into_iter().chain([(before.len(), after.len())]) {
            self.gap(&before[i..x], &after[j..y]);
            (i, j) = (x + 1, y + 1);
        }
    }

    /// Compares what stands in the two versions between equal statements.
    fn gap(&mut self, before: &[&Stmt], after: &[&Stmt]) {
        // Compound statements of the same kind are versions of each other:
        // the ones with the same first line, then in order.
        let mut pair = vec![None; before.len()];
        let mut taken = vec![false; after.len()];
        for same_head in [true, false] {
            for (i, b) in before.iter().enumerate() {
                let blocks = blocks_of(b);
                if pair[i].is_some() || blocks.is_empty() {
                    continue;
                }
                let main = |blocks: &[Block<'_>]| blocks[0].head.map(|h| h.key);
                // Another function or class is not a version of this one.
                let named = matches!(b, Stmt::FunctionDef(_) | Stmt::ClassDef(_));
                let found = after.iter().enumerate().position(|(j, a)| {
                    !taken[j]
                        && std::mem::discriminant(*a) == std::mem::discriminant(*b)
                        && (!same_head || main(&blocks) == main(&blocks_of(a)))
                        && (!named || name(a) == name(b))
                });
                if let Some(j) = found {
                    pair[i] = Some(j);
                    taken[j] = true;
                }
            }
        }
        for (b, j) in before.iter().zip(&pair) {
            if let Some(j) = j {
                self.compound(b, after[*j]);
            }
        }
        let old = Vec::from_iter(
            before
                .iter()
                .zip(&pair)
                .filter(|x| x.1.is_none())
                .map(|x| *x.0),
        );
        let new = Vec::from_iter(after.iter().zip(&taken).filter(|x| !x.1).map(|x| *x.0));
        self.unpaired(&old, &new);
    }

    /// Statements only one version has here: changed, but for those a new
    /// or a removed block holds and the other version has without it.
    fn unpaired(&mut self, before: &[&Stmt], after: &[&Stmt]) {
        let mut opened = [Vec::new(), Vec::new()];
        let mut any = false;
        for (version, list) in [before, after].into_iter().enumerate() {
            for stmt in list {
                let blocks = blocks_of(stmt);
                if blocks.is_empty() {
                    opened[version].push(*stmt);
                }
                for b in blocks {
                    any = true;
                    self.head(version, b.head);
                    opened[version].extend(b.body);
                }
            }
        }
        if any {
            let [old, new] = opened;
            return self.blocks(&old, &new);
        }
        for (version, list) in opened.iter().enumerate() {
            self.0[version].extend(list.iter().map(|s| (address(*s), s.range())));
        }
    }

    /// Compares two versions of a compound statement.
    fn compound(&mut self, before: &Stmt, after: &Stmt) {
        let (before, after) = (blocks_of(before), blocks_of(after));
        let mut pair = vec![None; before.len()];
        let mut taken = vec![false; after.len()];
        for same_head in [true, false] {
            for (i, b) in before.iter().enumerate() {
                if pair[i].is_some() {
                    continue;
                }
                let found = after.iter().enumerate().position(|(j, a)| {
                    !taken[j]
                        && a.part == b.part
                        && (!same_head || a.head.map(|h| h.key) == b.head.map(|h| h.key))
                });
                if let Some(j) = found {
                    pair[i] = Some(j);
                    taken[j] = true;
                }
            }
        }
        for (b, j) in before.iter().zip(&pair) {
            let Some(j) = j else { continue };
            let a = &after[*j];
            if a.head.map(|h| h.key) != b.head.map(|h| h.key) {
                self.head(0, b.head);
                self.head(1, a.head);
            }
            self.blocks(&b.body, &a.body);
        }
        let mut old = Vec::new();
        for (b, _) in before.iter().zip(&pair).filter(|x| x.1.is_none()) {
            self.head(0, b.head);
            old.extend(&b.body);
        }
        let mut new = Vec::new();
        for (a, _) in after.iter().zip(&taken).filter(|x| !x.1) {
            self.head(1, a.head);
            new.extend(&a.body);
        }
        self.blocks(&old, &new);
    }
}

fn name(stmt: &Stmt) -> Option<&str> {
    match stmt {
        Stmt::FunctionDef(f) => Some(f.name.as_str()),
        Stmt::ClassDef(c) => Some(c.name.as_str()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first lines of the changed statements of the function `f`.
    fn lines(before: &str, after: &str) -> [Vec<usize>; 2] {
        let parse = |text: &str| {
            ruff_python_parser::parse_module(text)
                .unwrap()
                .into_syntax()
        };
        let (b, a) = (parse(before), parse(after));
        let def = |m: &ruff_python_ast::ModModule| match &m.body[..] {
            [Stmt::FunctionDef(f)] => f.clone(),
            _ => panic!("one function expected"),
        };
        let (old, new) = (def(&b), def(&a));
        let [x, y] = changed_statements(Some(&old), Some(&new));
        let of = |found: Vec<(usize, TextRange)>, text: &str| {
            let mut out: Vec<usize> = found
                .iter()
                .map(|(_, r)| text[..r.start().to_usize()].matches('\n').count() + 1)
                .collect();
            out.sort_unstable();
            out
        };
        [of(x, before), of(y, after)]
    }

    #[test]
    fn docstrings_and_annotations_are_no_changes() {
        let got = lines(
            "def f(x):\n    'old'\n    y = x\n    return y\n",
            "def f(x: int) -> int:\n    'new'\n    y: int = x  # same\n    z: int\n    return (y)\n",
        );
        assert_eq!(got, [Vec::<usize>::new(), Vec::new()]);
    }

    #[test]
    fn only_the_statement_that_differs_counts() {
        let got = lines(
            "def f(x):\n    a = 1\n    if x:\n        b = 2\n        c = 3\n    return a\n",
            "def f(x):\n    a = 1\n    if x:\n        b = 2\n        c = 4\n    return a\n",
        );
        assert_eq!(got, [vec![5], vec![5]]);
    }

    #[test]
    fn a_changed_condition_is_its_line() {
        let got = lines(
            "def f(x):\n    if x > 1:\n        return 1\n    elif x < 0:\n        return 2\n    return 3\n",
            "def f(x):\n    if x > 1:\n        return 1\n    elif x <= 0:\n        return 2\n    return 3\n",
        );
        assert_eq!(got, [vec![4], vec![4]]);
    }

    #[test]
    fn code_put_into_a_block_is_the_same_code() {
        let got = lines(
            "def f(x):\n    a = g(x)\n    b = h(a)\n    return b\n",
            "def f(x):\n    if x:\n        a = g(x)\n        b = h(a)\n    else:\n        b = 0\n    return b\n",
        );
        assert_eq!(got, [vec![], vec![2, 6]]);
        let got = lines(
            "def f(x):\n    try:\n        a = g(x)\n    except ValueError:\n        a = 1\n    return a\n",
            "def f(x):\n    a = g(x)\n    return a\n",
        );
        assert_eq!(got, [vec![4, 5], vec![]]);
    }

    #[test]
    fn new_clauses_and_handlers_count_with_their_blocks() {
        let got = lines(
            "def f(x):\n    try:\n        return g(x)\n    except ValueError:\n        return 1\n",
            "def f(x):\n    try:\n        return g(x)\n    except ValueError:\n        return 1\n    except KeyError as e:\n        return e\n",
        );
        assert_eq!(got, [vec![], vec![6, 7]]);
        let got = lines(
            "def f(x):\n    match x:\n        case 1:\n            return 1\n",
            "def f(x):\n    match x:\n        case 1:\n            return 1\n        case 2:\n            return 2\n",
        );
        assert_eq!(got, [vec![], vec![5, 6]]);
    }

    #[test]
    fn removed_statements_are_in_the_old_version_only() {
        let got = lines(
            "def f(x):\n    if x is None:\n        return None\n    return x.y\n",
            "def f(x):\n    return x.y\n",
        );
        assert_eq!(got, [vec![2, 3], vec![]]);
    }

    #[test]
    fn a_change_in_a_function_inside_counts() {
        let got = lines(
            "def f(x):\n    def g():\n        return 1\n    return g\n",
            "def f(x):\n    def g():\n        return 2\n    return g\n",
        );
        assert_eq!(got, [vec![3], vec![3]]);
    }
}
