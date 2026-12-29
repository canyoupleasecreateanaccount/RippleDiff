//! Values shaped as the code reads them: a dict with the keys it reads, and
//! in it the dicts and lists it reads from those (`job["request"]["plan"]`,
//! `for row in rows: row["id"]`), also where another function reads them.

use std::collections::BTreeMap;

use ruff_text_size::Ranged;

use super::*;

/// Functions read for one value, and calls followed into one another.
const FUNCTIONS: usize = 24;
const CALLS: usize = 3;
/// Dicts and lists inside one another.
const LEVELS: usize = 5;
/// Values made for one shape, and for the dict that is the only input.
pub(super) const VALUES: usize = 9;
pub(super) const VALUES_ALONE: usize = 24;

/// One step into a value.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Step {
    /// `x["name"]`, `x.get("name")`
    Key(String),
    /// `for item in x`, `x[0]`
    Item,
    /// `for k, value in x.items()`
    Value,
    /// `json.loads(x)`
    Json,
}

type Path = Vec<Step>;

/// How the code reads a value.
#[derive(Default)]
pub(super) struct Shape {
    keys: Vec<(String, Shape)>,
    items: Option<Box<Shape>>,
    values: Option<Box<Shape>>,
    /// It is a text, read as JSON: what comes out.
    json: Option<Box<Shape>>,
    /// Literals it is compared with.
    compared: Vec<Value>,
    kind: Option<&'static str>,
    /// An attribute no builtin type has is read from it.
    object: bool,
    /// `len(x)`: it has items or characters.
    sized: bool,
    /// `if x`, `not x`: the code asks whether it is empty.
    asked: bool,
    /// Read as `x["name"]`, which needs the key.
    needed: bool,
    /// The versions that read it, one bit each.
    sides: u8,
}

impl Shape {
    fn at(&mut self, path: &[Step], side: u8) -> &mut Shape {
        self.sides |= side;
        let Some((step, rest)) = path.split_first() else {
            return self;
        };
        let next = match step {
            Step::Key(k) => {
                let at = (self.keys.iter()).position(|(x, _)| x == k);
                let at = at.unwrap_or_else(|| {
                    self.keys.push((k.clone(), Shape::default()));
                    self.keys.len() - 1
                });
                &mut self.keys[at].1
            }
            Step::Item => self.items.get_or_insert_default(),
            Step::Value => self.values.get_or_insert_default(),
            Step::Json => self.json.get_or_insert_default(),
        };
        next.at(rest, side)
    }

    /// Whether it is a dict or a list the code reads something from.
    fn is_nested(&self) -> bool {
        let tells = |s: &Shape| {
            !s.keys.is_empty()
                || s.items.is_some()
                || s.values.is_some()
                || s.json.is_some()
                || !s.compared.is_empty()
                || s.kind.is_some()
        };
        !self.keys.is_empty()
            || [&self.items, &self.values]
                .into_iter()
                .flatten()
                .any(|s| tells(s))
    }

    /// Whether what it holds is a dict or a list again.
    fn is_deep(&self) -> bool {
        (self.keys.iter().map(|(_, s)| s))
            .chain(self.items.as_deref())
            .chain(self.values.as_deref())
            .any(Shape::is_container)
    }

    /// Whether it is a dict or a list.
    pub(super) fn is_container(&self) -> bool {
        !self.keys.is_empty() || self.values.is_some() || self.items.is_some()
    }

    /// Whether it is a list of dicts or lists.
    pub(super) fn is_list_of_containers(&self) -> bool {
        self.is_list() && self.is_deep()
    }

    /// The names of the keys the code reads.
    pub(super) fn key_names(&self) -> impl Iterator<Item = &String> {
        self.keys.iter().map(|(k, _)| k)
    }

    /// The same without some of its keys.
    pub(super) fn without(mut self, names: &[String]) -> Shape {
        self.keys.retain(|(k, _)| !names.contains(k));
        self
    }

    fn is_list(&self) -> bool {
        self.keys.is_empty() && self.values.is_none() && self.items.is_some()
    }
}

/// The methods of dicts, lists and texts: reading one says no object is
/// needed.
fn of_builtins(attr: &str) -> bool {
    matches!(
        attr,
        "get"
            | "items"
            | "keys"
            | "values"
            | "pop"
            | "popitem"
            | "setdefault"
            | "update"
            | "copy"
            | "clear"
            | "append"
            | "extend"
            | "insert"
            | "remove"
            | "sort"
            | "reverse"
            | "index"
            | "count"
            | "add"
            | "discard"
            | "union"
            | "is_integer"
    ) || is_text_method(attr)
}

fn is_text_method(attr: &str) -> bool {
    matches!(
        attr,
        "upper"
            | "lower"
            | "strip"
            | "lstrip"
            | "rstrip"
            | "split"
            | "rsplit"
            | "splitlines"
            | "startswith"
            | "endswith"
            | "replace"
            | "title"
            | "capitalize"
            | "casefold"
            | "partition"
            | "rpartition"
            | "removeprefix"
            | "removesuffix"
            | "isdigit"
            | "isalpha"
            | "isalnum"
            | "isspace"
            | "isidentifier"
            | "zfill"
            | "ljust"
            | "rjust"
            | "center"
            | "encode"
            | "format"
            | "join"
            | "find"
            | "rfind"
    )
}

