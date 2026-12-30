//! A backtracking matcher for Python's `re` syntax.
//!
//! CPython's `re` is a backtracking engine with leftmost-first alternation,
//! and so is this one, so the same pattern finds the same match. What could
//! differ is declined with [`Unsupported`] instead of guessed: Unicode
//! rules for `\w`, `\d`, `\s`, `\b` and case-insensitive matching on
//! non-ASCII text, syntax errors (their messages vary by version),
//! constructs this engine lacks (conditional groups, atomic groups,
//! possessive quantifiers, `\N{...}`), quantified sub-patterns that can
//! match the empty string, and runs over a step budget.

use super::bytes;
use super::value::Value;
use std::fmt;

pub const IGNORECASE: u32 = 2;
pub const LOCALE: u32 = 4;
pub const MULTILINE: u32 = 8;
pub const DOTALL: u32 = 16;
pub const UNICODE: u32 = 32;
pub const VERBOSE: u32 = 64;
pub const ASCII: u32 = 256;

/// Why a pattern or a match is not modeled.
#[derive(Debug, Clone, PartialEq)]
pub struct Unsupported(pub String);

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn no<T>(why: impl Into<String>) -> Result<T, Unsupported> {
    Err(Unsupported(why.into()))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cls {
    Digit,
    Word,
    Space,
}

/// How letters of both cases are taken as one.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fold {
    No,
    /// `re.ASCII` and patterns of bytes: letters outside ASCII are not.
    Ascii,
    Any,
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Range(char, char),
    Class(Cls, bool),
}

#[derive(Debug, Clone, PartialEq)]
struct Set {
    items: Vec<Item>,
    negated: bool,
    icase: bool,
    ascii: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Empty,
    Char(char, Fold),
    Any(bool),
    Set(Set),
    /// `^`: multiline or not.
    Bol(bool),
    /// `$`: multiline or not.
    Eol(bool),
    StartText,
    EndText,
    WordB(bool, bool),
    Group(Option<usize>, Box<Node>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
    Backref(usize, Fold),
    Look {
        ahead: bool,
        negate: bool,
        node: Box<Node>,
    },
}

#[derive(Clone, Copy)]
struct Flags {
    icase: bool,
    multiline: bool,
    dotall: bool,
    verbose: bool,
    ascii: bool,
}

impl Flags {
    fn fold(self) -> Fold {
        match (self.icase, self.ascii) {
            (false, _) => Fold::No,
            (true, true) => Fold::Ascii,
            (true, false) => Fold::Any,
        }
    }
}

struct Parser<'a> {
    src: &'a [char],
    /// The pattern is of bytes.
    bytes: bool,
    pos: usize,
    groups: usize,
    names: Vec<(String, usize)>,
    /// Groups whose closing parenthesis was seen.
    closed: Vec<usize>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.src.get(self.pos).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn rest_starts(&self, s: &str) -> bool {
        let s: Vec<char> = s.chars().collect();
        self.src[self.pos..].starts_with(&s)
    }

