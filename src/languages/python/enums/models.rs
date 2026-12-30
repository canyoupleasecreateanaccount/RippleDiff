//! What a class body says of the pydantic model it makes: its fields,
//! validators and options. The simulation gives such a class the base
//! `BaseModel` of its library in place of the one outside.

use super::*;

/// The names of the base class of models.
pub const BASES: &[&str] = &[
    "pydantic.BaseModel",
    "pydantic.main.BaseModel",
    "pydantic.v1.BaseModel",
    "pydantic.v1.main.BaseModel",
];

/// Methods that change how an object is made or what its attributes are.
const HOOKS: &[&str] = &[
    "__class_getitem__",
    "__delattr__",
    "__get_pydantic_core_schema__",
    "__get_validators__",
    "__getattr__",
    "__getattribute__",
    "__new__",
    "__pydantic_init_subclass__",
    "__setattr__",
    "__validate__",
    "_calculate_keys",
    "_iter",
    "validate",
];

/// Names only pydantic 2 has, and names from pydantic 1 that go with none of
/// these.
const OF_TWO: &[&str] = &[
    "AfterValidator",
    "BeforeValidator",
    "ConfigDict",
    "TypeAdapter",
    "computed_field",
    "field_serializer",
    "field_validator",
    "model_config",
    "model_dump",
    "model_fields",
    "model_post_init",
    "model_serializer",
    "model_validate",
    "model_validator",
    "pydantic_core",
    "pydantic_settings",
];
const OF_ONE: &[&str] = &[
    "allow_population_by_field_name",
    "orm_mode",
    "parse_obj",
    "pydantic.v1",
    "root_validator",
    "update_forward_refs",
    "validator",
];

/// A class of pydantic, by the names it can be imported under.
pub fn pydantic_name(full: &str) -> Option<&str> {
    let rest = full.strip_prefix("pydantic.")?;
    rest.rsplit('.').next()
}

/// A pydantic model of the analyzed code, with what its bases give.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct ModelDef {
    pub fields: Vec<ModelField>,
    /// `_seen: int = 0`.
    pub private: Vec<ModelField>,
    pub checks: Vec<FieldCheck>,
    pub whole: Vec<WholeCheck>,
    /// Properties under `@computed_field`.
    pub computed: Vec<String>,
    /// What `model_config` or `class Config` sets.
    pub config: BTreeMap<String, Setting>,
    /// Some code of its own writes it out (`@field_serializer`).
    pub serializes: bool,
    /// Whether it is pydantic 1 or 2 is not known: they convert some values
    /// differently.
    pub either: bool,
}

/// A field of a model as the class body has it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ModelField {
    pub name: String,
    /// The class whose body has it.
    pub owner: String,
    /// The text of its annotation, and where that is.
    pub annotation: String,
    pub kind: Option<Written>,
    /// What stands after `=`.
    pub value: Option<Written>,
    pub default: FieldDefault,
    /// The names the constructor takes it by, when it has others.
    pub aliases: Vec<String>,
}

/// `@field_validator("size", mode="before")`, or `@validator` of pydantic 1.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FieldCheck {
    pub name: String,
    pub does: Does,
    pub fields: Vec<String>,
    pub mode: Mode,
    pub classic: bool,
    pub each_item: bool,
    pub always: bool,
}

/// `@model_validator(mode="after")`, or `@root_validator` of pydantic 1.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WholeCheck {
    pub name: String,
    pub does: Does,
    pub mode: Mode,
    pub classic: bool,
}

/// The function of a validator: a method of the class, with whether it gets
/// the class first, or an expression that is given to the decorator.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    Method(String, bool),
    Given(Written, String),
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Before,
    After,
    Plain,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    Flag(bool),
    Number(i64),
    Text(String),
    Code(Written, String),
}

impl ModelDef {
    pub fn flag(&self, name: &str) -> bool {
        matches!(self.config.get(name), Some(Setting::Flag(true)))
    }