/// Reads one function.
struct Reader<'s> {
    shape: &'s mut Shape,
    /// The names bound to the value or to something in it.
    names: HashMap<String, Path>,
    /// Attributes of any object are values of interest, by their names.
    attributes: bool,
    text: &'s str,
    /// The version it is of.
    side: u8,
    /// The arguments that are something in the value.
    passed: Vec<(String, Path)>,
    /// The names that start as a number (`total = 0`).
    counts: Vec<String>,
    /// A name that stays what it is, whatever is assigned to it.
    fixed: Option<&'s str>,
}

fn literals_of(e: &Expr) -> Vec<Value> {
    match e {
        Expr::Tuple(t) => t.elts.iter().filter_map(literal_default).collect(),
        Expr::List(l) => l.elts.iter().filter_map(literal_default).collect(),
        Expr::Set(s) => s.elts.iter().filter_map(literal_default).collect(),
        _ => literal_default(e).into_iter().collect(),
    }
}

impl Reader<'_> {
    fn path_of(&self, e: &Expr) -> Option<Path> {
        let then = |path: Option<Path>, step: Step| {
            let mut path = path?;
            path.push(step);
            Some(path)
        };
        match e {
            Expr::Name(n) => self.names.get(n.id.as_str()).cloned(),
            Expr::Attribute(a) if self.attributes => Some(vec![Step::Key(a.attr.id.to_string())]),
            Expr::Subscript(s) => match s.slice.as_ref() {
                Expr::StringLiteral(k) => {
                    then(self.path_of(&s.value), Step::Key(k.value.to_str().into()))
                }
                Expr::NumberLiteral(_) | Expr::UnaryOp(_) => {
                    then(self.path_of(&s.value), Step::Item)
                }
                Expr::Slice(_) => self.path_of(&s.value),
                _ => None,
            },
            Expr::Call(c) => self.path_of_call(c),
            Expr::BoolOp(b) => self.path_of(b.values.first()?),
            Expr::If(i) => self.path_of(&i.body).or_else(|| self.path_of(&i.orelse)),
            Expr::Named(n) => self.path_of(&n.value),
            Expr::Await(a) => self.path_of(&a.value),
            // `{**defaults, **config}`
            Expr::Dict(d) => (d.items.iter())
                .filter(|i| i.key.is_none())
                .filter_map(|i| self.path_of(&i.value))
                .next_back(),
            _ => None,
        }
    }

    /// `x.get("name")`, `x.pop()`, `list(x)`
    fn path_of_call(&self, c: &ast::ExprCall) -> Option<Path> {
        let then = |path: Option<Path>, step: Step| {
            let mut path = path?;
            path.push(step);
            Some(path)
        };
        if json_texts::parses(c, &|x| self.path_of(x).is_some()) {
            return then(self.path_of(c.arguments.args.first()?), Step::Json);
        }
        match c.func.as_ref() {
            Expr::Attribute(a) => match (a.attr.as_str(), c.arguments.args.first()) {
                ("get" | "pop" | "setdefault", Some(Expr::StringLiteral(k)))
                    if c.arguments.keywords.is_empty() =>
                {
                    then(self.path_of(&a.value), Step::Key(k.value.to_str().into()))
                }
                ("pop", None | Some(Expr::NumberLiteral(_))) => {
                    then(self.path_of(&a.value), Step::Item)
                }
                ("copy", None) => self.path_of(&a.value),
                ("copy" | "deepcopy", Some(x)) => self.path_of(x),
                _ => None,
            },
            Expr::Name(n) if matches!(n.id.as_str(), "dict" | "list" | "sorted" | "tuple") => {
                self.path_of(c.arguments.args.first()?)
            }
            _ => None,
        }
    }

    /// Marks what `e` is read from as read.
    fn note(&mut self, e: &Expr) -> Option<&mut Shape> {
        let path = self.path_of(e)?;
        let side = self.side;
        (path.len() <= LEVELS + 1).then(|| self.shape.at(&path, side))
    }

    fn is_kind(&mut self, e: &Expr, kind: &'static str) {
        if let Some(s) = self.note(e) {
            s.kind.get_or_insert(kind);
        }
    }

    /// `if e`, `not e`
    fn asks(&mut self, e: &Expr) {
        if let Some(s) = self.note(e) {
            s.asked = true;
        }
    }

    fn bind(&mut self, target: &Expr, path: Option<Path>) {
        match (target, path) {
            (Expr::Name(n), Some(p)) => {
                self.names.insert(n.id.to_string(), p);
            }
            (Expr::Name(n), None) => {
                if self.fixed != Some(n.id.as_str()) {
                    self.names.remove(n.id.as_str());
                }
            }
            (Expr::Tuple(t), Some(p)) => {
                for e in &t.elts {
                    let mut p = p.clone();
                    p.push(Step::Item);
                    self.bind(e, Some(p));
                }
            }
            (Expr::Tuple(t), None) => t.elts.iter().for_each(|e| self.bind(e, None)),
            _ => {}
        }
    }

    /// Binds the names of `for target in iter`.
    fn bind_items(&mut self, target: &Expr, iter: &Expr) {
        let second = |t: &Expr| match t {
            Expr::Tuple(t) if t.elts.len() == 2 => Some((t.elts[0].clone(), t.elts[1].clone())),
            _ => None,
        };
        if let Expr::Call(c) = iter {
            match (c.func.as_ref(), c.arguments.args.first()) {
                (Expr::Attribute(a), None) => {
                    let of = self.path_of(&a.value);
                    let held = of.map(|mut p| {
                        p.push(Step::Value);
                        p
                    });
                    match a.attr.as_str() {
                        "items" => {
                            if let Some((k, v)) = second(target) {
                                self.bind(&k, None);
                                if let Some(p) = &held {
                                    self.shape.at(p, self.side);
                                }
                                return self.bind(&v, held);
                            }
                        }
                        "values" => {
                            if let Some(p) = &held {
                                self.shape.at(p, self.side);
                            }
                            return self.bind(target, held);
                        }
                        "keys" => {
                            if let Some(p) = &held {
                                self.shape.at(p, self.side);
                            }
                            return self.bind(target, None);
                        }
                        _ => {}
                    }
                }
                (Expr::Name(n), Some(of)) => match n.id.as_str() {
                    "enumerate" => {
                        if let Some((i, item)) = second(target) {
                            self.bind(&i, None);
                            return self.bind_items(&item, of);
                        }
                    }
                    "reversed" | "set" | "iter" => return self.bind_items(target, of),
                    "zip" => {
                        if let Expr::Tuple(t) = target {
                            for (t, of) in t.elts.iter().zip(&c.arguments.args) {
                                self.bind_items(t, of);
                            }
                            return;
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        let item = self.path_of(iter).map(|mut p| {
            p.push(Step::Item);
            p
        });
        if let Some(p) = &item {
            self.shape.at(p, self.side);
        }
        self.bind(target, item);
    }

    fn generators(&mut self, all: &[ast::Comprehension]) {
        for g in all {
            self.visit_expr(&g.iter);
            self.bind_items(&g.target, &g.iter);
            g.ifs.iter().for_each(|e| self.visit_expr(e));
        }
    }

    /// `isinstance(x, dict)`
    fn checked(&mut self, x: &Expr, types: &Expr) {
        let types: Vec<&Expr> = match types {
            Expr::Tuple(t) => t.elts.iter().collect(),
            e => vec![e],
        };
        let Some(shape) = self.note(x) else { return };
        for t in types {
            let Expr::Name(n) = t else { continue };
            let kind = match n.id.as_str() {
                "dict" | "Mapping" => {
                    shape.values.get_or_insert_default();
                    return;
                }
                "list" | "tuple" | "Sequence" => {
                    shape.items.get_or_insert_default();
                    return;
                }
                "str" => "str",
                "int" => "int",
                "float" => "float",
                "bool" => "bool",
                _ => continue,
            };
            shape.kind.get_or_insert(kind);
        }
    }

    fn call(&mut self, c: &ast::ExprCall) {
        let args = &c.arguments.args;
        match c.func.as_ref() {
            Expr::Name(n) => match (n.id.as_str(), args.first()) {
                ("isinstance", Some(x)) if args.len() == 2 => self.checked(x, &args[1]),
                ("int", Some(x)) => self.is_kind(x, "int"),
                ("float" | "round" | "abs", Some(x)) => self.is_kind(x, "float"),
                ("range", Some(_)) => args.iter().for_each(|x| self.is_kind(x, "int")),
                ("sum", Some(x)) => {
                    if let Some(s) = self.note(x) {
                        let item = s.items.get_or_insert_default();
                        item.kind.get_or_insert("int");
                    }
                }
                ("len", Some(x)) => {
                    if let Some(s) = self.note(x) {
                        s.sized = true;
                    }
                }
                ("bool", Some(x)) => self.asks(x),
                ("str" | "repr" | "print", _) => {}
                _ => self.pass(c),
            },
            Expr::Attribute(a) => {
                let attr = a.attr.as_str();
                if is_text_method(attr) {
                    self.is_kind(&a.value, "str");
                }
                if let Some((read, texts)) = date_texts::of_call(c)
                    && let Some(s) = self.note(read)
                {
                    s.compared.splice(0..0, texts);
                }
                // Any other text is refused by the parser.
                if json_texts::parses(c, &|x| self.path_of(x).is_some())
                    && let Some(s) = args.first().and_then(|x| self.note(x))
                {
                    s.json.get_or_insert_default();
                }
                if attr == "join"
                    && let Some(s) = args.first().and_then(|x| self.note(x))
                {
                    let item = s.items.get_or_insert_default();
                    item.kind.get_or_insert("str");
                }
                // `x.get("ratio", 0.5)`: the default is of its kind.
                if let ("get" | "pop" | "setdefault", [key, default]) = (attr, &**args)
                    && matches!(key, Expr::StringLiteral(_))
                {
                    let kind = match literal_default(default) {
                        Some(Value::Str(_)) => Some("str"),
                        Some(Value::Bool(_)) => Some("bool"),
                        Some(Value::Int(_)) => Some("int"),
                        Some(Value::Float(_)) => Some("float"),
                        _ => None,
                    };
                    if let (Some(kind), Some(path)) = (kind, self.path_of_call(c)) {
                        let side = self.side;
                        self.shape.at(&path, side).kind.get_or_insert(kind);
                    }
                }
                match attr {
                    "append" | "extend" | "insert" => {
                        if let Some(s) = self.note(&a.value) {
                            s.items.get_or_insert_default();
                        }
                    }
                    "items" | "values" | "keys" | "update" if c.arguments.keywords.is_empty() => {
                        if let Some(s) = self.note(&a.value) {
                            s.values.get_or_insert_default();
                        }
                    }
                    _ => {}
                }
                self.pass(c);
            }
            _ => self.pass(c),
        }
        for k in &c.arguments.keywords {
            if k.arg.is_none()
                && let Some(s) = self.note(&k.value)
            {
                s.values.get_or_insert_default();
            }
        }
    }

    /// Remembers which arguments are something in the value.
    fn pass(&mut self, c: &ast::ExprCall) {
        let all = c.arguments.args.iter();
        for e in all.chain(c.arguments.keywords.iter().map(|k| &k.value)) {
            if let Some(path) = self.path_of(e)
                && let Some(text) = self.text.get(e.range().to_std_range())
                && self.passed.iter().all(|(t, p)| t != text || *p != path)
            {
                self.passed.push((text.to_owned(), path));
            }
        }
    }
}

impl Visitor<'_> for Reader<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::For(f) => {
                self.visit_expr(&f.iter);
                self.bind_items(&f.target, &f.iter);
                self.visit_body(&f.body);
                self.visit_body(&f.orelse);
            }
            Stmt::Assign(a) => {
                self.visit_expr(&a.value);
                if let [Expr::Name(n)] = a.targets.as_slice()
                    && matches!(a.value.as_ref(), Expr::NumberLiteral(_))
                {
                    self.counts.push(n.id.to_string());
                }
                let path = self.path_of(&a.value);
                // `if x is None: x = {}` keeps what the name is.
                let stays = path.is_none() && nothing(&a.value);
                for t in &a.targets {
                    match t {
                        Expr::Name(_) | Expr::Tuple(_) if !stays => self.bind(t, path.clone()),
                        Expr::Name(_) | Expr::Tuple(_) => {}
                        // What is stored under a key is not read from it.
                        Expr::Subscript(s) => self.visit_expr(&s.value),
                        _ => self.visit_expr(t),
                    }
                }
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    self.visit_expr(v);
                    let path = self.path_of(v);
                    if path.is_some() || !nothing(v) {
                        self.bind(&a.target, path);
                    }
                }
            }
            Stmt::AugAssign(a) => {
                if is_number(&a.value) {
                    self.is_kind(&a.target, "int");
                } else if a.op != Operator::Add
                    || self
                        .counts
                        .contains(&name_of(&a.target).unwrap_or_default())
                {
                    self.is_kind(&a.value, "int");
                }
                walk_stmt(self, stmt);
            }
            Stmt::If(i) => {
                self.asks(&i.test);
                for c in &i.elif_else_clauses {
                    if let Some(t) = &c.test {
                        self.asks(t);
                    }
                }
                walk_stmt(self, stmt);
            }
            Stmt::While(w) => {
                self.asks(&w.test);
                walk_stmt(self, stmt);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::ListComp(c) => {
                self.generators(&c.generators);
                return self.visit_expr(&c.elt);
            }
            Expr::SetComp(c) => {
                self.generators(&c.generators);
                return self.visit_expr(&c.elt);
            }
            Expr::Generator(c) => {
                self.generators(&c.generators);
                return self.visit_expr(&c.elt);
            }
            Expr::DictComp(c) => {
                self.generators(&c.generators);
                if let Some(k) = &c.key {
                    self.visit_expr(k);
                }
                return self.visit_expr(&c.value);
            }
            Expr::Named(n) => {
                self.visit_expr(&n.value);
                let path = self.path_of(&n.value);
                return self.bind(&n.target, path);
            }
            Expr::Compare(c) => {
                let all: Vec<&Expr> = c.operands.iter().collect();
                for (pair, op) in all.windows(2).zip(c.ops.iter()) {
                    let [a, b] = pair else { continue };
                    let inside = matches!(op, ast::CmpOp::In | ast::CmpOp::NotIn);
                    if inside && let Expr::StringLiteral(k) = a {
                        let side = self.side;
                        if let Some(s) = self.note(b) {
                            s.at(&[Step::Key(k.value.to_str().into())], side);
                        }
                        continue;
                    }
                    for (x, other) in [(a, b), (b, a)] {
                        let literals = literals_of(other);
                        if let Some(s) = self.note(x) {
                            for l in literals {
                                if !matches!(l, Value::None)
                                    && !s.compared.iter().any(|v| v.same(&l))
                                {
                                    s.compared.push(l);
                                }
                            }
                        }
                    }
                }
            }
            Expr::BinOp(b) => {
                for (x, other) in [(&b.left, &b.right), (&b.right, &b.left)] {
                    let kind = match other.as_ref() {
                        o if is_text(o) && b.op == Operator::Add => "str",
                        Expr::NumberLiteral(n) if matches!(n.value, Number::Float(_)) => "float",
                        o if is_number(o) => "int",
                        _ if matches!(b.op, Operator::Sub | Operator::Div | Operator::FloorDiv) => {
                            "int"
                        }
                        _ => continue,
                    };
                    self.is_kind(x, kind);
                }
            }
            Expr::UnaryOp(u) if u.op == ast::UnaryOp::Not => self.asks(&u.operand),
            Expr::BoolOp(b) => b.values.iter().for_each(|x| self.asks(x)),
            Expr::If(i) => self.asks(&i.test),
            Expr::Call(c) => self.call(c),
            Expr::Subscript(s) => {
                let needed = matches!(s.slice.as_ref(), Expr::StringLiteral(_));
                if let Some(s) = self.note(expr) {
                    s.needed |= needed;
                }
            }
            Expr::Attribute(a) => {
                if !of_builtins(a.attr.as_str())
                    && !matches!(a.value.as_ref(), Expr::Attribute(_))
                    && let Some(s) = self.note(&a.value)
                {
                    s.object = true;
                }
                if self.attributes {
                    self.note(expr);
                }
            }
            _ => {}
        }
        // `x.get("k")` reads the key itself.
        if matches!(expr, Expr::Call(_)) {
            self.note(expr);
        }
        walk_expr(self, expr);
    }
}