    fn skip_verbose(&mut self, fl: Flags) {
        if !fl.verbose {
            return;
        }
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => self.pos += 1,
                Some('#') => {
                    while let Some(c) = self.peek() {
                        self.pos += 1;
                        if c == '\n' {
                            break;
                        }
                    }
                }
                _ => return,
            }
        }
    }

    fn alternation(&mut self, fl: Flags) -> Result<Node, Unsupported> {
        let mut alts = vec![self.concat(fl)?];
        while self.eat('|') {
            alts.push(self.concat(fl)?);
        }
        Ok(if alts.len() == 1 {
            alts.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alt(alts)
        })
    }

    fn concat(&mut self, fl: Flags) -> Result<Node, Unsupported> {
        let mut items = Vec::new();
        loop {
            self.skip_verbose(fl);
            match self.peek() {
                None | Some('|') | Some(')') => break,
                _ => {}
            }
            let atom = self.atom(fl)?;
            let atom = self.quantified(atom, fl)?;
            items.push(atom);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Concat(items),
        })
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if start == self.pos {
            return None;
        }
        self.src[start..self.pos]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }

    /// `{m,n}` at the current position, or `None` (then `{` is literal).
    fn braces(&mut self) -> Result<Option<(u32, Option<u32>)>, Unsupported> {
        let save = self.pos;
        if !self.eat('{') {
            return Ok(None);
        }
        let min = self.number();
        let (min, max) = if self.eat(',') {
            let max = self.number();
            (min.unwrap_or(0), max)
        } else {
            match min {
                Some(m) => (m, Some(m)),
                None => {
                    self.pos = save;
                    return Ok(None);
                }
            }
        };
        if !self.eat('}') {
            self.pos = save;
            return Ok(None);
        }
        if max.is_some_and(|m| m < min) {
            return no("a repeat range with min over max is a pattern error");
        }
        Ok(Some((min, max)))
    }

    fn quantified(&mut self, atom: Node, fl: Flags) -> Result<Node, Unsupported> {
        self.skip_verbose(fl);
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => match self.braces()? {
                Some(r) => r,
                None => return Ok(atom),
            },
            _ => return Ok(atom),
        };
        let greedy = !self.eat('?');
        if matches!(self.peek(), Some('*' | '+' | '?' | '{')) && self.braces_ahead() {
            return no("possessive or repeated quantifiers are outside the simulation subset");
        }
        match atom {
            Node::Bol(_)
            | Node::Eol(_)
            | Node::StartText
            | Node::EndText
            | Node::WordB(..)
            | Node::Empty
            | Node::Look { .. } => {
                return no("a quantifier on an assertion is outside the simulation subset");
            }
            _ => {}
        }
        if nullable(&atom) && max != Some(1) {
            return no(
                "a repeated sub-pattern that can match the empty string is outside the simulation subset",
            );
        }
        if min > 1000 || max.is_some_and(|m| m > 1000) {
            return no("repeat counts over 1000 are outside the simulation subset");
        }
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
            greedy,
        })
    }

    /// A quantifier character follows (`{` only when it forms a range).
    fn braces_ahead(&mut self) -> bool {
        if self.peek() != Some('{') {
            return true;
        }
        let save = self.pos;
        let r = matches!(self.braces(), Ok(Some(_)));
        self.pos = save;
        r
    }

    fn group_name(&mut self, end: char) -> Result<String, Unsupported> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c != end) {
            self.pos += 1;
        }
        let name: String = self.src[start..self.pos].iter().collect();
        if !self.eat(end) {
            return no("an unterminated group name is a pattern error");
        }
        let mut chars = name.chars();
        if !chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return no("this group name is outside the simulation subset");
        }
        Ok(name)
    }

    fn atom(&mut self, fl: Flags) -> Result<Node, Unsupported> {
        let Some(c) = self.peek() else {
            return no("an unexpected end of pattern is a pattern error");
        };
        self.pos += 1;
        Ok(match c {
            '.' => Node::Any(fl.dotall),
            '^' => Node::Bol(fl.multiline),
            '$' => Node::Eol(fl.multiline),
            '*' | '+' | '?' => return no("nothing to repeat is a pattern error"),
            '{' => {
                self.pos -= 1;
                if matches!(self.braces(), Ok(Some(_))) {
                    return no("nothing to repeat is a pattern error");
                }
                self.pos += 1;
                Node::Char('{', fl.fold())
            }
            '[' => Node::Set(self.set(fl)?),
            '\\' => self.escape(fl)?,
            '(' => self.group(fl)?,
            c => Node::Char(c, fl.fold()),
        })
    }

    fn group(&mut self, fl: Flags) -> Result<Node, Unsupported> {
        if !self.eat('?') {
            self.groups += 1;
            let idx = self.groups;
            let inner = self.alternation(fl)?;
            if !self.eat(')') {
                return no("a missing ) is a pattern error");
            }
            self.closed.push(idx);
            return Ok(Node::Group(Some(idx), Box::new(inner)));
        }
        if self.eat(':') {
            let inner = self.alternation(fl)?;
            if !self.eat(')') {
                return no("a missing ) is a pattern error");
            }
            return Ok(Node::Group(None, Box::new(inner)));
        }
        if self.rest_starts("P<") {
            self.pos += 2;
            let name = self.group_name('>')?;
            if self.names.iter().any(|(n, _)| *n == name) {
                return no("a redefined group name is a pattern error");
            }
            self.groups += 1;
            let idx = self.groups;
            self.names.push((name, idx));
            let inner = self.alternation(fl)?;
            if !self.eat(')') {
                return no("a missing ) is a pattern error");
            }
            self.closed.push(idx);
            return Ok(Node::Group(Some(idx), Box::new(inner)));
        }
        if self.rest_starts("P=") {
            self.pos += 2;
            let name = self.group_name(')')?;
            let Some(&(_, idx)) = self.names.iter().find(|(n, _)| *n == name) else {
                return no("an unknown group name is a pattern error");
            };
            if !self.closed.contains(&idx) {
                return no("a reference to an open group is outside the simulation subset");
            }
            return Ok(Node::Backref(idx, fl.fold()));
        }
        if self.eat('#') {
            while let Some(c) = self.peek() {
                self.pos += 1;
                if c == ')' {
                    return Ok(Node::Empty);
                }
            }
            return no("an unterminated comment is a pattern error");
        }
        let look = if self.eat('=') {
            Some((true, false))
        } else if self.eat('!') {
            Some((true, true))
        } else if self.rest_starts("<=") {
            self.pos += 2;
            Some((false, false))
        } else if self.rest_starts("<!") {
            self.pos += 2;
            Some((false, true))
        } else {
            None
        };
        if let Some((ahead, negate)) = look {
            let inner = self.alternation(fl)?;
            if !self.eat(')') {
                return no("a missing ) is a pattern error");
            }
            if !ahead && fixed_width(&inner).is_none() {
                return no("a look-behind without a fixed width is a pattern error");
            }
            return Ok(Node::Look {
                ahead,
                negate,
                node: Box::new(inner),
            });
        }
        // Scoped flags `(?i:...)`; global flags `(?i)` only at the start.
        let start = self.pos;
        let mut on = fl;
        let mut off = false;
        while let Some(c) = self.peek() {
            match c {
                'i' => set_flag(&mut on.icase, off),
                'm' => set_flag(&mut on.multiline, off),
                's' => set_flag(&mut on.dotall, off),
                'x' => set_flag(&mut on.verbose, off),
                'a' => on.ascii = !off,
                'u' if !self.bytes => {}
                '-' if !off => off = true,
                _ => break,
            }
            self.pos += 1;
        }
        if self.pos == start {
            return no("this group syntax is outside the simulation subset");
        }
        if self.eat(':') {
            let inner = self.alternation(on)?;
            if !self.eat(')') {
                return no("a missing ) is a pattern error");
            }
            return Ok(Node::Group(None, Box::new(inner)));
        }
        no("inline flags not at the start of the pattern are outside the simulation subset")
    }

    fn escape(&mut self, fl: Flags) -> Result<Node, Unsupported> {
        let Some(c) = self.peek() else {
            return no("a trailing backslash is a pattern error");
        };
        self.pos += 1;
        let class = |cls, neg| {
            Node::Set(Set {
                items: vec![Item::Class(cls, neg)],
                negated: false,
                icase: false,
                ascii: fl.ascii,
            })
        };
        Ok(match c {
            'd' => class(Cls::Digit, false),
            'D' => class(Cls::Digit, true),
            'w' => class(Cls::Word, false),
            'W' => class(Cls::Word, true),
            's' => class(Cls::Space, false),
            'S' => class(Cls::Space, true),
            'b' => Node::WordB(true, fl.ascii),
            'B' => Node::WordB(false, fl.ascii),
            'A' => Node::StartText,
            'Z' => Node::EndText,
            '1'..='9' => {
                let mut n = c.to_digit(10).unwrap_or(0) as usize;
                if let Some(d) = self.peek().and_then(|d| d.to_digit(10)) {
                    // `\12` is group 12; three octal digits are a char.
                    if self.src.get(self.pos + 1).is_some_and(|x| x.is_digit(8))
                        && c <= '7'
                        && d <= 7
                    {
                        return no("octal escapes are outside the simulation subset");
                    }
                    n = n * 10 + d as usize;
                    self.pos += 1;
                }
                if !self.closed.contains(&n) {
                    return no("a reference to a missing or open group is a pattern error");
                }
                Node::Backref(n, fl.fold())
            }
            c => match self.code_escape(c)? {
                Ok(c) => Node::Char(c, fl.fold()),
                // No text of the simulation holds a surrogate.
                Err(_) => Node::Set(Set {
                    items: Vec::new(),
                    negated: false,
                    icase: false,
                    ascii: fl.ascii,
                }),
            },
        })
    }

    /// [`Parser::char_escape`], or the surrogate (`\ud800`) it stands for.
    fn code_escape(&mut self, c: char) -> Result<Result<char, u32>, Unsupported> {
        let (from, digits) = (self.pos, if c == 'u' { 4 } else { 8 });
        let text = self.src.get(from..from + digits);
        let code = (matches!(c, 'u' | 'U') && !self.bytes)
            .then(|| u32::from_str_radix(&text?.iter().collect::<String>(), 16).ok())
            .flatten();
        if let Some(code @ 0xD800..=0xDFFF) = code {
            self.pos += digits;
            return Ok(Err(code));
        }
        self.char_escape(c).map(Ok)
    }

    /// An escape that stands for one character (also inside a set).
    fn char_escape(&mut self, c: char) -> Result<char, Unsupported> {
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'f' => '\x0c',
            'v' => '\x0b',
            'a' => '\x07',
            '0' => {
                let mut v = 0u32;
                let mut k = 0;
                while k < 2 && self.peek().is_some_and(|d| d.is_digit(8)) {
                    v = v * 8 + self.peek().and_then(|d| d.to_digit(8)).unwrap_or(0);
                    self.pos += 1;
                    k += 1;
                }
                char::from_u32(v).unwrap_or('\0')
            }
            'x' => self.hex(2)?,
            'u' if !self.bytes => self.hex(4)?,
            'U' if !self.bytes => self.hex(8)?,
            c if c.is_ascii_alphanumeric() => {
                return no(format!("the escape \\{c} is outside the simulation subset"));
            }
            c => c,
        })
    }

    fn hex(&mut self, n: usize) -> Result<char, Unsupported> {
        let digits: String = self
            .src
            .get(self.pos..self.pos + n)
            .map_or(String::new(), |s| s.iter().collect());
        if digits.len() != n || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return no("an incomplete hex escape is a pattern error");
        }
        self.pos += n;
        u32::from_str_radix(&digits, 16)
            .ok()
            .and_then(char::from_u32)
            .map_or_else(|| no("an invalid code point is a pattern error"), Ok)
    }

    fn set(&mut self, fl: Flags) -> Result<Set, Unsupported> {
        let negated = self.eat('^');
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                return no("an unterminated character set is a pattern error");
            };
            if c == ']' && !first {
                self.pos += 1;
                break;
            }
            first = false;
            if self.rest_starts("[:")
                || self.rest_starts("--")
                || self.rest_starts("&&")
                || self.rest_starts("~~")
                || self.rest_starts("||")
            {
                // CPython warns about these (possible future set syntax).
                return no("this character set syntax is outside the simulation subset");
            }
            self.pos += 1;
            let lo = if c == '\\' {
                let Some(e) = self.peek() else {
                    return no("a trailing backslash is a pattern error");
                };
                self.pos += 1;
                let cls = match e {
                    'd' => Some((Cls::Digit, false)),
                    'D' => Some((Cls::Digit, true)),
                    'w' => Some((Cls::Word, false)),
                    'W' => Some((Cls::Word, true)),
                    's' => Some((Cls::Space, false)),
                    'S' => Some((Cls::Space, true)),
                    _ => None,
                };
                if let Some((cls, neg)) = cls {
                    items.push(Item::Class(cls, neg));
                    continue;
                }
                match e {
                    'b' => Ok('\x08'),
                    '1'..='9' => return no("octal escapes are outside the simulation subset"),
                    e => self.code_escape(e)?,
                }
            } else {
                Ok(c)
            };
            if self.peek() == Some('-') && self.src.get(self.pos + 1).is_some_and(|&x| x != ']') {
                self.pos += 1;
                let Some(h) = self.peek() else {
                    return no("an unterminated character set is a pattern error");
                };
                self.pos += 1;
                let hi = if h == '\\' {
                    let Some(e) = self.peek() else {
                        return no("a trailing backslash is a pattern error");
                    };
                    self.pos += 1;
                    match e {
                        'b' => Ok('\x08'),
                        'd' | 'D' | 'w' | 'W' | 's' | 'S' => {
                            return no("a range with a class is a pattern error");
                        }
                        e => self.code_escape(e)?,
                    }
                } else {
                    Ok(h)
                };
                let code = |c: Result<char, u32>| c.map_or_else(|s| s, u32::from);
                if code(hi) < code(lo) {
                    return no("a bad character range is a pattern error");
                }
                // Of a range the characters that are no surrogates.
                let (lo, hi) = (lo.unwrap_or('\u{E000}'), hi.unwrap_or('\u{D7FF}'));
                if lo <= hi {
                    items.push(Item::Range(lo, hi));
                }
            } else if let Ok(lo) = lo {
                items.push(Item::Range(lo, lo));
            }
        }
        Ok(Set {
            items,
            negated,
            icase: fl.icase,
            ascii: fl.ascii,
        })
    }
}