    /// The first of `names` that is set: pydantic 2 has other names for some
    /// options.
    fn any_flag(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.flag(n))
    }

    pub fn number(&self, names: &[&str]) -> Option<i64> {
        names.iter().find_map(|n| match self.config.get(*n) {
            Some(Setting::Number(n)) => Some(*n),
            _ => None,
        })
    }

    /// What happens to values that are no fields: `ignore`, `allow` or
    /// `forbid`.
    pub fn extra(&self) -> &str {
        match self.config.get("extra") {
            Some(Setting::Text(t)) => t,
            _ => "ignore",
        }
    }

    pub fn frozen(&self) -> bool {
        self.flag("frozen")
            || matches!(
                self.config.get("allow_mutation"),
                Some(Setting::Flag(false))
            )
    }

    /// Whether a field with an alias is taken by its name too.
    pub fn by_name(&self) -> bool {
        self.any_flag(&[
            "populate_by_name",
            "allow_population_by_field_name",
            "validate_by_name",
        ])
    }

    pub fn strips(&self) -> bool {
        self.any_flag(&["str_strip_whitespace", "anystr_strip_whitespace"])
    }

    pub fn lowers(&self) -> bool {
        self.any_flag(&["str_to_lower", "anystr_lower"])
    }

    pub fn uppers(&self) -> bool {
        self.any_flag(&["str_to_upper", "anystr_upper"])
    }

    pub fn field(&self, name: &str) -> Option<&ModelField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The fields as those of a class whose constructor takes them by name.
    pub fn as_fields(&self) -> Vec<FieldDef> {
        let field = |f: &ModelField| FieldDef {
            name: f.name.clone(),
            default: f.default.clone(),
            annotation: Some(f.annotation.clone()),
            kw_only: true,
            no_init: false,
            no_repr: false,
            no_compare: false,
            init_only: false,
            hooks: f.aliases.first().map(|alias| {
                Box::new(AttrsHooks {
                    alias: Some(alias.clone()),
                    ..AttrsHooks::default()
                })
            }),
        };
        self.fields.iter().map(field).collect()
    }

    /// Adds what the body of a class derived from this one has.
    fn extended(&mut self, own: ModelDef) {
        fn put<T>(all: &mut Vec<T>, new: Vec<T>, name: impl Fn(&T) -> &str) {
            for x in new {
                match all.iter().position(|y| name(y) == name(&x)) {
                    Some(i) => all[i] = x,
                    None => all.push(x),
                }
            }
        }
        put(&mut self.fields, own.fields, |f| &f.name);
        put(&mut self.private, own.private, |f| &f.name);
        put(&mut self.checks, own.checks, |c| &c.name);
        put(&mut self.whole, own.whole, |c| &c.name);
        put(&mut self.computed, own.computed, |c| c);
        self.config.extend(own.config);
        self.serializes |= own.serializes;
        self.either |= own.either;
    }
}

/// The name of a call or of a name without arguments, and the call.
fn called(e: &Expr) -> (&Expr, Option<&ast::ExprCall>) {
    match e {
        Expr::Call(c) => (c.func.as_ref(), Some(c)),
        e => (e, None),
    }
}

fn text(e: &Expr) -> Option<String> {
    match e {
        Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
        _ => None,
    }
}

fn keyword<'e>(c: &'e ast::ExprCall, name: &str) -> Option<&'e Expr> {
    let mut all = c.arguments.keywords.iter();
    all.find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == name))
        .map(|k| &k.value)
}

fn is_true(e: Option<&Expr>) -> bool {
    matches!(e, Some(Expr::BooleanLiteral(b)) if b.value)
}

/// Whether the decorator `full` makes a class method of `f` when that is
/// none: the validators of pydantic, by the name of its first parameter.
pub(super) fn makes_class_method(full: Option<&str>, f: &ast::StmtFunctionDef) -> bool {
    matches!(
        full.and_then(pydantic_name),
        Some("field_validator" | "validator" | "root_validator" | "model_validator")
    ) && (f.parameters.iter_non_variadic_params().next())
        .is_some_and(|p| p.parameter.name.as_str() == "cls")
}

impl EnumIndex {
    /// Whether some module uses pydantic, and whether nothing in them says
    /// that it is pydantic 2 while something reads as pydantic 1.
    pub(super) fn note_pydantic(&mut self, modules: &BTreeMap<String, ParsedModule>) {
        let users = || modules.values().filter(|m| m.text.contains("pydantic"));
        let has = |names: &[&str]| users().any(|m| names.iter().any(|n| m.text.contains(n)));
        self.pydantic = users().next().map(|_| !has(OF_TWO) && has(OF_ONE));
    }