fn name_of(e: &Expr) -> Option<String> {
    match e {
        Expr::Name(n) => Some(n.id.to_string()),
        _ => None,
    }
}

/// `None`, `{}`, `[]`, `dict()`: what a name gets when it has no value.
fn nothing(e: &Expr) -> bool {
    match e {
        Expr::NoneLiteral(_) => true,
        Expr::Dict(d) => d.items.is_empty(),
        Expr::List(l) => l.elts.is_empty(),
        Expr::Call(c) => {
            matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "dict" | "list"))
                && c.arguments.is_empty()
        }
        _ => false,
    }
}

/// Reads `function` and what it hands on, up to `calls` calls deep.
#[allow(clippy::too_many_arguments)]
fn read(
    env: &dyn SimEnv,
    function: &str,
    names: HashMap<String, Path>,
    attributes: bool,
    calls: usize,
    side: u8,
    shape: &mut Shape,
    seen: &mut HashSet<(String, String, Path)>,
) {
    let Some((def, _, module)) = env.function(function) else {
        return;
    };
    let mut reader = Reader {
        shape,
        names,
        attributes,
        text: &module.text,
        side,
        passed: Vec::new(),
        counts: Vec::new(),
        fixed: None,
    };
    reader.visit_body(&def.body);
    let passed = reader.passed;
    if calls == 0 {
        return;
    }
    for (text, path) in passed {
        for (symbol, _, param) in passed_to(env, function, &text) {
            if seen.len() >= FUNCTIONS || path.len() > LEVELS {
                return;
            }
            if seen.insert((symbol.clone(), param.clone(), path.clone())) {
                let names = HashMap::from_iter([(param, path.clone())]);
                read(env, &symbol, names, false, calls - 1, side, shape, seen);
            }
        }
    }
}