fn set_flag(slot: &mut bool, off: bool) {
    *slot = !off;
}

fn nullable(n: &Node) -> bool {
    match n {
        Node::Empty
        | Node::Bol(_)
        | Node::Eol(_)
        | Node::StartText
        | Node::EndText
        | Node::WordB(..)
        | Node::Look { .. } => true,
        // A group that matched empty makes its reference empty too.
        Node::Backref(..) => true,
        Node::Char(..) | Node::Any(_) | Node::Set(_) => false,
        Node::Group(_, n) => nullable(n),
        Node::Concat(v) => v.iter().all(nullable),
        Node::Alt(v) => v.iter().any(nullable),
        Node::Repeat { node, min, .. } => *min == 0 || nullable(node),
    }
}

fn fixed_width(n: &Node) -> Option<usize> {
    match n {
        Node::Empty
        | Node::Bol(_)
        | Node::Eol(_)
        | Node::StartText
        | Node::EndText
        | Node::WordB(..)
        | Node::Look { .. } => Some(0),
        Node::Char(..) | Node::Any(_) | Node::Set(_) => Some(1),
        Node::Backref(..) => None,
        Node::Group(_, n) => fixed_width(n),
        Node::Concat(v) => v.iter().map(fixed_width).sum(),
        Node::Alt(v) => {
            let w = fixed_width(v.first()?)?;
            v.iter().all(|x| fixed_width(x) == Some(w)).then_some(w)
        }
        Node::Repeat { node, min, max, .. } => {
            (Some(*min) == *max).then(|| fixed_width(node).map(|w| w * *min as usize))?
        }
    }
}