    /// What the modules call the models.
    pub(super) fn words_for_models(&self) -> BTreeSet<String> {
        let last = |full: &str| full.rsplit('.').next().unwrap_or(full).to_owned();
        let models = self.records.iter().filter(|(_, r)| r.model.is_some());
        let mut words: BTreeSet<String> = models.map(|(symbol, _)| last(symbol)).collect();
        if words.is_empty() {
            return words;
        }
        let renamed: Vec<String> = (self.aliases.values().flatten())
            .filter(|(name, full)| !words.contains(*name) && words.contains(&last(full)))
            .map(|(name, _)| name.clone())
            .collect();
        words.extend(renamed);
        words
    }

    /// Whether the constructor of `class` is that of pydantic, which makes an
    /// object by what the class body says, also of a class whose fields are
    /// not described here.
    pub fn is_model(&self, class: &str) -> bool {
        let line = self.line_of(class).unwrap_or_default();
        line.iter().filter_map(|c| self.record_def(c)).any(|r| {
            let theirs = |b: &String| {
                b == super::super::library::MODEL
                    || b.starts_with("pydantic.")
                    || b.starts_with("pydantic_settings.")
            };
            r.model.is_some() || r.bases.iter().any(theirs)
        })
    }

    /// `name`, or `pydantic.ValidationError` for its other names. That of
    /// `pydantic.v1` is another class when both versions are used.
    pub fn model_error<'n>(&self, name: &'n str) -> &'n str {
        const ONE: &str = super::super::library::MODEL_ERROR;
        match name {
            "pydantic_core.ValidationError"
            | "pydantic_core._pydantic_core.ValidationError"
            | "pydantic.error_wrappers.ValidationError" => ONE,
            "pydantic.v1.ValidationError" | "pydantic.v1.error_wrappers.ValidationError"
                if self.pydantic == Some(true) =>
            {
                ONE
            }
            name => name,
        }
    }

    /// The name in pydantic that `e` is, `Field`.
    pub fn of_pydantic(&self, module: &str, e: &Expr) -> Option<String> {
        let full = self.resolve(module, &dotted(e)?)?;
        pydantic_name(&full).map(str::to_owned)
    }

    /// What the body of `c`, the class `symbol`, says of a model. `None`
    /// when it has something that is not known here.
    pub(super) fn model_body(
        &self,
        module: &str,
        symbol: &str,
        c: &ast::StmtClassDef,
        body: &[&Stmt],
        def: &RecordDef,
    ) -> Option<Box<ModelDef>> {
        let either = self.pydantic?;
        let mut model = ModelDef {
            either,
            ..ModelDef::default()
        };
        let method = |name: &str| def.symbol_of(symbol, name);
        for k in c.arguments.iter().flat_map(|a| a.keywords.iter()) {
            let name = k.arg.as_ref()?.as_str();
            if name == "metaclass" {
                return None;
            }
            self.setting(module, name, &k.value, &mut model)?;
        }
        for s in body {
            match s {
                Stmt::FunctionDef(f) => {
                    let name = f.name.as_str();
                    if HOOKS.contains(&name) {
                        return None;
                    }
                    self.model_method(module, f, &method(name), &mut model)?;
                }
                Stmt::ClassDef(inner) if inner.name.as_str() == "Config" => {
                    for s in &inner.body {
                        if let Stmt::Assign(a) = s
                            && let [Expr::Name(n)] = a.targets.as_slice()
                        {
                            self.setting(module, n.id.as_str(), &a.value, &mut model)?;
                        }
                    }
                }
                Stmt::AnnAssign(a) => {
                    let Expr::Name(n) = a.target.as_ref() else {
                        return None;
                    };
                    let name = n.id.as_str();
                    if name == "model_config" {
                        self.model_config(module, a.value.as_deref()?, &mut model)?;
                        continue;
                    }
                    let annotation = text_of(module, a.annotation.as_ref());
                    if annotated_as(&annotation, "ClassVar") || name.starts_with("__") {
                        continue;
                    }
                    let kind = Some(Written::at(module, &a.annotation));
                    let field = self.model_field(
                        module,
                        symbol,
                        name,
                        kind,
                        annotation,
                        a.value.as_deref(),
                    )?;
                    match name.starts_with('_') {
                        true => model.private.push(field),
                        false => {
                            model.fields.retain(|f| f.name != name);
                            model.fields.push(field);
                        }
                    }
                }
                Stmt::Assign(a) => {
                    let [Expr::Name(n)] = a.targets.as_slice() else {
                        return None;
                    };
                    let name = n.id.as_str();
                    if name == "model_config" {
                        self.model_config(module, &a.value, &mut model)?;
                        continue;
                    }
                    // `_strip = field_validator("a", "b")(strip)`.
                    if let Expr::Call(outer) = a.value.as_ref()
                        && let Expr::Call(maker) = outer.func.as_ref()
                        && let Some(of) = self.of_pydantic(module, &maker.func)
                    {
                        let [given] = outer.arguments.args.as_ref() else {
                            return None;
                        };
                        let does = Does::Given(Written::at(module, given), symbol.to_owned());
                        let check = field_check(name, &of, maker, does)?;
                        model.checks.retain(|c| c.name != name);
                        model.checks.push(check);
                        continue;
                    }
                    if name.starts_with('_') && !name.starts_with("__") {
                        let field = self.model_field(
                            module,
                            symbol,
                            name,
                            None,
                            String::new(),
                            Some(&a.value),
                        )?;
                        model.private.push(field);
                    }
                }
                Stmt::Expr(_) | Stmt::Pass(_) | Stmt::ClassDef(_) => {}
                _ => return None,
            }
        }
        Some(Box::new(model))
    }

    /// A method of the body: a validator, a computed field, a serializer.
    fn model_method(
        &self,
        module: &str,
        f: &ast::StmtFunctionDef,
        symbol: &str,
        model: &mut ModelDef,
    ) -> Option<()> {
        let name = f.name.as_str();
        for (i, d) in f.decorator_list.iter().enumerate() {
            let (func, call) = called(&d.expression);
            let Some(of) = self.of_pydantic(module, func) else {
                continue;
            };
            let below = &f.decorator_list[i + 1..];
            let plain = |d: &ast::Decorator| match dotted(&d.expression).as_deref() {
                Some(["classmethod"]) => Some(true),
                Some(["staticmethod"]) => Some(false),
                _ => None,
            };
            let does = || {
                let first = f.parameters.iter_non_variadic_params().next();
                let named = first.is_some_and(|p| p.parameter.name.as_str() == "cls");
                match (i, below) {
                    (0, []) => Some(Does::Method(symbol.to_owned(), named)),
                    (0, [d]) => Some(Does::Method(symbol.to_owned(), plain(d)?)),
                    _ => None,
                }
            };
            match of.as_str() {
                "field_validator" | "validator" => {
                    let check = field_check(name, &of, call?, does()?)?;
                    model.checks.retain(|c| c.name != name);
                    model.checks.push(check);
                }
                "model_validator" => {
                    let mode = match text(keyword(call?, "mode")?)?.as_str() {
                        "before" => Mode::Before,
                        "after" => Mode::After,
                        _ => return None,
                    };
                    model.whole.push(WholeCheck {
                        name: name.to_owned(),
                        does: does()?,
                        mode,
                        classic: false,
                    });
                }
                "root_validator" => {
                    let before = call.is_some_and(|c| is_true(keyword(c, "pre")));
                    model.whole.push(WholeCheck {
                        name: name.to_owned(),
                        does: does()?,
                        mode: if before { Mode::Before } else { Mode::After },
                        classic: true,
                    });
                }
                "computed_field" => {
                    model.serializes |= call.is_some_and(|c| !c.arguments.is_empty());
                    model.computed.push(name.to_owned());
                }
                "field_serializer" | "model_serializer" => model.serializes = true,
                "validate_call" | "validate_arguments" => {}
                _ => return None,
            }
        }
        Some(())
    }

    fn model_field(
        &self,
        module: &str,
        owner: &str,
        name: &str,
        kind: Option<Written>,
        annotation: String,
        value: Option<&Expr>,
    ) -> Option<ModelField> {
        let mut aliases = Vec::new();
        let default = |e: &Expr| match e {
            Expr::EllipsisLiteral(_) => FieldDefault::Required,
            e => (literal(e).or_else(|| literal_tuple(e))).map_or_else(
                || {
                    let w = Written::at(module, e);
                    FieldDefault::Expr {
                        module: w.module,
                        start: w.start,
                        end: w.end,
                    }
                },
                FieldDefault::Literal,
            ),
        };
        let default = match value {
            None => FieldDefault::Required,
            Some(Expr::Call(c))
                if matches!(
                    self.of_pydantic(module, &c.func).as_deref(),
                    Some("Field" | "PrivateAttr")
                ) =>
            {
                let mut given = c.arguments.args.first().map(&default);
                for k in &c.arguments.keywords {
                    match k.arg.as_ref()?.as_str() {
                        "default" => given = Some(default(&k.value)),
                        "default_factory" => given = Some(self.made_by(module, &k.value)),
                        "alias" if aliases.is_empty() => aliases.push(text(&k.value)?),
                        "validation_alias" => {
                            aliases = match &k.value {
                                Expr::Call(c)
                                    if self.of_pydantic(module, &c.func).as_deref()
                                        == Some("AliasChoices") =>
                                {
                                    c.arguments.args.iter().map(text).collect::<Option<_>>()?
                                }
                                e => vec![text(e)?],
                            };
                        }
                        _ => {}
                    }
                }
                given.unwrap_or(FieldDefault::Required)
            }
            Some(e) => default(e),
        };
        Some(ModelField {
            name: name.to_owned(),
            owner: owner.to_owned(),
            annotation,
            kind,
            value: value.map(|v| Written::at(module, v)),
            default,
            aliases,
        })
    }

    /// `model_config = ConfigDict(extra="forbid")`, also as a dict.
    fn model_config(&self, module: &str, value: &Expr, model: &mut ModelDef) -> Option<()> {
        match value {
            Expr::Call(c) if c.arguments.args.is_empty() => {
                let of = self.of_pydantic(module, &c.func);
                let plain = matches!(dotted(&c.func).as_deref(), Some(["dict"]));
                if of.as_deref() != Some("ConfigDict") && !plain {
                    return None;
                }
                for k in &c.arguments.keywords {
                    self.setting(module, k.arg.as_ref()?.as_str(), &k.value, model)?;
                }
            }
            Expr::Dict(d) => {
                for item in &d.items {
                    let name = text(item.key.as_ref()?)?;
                    self.setting(module, &name, &item.value, model)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// One option of the model. Those that change neither the values nor
    /// the errors are left out.
    fn setting(&self, module: &str, name: &str, value: &Expr, model: &mut ModelDef) -> Option<()> {
        let setting = match (name, value) {
            ("fields" | "getter_dict" | "error_msg_templates", _) => return None,
            ("revalidate_instances", v) if text(v)? != "never" => return None,
            ("alias_generator", Expr::NoneLiteral(_)) => return Some(()),
            ("alias_generator", e) => Setting::Code(Written::at(module, e), String::new()),
            (
                "extra"
                | "frozen"
                | "allow_mutation"
                | "populate_by_name"
                | "validate_by_name"
                | "validate_by_alias"
                | "allow_population_by_field_name"
                | "str_strip_whitespace"
                | "anystr_strip_whitespace"
                | "str_to_lower"
                | "anystr_lower"
                | "str_to_upper"
                | "anystr_upper"
                | "str_min_length"
                | "min_anystr_length"
                | "str_max_length"
                | "max_anystr_length"
                | "use_enum_values"
                | "validate_assignment"
                | "validate_default"
                | "validate_all"
                | "coerce_numbers_to_str"
                | "strict"
                | "allow_inf_nan"
                | "from_attributes"
                | "orm_mode"
                | "arbitrary_types_allowed",
                e,
            ) => match (literal(e), e) {
                (Some(Lit::Bool(b)), _) => Setting::Flag(b),
                (Some(Lit::Int(n)), _) => Setting::Number(n),
                (Some(Lit::None), _) => return Some(()),
                (_, Expr::StringLiteral(s)) => Setting::Text(s.value.to_str().to_owned()),
                // `extra = Extra.forbid`.
                (_, Expr::Attribute(a))
                    if self.of_pydantic(module, &a.value).as_deref() == Some("Extra") =>
                {
                    Setting::Text(a.attr.to_string())
                }
                _ => return None,
            },
            _ => return Some(()),
        };
        model.config.insert(name.to_owned(), setting);
        Some(())
    }

    /// Finds the classes derived from `BaseModel` alone whose bodies and
    /// whose bases' bodies are known, and gives them the one of the library.
    pub(super) fn find_models(&mut self) {
        fn known(
            index: &EnumIndex,
            symbol: &str,
            seen: &mut BTreeMap<String, Option<bool>>,
            depth: usize,
        ) -> Option<bool> {
            if let Some(k) = seen.get(symbol) {
                return *k;
            }
            // While it is looked at: a class that is its own base.
            seen.insert(symbol.to_owned(), None);
            let rec = index.records.get(symbol)?;
            let mut is = false;
            for b in &rec.bases {
                is |= match BASES.contains(&b.as_str()) {
                    true => true,
                    false if depth > 32 => return None,
                    false => known(index, b, seen, depth + 1)?,
                };
            }
            let fine = match is {
                true => {
                    rec.model.is_some()
                        && rec.class_decorators.is_empty()
                        && rec.kind == RecordKind::Plain
                        && rec.exception_base.is_none()
                        && (rec.opaque.as_deref()).is_none_or(|o| o == CLASS_KEYWORDS)
                }
                // A mixin.
                false => {
                    rec.annotations.is_empty()
                        && rec.kind == RecordKind::Plain
                        && rec.opaque.is_none()
                }
            };
            let found = fine.then_some(is);
            seen.insert(symbol.to_owned(), found);
            found
        }
        let mut seen = BTreeMap::new();
        if self.pydantic.is_some() {
            for symbol in self.records.keys() {
                known(self, symbol, &mut seen, 0);
            }
        }
        for (symbol, rec) in &mut self.records {
            if seen.get(symbol).copied().flatten() != Some(true) {
                rec.model = None;
                continue;
            }
            rec.opaque = None;
            // Those of `pydantic.v1` are the ones of pydantic 1.
            if rec.bases.iter().any(|b| b.starts_with("pydantic.v1."))
                && let Some(model) = &mut rec.model
            {
                model.either = true;
            }
            let bases = (rec.bases.iter_mut()).chain(rec.direct.iter_mut().flatten());
            for b in bases.filter(|b| BASES.contains(&b.as_str())) {
                super::super::library::MODEL.clone_into(b);
            }
        }
        let others = self.local_records.values_mut();
        for rec in others.chain(self.branch_records.values_mut()) {
            rec.model = None;
        }
    }

    /// Adds to each model what its bases say, once the order of these is
    /// known.
    pub(super) fn inherit_models(&mut self) {
        let own: BTreeMap<String, ModelDef> = (self.records.iter())
            .filter_map(|(s, r)| Some((s.clone(), r.model.as_deref()?.clone())))
            .collect();
        for (symbol, model) in &own {
            let rec = self.records.get_mut(symbol).expect("a record");
            let mut all = ModelDef::default();
            for b in rec.bases.iter().rev().filter_map(|b| own.get(b)) {
                all.extended(b.clone());
            }
            all.extended(model.clone());
            rec.model = Some(Box::new(all));
        }
        // What the body of a class derived from a model leaves open is with
        // pydantic: its objects are made outside.
        for rec in self.records.values_mut().filter(|r| r.model.is_none()) {
            for b in (rec.bases.iter_mut()).filter(|b| *b == super::super::library::MODEL) {
                BASES[0].clone_into(b);
            }
        }
    }
}

/// The validator `of("a", "b", ...)` makes of a function.
fn field_check(name: &str, of: &str, call: &ast::ExprCall, does: Does) -> Option<FieldCheck> {
    let classic = match of {
        "field_validator" => false,
        "validator" => true,
        _ => return None,
    };
    let fields: Vec<String> = call
        .arguments
        .args
        .iter()
        .map(text)
        .collect::<Option<_>>()?;
    let mode = match keyword(call, "mode").map(text) {
        Some(m) => match m?.as_str() {
            "before" => Mode::Before,
            "after" => Mode::After,
            "plain" => Mode::Plain,
            _ => return None,
        },
        None if is_true(keyword(call, "pre")) => Mode::Before,
        None => Mode::After,
    };
    let known = |k: &ast::Keyword| {
        k.arg.as_ref().is_some_and(|a| {
            matches!(
                a.as_str(),
                "mode"
                    | "check_fields"
                    | "pre"
                    | "each_item"
                    | "always"
                    | "allow_reuse"
                    | "json_schema_input_type"
            )
        })
    };
    (!fields.is_empty() && call.arguments.keywords.iter().all(known)).then(|| FieldCheck {
        name: name.to_owned(),
        does,
        fields,
        mode,
        classic,
        each_item: is_true(keyword(call, "each_item")),
        always: is_true(keyword(call, "always")),
    })
}