/// How `function` reads its parameter `param`, in both versions.
pub(super) fn of_parameter(envs: &[&dyn SimEnv], function: &str, param: &str) -> Shape {
    let mut shape = Shape::default();
    for (side, env) in [1, 2].into_iter().zip(envs) {
        let names = HashMap::from_iter([(param.to_owned(), Vec::new())]);
        read(
            *env,
            function,
            names,
            false,
            CALLS,
            side,
            &mut shape,
            &mut HashSet::default(),
        );
    }
    shape
}

/// How the body of `def` alone reads what its name `name` holds.
pub(super) fn of_body(def: &StmtFunctionDef, name: &str) -> Shape {
    let mut shape = Shape::default();
    let mut reader = Reader {
        shape: &mut shape,
        names: HashMap::from_iter([(name.to_owned(), Vec::new())]),
        attributes: false,
        text: "",
        side: 1,
        passed: Vec::new(),
        counts: Vec::new(),
        fixed: Some(name),
    };
    reader.visit_body(&def.body);
    shape
}

/// The keys the code reads from the `**config` of the constructor `init`,
/// there or from the attribute it keeps it in, each with values for it.
pub(super) fn of_options(
    envs: &[&dyn SimEnv],
    init: &str,
    config: &str,
    lits: &Literals,
) -> Vec<(String, Vec<Value>)> {
    const KEYS: usize = 8;
    const EACH: usize = 3;
    let kept = (envs.iter()).filter_map(|e| Some(e.function(init)?.0));
    let kept: Vec<String> = kept.flat_map(|def| kept_as(def, config)).collect();
    let own = of_parameter(envs, init, config);
    let shapes = std::iter::once(&own).chain(kept.iter().filter_map(|a| lits.attributes.get(a)));
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for shape in shapes {
        let some = values(shape, None, config, lits, envs, VALUES);
        for key in shape.key_names() {
            if out.len() >= KEYS || out.iter().any(|(k, _)| k == key) {
                continue;
            }
            let mut each = Vec::new();
            for dict in &some {
                if let Value::Dict(d) = dict
                    && let Some((_, v)) = d.borrow().iter().find(|(k, _)| k.same(&Value::str(key)))
                {
                    push(&mut each, v.clone());
                }
            }
            each.truncate(EACH);
            if !each.is_empty() {
                out.push((key.clone(), each));
            }
        }
    }
    out
}