#[derive(Debug, Clone)]
enum Inst {
    Char(char, Fold),
    Any(bool),
    Set(Box<Set>),
    Bol(bool),
    Eol(bool),
    StartText,
    EndText,
    WordB(bool, bool),
    Save(usize),
    /// Try the first target, then the second.
    Split(usize, usize),
    Jmp(usize),
    Backref(usize, Fold),
    Look {
        ahead: bool,
        negate: bool,
        width: usize,
        prog: Box<[Inst]>,
    },
    Match,
}

struct Compiler {
    prog: Vec<Inst>,
}

impl Compiler {
    fn emit(&mut self, i: Inst) -> usize {
        self.prog.push(i);
        self.prog.len() - 1
    }

    fn node(&mut self, n: &Node) -> Result<(), Unsupported> {
        if self.prog.len() > 100_000 {
            return no("the pattern is too large for the simulation");
        }
        match n {
            Node::Empty => {}
            Node::Char(c, i) => {
                self.emit(Inst::Char(*c, *i));
            }
            Node::Any(d) => {
                self.emit(Inst::Any(*d));
            }
            Node::Set(s) => {
                self.emit(Inst::Set(Box::new(s.clone())));
            }
            Node::Bol(m) => {
                self.emit(Inst::Bol(*m));
            }
            Node::Eol(m) => {
                self.emit(Inst::Eol(*m));
            }
            Node::StartText => {
                self.emit(Inst::StartText);
            }
            Node::EndText => {
                self.emit(Inst::EndText);
            }
            Node::WordB(b, a) => {
                self.emit(Inst::WordB(*b, *a));
            }
            Node::Group(idx, inner) => {
                if let Some(i) = idx {
                    self.emit(Inst::Save(2 * i));
                }
                self.node(inner)?;
                if let Some(i) = idx {
                    self.emit(Inst::Save(2 * i + 1));
                }
            }
            Node::Concat(v) => {
                for x in v {
                    self.node(x)?;
                }
            }
            Node::Alt(v) => {
                let mut jumps = Vec::new();
                for (k, x) in v.iter().enumerate() {
                    if k + 1 < v.len() {
                        let split = self.emit(Inst::Split(0, 0));
                        self.node(x)?;
                        jumps.push(self.emit(Inst::Jmp(0)));
                        let next = self.prog.len();
                        self.prog[split] = Inst::Split(split + 1, next);
                    } else {
                        self.node(x)?;
                    }
                }
                let end = self.prog.len();
                for j in jumps {
                    self.prog[j] = Inst::Jmp(end);
                }
            }
            Node::Repeat {
                node,
                min,
                max,
                greedy,
            } => {
                for _ in 0..*min {
                    self.node(node)?;
                }
                match max {
                    None => {
                        let split = self.emit(Inst::Split(0, 0));
                        self.node(node)?;
                        self.emit(Inst::Jmp(split));
                        let out = self.prog.len();
                        self.prog[split] = if *greedy {
                            Inst::Split(split + 1, out)
                        } else {
                            Inst::Split(out, split + 1)
                        };
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.emit(Inst::Split(0, 0)));
                            self.node(node)?;
                        }
                        let out = self.prog.len();
                        for s in splits {
                            self.prog[s] = if *greedy {
                                Inst::Split(s + 1, out)
                            } else {
                                Inst::Split(out, s + 1)
                            };
                        }
                    }
                }
            }
            Node::Backref(i, c) => {
                self.emit(Inst::Backref(*i, *c));
            }
            Node::Look {
                ahead,
                negate,
                node,
            } => {
                let mut sub = Compiler { prog: Vec::new() };
                sub.node(node)?;
                sub.emit(Inst::Match);
                self.emit(Inst::Look {
                    ahead: *ahead,
                    negate: *negate,
                    width: if *ahead {
                        0
                    } else {
                        fixed_width(node).unwrap_or(0)
                    },
                    prog: sub.prog.into_boxed_slice(),
                });
            }
        }
        Ok(())
    }
}

/// A compiled pattern.
#[derive(Debug, Clone)]
pub struct Regex {
    /// Of a pattern of bytes: one character for each.
    pub pattern: String,
    pub bytes: bool,
    /// The flags as `Pattern.flags` shows them (with `re.UNICODE`).
    pub flags: u32,
    pub groups: usize,
    pub names: Vec<(String, usize)>,
    prog: Vec<Inst>,
}

impl Regex {
    /// A piece of the text matched: `str` or `bytes`, like the pattern.
    pub fn value(&self, text: &[char]) -> Value {
        if self.bytes {
            return bytes::of_latin(text.iter().copied());
        }
        Value::str(&text.iter().collect::<String>())
    }

    /// The pattern as it was given.
    pub fn source(&self) -> Value {
        self.value(&self.pattern.chars().collect::<Vec<char>>())
    }
}

impl PartialEq for Regex {
    /// `re.Pattern` equality: same pattern text and flags.
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern && self.flags == other.flags && self.bytes == other.bytes
    }
}

/// Group spans of a match: `[start0, end0, start1, end1, ...]`.
pub type Spans = Vec<Option<usize>>;

pub fn compile(pattern: &str, flags: u32) -> Result<Regex, Unsupported> {
    compile_tree(pattern, flags, false).map(|(regex, _)| regex)
}

/// A pattern of bytes: `text` holds one character for each.
pub fn compile_bytes(text: &str, flags: u32) -> Result<Regex, Unsupported> {
    compile_tree(text, flags, true).map(|(regex, _)| regex)
}

fn compile_tree(pattern: &str, flags: u32, bytes: bool) -> Result<(Regex, Node), Unsupported> {
    if flags & LOCALE != 0 {
        return no("re.LOCALE is outside the simulation subset");
    }
    if flags & !(IGNORECASE | MULTILINE | DOTALL | UNICODE | VERBOSE | ASCII) != 0 {
        return no("these regular expression flags are outside the simulation subset");
    }
    let src: Vec<char> = pattern.chars().collect();
    let mut fl = Flags {
        icase: flags & IGNORECASE != 0,
        multiline: flags & MULTILINE != 0,
        dotall: flags & DOTALL != 0,
        verbose: flags & VERBOSE != 0,
        ascii: bytes || flags & ASCII != 0,
    };
    let mut p = Parser {
        src: &src,
        bytes,
        pos: 0,
        groups: 0,
        names: Vec::new(),
        closed: Vec::new(),
    };
    // Global inline flags at the start: `(?i)`, `(?x)`...
    let mut extra = 0;
    while p.rest_starts("(?") {
        let save = p.pos;
        p.pos += 2;
        let start = p.pos;
        while let Some(c) = p.peek() {
            match c {
                'i' => {
                    fl.icase = true;
                    extra |= IGNORECASE;
                }
                'm' => {
                    fl.multiline = true;
                    extra |= MULTILINE;
                }
                's' => {
                    fl.dotall = true;
                    extra |= DOTALL;
                }
                'x' => {
                    fl.verbose = true;
                    extra |= VERBOSE;
                }
                'a' => {
                    fl.ascii = true;
                    extra |= ASCII;
                }
                'u' if !bytes => {}
                'L' => return no("re.LOCALE is outside the simulation subset"),
                _ => break,
            }
            p.pos += 1;
        }
        if p.pos > start && p.eat(')') {
            continue;
        }
        p.pos = save;
        break;
    }
    let node = p.alternation(fl)?;
    if p.pos < src.len() {
        return no("an unbalanced ) is a pattern error");
    }
    let mut c = Compiler { prog: Vec::new() };
    c.emit(Inst::Save(0));
    c.node(&node)?;
    c.emit(Inst::Save(1));
    c.emit(Inst::Match);
    let all = flags | extra;
    let regex = Regex {
        pattern: pattern.to_owned(),
        bytes,
        flags: if all & ASCII == 0 && !bytes {
            all | UNICODE
        } else {
            all
        },
        groups: p.groups,
        names: p.names,
        prog: c.prog,
    };
    Ok((regex, node))
}