/// The attributes `def` keeps its parameter `name` in (`self._c = config`).
fn kept_as(def: &StmtFunctionDef, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for stmt in &def.body {
        if let Stmt::Assign(a) = stmt
            && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == name)
        {
            out.extend(a.targets.iter().filter_map(|t| match t {
                Expr::Attribute(a) => Some(a.attr.id.to_string()),
                _ => None,
            }));
        }
    }
    out
}

/// How `functions` read the attributes of any objects, by their names.
pub(super) fn of_attributes(envs: &[&dyn SimEnv], functions: &[String]) -> BTreeMap<String, Shape> {
    let mut shape = Shape::default();
    for (side, env) in [1, 2].into_iter().zip(envs) {
        let mut seen = HashSet::default();
        for f in functions {
            read(
                *env,
                f,
                HashMap::default(),
                true,
                1,
                side,
                &mut shape,
                &mut seen,
            );
        }
    }
    let tells = |s: &Shape| !s.keys.is_empty() || s.is_deep() || !s.compared.is_empty();
    (shape.keys.into_iter()).filter(|(_, s)| tells(s)).collect()
}

/// How a value is made from a shape.
#[derive(Clone, Copy, Default)]
struct How<'a> {
    /// Which of its values a leaf gets.
    leaf: usize,
    /// How many items lists have.
    items: usize,
    /// The place of a key that is left out, or whose value is empty.
    other: Option<(&'a [&'a str], Other)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Other {
    Missing,
    Empty,
    /// Another of its values.
    Leaf(usize),
}

struct Maker<'a> {
    lits: &'a Literals,
    envs: &'a [&'a dyn SimEnv],
}

impl Maker<'_> {
    fn leaves(&self, shape: &Shape, ty: Option<&str>, name: &str) -> Vec<Value> {
        // A literal it is compared with, and its neighbour below: the
        // boundary of the comparison.
        if let Some(first) = shape.compared.first() {
            let below = match first {
                Value::Int(i) => i.checked_sub(1).map(Value::Int),
                Value::Float(f) => Some(Value::Float(f - 1.0)),
                _ => None,
            };
            let mut values = vec![first.clone()];
            values.extend(below);
            for v in &shape.compared {
                push(&mut values, v.clone());
            }
            return values;
        }
        if shape.object {
            return vec![external_input(name)];
        }
        let declared = ty.filter(|t| !matches!(*t, "?" | "Any" | "object"));
        let by_name = || named::kind_by_name(name);
        let mut values = match shape.kind.or(declared).or_else(by_name) {
            Some(tag) => {
                held_candidates(tag, self.lits, MAX_VALUES_PER_INPUT, self.envs).unwrap_or_default()
            }
            None => Vec::new(),
        };
        // Zero and an empty text hide what is done with them; a text with
        // upper case and a space shows it.
        let empty = |v: &Value| match v {
            Value::Str(s) => s.is_empty(),
            Value::Int(i) => *i == 0,
            Value::Float(f) => *f == 0.0,
            _ => false,
        };
        if let [Value::Bool(false), Value::Bool(true)] = values.as_slice() {
            values.reverse();
        }
        values.sort_by_key(empty);
        values.retain(|v| !matches!(v, Value::Str(s) if s.is_empty()));
        let telling = |v: &Value| matches!(v, Value::Str(s) if s.contains(' ') && s.chars().any(char::is_uppercase));
        if let Some(at) = values.iter().position(telling).filter(|at| *at > 1) {
            let v = values.remove(at);
            values.insert(1, v);
        }
        values.truncate(3);
        if values.is_empty() {
            return vec![Value::str("x"), Value::Int(1)];
        }
        values
    }

    /// The empty value of its kind.
    fn empty(&self, shape: &Shape, ty: Option<&str>, name: &str) -> Value {
        if ty.is_some_and(|t| t.starts_with("optional:")) || shape.object {
            return Value::None;
        }
        let some = How {
            leaf: 0,
            items: 1,
            other: None,
        };
        match self.make(shape, ty, name, some, LEVELS) {
            Value::Str(_) => Value::str(""),
            Value::Int(_) => Value::Int(0),
            Value::Float(_) => Value::Float(0.0),
            Value::Bool(_) => Value::Bool(false),
            Value::List(_) => Value::list(Vec::new()),
            Value::Dict(_) => Value::dict(Vec::new()),
            _ => Value::None,
        }
    }

    fn make(
        &self,
        shape: &Shape,
        ty: Option<&str>,
        name: &str,
        how: How<'_>,
        level: usize,
    ) -> Value {
        let ty = ty.map(|t| t.strip_prefix("optional:").unwrap_or(t));
        let inner: Option<Vec<String>> = ty
            .and_then(|t| t.strip_prefix("dict:"))
            .and_then(|t| serde_json::from_str(t).ok());
        let of_dict = inner.as_deref().and_then(|t| t.get(1)).map(String::as_str);
        let of_list = ty.and_then(|t| t.strip_prefix("list:"));
        if level > LEVELS {
            return self.leaves(shape, ty, name)[0].clone();
        }
        if let Some(read) = &shape.json {
            let mut texts = Vec::new();
            if read.is_container() {
                let how = How { other: None, ..how };
                let made = self.make(read, None, name, how, level + 1);
                texts.extend(json_texts::as_json(&made).map(|j| Value::str(&j.to_string())));
            }
            for text in ["[\"a\"]", "{}"] {
                push(&mut texts, Value::str(text));
            }
            return texts[how.leaf % texts.len()].clone();
        }
        if !shape.keys.is_empty() {
            let mut items = Vec::new();
            for (k, s) in shape.keys.iter().take(MAX_SYNTHESIZED_ATTRS) {
                let other = match how.other {
                    Some(([only], Other::Missing)) if only == k => continue,
                    Some(([only], Other::Empty)) if only == k => {
                        items.push((Value::str(k), self.empty(s, of_dict, k)));
                        continue;
                    }
                    Some(([first, rest @ ..], other)) if first == k => Some((rest, other)),
                    _ => None,
                };
                let how = match how.other {
                    Some(([only], Other::Leaf(leaf))) if only == k => How {
                        leaf,
                        items: 3 - how.items.clamp(1, 2),
                        other: None,
                    },
                    // `x["old"]` of one version is `x["new"]` of the other:
                    // equal values would hide it.
                    _ => How {
                        leaf: how.leaf + usize::from(s.sides == 2),
                        other,
                        ..how
                    },
                };
                items.push((Value::str(k), self.make(s, of_dict, k, how, level + 1)));
            }
            // `for k, v in x.items()` next to `x["name"]`: a key more.
            if let Some(s) = &shape.values {
                let how = How { other: None, ..how };
                items.push((
                    Value::str("other"),
                    self.make(s, of_dict, "other", how, level + 1),
                ));
            }
            return Value::dict(items);
        }
        let one = |s: &Shape, t: Option<&str>, i: usize| {
            let how = How {
                leaf: how.leaf + i,
                ..how
            };
            self.make(s, t, name, how, level + 1)
        };
        if let Some(s) = &shape.values {
            let names = self
                .lits
                .strs
                .iter()
                .filter(|s| !s.is_empty())
                .map(String::as_str);
            let names: Vec<&str> = names.chain(["x", "y"]).take(2).collect();
            let items = (0..how.items).map(|i| (Value::str(names[i.min(1)]), one(s, of_dict, i)));
            return Value::dict(items.collect());
        }
        if let Some(s) = &shape.items {
            // Texts and numbers: two first, then one.
            let plain = s.keys.is_empty() && s.items.is_none() && s.values.is_none();
            let count = match how.items {
                1 | 2 if plain => 3 - how.items,
                n => n,
            };
            return Value::list((0..count).map(|i| one(s, of_list, i)).collect());
        }
        if shape.sized && shape.kind.is_none() && shape.compared.is_empty() && of_list.is_none() {
            return Value::list((0..how.items).map(|_| Value::str("x")).collect());
        }
        let leaves = self.leaves(shape, ty, name);
        leaves[how.leaf % leaves.len()].clone()
    }
}