/// Texts `pattern` matches as a whole: with what it leaves optional, without
/// it, and with other alternatives. Empty where none is found.
pub fn samples(pattern: &str, flags: u32) -> Vec<String> {
    let Ok((regex, node)) = compile_tree(pattern, flags, false) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for way in 0..SAMPLE_WAYS {
        let mut sample = Sample {
            way,
            text: String::new(),
            groups: vec![None; regex.groups + 1],
        };
        if sample.node(&node).is_none() || sample.text.len() > SAMPLE_LEN {
            continue;
        }
        let chars: Vec<char> = sample.text.chars().collect();
        let mut budget = SAMPLE_STEPS;
        let matches = regex.find(&chars, 0, chars.len(), Mode::Search, None, &mut budget);
        if matches!(matches, Ok(Some(_))) && !out.contains(&sample.text) {
            out.push(sample.text);
        }
    }
    out
}

const SAMPLE_WAYS: usize = 4;
const SAMPLE_LEN: usize = 400;
const SAMPLE_STEPS: u64 = 20_000;

/// A text made along a pattern.
struct Sample {
    /// Counts the texts made of one pattern.
    way: usize,
    text: String,
    /// What the groups matched.
    groups: Vec<Option<String>>,
}

impl Sample {
    /// `None` where no text is found for a part.
    fn node(&mut self, node: &Node) -> Option<()> {
        if self.text.len() > SAMPLE_LEN {
            return None;
        }
        match node {
            Node::Char(c, _) => self.text.push(*c),
            Node::Any(_) => self.text.push('x'),
            Node::Set(set) => {
                let c = self.of_set(set)?;
                self.text.push(c);
            }
            Node::Group(at, inner) => {
                let start = self.text.len();
                self.node(inner)?;
                if let Some(place) = at.and_then(|at| self.groups.get_mut(at)) {
                    *place = Some(self.text[start..].to_owned());
                }
            }
            Node::Concat(all) => all.iter().try_for_each(|n| self.node(n))?,
            Node::Alt(all) => self.node(all.get(self.way.div_ceil(2) % all.len())?)?,
            Node::Repeat { node, min, max, .. } => {
                let wanted = match self.way {
                    0 | 3 => 1,
                    1 => *min,
                    _ => 2,
                };
                let times = wanted.max(*min).min(max.unwrap_or(u32::MAX));
                (0..times).try_for_each(|_| self.node(node))?;
            }
            Node::Backref(at, _) => {
                let text = self.groups.get(*at)?.clone()?;
                self.text.push_str(&text);
            }
            // The text is checked with the pattern in the end.
            Node::Empty
            | Node::Bol(_)
            | Node::Eol(_)
            | Node::StartText
            | Node::EndText
            | Node::WordB(..)
            | Node::Look { .. } => {}
        }
        Some(())
    }

    fn of_set(&self, set: &Set) -> Option<char> {
        let usual = ['a', '1', 'B', '_', '-', '.', ' ', '/', ':', '\n'];
        let first = set.items.iter().filter_map(|i| match i {
            Item::Range(from, _) => Some(*from),
            Item::Class(..) => None,
        });
        let turn = if self.way == 2 { 1 } else { 0 };
        let mut usual = usual;
        usual.rotate_left(turn);
        (usual.into_iter().chain(first)).find(|c| set_has(set, *c) == Ok(true))
    }
}

/// How a match is tried.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// At `pos` only (`re.match`).
    Match,
    /// At `pos` only, through to the end (`re.fullmatch`).
    Full,
    /// At the first position from `pos` where one matches (`re.search`).
    Search,
}

/// Why a match could not be decided.
#[derive(Debug)]
pub enum Fail {
    Unsupported(Unsupported),
    Budget,
}

impl From<Unsupported> for Fail {
    fn from(u: Unsupported) -> Self {
        Fail::Unsupported(u)
    }
}

const SPACES: &[char] = &[
    ' ', '\t', '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\x1f',
];
/// Those of them `re.ASCII` leaves.
const ASCII_SPACES: usize = 6;

/// `\d`, `\w`, `\s` on one char (`None`: Unicode rules not modeled).
fn class_has(cls: Cls, c: char, ascii: bool) -> Option<bool> {
    if !c.is_ascii() {
        return if ascii { Some(false) } else { None };
    }
    Some(match cls {
        Cls::Digit => c.is_ascii_digit(),
        Cls::Word => c.is_ascii_alphanumeric() || c == '_',
        Cls::Space if ascii => SPACES[..ASCII_SPACES].contains(&c),
        Cls::Space => SPACES.contains(&c),
    })
}

fn is_word(c: char, ascii: bool) -> Result<bool, Unsupported> {
    class_has(Cls::Word, c, ascii).map_or_else(
        || no("\\b next to non-ASCII text is outside the simulation subset"),
        Ok,
    )
}

fn set_has(s: &Set, c: char) -> Result<bool, Unsupported> {
    let unicode = || no("Unicode classes and case folding are outside the simulation subset");
    if s.icase && !s.ascii && !c.is_ascii() {
        return unicode();
    }
    let mut hit = false;
    for item in &s.items {
        let found = match *item {
            Item::Range(lo, hi) => {
                if s.icase && !s.ascii && (!lo.is_ascii() || !hi.is_ascii()) {
                    return unicode();
                }
                let within = |x: char| lo <= x && x <= hi;
                within(c)
                    || (s.icase
                        && (within(c.to_ascii_lowercase()) || within(c.to_ascii_uppercase())))
            }
            Item::Class(cls, neg) => match class_has(cls, c, s.ascii) {
                Some(b) => b != neg,
                None => return unicode(),
            },
        };
        if found {
            hit = true;
            break;
        }
    }
    Ok(hit != s.negated)
}

fn char_eq(p: char, c: char, fold: Fold) -> Result<bool, Unsupported> {
    if fold == Fold::No || p == c {
        return Ok(p == c);
    }
    if fold == Fold::Ascii {
        return Ok(p.eq_ignore_ascii_case(&c));
    }
    if !p.is_ascii() || !c.is_ascii() {
        if p.is_alphabetic() || c.is_alphabetic() {
            return no(
                "case-insensitive matching of non-ASCII text is outside the simulation subset",
            );
        }
        return Ok(false);
    }
    Ok(p.eq_ignore_ascii_case(&c))
}

struct Vm<'a> {
    text: &'a [char],
    budget: &'a mut u64,
}

impl Vm<'_> {
    /// Run `prog` at `pos`; `None` when it does not match. `refuse` is a
    /// start position where an empty match does not count (`finditer`
    /// after an empty match). `end` is where the match must end
    /// (`fullmatch`, look-behind).
    fn run(
        &mut self,
        prog: &[Inst],
        pos: usize,
        caps: &mut Spans,
        refuse: Option<usize>,
        end: Option<usize>,
    ) -> Result<Option<usize>, Fail> {
        let mut stack: Vec<(usize, usize, Spans)> = vec![(0, pos, caps.clone())];
        let text = self.text;
        while let Some((mut pc, mut at, mut cur)) = stack.pop() {
            loop {
                if *self.budget == 0 {
                    return Err(Fail::Budget);
                }
                *self.budget -= 1;
                let ok = match &prog[pc] {
                    Inst::Match => {
                        if end.is_some_and(|e| e != at)
                            || refuse.is_some_and(|r| r == pos && at == pos)
                        {
                            false
                        } else {
                            *caps = cur;
                            return Ok(Some(at));
                        }
                    }
                    Inst::Char(p, i) => match text.get(at) {
                        Some(&c) if char_eq(*p, c, *i)? => {
                            at += 1;
                            true
                        }
                        _ => false,
                    },
                    Inst::Any(dotall) => match text.get(at) {
                        Some(&c) if *dotall || c != '\n' => {
                            at += 1;
                            true
                        }
                        _ => false,
                    },
                    Inst::Set(s) => match text.get(at) {
                        Some(&c) if set_has(s, c)? => {
                            at += 1;
                            true
                        }
                        _ => false,
                    },
                    Inst::Bol(m) => at == 0 || (*m && text[at - 1] == '\n'),
                    Inst::Eol(m) => {
                        at == text.len() || (text[at] == '\n' && (*m || at + 1 == text.len()))
                    }
                    Inst::StartText => at == 0,
                    Inst::EndText => at == text.len(),
                    Inst::WordB(b, ascii) => {
                        let before = at > 0 && is_word(text[at - 1], *ascii)?;
                        let after = at < text.len() && is_word(text[at], *ascii)?;
                        (before != after) == *b
                    }
                    Inst::Save(slot) => {
                        cur[*slot] = Some(at);
                        true
                    }
                    Inst::Split(a, b) => {
                        stack.push((*b, at, cur.clone()));
                        pc = *a;
                        continue;
                    }
                    Inst::Jmp(t) => {
                        pc = *t;
                        continue;
                    }
                    Inst::Backref(g, fold) => match (cur[2 * g], cur[2 * g + 1]) {
                        (Some(s), Some(e)) => {
                            let n = e - s;
                            if at + n > text.len() {
                                false
                            } else {
                                let mut same = true;
                                for k in 0..n {
                                    if !char_eq(text[s + k], text[at + k], *fold)? {
                                        same = false;
                                        break;
                                    }
                                }
                                if same {
                                    at += n;
                                }
                                same
                            }
                        }
                        // A reference to a group that did not take part
                        // fails.
                        _ => false,
                    },
                    Inst::Look {
                        ahead,
                        negate,
                        width,
                        prog: sub,
                    } => {
                        let start = if *ahead {
                            Some(at)
                        } else {
                            at.checked_sub(*width)
                        };
                        let mut inner = cur.clone();
                        let found = match start {
                            Some(s) => {
                                let mut vm = Vm {
                                    text,
                                    budget: self.budget,
                                };
                                let stop = if *ahead { None } else { Some(at) };
                                vm.run(sub, s, &mut inner, None, stop)?.is_some()
                            }
                            None => false,
                        };
                        if found && !*negate {
                            cur = inner;
                        }
                        found != *negate
                    }
                };
                if !ok {
                    break;
                }
                pc += 1;
            }
        }
        Ok(None)
    }
}