/// Values of `shape`: with everything the code reads, with other values and
/// more items, empty, and with each of the first keys missing.
pub(super) fn values(
    shape: &Shape,
    declared: Option<&str>,
    name: &str,
    lits: &Literals,
    envs: &[&dyn SimEnv],
    most: usize,
) -> Vec<Value> {
    if !shape.is_nested() {
        return Vec::new();
    }
    let maker = Maker { lits, envs };
    let make = |how: How<'_>| maker.make(shape, declared, name, how, 0);
    let full = How {
        leaf: 0,
        items: 1,
        other: None,
    };
    let mut out = vec![make(full)];
    let second = How {
        leaf: 1,
        items: 2,
        other: None,
    };
    push(&mut out, make(second));
    push(
        &mut out,
        if shape.is_list() {
            Value::list(Vec::new())
        } else {
            Value::dict(Vec::new())
        },
    );
    // The keys of the dict, or of the dicts in the list, and those one
    // level deeper.
    let read = match &shape.items {
        Some(item) if shape.is_list() => item,
        _ => match &shape.values {
            Some(item) if shape.keys.is_empty() => item,
            _ => shape,
        },
    };
    let mut places: Vec<(Vec<&str>, &Shape)> = Vec::new();
    for (k, s) in &read.keys {
        places.push((vec![k], s));
    }
    for (k, s) in &read.keys {
        places.extend(
            s.keys
                .iter()
                .map(|(n, s)| (vec![k.as_str(), n.as_str()], s)),
        );
    }
    let mut others: Vec<(&[&str], Other)> = Vec::new();
    // A key only one version needs: what a dict without it does is what
    // the change does.
    let alone = |s: &Shape| s.sides != shape.sides && s.needed;
    let one = places.iter().filter(|(_, s)| alone(s));
    others.extend(one.take(2).map(|(p, _)| (p.as_slice(), Other::Missing)));
    let asked = places.iter().filter(|(_, s)| s.asked);
    others.extend(asked.take(3).map(|(p, _)| (p.as_slice(), Other::Empty)));
    for (needed, most) in [(false, 3), (true, 2)] {
        let some = places
            .iter()
            .filter(|(_, s)| s.needed == needed && !alone(s));
        others.extend(some.take(most).map(|(p, _)| (p.as_slice(), Other::Missing)));
    }
    for other in others {
        push(
            &mut out,
            make(How {
                other: Some(other),
                ..full
            }),
        );
    }
    if shape.is_deep() {
        push(&mut out, make(How { items: 0, ..full }));
    }
    push(&mut out, make(How { leaf: 2, ..second }));
    // With room for more: each key alone with another of its values.
    for leaf in [1, 2] {
        for (place, s) in &places {
            if out.len() >= most {
                break;
            }
            if s.keys.is_empty() {
                let other = Some((place.as_slice(), Other::Leaf(leaf)));
                push(&mut out, make(How { other, ..full }));
            }
        }
    }
    out.truncate(most);
    out
}

/// The values made for a dict or a list by its type alone, with those of
/// `shape` in front when it says more. `declared` is the annotation, `most`
/// how many of its values to make.
#[allow(clippy::too_many_arguments)]
pub(super) fn in_front(
    generated: Option<Vec<Value>>,
    shape: &Shape,
    ty: Option<&str>,
    declared: Option<&str>,
    name: &str,
    lits: &Literals,
    envs: &[&dyn SimEnv],
    most: usize,
) -> Option<Vec<Value>> {
    let plain = ty.map(|t| t.strip_prefix("optional:").unwrap_or(t));
    let fits = match plain {
        None => shape.is_nested() && !shape.is_list() || shape.is_list_of_containers(),
        Some(t) if t.starts_with("dict:") => !shape.is_list(),
        Some(t) if t.starts_with("list:") => shape.is_list_of_containers(),
        Some(_) => false,
    };
    if !fits {
        return generated;
    }
    let mut all = values(shape, declared, name, lits, envs, most);
    if all.is_empty() {
        return generated;
    }
    // `config: dict | None`: None among the first ones.
    if ty != plain {
        all.insert(1, Value::None);
    }
    // Those made by the type alone have none of the keys the code reads.
    for v in generated.unwrap_or_default() {
        let other = match &v {
            Value::Dict(d) => d.borrow().is_empty(),
            Value::List(l) => l.borrow().is_empty(),
            _ => true,
        };
        if other || declared.is_some_and(is_of_scalars) && !shape.is_deep() {
            push(&mut all, v);
        }
    }
    Some(all)
}

/// `values` of an attribute with the literals it is compared with first, and
/// with the numbers on both sides of the only one.
pub(super) fn compared_first(values: Vec<Value>, shape: &Shape) -> Vec<Value> {
    let kind = std::mem::discriminant::<Value>;
    let known = |l: &&Value| values.iter().any(|v| kind(v) == kind(l));
    let mut out: Vec<Value> = shape
        .compared
        .iter()
        .filter(known)
        .take(2)
        .cloned()
        .collect();
    if let [Value::Int(l)] = out.as_slice() {
        let l = *l;
        out.extend(l.checked_add(1).map(Value::Int));
        if let Some(none) = values.iter().find(|v| matches!(v, Value::None)) {
            push(&mut out, none.clone());
        }
        if !values.iter().any(|v| matches!(v, Value::Int(v) if *v < l)) {
            out.extend(l.checked_sub(1).map(Value::Int));
        }
    }
    for v in values {
        push(&mut out, v);
    }
    out
}

/// `dict[str, int]`: the type says what its values are.
fn is_of_scalars(ty: &str) -> bool {
    ty.strip_prefix("optional:")
        .unwrap_or(ty)
        .strip_prefix("dict:")
        .and_then(|t| serde_json::from_str::<Vec<String>>(t).ok())
        .and_then(|t| t.into_iter().nth(1))
        .is_some_and(|t| matches!(t.as_str(), "int" | "float" | "bool" | "str"))
}