impl Regex {
    /// The first match in `text[..endpos]` from `pos`: group spans.
    pub fn find(
        &self,
        text: &[char],
        pos: usize,
        endpos: usize,
        mode: Mode,
        refuse_empty_at: Option<usize>,
        budget: &mut u64,
    ) -> Result<Option<Spans>, Fail> {
        let endpos = endpos.min(text.len());
        let text = &text[..endpos];
        if pos > endpos {
            return Ok(None);
        }
        let mut vm = Vm { text, budget };
        let starts = match mode {
            Mode::Match | Mode::Full => pos..=pos,
            Mode::Search => pos..=endpos,
        };
        for s in starts {
            let mut caps = vec![None; 2 * (self.groups + 1)];
            if vm
                .run(
                    &self.prog,
                    s,
                    &mut caps,
                    refuse_empty_at,
                    (mode == Mode::Full).then_some(endpos),
                )?
                .is_some()
            {
                return Ok(Some(caps));
            }
        }
        Ok(None)
    }

    /// Successive non-overlapping matches (`finditer`, `findall`, `sub`,
    /// `split`), as CPython 3.7+: an empty match may follow a non-empty
    /// one, but not start where the previous empty match was.
    pub fn find_all(
        &self,
        text: &[char],
        limit: usize,
        budget: &mut u64,
    ) -> Result<Vec<Spans>, Fail> {
        let mut out = Vec::new();
        let mut pos = 0;
        let mut refuse = None;
        while pos <= text.len() && (limit == 0 || out.len() < limit) {
            let Some(m) = self.find(text, pos, text.len(), Mode::Search, refuse, budget)? else {
                break;
            };
            let (s, e) = (m[0].unwrap_or(pos), m[1].unwrap_or(pos));
            refuse = (s == e).then_some(e);
            pos = e;
            out.push(m);
        }
        Ok(out)
    }

    /// The group number of a name.
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.names.iter().find(|(n, _)| n == name).map(|(_, i)| *i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(p: &str, t: &str, mode: Mode) -> Option<(usize, usize)> {
        let r = compile(p, 0).unwrap();
        let text: Vec<char> = t.chars().collect();
        let mut budget = 1_000_000;
        r.find(&text, 0, text.len(), mode, None, &mut budget)
            .unwrap()
            .map(|m| (m[0].unwrap(), m[1].unwrap()))
    }

    #[test]
    fn matches_like_python() {
        assert_eq!(find(r"a+", "baaa", Mode::Search), Some((1, 4)));
        assert_eq!(find(r"a+?", "baaa", Mode::Search), Some((1, 2)));
        assert_eq!(find(r"a|ab", "ab", Mode::Match), Some((0, 1)));
        assert_eq!(find(r"a|ab", "ab", Mode::Full), Some((0, 2)));
        assert_eq!(find(r"\d{2,3}", "x12345", Mode::Search), Some((1, 4)));
        assert_eq!(find(r"^abc$", "abc\n", Mode::Search), Some((0, 3)));
        assert_eq!(find(r"(?<=a)b", "cab", Mode::Search), Some((2, 3)));
        assert_eq!(find(r"(\w)\1", "abccd", Mode::Search), Some((2, 4)));
        assert_eq!(find(r"(?i)HELLO", "say hello", Mode::Search), Some((4, 9)));
        assert_eq!(find(r"[^a-c]+", "abcdefa", Mode::Search), Some((3, 6)));
        assert_eq!(find(r"x(?!y)", "xyxz", Mode::Search), Some((2, 3)));
        assert!(compile(r"(a*)*", 0).is_err());
        assert!(compile(r"(?(1)a|b)", 0).is_err());
    }

    #[test]
    fn find_all_handles_empty_matches() {
        let r = compile(r"x*", 0).unwrap();
        let text: Vec<char> = "axxb".chars().collect();
        let mut budget = 1_000_000;
        let spans: Vec<(usize, usize)> = r
            .find_all(&text, 0, &mut budget)
            .unwrap()
            .iter()
            .map(|m| (m[0].unwrap(), m[1].unwrap()))
            .collect();
        // re.findall('x*', 'axxb') == ['', 'xx', '', '']
        assert_eq!(spans, vec![(0, 0), (1, 3), (3, 3), (4, 4)]);
    }
}
