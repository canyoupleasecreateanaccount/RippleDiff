//! Scenarios: paired evaluation of one entry point in both snapshots
//! (SDD §9.2, §9.3).
//!
//! - Inputs bind by parameter name, shared by default, with optional
//!   per-version overrides. A parameter without input uses its literal
//!   default; otherwise it is unknown. Defaults are never invented.
//! - Stubs replace any callee symbol with an explicit value; every stubbed
//!   call is recorded with its arguments, and differing stub calls between
//!   versions are listed as assumptions.
//! - Cells are keyed by flow node ids (ADR 0003). Nodes of an entered
//!   function that produced no value are NOT_EXECUTED, or UNKNOWN when the
//!   function stopped at an unknown decision.
//! - Before/after cells are paired by node alignment and compared:
//!   SAME / DIFFERENT / NOT_COMPARABLE, with status changes first-class.

pub mod explore;
mod funcs;
mod guard;
mod outside;
mod raised;
mod settled;

pub(crate) use funcs::ChangedMembers;

use crate::fast::HashMap;
use crate::fast::Id;
use crate::languages::python::watch::Tracked;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::diff;
use crate::error::InputError;
use crate::languages::python::PythonSnapshot;
use crate::languages::python::eval::{self, Abort, Interp, Limits, SimEnv, Val};
use std::rc::Rc;

use crate::languages::python::value::{
    EnumKind, EnumMember, Flow, MAX_ITEMS, MAX_STR_LEN, Value, dict_set,
};
use crate::model::{
    Cell, CellComparison, CellState, CellStatus, Comparison3, NodeKind, ParamBinding, Provenance,
    ResultComparison, RunStatus, ScenarioRun, SideRun, StubCallRecord, TypedValue,
};

/// (function, kind, label, before id, after id) of an aligned node pair.
type NodePair = (String, NodeKind, Id, Option<Id>, Option<Id>);

pub const SCENARIO_VERSION: &str = "1.0";
/// The version files had before 1.0; the format is the same.
const FIRST_SCENARIO_VERSION: &str = "0.1";
/// Interface version between report.html and the simulator wasm module.
pub const SIM_ABI: u32 = 1;
const DEFAULT_MAX_STEPS: u64 = 100_000;
const HARD_MAX_STEPS: u64 = 1_000_000;
const DEFAULT_MAX_DEPTH: usize = 64;
const HARD_MAX_DEPTH: usize = 200;
const FILL_ME: &str = "FILL_ME";
/// One-key objects with these names are markers, not dicts.
const RESERVED_KEYS: [&str; 12] = [
    "bytes",
    "set",
    "frozenset",
    "enum",
    "tuple",
    "dict",
    "decimal",
    "date",
    "datetime",
    "timedelta",
    "int",
    "new",
];

#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct ScenarioLimits {
    pub max_steps: Option<u64>,
    pub max_depth: Option<usize>,
    /// Most generated cases when the scenario asks for an exploration.
    pub max_cases: Option<usize>,
}

/// A scenario file (`docs/schema/scenario.schema.json`).
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct ScenarioSpec {
    pub scenario_version: String,
    pub id: String,
    /// Canonical symbol of the entry function, in both versions.
    pub entry: String,
    #[serde(default)]
    pub inputs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub inputs_before: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub inputs_after: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub stubs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub stubs_before: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub stubs_after: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub limits: ScenarioLimits,
    /// Call what the entry returns with these inputs, then what that
    /// returns with the next ones: the scenario's result is what the last
    /// call gives (a factory or decorator and the function it makes).
    #[serde(default)]
    pub then_call: Vec<ThenCall>,
}

/// One call of a function an entry returned (`ScenarioSpec::then_call`).
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct ThenCall {
    #[serde(default)]
    pub inputs: BTreeMap<String, serde_json::Value>,
}

/// Whether the text of a `{"class": ...}` value is a class symbol.
fn names_class(symbol: &str) -> bool {
    let part = |p: &str| {
        let mut chars = p.chars();
        chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
            && chars.all(|c| c.is_alphanumeric() || c == '_')
    };
    symbol.contains('.') && symbol.split('.').all(part)
}

fn json_value(v: &serde_json::Value, what: &str) -> Result<Value> {
    match v {
        serde_json::Value::Null => Ok(Value::None),
        serde_json::Value::Bool(b) => Ok(Value::Bool(*b)),
        serde_json::Value::Number(n) if n.is_i64() => Ok(Value::Int(n.as_i64().unwrap_or_default())),
        serde_json::Value::Number(n) if n.is_u64() => Ok(crate::languages::python::value::int_value(n.as_u64().unwrap_or(0).into())),
        serde_json::Value::Object(o) if o.len() == 1 && o.get("int").is_some_and(|x| x.is_string()) => {
            match o["int"].as_str().unwrap_or_default().parse::<num_bigint::BigInt>() {
                Ok(b) => Ok(crate::languages::python::value::int_value(b)),
                Err(_) => Err(InputError(format!("{what}: \"int\" must be decimal digits")).into()),
            }
        }
        serde_json::Value::Number(n) => Ok(Value::Float(n.as_f64().unwrap_or(f64::NAN))),
        serde_json::Value::String(s) if s == FILL_ME => Err(InputError(format!("{what} is not filled in (still {FILL_ME})")).into()),
        serde_json::Value::String(s) if s.len() > MAX_STR_LEN => Err(InputError(format!("{what}: strings longer than {MAX_STR_LEN} bytes are not supported")).into()),
        serde_json::Value::String(s) => Ok(Value::str(s)),
        serde_json::Value::Object(o) if o.len() == 1 && o.get("enum").is_some_and(|e| e.is_string()) => {
            let symbol = o["enum"].as_str().unwrap_or_default();
            match symbol.rsplit_once('.') {
                // Resolved against each version when the scenario runs.
                Some((class, name)) if !class.is_empty() && !name.is_empty() => Ok(Value::Enum(Rc::new(EnumMember {
                    class: class.to_owned(),
                    name: name.to_owned(),
                    kind: EnumKind::Plain,
                    mixin: false,
                    flag: false,
                    custom: false,
                    value: None,
                }))),
                _ => Err(InputError(format!("{what}: enum member must be a full symbol like \"pkg.module.Color.RED\"")).into()),
            }
        }
        // A class: `{"class": "pkg.models.Order"}`, `{"class":
        // "builtins.ValueError"}`.
        serde_json::Value::Object(o) if o.len() == 1 && o.get("class").and_then(|x| x.as_str()).is_some_and(names_class) => {
            let class = o["class"].as_str().unwrap_or_default();
            Ok(Value::Class(class.strip_prefix("builtins.").unwrap_or(class).into()))
        }
        serde_json::Value::Array(items) => {
            if items.len() > MAX_ITEMS {
                return Err(InputError(format!("{what}: more than {MAX_ITEMS} items")).into());
            }
            Ok(Value::list(items.iter().map(|x| json_value(x, what)).collect::<Result<_>>()?))
        }
        serde_json::Value::Object(o)
            if o.get("new").is_some_and(|x| x.is_string())
                && o.keys().all(|k| k == "new" || k == "args" || k == "unfinished")
                && o.get("unfinished").is_none_or(|x| x.is_boolean())
                && o.get("args").is_none_or(|x| x.is_object()) =>
        {
            let mut args = Vec::new();
            for (k, x) in o.get("args").and_then(|x| x.as_object()).into_iter().flatten() {
                args.push((k.clone(), json_value(x, what)?));
            }
            Ok(Value::New(Rc::new(crate::languages::python::value::NewVal {
                class: o["new"].as_str().unwrap_or_default().to_owned(),
                args,
                unfinished: o.get("unfinished").and_then(|x| x.as_bool()) == Some(true),
            })))
        }
        serde_json::Value::Object(o)
            if o.get("object").is_some_and(|x| x.is_string())
                && o.keys().all(|k| k == "object" || k == "fields")
                && o.get("fields").is_none_or(|x| x.is_object()) =>
        {
            let class = o["object"].as_str().unwrap_or_default();
            // The module may be in a hidden directory (`.github/scripts`).
            let named = class.strip_prefix('.').map_or(!class.is_empty(), |c| c.contains('.'));
            if !named || class.ends_with('.') {
                return Err(InputError(format!("{what}: \"object\" must be a class symbol like \"pkg.models.Order\"")).into());
            }
            let mut attrs = Vec::new();
            if let Some(fields) = o.get("fields").and_then(|x| x.as_object()) {
                for (k, x) in fields {
                    attrs.push((k.clone(), json_value(x, what)?));
                }
            }
            Ok(Value::Object(Rc::new(crate::languages::python::value::Object {
                class: class.to_owned(),
                kind: crate::languages::python::value::ObjectKind::Plain,
                frozen: false,
                hashed: false,
                eq: false,
                order: false,
                fields: Vec::new(),
                unshown: Vec::new(),
                uncompared: Vec::new(),
                attrs: Tracked::new(attrs),
                unresolved: true,
                left: Default::default(),
                unknown: Default::default(),
                custom: false,
            })))
        }
        serde_json::Value::Object(o)
            if o.len() == 1
                && let Some((tag @ ("set" | "frozenset"), serde_json::Value::Array(items))) =
                    o.iter().next().map(|(k, v)| (k.as_str(), v)) =>
        {
            let items = items
                .iter()
                .map(|x| json_value(x, what))
                .collect::<Result<Vec<_>>>()?;
            match crate::languages::python::value::make_set(items, tag == "frozenset") {
                crate::languages::python::value::Flow::Value(v) => Ok(v),
                _ => Err(InputError(format!("{what}: set items must be hashable")).into()),
            }
        }
        serde_json::Value::Object(o) if o.len() == 1 && o.get("bytes").is_some_and(|x| x.is_string()) => {
            let text = o["bytes"].as_str().unwrap_or_default();
            match text.chars().map(|c| u8::try_from(c as u32)).collect::<std::result::Result<Vec<u8>, _>>() {
                Ok(b) => Ok(Value::Bytes(Rc::from(b))),
                Err(_) => Err(InputError(format!("{what}: bytes are written one character per byte, U+0000..U+00FF")).into()),
            }
        }
        serde_json::Value::Object(o) if o.len() == 1 && o.get("decimal").is_some_and(|x| x.is_string()) => {
            match crate::languages::python::decimal::Dec::parse(o["decimal"].as_str().unwrap_or_default()) {
                Ok(d) => Ok(Value::Decimal(Rc::new(d))),
                Err(_) => Err(InputError(format!("{what}: invalid Decimal {}", o["decimal"])).into()),
            }
        }
        serde_json::Value::Object(o) if o.len() == 1 && o.get("date").is_some_and(|x| x.is_string()) => {
            match crate::languages::python::dates::Date::parse(o["date"].as_str().unwrap_or_default()) {
                Ok(d) => Ok(Value::Date(d)),
                Err(e) => Err(InputError(format!("{what}: {e} (expected YYYY-MM-DD)")).into()),
            }
        }
        serde_json::Value::Object(o) if o.len() == 1 && o.get("datetime").is_some_and(|x| x.is_string()) => {
            match crate::languages::python::dates::DateTime::parse(o["datetime"].as_str().unwrap_or_default()) {
                Ok(d) => Ok(Value::DateTime(d)),
                Err(e) => Err(InputError(format!("{what}: {e} (expected YYYY-MM-DDTHH:MM:SS)")).into()),
            }
        }
        serde_json::Value::Object(o) if o.len() == 1 && o.get("timedelta").is_some_and(|x| x.is_object()) => {
            let mut vals = [0i64; 7];
            for (k, x) in o["timedelta"].as_object().into_iter().flatten() {
                let i = crate::languages::python::enums::TIMEDELTA_ARGS.iter().position(|n| n == k);
                match (i, x.as_i64()) {
                    (Some(i), Some(v)) => vals[i] = v,
                    _ => return Err(InputError(format!("{what}: timedelta fields are integer days, seconds, microseconds, milliseconds, minutes, hours or weeks")).into()),
                }
            }
            match crate::languages::python::dates::TimeDelta::from_us(crate::languages::python::enums::timedelta_us(&vals)) {
                Some(td) => Ok(Value::TimeDelta(td)),
                None => Err(InputError(format!("{what}: timedelta out of range")).into()),
            }
        }
        serde_json::Value::Object(o) if o.len() == 1 && o.get("tuple").is_some_and(|x| x.is_array()) => {
            let items = o["tuple"].as_array().map(Vec::as_slice).unwrap_or_default();
            Ok(Value::tuple(items.iter().map(|x| json_value(x, what)).collect::<Result<_>>()?))
        }
        serde_json::Value::Object(o) if o.len() == 1 && o.get("dict").is_some_and(|x| x.is_array()) => {
            let out = Value::dict(Vec::new());
            let Value::Dict(cell) = &out else { unreachable!() };
            for pair in o["dict"].as_array().map(Vec::as_slice).unwrap_or_default() {
                let Some([k, v]) = pair.as_array().map(Vec::as_slice).and_then(|p| <&[_; 2]>::try_from(p).ok()) else {
                    return Err(InputError(format!("{what}: \"dict\" must be a list of [key, value] pairs")).into());
                };
                let (key, value) = (json_value(k, what)?, json_value(v, what)?);
                let flow = dict_set(cell, key.clone(), value.clone());
                // Keys written one after another are different ones, also
                // when no one can tell (objects of a class from outside).
                let room = cell.borrow().len() < MAX_ITEMS;
                if matches!(flow, Flow::Unknown(_)) && room {
                    cell.borrow_mut().push((key, value));
                } else if !matches!(flow, Flow::Value(_)) {
                    return Err(InputError(format!("{what}: invalid dict key {k}")).into());
                }
            }
            Ok(out)
        }
        serde_json::Value::Object(o)
            if !(o.len() == 1 && o.keys().all(|k| RESERVED_KEYS.contains(&k.as_str())))
                && !o.contains_key("object")
                && !o.contains_key("new") =>
        {
            if o.len() > MAX_ITEMS {
                return Err(InputError(format!("{what}: more than {MAX_ITEMS} items")).into());
            }
            Ok(Value::dict(
                o.iter()
                    .map(|(k, v)| Ok((Value::str(k), json_value(v, what)?)))
                    .collect::<Result<_>>()?,
            ))
        }
        other => Err(InputError(format!("{what}: {other} is not a supported value (use null, true/false, an integer, a number with a decimal point, a string, a list, an object (dict), {{\"tuple\": [...]}}, {{\"dict\": [[key, value], ...]}}, {{\"enum\": \"pkg.module.Class.MEMBER\"}} or {{\"class\": \"pkg.module.Class\"}})")).into()),
    }
}

/// A simulation value as scenario JSON (the inverse of [`value_of`]).
/// The value has a finite JSON form: no cycles and nesting of at most 32.
pub fn representable(v: &Value) -> bool {
    /// Values a form has at most.
    const MOST: usize = 1_000_000;
    /// The number of values in the form. `fine`: the depth at which a
    /// container was met, with that number: one that many others hold would
    /// be walked again on every way to it.
    fn walk(
        v: &Value,
        depth: usize,
        path: &mut Vec<usize>,
        fine: &mut HashMap<usize, (usize, usize)>,
    ) -> Option<usize> {
        if depth > 32 {
            return None;
        }
        let (key, children): (Option<usize>, Vec<Value>) = match v {
            Value::List(l) => (
                Some(Rc::as_ptr(l) as *const u8 as usize),
                l.borrow().clone(),
            ),
            Value::Tuple(items) => (None, items.to_vec()),
            Value::Dict(d) => (
                Some(Rc::as_ptr(d) as *const u8 as usize),
                d.borrow()
                    .iter()
                    .flat_map(|(k, x)| [k.clone(), x.clone()])
                    .collect(),
            ),
            // An attribute the run does not know has no JSON form.
            Value::Object(o) if o.has_unknown() => return None,
            Value::Object(o) => (
                Some(Rc::as_ptr(o) as *const u8 as usize),
                o.attrs.borrow().iter().map(|(_, x)| x.clone()).collect(),
            ),
            Value::New(n) => (None, n.args.iter().map(|(_, x)| x.clone()).collect()),
            // A set can hold an object that holds the set.
            Value::Set(items, _) => (
                Some(Rc::as_ptr(items) as *const u8 as usize),
                items.borrow().clone(),
            ),
            _ => return Some(1),
        };
        if let Some(k) = key {
            if path.contains(&k) {
                return None;
            }
            if let Some((at, size)) = fine.get(&k)
                && depth <= *at
            {
                return Some(*size);
            }
            path.push(k);
        }
        let mut size = Some(1);
        for c in &children {
            size = walk(c, depth + 1, path, fine)
                .and_then(|n| Some(size? + n))
                .filter(|n| *n <= MOST);
            if size.is_none() {
                break;
            }
        }
        if let Some(k) = key {
            path.pop();
            if let Some(size) = size {
                fine.insert(k, (depth, size));
            }
        }
        size
    }
    walk(v, 0, &mut Vec::new(), &mut HashMap::default()).is_some()
}

/// The classes a value of the report names: its own, and those of what is
/// in it.
#[cfg(feature = "cli")]
pub(crate) fn classes_in(v: &TypedValue) -> BTreeSet<String> {
    fn walk(v: &serde_json::Value, out: &mut BTreeSet<String>) {
        match v {
            serde_json::Value::Array(items) => items.iter().for_each(|x| walk(x, out)),
            serde_json::Value::Object(o) => {
                for (k, x) in o {
                    match x.as_str() {
                        Some(name) if matches!(k.as_str(), "class" | "object" | "new") => {
                            out.insert(name.to_owned());
                        }
                        Some(name) if k == "enum" => {
                            out.extend(name.rsplit_once('.').map(|(class, _)| class.to_owned()));
                        }
                        _ => walk(x, out),
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    match (&v.symbol, v.ty) {
        (Some(s), "enum") => out.extend(s.rsplit_once('.').map(|(class, _)| class.to_owned())),
        (Some(s), _) => out.extend([s.clone()]),
        (None, _) => {}
    }
    if let Some(json) = v.json.as_deref().and_then(|t| serde_json::from_str(t).ok()) {
        walk(&json, &mut out);
    }
    out
}

pub fn to_json(v: &Value) -> serde_json::Value {
    // `{tag: body}`, built in place: `json!` would serialize (copy) the
    // body again at every level of nesting.
    fn tagged(tag: &str, body: serde_json::Value) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert(tag.to_owned(), body);
        serde_json::Value::Object(m)
    }
    let array = serde_json::Value::Array;
    match v {
        Value::None => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::json!(i),
        Value::Float(f) => serde_json::Number::from_f64(*f)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        Value::Str(s) => serde_json::Value::String(s.to_string()),
        Value::Enum(m) => serde_json::json!({ "enum": m.symbol() }),
        Value::List(l) => serde_json::Value::Array(l.borrow().iter().map(to_json).collect()),
        Value::Tuple(items) => tagged("tuple", array(items.iter().map(to_json).collect())),
        Value::Gen(_) | Value::Coro(_) | Value::Module(_) | Value::Pattern(_) | Value::Match(_) => {
            serde_json::Value::String(v.to_string())
        }
        Value::Bytes(b) => {
            serde_json::json!({ "bytes": b.iter().map(|&c| c as char).collect::<String>() })
        }
        // Items in a canonical order: CPython's iteration order is not modeled.
        Value::Set(items, frozen) => {
            let mut items: Vec<serde_json::Value> = items.borrow().iter().map(to_json).collect();
            items.sort_by_key(|x| x.to_string());
            tagged(if *frozen { "frozenset" } else { "set" }, array(items))
        }
        Value::Dict(d) => {
            let d = d.borrow();
            let keys: Option<Vec<&str>> = d
                .iter()
                .map(|(k, _)| match k {
                    Value::Str(s) => Some(&**s),
                    _ => None,
                })
                .collect();
            // An object shaped like a marker would read back as the marker.
            let marker = |keys: &[&str]| {
                (keys.len() == 1 && (RESERVED_KEYS.contains(&keys[0]) || keys[0] == "class"))
                    || keys.contains(&"object")
                    || keys.contains(&"new")
            };
            match keys {
                Some(keys) if !marker(&keys) => serde_json::Value::Object(
                    keys.iter()
                        .zip(d.iter())
                        .map(|(k, (_, v))| ((*k).to_owned(), to_json(v)))
                        .collect(),
                ),
                _ => tagged(
                    "dict",
                    array(
                        d.iter()
                            .map(|(k, v)| array(vec![to_json(k), to_json(v)]))
                            .collect(),
                    ),
                ),
            }
        }
        Value::Class(c) if names_class(c) => tagged("class", (&**c).into()),
        Value::Class(c) if eval::is_class_of_builtins(c) => {
            tagged("class", format!("builtins.{c}").into())
        }
        Value::Range(..) | Value::View(..) | Value::Class(_) | Value::Func(_) | Value::Slice(_) => {
            serde_json::Value::String(v.to_string())
        }
        Value::New(n) => {
            let mut m = serde_json::Map::new();
            m.insert("new".to_owned(), n.class.as_str().into());
            m.insert(
                "args".to_owned(),
                serde_json::Value::Object(
                    n.args
                        .iter()
                        .map(|(k, v)| (k.clone(), to_json(v)))
                        .collect(),
                ),
            );
            if n.unfinished {
                m.insert("unfinished".to_owned(), true.into());
            }
            serde_json::Value::Object(m)
        }
        Value::Decimal(d) => serde_json::json!({ "decimal": d.to_sci_string() }),
        Value::BigInt(b) => serde_json::json!({ "int": b.to_string() }),
        Value::Date(d) => serde_json::json!({ "date": d.to_string() }),
        Value::DateTime(d) => {
            serde_json::json!({ "datetime": d.to_string().replacen(' ', "T", 1) })
        }
        Value::TimeDelta(d) => serde_json::json!({
            "timedelta": { "days": d.days, "seconds": d.seconds, "microseconds": d.micro }
        }),
        Value::Object(o) => {
            let mut m = serde_json::Map::new();
            m.insert("object".to_owned(), o.class.as_str().into());
            m.insert(
                "fields".to_owned(),
                serde_json::Value::Object(
                    o.attrs
                        .borrow()
                        .iter()
                        .map(|(k, v)| (k.clone(), to_json(v)))
                        .collect(),
                ),
            );
            serde_json::Value::Object(m)
        }
    }
}

/// Enum members and objects from a scenario, looked up in one version
/// (also inside containers).
fn resolve(env: &dyn SimEnv, v: &Value) -> Result<Value, String> {
    use crate::languages::python::enums::{FieldDefault, RecordKind};
    use crate::languages::python::value::{Object, ObjectKind};
    match v {
        Value::Enum(m) => env
            .enums()
            .member_by_symbol(&m.symbol())
            .ok_or_else(|| format!("enum member {} is not defined in this version", m.symbol())),
        Value::List(l) => Ok(Value::list(
            l.borrow()
                .iter()
                .map(|x| resolve(env, x))
                .collect::<Result<_, _>>()?,
        )),
        Value::Tuple(items) => Ok(Value::tuple(
            items
                .iter()
                .map(|x| resolve(env, x))
                .collect::<Result<_, _>>()?,
        )),
        Value::Dict(d) => Ok(Value::dict(
            d.borrow()
                .iter()
                .map(|(k, x)| Ok((resolve(env, k)?, resolve(env, x)?)))
                .collect::<Result<_, String>>()?,
        )),
        Value::New(n) => {
            if env.enums().module_record(&n.class).is_none() {
                return Err(format!("class {} is not defined in this version", n.class));
            }
            Ok(Value::New(Rc::new(
                crate::languages::python::value::NewVal {
                    class: n.class.clone(),
                    args: n
                        .args
                        .iter()
                        .map(|(k, x)| Ok((k.clone(), resolve(env, x)?)))
                        .collect::<Result<_, String>>()?,
                    unfinished: n.unfinished,
                },
            )))
        }
        // A class of a module this version has is one it defines.
        Value::Class(c)
            if c.rsplit_once('.')
                .is_some_and(|(owner, _)| env.parsed_module(owner).is_some())
                && env.enums().body_of(c).is_none() =>
        {
            Err(format!("class {c} is not defined in this version"))
        }
        // A synthesized input keeps its attributes in every version.
        Value::Object(o)
            if o.unresolved && crate::languages::python::value::is_synthesized(&o.class) =>
        {
            let attrs: Vec<(String, Value)> = o
                .attrs
                .borrow()
                .iter()
                .map(|(k, x)| Ok((k.clone(), resolve(env, x)?)))
                .collect::<Result<_, String>>()?;
            let label = crate::languages::python::value::synthesized_label(&o.class);
            let custom = env.enums().named_compares(label);
            Ok(crate::languages::python::value::stand_in(
                label, attrs, custom,
            ))
        }
        Value::Object(o) if o.unresolved => {
            let Some(def) = env.enums().module_record(&o.class) else {
                return Err(format!("class {} is not defined in this version", o.class));
            };
            if let Some(why) = &def.opaque {
                return Err(format!(
                    "instances of {} are outside the simulation subset ({why})",
                    o.class
                ));
            }
            let given: Vec<(String, Value)> = o
                .attrs
                .borrow()
                .iter()
                .map(|(k, x)| Ok((k.clone(), resolve(env, x)?)))
                .collect::<Result<_, String>>()?;
            let mut attrs = Vec::new();
            let fields: Vec<String> = def.fields.iter().map(|f| f.name.clone()).collect();
            if def.kind != RecordKind::Plain {
                for (k, _) in &given {
                    if !fields.contains(k) {
                        return Err(format!("{} has no field '{k}'", o.class));
                    }
                }
                for f in &def.fields {
                    let value = match given.iter().find(|(k, _)| *k == f.name) {
                        Some((_, x)) => x.clone(),
                        None => match &f.default {
                            FieldDefault::Literal(l) => Value::from_json_lit(l),
                            // Code that runs later sets it.
                            FieldDefault::Required if f.no_init => {
                                let class = o.class.rsplit('.').next().unwrap_or(&o.class);
                                crate::languages::python::value::external_object(&format!(
                                    "{class}.{}",
                                    f.name
                                ))
                            }
                            _ => {
                                return Err(format!(
                                    "field '{}' of {} has no value",
                                    f.name, o.class
                                ));
                            }
                        },
                    };
                    attrs.push((f.name.clone(), value));
                }
            } else {
                attrs = given;
            }
            Ok(Value::Object(Rc::new(Object {
                class: o.class.clone(),
                kind: match def.kind {
                    RecordKind::Dataclass => ObjectKind::Dataclass,
                    RecordKind::NamedTuple => ObjectKind::NamedTuple,
                    RecordKind::Plain => ObjectKind::Plain,
                },
                frozen: def.frozen,
                hashed: def.hashed,
                eq: def.eq,
                order: def.order,
                fields: if def.kind == RecordKind::Plain {
                    Vec::new()
                } else {
                    fields
                },
                unshown: def.unshown(),
                uncompared: def.uncompared(),
                attrs: Tracked::new(attrs),
                unresolved: false,
                left: Default::default(),
                unknown: Default::default(),
                custom: env.enums().is_custom(&o.class),
            })))
        }
        other => Ok(other.clone()),
    }
}

/// A scenario JSON value as a simulation value.
pub fn value_of(v: &serde_json::Value) -> Result<Value> {
    json_value(v, "value")
}

fn values(
    map: &BTreeMap<String, serde_json::Value>,
    what: &str,
) -> Result<BTreeMap<String, Value>> {
    map.iter()
        .map(|(k, v)| Ok((k.clone(), json_value(v, &format!("{what} {k:?}"))?)))
        .collect()
}

pub fn load(path: &Path) -> Result<ScenarioSpec> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| InputError(format!("cannot read scenario {}: {e}", path.display())))?;
    parse(&text, &path.display().to_string())
}

/// Parse and validate a scenario; `origin` names it in error messages.
pub fn parse(text: &str, origin: &str) -> Result<ScenarioSpec> {
    let spec: ScenarioSpec = serde_json::from_str(text)
        .map_err(|e| InputError(format!("invalid scenario {origin}: {e}")))?;
    if ![SCENARIO_VERSION, FIRST_SCENARIO_VERSION].contains(&spec.scenario_version.as_str()) {
        return Err(InputError(format!(
            "scenario {origin}: unsupported scenario_version {:?} (expected {SCENARIO_VERSION:?})",
            spec.scenario_version
        ))
        .into());
    }
    let valid_id = !spec.id.is_empty()
        && spec.id.len() <= 100
        && spec
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if !valid_id {
        return Err(InputError(format!(
            "scenario {origin}: id must be 1-100 characters of letters, digits, '.', '_' or '-'"
        ))
        .into());
    }
    // Validate every value now, so errors name the scenario.
    for (map, what) in [
        (&spec.inputs, "input"),
        (&spec.inputs_before, "input_before"),
        (&spec.inputs_after, "input_after"),
        (&spec.stubs, "stub"),
        (&spec.stubs_before, "stub_before"),
        (&spec.stubs_after, "stub_after"),
    ] {
        values(map, what).with_context(|| format!("scenario {origin}"))?;
    }
    Ok(spec)
}

fn typed(v: &Value) -> TypedValue {
    TypedValue::of(v)
}

fn provenance(p: eval::Provenance) -> Provenance {
    match p {
        eval::Provenance::Input => Provenance::Input,
        eval::Provenance::Default => Provenance::Default,
        eval::Provenance::Stub => Provenance::Stub,
        eval::Provenance::Computed => Provenance::Computed,
    }
}

fn fnv1a(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// How much of a run is turned into its report form.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Detail {
    /// Everything a scenario run shows.
    Full,
    /// No trace: Explore reads statuses, results and comparisons, and
    /// runs many cases, so the values of the cells are not rendered.
    Summary,
}

#[derive(Clone)]
struct SideOutcome {
    run: SideRun,
    raw: Vec<eval::Cell>,
    entered: BTreeMap<String, bool>,
    /// The first of `raw` the comparison reads: exploration leaves out what
    /// the constructors of the inputs did, which is not what the entry does.
    built_cells: usize,
    result: Option<Result<Val, String>>,
    /// See [`eval::RunResult::external_log`].
    external_log: Option<Vec<Value>>,
    /// See [`eval::RunResult::orders`].
    orders: Vec<eval::orders::Order>,
    /// See [`eval::RunResult::outside_sets`].
    outside_sets: BTreeMap<String, Val>,
    /// See [`eval::RunResult::stopped`].
    stopped: Vec<eval::StoppedCall>,
    /// See [`eval::RunResult::given_unknown`].
    given_unknown: BTreeMap<String, String>,
    /// See [`eval::RunResult::outside_inits`].
    outside_inits: Vec<(usize, Value)>,
    /// See [`eval::RunResult::unplaced_calls`].
    unplaced_calls: bool,
    /// The calls stubs gave the results of: the function and the call as
    /// shown (see [`eval::StubCall::shown`]).
    stubbed: Vec<funcs::Stubbed>,
    /// The dicts, lists, sets and objects given as inputs, as the run left
    /// them.
    args_after: Vec<(String, Left)>,
    /// The objects built for `{"new": ...}` inputs, and the other inputs
    /// in `args_after` whose state was known, as the run started (`None`:
    /// their state was not known then).
    built_before: Vec<(String, Option<Value>)>,
    /// See [`eval::RunResult::raised`].
    raised: Option<Val>,
    /// See [`eval::RunResult::raised_class`].
    raised_class: Option<String>,
    /// See [`eval::RunResult::state_built`].
    state_built: funcs::State,
    /// See [`eval::RunResult::module_state`]; `None`: what is in one is not
    /// known.
    module_state: funcs::State,
    /// Why what those hold that are `None` there is not known.
    module_unknown: BTreeMap<String, String>,
    /// See [`eval::RunResult::changed_given`].
    changed_given: BTreeSet<eval::CallNumber>,
}

/// What a run left in an input.
#[derive(Clone)]
struct Left {
    /// `None`: what is in it is not known.
    value: Option<Value>,
    /// The attributes of the object whose values are not known, with why;
    /// for a `value` that is not known, why, without a name.
    unknown: Vec<(String, String)>,
}

impl Left {
    fn of(v: Value) -> Self {
        use crate::languages::python::value as pv;
        let whole = pv::poisoned_in(&v)
            .or_else(|| pv::first_unknown_attr(&v))
            .or_else(|| {
                let large = pv::measure_shared(&v, eval::TRACE_VALUE_ITEMS).is_err();
                large.then(|| "it is too large".to_owned())
            });
        let Some(why) = whole else {
            let unknown = Vec::new();
            return Self {
                value: Some(v),
                unknown,
            };
        };
        if let Value::Object(o) = &v
            && !pv::is_external(&o.class)
            && !o.attrs.poisoned()
            && pv::measure_shared(&v, eval::TRACE_VALUE_ITEMS).is_ok()
        {
            let unknown = unknown_attrs(o);
            return Self {
                value: Some(v),
                unknown,
            };
        }
        Self {
            value: None,
            unknown: vec![(String::new(), why)],
        }
    }
}

/// The attributes of `o` whose values are not known, wholly or in part, with
/// why.
fn unknown_attrs(o: &crate::languages::python::value::Object) -> Vec<(String, String)> {
    use crate::languages::python::value::{assigned_attrs, unknown_beside};
    let mut out = o.unknown_list();
    for (k, v) in assigned_attrs(o) {
        if let Some(why) = unknown_beside(&v, o) {
            out.push((k, why));
        }
    }
    out
}

impl SideOutcome {
    /// The values the run got from outside and the constructors of outside
    /// base classes it called; `None` when not all of them are known.
    fn outside_log(&self) -> Option<Vec<Value>> {
        (!self.unplaced_calls).then(|| self.all_calls()).flatten()
    }

    /// The outside log with the constructors of outside base classes at
    /// their places in it.
    fn all_calls(&self) -> Option<Vec<Value>> {
        let log = self.external_log.as_deref()?;
        let mut all = Vec::with_capacity(log.len() + self.outside_inits.len());
        let mut taken = 0;
        for (at, call) in &self.outside_inits {
            let at = (*at).clamp(taken, log.len());
            all.extend_from_slice(&log[taken..at]);
            all.push(call.clone());
            taken = at;
        }
        all.extend_from_slice(&log[taken..]);
        Some(all)
    }

    /// The outcome of a side whose run (or the comparison of its values)
    /// could not be finished: unknown, with nothing recorded.
    fn unknown(reason: String) -> Self {
        Self {
            run: SideRun {
                status: RunStatus::Unknown,
                result: None,
                reason: Some(reason),
                bindings: Vec::new(),
                cells: Vec::new(),
                stub_calls: Vec::new(),
                diagnostics: Vec::new(),
                unknown_calls: Vec::new(),
                questions: Vec::new(),
                made_answers: Vec::new(),
                lookups: Vec::new(),
                none_place: None,
                changed_ran: Default::default(),
                raised_at: None,
                on_way: Default::default(),
                may_raise: Default::default(),
                interrupted: Default::default(),
                not_set: Default::default(),
                followed: false,
                facts: Vec::new(),
                known_conditions: Vec::new(),
                built_conditions: 0,
                assumes_nothing: false,
                own_raise: false,
                impossible: false,
                steps: 0,
            },
            raw: Vec::new(),
            entered: BTreeMap::new(),
            built_cells: 0,
            result: Some(Ok(None)),
            external_log: None,
            orders: Vec::new(),
            outside_sets: BTreeMap::new(),
            stopped: Vec::new(),
            given_unknown: BTreeMap::new(),
            outside_inits: Vec::new(),
            unplaced_calls: false,
            stubbed: Vec::new(),
            args_after: Vec::new(),
            built_before: Vec::new(),
            raised: None,
            raised_class: None,
            state_built: Default::default(),
            module_state: Default::default(),
            module_unknown: BTreeMap::new(),
            changed_given: BTreeSet::new(),
        }
    }
}

/// The stub that has a run answer the questions no other stub answers, with
/// a number to vary the answers by (see `Interp::answer_rest`). Explore uses
/// it and writes the answers into the case as stubs of their own.
const ANSWER_REST: &str = "?";

/// The stub that has a run ask about each of the first few calls at one
/// place apart (see `Interp::answer_apart`). Of Explore, too.
const ASK_APART: &str = "?#";

/// The stub that has a run interrupt every loop that ends only from outside
/// (see `eval::endless`). Of Explore, too.
const INTERRUPT_LOOPS: &str = "?while";

/// One version's run. A panic inside the evaluator costs this side only:
/// everything the run built is dropped by the unwinding, and the next run
/// starts from fresh state (`Interp::run` resets the per-thread counters).
fn run_side(
    spec: &ScenarioSpec,
    snap: &dyn SimEnv,
    unchanged: Option<Same<'_>>,
    side_inputs: &BTreeMap<String, serde_json::Value>,
    side_stubs: &BTreeMap<String, serde_json::Value>,
    detail: Detail,
) -> Result<SideOutcome> {
    /// Runs of one version that keep what more and more calls are given.
    const TURNS: usize = 4;
    let mut keep = std::rc::Rc::new(BTreeSet::new());
    let mut steps = 0;
    for turn in 1.. {
        let unchanged = unchanged.map(|same| (same, keep.clone()));
        let mut out = run_side_once(spec, snap, unchanged, side_inputs, side_stubs, detail)?;
        steps += out.run.steps;
        out.run.steps = steps;
        let more = std::mem::take(&mut out.changed_given);
        if turn == TURNS || more.is_empty() {
            return Ok(out);
        }
        std::rc::Rc::make_mut(&mut keep).extend(more);
    }
    unreachable!("the last turn returns")
}

/// See [`eval::Unchanged`].
type Same<'a> = &'a dyn Fn(&str) -> Option<std::rc::Rc<eval::ReadNames>>;

/// See [`Same`], and the calls whose arguments the run keeps as they are
/// given.
type SameKept<'a> = (Same<'a>, std::rc::Rc<BTreeSet<eval::CallNumber>>);

thread_local! {
    static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// What starting a run of one version and comparing it takes, in steps.
const WORK_OF_RUN: u64 = 100;

/// The work of the runs made so far on this thread, in evaluation steps.
/// Unlike their time, it is the same on every machine: a step takes about
/// 2 to 8 microseconds.
pub fn work() -> u64 {
    WORK.with(|w| w.get())
}

fn run_side_once(
    spec: &ScenarioSpec,
    snap: &dyn SimEnv,
    unchanged: Option<SameKept<'_>>,
    side_inputs: &BTreeMap<String, serde_json::Value>,
    side_stubs: &BTreeMap<String, serde_json::Value>,
    detail: Detail,
) -> Result<SideOutcome> {
    // Turning the run's values into the report walks them again; they
    // were measured when recorded, and the count is a second line of
    // defense (a recorded generator or function still shares its items
    // with the run).
    let guarded = guard::guarded(|| {
        let outcome = run_side_unguarded(spec, snap, unchanged, side_inputs, side_stubs, detail);
        let (walked, stop) = crate::languages::python::value::end_run();
        let steps = outcome.as_ref().map_or(0, |o| o.run.steps);
        WORK.with(|w| w.set(w.get() + WORK_OF_RUN + steps + walked));
        (outcome, stop)
    });
    match guarded {
        Ok((outcome, None)) => outcome,
        Ok((Err(e), _)) => Err(e),
        Ok((Ok(_), Some(stop))) => Ok(SideOutcome::unknown(stop.reason())),
        Err(message) => Ok(SideOutcome::unknown(guard::internal_error(&message))),
    }
}

fn run_side_unguarded(
    spec: &ScenarioSpec,
    snap: &dyn SimEnv,
    unchanged: Option<SameKept<'_>>,
    side_inputs: &BTreeMap<String, serde_json::Value>,
    side_stubs: &BTreeMap<String, serde_json::Value>,
    detail: Detail,
) -> Result<SideOutcome> {
    let mut inputs = values(&spec.inputs, "input")?;
    inputs.extend(values(side_inputs, "input")?);
    let mut stubs_map = values(&spec.stubs, "stub")?;
    stubs_map.extend(values(side_stubs, "stub")?);
    let answer_rest = match stubs_map.remove(ANSWER_REST) {
        Some(Value::Int(seed)) => Some(seed as u64),
        _ => None,
    };
    let apart = stubs_map.remove(ASK_APART).is_some();
    let interrupt = stubs_map.remove(INTERRUPT_LOOPS).is_some();
    let mut diagnostics = Vec::new();
    let mut stubs: HashMap<String, Value> = HashMap::default();
    for (k, v) in stubs_map {
        match resolve(snap, &v) {
            Ok(v) => {
                stubs.insert(k, v);
            }
            Err(e) => diagnostics.push(format!("stub {k}: {e}")),
        }
    }

    let Some((def, _, _)) = snap.function(&spec.entry) else {
        return Ok(SideOutcome {
            run: SideRun {
                status: RunStatus::Absent,
                result: None,
                reason: Some(format!("{} does not exist in this version", spec.entry)),
                bindings: Vec::new(),
                cells: Vec::new(),
                stub_calls: Vec::new(),
                diagnostics,
                unknown_calls: Vec::new(),
                questions: Vec::new(),
                made_answers: Vec::new(),
                lookups: Vec::new(),
                none_place: None,
                changed_ran: Default::default(),
                raised_at: None,
                on_way: Default::default(),
                may_raise: Default::default(),
                interrupted: Default::default(),
                not_set: Default::default(),
                followed: false,
                facts: Vec::new(),
                known_conditions: Vec::new(),
                built_conditions: 0,
                assumes_nothing: false,
                own_raise: false,
                impossible: false,
                steps: 0,
            },
            raw: Vec::new(),
            entered: BTreeMap::new(),
            built_cells: 0,
            result: None,
            external_log: None,
            orders: Vec::new(),
            outside_sets: BTreeMap::new(),
            stopped: Vec::new(),
            given_unknown: BTreeMap::new(),
            outside_inits: Vec::new(),
            unplaced_calls: false,
            stubbed: Vec::new(),
            args_after: Vec::new(),
            built_before: Vec::new(),
            raised: None,
            raised_class: None,
            state_built: Default::default(),
            module_state: Default::default(),
            module_unknown: BTreeMap::new(),
            changed_given: BTreeSet::new(),
        });
    };
    let p = &def.parameters;
    let mut params = Vec::new();
    let mut bindings = Vec::new();
    // A classmethod's `cls` is bound to its class by the evaluator.
    let cls_param = spec
        .entry
        .rsplit_once('.')
        .filter(|(owner, name)| {
            snap.enums()
                .body_of(owner)
                .is_some_and(|r| r.takes_class(name))
        })
        .and_then(|_| p.posonlyargs.iter().chain(p.args.iter()).next())
        .map(|pd| pd.parameter.name.id.to_string());
    for pd in p
        .posonlyargs
        .iter()
        .chain(p.args.iter())
        .chain(p.kwonlyargs.iter())
    {
        let name = pd.parameter.name.id.to_string();
        if cls_param.as_deref() == Some(name.as_str()) && !inputs.contains_key(&name) {
            continue;
        }
        let (v, prov, reason) = match inputs.get(&name) {
            Some(v) => match resolve(snap, v) {
                Ok(v) => (Some(v), eval::Provenance::Input, None),
                Err(e) => {
                    diagnostics.push(format!("input {name:?}: {e}"));
                    (None, eval::Provenance::Input, Some(e))
                }
            },
            None => match pd.default.as_deref().map(eval::literal_default) {
                Some(Some(v)) => (Some(v), eval::Provenance::Default, None),
                Some(None) => {
                    diagnostics.push(format!("parameter '{name}' has a default that is not a literal: the value it has once its module is imported"));
                    (
                        None,
                        eval::Provenance::Default,
                        Some(format!("non-literal default for '{name}' is not evaluated")),
                    )
                }
                None => {
                    diagnostics.push(format!("{} '{name}'", eval::NO_INPUT));
                    (
                        None,
                        eval::Provenance::Input,
                        Some(format!("{} '{name}'", eval::NO_INPUT)),
                    )
                }
            },
        };
        bindings.push(ParamBinding {
            parameter: name.clone(),
            value: v.as_ref().map(typed),
            provenance: provenance(prov),
        });
        params.push((name, v, prov, reason));
    }
    // *args and **kwargs take an input of the same name (a list or tuple,
    // a dict). Without one, *args is empty and **kwargs collects the inputs
    // no other parameter takes, as a call by keyword would (a version that
    // replaced named parameters with `**interface`).
    let named: BTreeSet<String> = params
        .iter()
        .map(|p| p.0.clone())
        .chain(p.vararg.iter().map(|a| a.name.id.to_string()))
        .collect();
    for (name, tuple) in [(p.vararg.as_ref(), true), (p.kwarg.as_ref(), false)]
        .into_iter()
        .filter_map(|(n, t)| n.map(|n| (n.name.id.to_string(), t)))
    {
        let rest;
        let v = match inputs.get(&name) {
            Some(v) => v,
            None if !tuple => {
                let extra: Vec<(Value, Value)> = inputs
                    .iter()
                    .filter(|(k, _)| !named.contains(*k))
                    .map(|(k, v)| (Value::str(k), v.clone()))
                    .collect();
                if extra.is_empty() {
                    continue;
                }
                rest = Value::dict(extra);
                &rest
            }
            None => continue,
        };
        let v = match (tuple, v) {
            (true, Value::List(l)) => Value::tuple(l.borrow().clone()),
            (true, Value::Tuple(_)) | (false, Value::Dict(_)) => v.clone(),
            _ => {
                diagnostics.push(format!(
                    "input {name:?} must be a {}",
                    if tuple { "list or tuple" } else { "dict" }
                ));
                continue;
            }
        };
        let v = resolve(snap, &v).ok();
        bindings.push(ParamBinding {
            parameter: name.clone(),
            value: v.as_ref().map(typed),
            provenance: provenance(eval::Provenance::Input),
        });
        params.push((name, v, eval::Provenance::Input, None));
    }
    let names: BTreeSet<&String> = params.iter().map(|p| &p.0).collect();
    for k in inputs
        .keys()
        .filter(|k| !names.contains(k) && p.kwarg.is_none())
    {
        diagnostics.push(format!(
            "input {k:?} does not match a parameter of {} in this version",
            spec.entry
        ));
    }

    let limits = Limits {
        max_steps: spec
            .limits
            .max_steps
            .unwrap_or(DEFAULT_MAX_STEPS)
            .min(HARD_MAX_STEPS),
        max_depth: spec
            .limits
            .max_depth
            .unwrap_or(DEFAULT_MAX_DEPTH)
            .min(HARD_MAX_DEPTH),
    };
    let mut then = Vec::new();
    for (i, call) in spec.then_call.iter().enumerate() {
        let mut step = Vec::new();
        for (k, v) in values(&call.inputs, "input")? {
            match resolve(snap, &v) {
                Ok(v) => step.push((k, v)),
                Err(e) => {
                    diagnostics.push(format!("input {k:?} of call {} of the result: {e}", i + 1))
                }
            }
        }
        then.push(step);
    }
    let mut interp = Interp::new(snap, &stubs, limits).then_call(then);
    if let Some(seed) = answer_rest {
        interp.answer_rest(seed);
    }
    if apart {
        interp.answer_apart();
    }
    if interrupt {
        interp.interrupt_loops();
    }
    if let Some((same, keep)) = unchanged {
        interp = interp.unchanged(std::rc::Rc::new(same), keep);
    }
    let interp = match detail {
        Detail::Full => interp,
        Detail::Summary => interp.statuses_only(),
    };
    // Dicts, lists, sets and objects given as inputs (`self` of a method
    // or of `__init__`): what the function leaves in them is compared too,
    // as its result is (see `paired`). Not objects from outside the
    // analyzed code, and not `*args` or `**kwargs`: the call makes those
    // afresh, so the caller never sees what the function does to them.
    let packed: BTreeSet<String> = p
        .vararg
        .iter()
        .chain(p.kwarg.iter())
        .map(|a| a.name.id.to_string())
        .collect();
    let given: Vec<(String, Value)> = params
        .iter()
        // An object the run builds itself is there as it was built.
        .filter(|(n, v, ..)| {
            !packed.contains(n) && !v.as_ref().is_some_and(|v| eval::inputs::holds_new(v, 0))
        })
        .filter_map(|(n, v, _, _)| match v {
            Some(v @ (Value::Dict(_) | Value::List(_) | Value::Set(..))) => {
                Some((n.clone(), v.clone()))
            }
            Some(v @ Value::Object(_)) => Some((n.clone(), v.clone())),
            _ => None,
        })
        .collect();
    // A copy of each given value as the run starts: an input each version
    // makes differently (deptry's dataclass field renamed) differs before
    // the function runs, which is no change of the function's own.
    let given_before: Vec<(String, Option<Value>)> = given
        .iter()
        .filter_map(|(n, v)| {
            v.snapshot(eval::TRACE_VALUE_ITEMS)
                .map(|s| (n.clone(), Some(s)))
        })
        .collect();
    let mut out = interp.run(&spec.entry, params);
    crate::languages::python::value::begin_run();
    // The objects the run built for `{"new": ...}` inputs (`self`).
    let state_built = std::mem::take(&mut out.state_built).into_iter().collect();
    let (built, mut built_before): (Vec<_>, Vec<_>) = std::mem::take(&mut out.built)
        .into_iter()
        .filter(|(n, v, _)| {
            !packed.contains(n)
                && !matches!(v, Value::Object(o) if crate::languages::python::value::is_external(&o.class))
        })
        .map(|(n, v, start)| ((n.clone(), v), (n, start)))
        .unzip();
    built_before.extend(given_before);
    let known = |v: &Value| {
        crate::languages::python::value::poisoned_in(v).is_none()
            && crate::languages::python::value::measure_shared(v, eval::TRACE_VALUE_ITEMS).is_ok()
            && !crate::languages::python::value::holds_unknown_attr(v)
    };
    let mut args_after: Vec<(String, Left)> = given
        .into_iter()
        .chain(built)
        .map(|(n, v)| (n, Left::of(v)))
        .collect();
    // A returned generator changes the object as it is read, which ran it
    // to its end here: what is compared is the object after that.
    if matches!(&out.result, Ok(Some(Value::Gen(_)))) {
        for (_, left) in &mut args_after {
            if let Some(Value::Object(o)) = &left.value {
                let known = o.unknown.borrow();
                left.unknown.retain(|(k, _)| {
                    known.iter().any(|(n, _)| n == k)
                        || o.get(k).is_some_and(|v| {
                            crate::languages::python::value::unknown_beside(&v, o).is_some()
                        })
                });
            }
        }
    }
    let cells = std::mem::take(&mut out.cells_left);
    let around = std::mem::take(&mut out.around);
    let mut module_unknown: BTreeMap<String, String> = BTreeMap::new();
    for (n, v) in &out.module_state {
        if n.starts_with(eval::READ_KEY) {
            continue;
        }
        let why = match v {
            None => out.module_reasons.get(n).cloned(),
            Some(v) if known(v) => continue,
            Some(v) => Left::of(v.clone()).unknown.into_iter().next().map(|u| u.1),
        };
        let why = why.unwrap_or_else(|| "an unknown value was assigned to it".into());
        module_unknown.insert(n.clone(), why);
    }
    let module_state: funcs::State = std::mem::take(&mut out.module_state)
        .into_iter()
        .chain(
            cells
                .into_iter()
                .enumerate()
                .filter_map(|(i, v)| Some((format!("{}{i}", eval::CELL_KEY), v?))),
        )
        .chain(
            around
                .into_iter()
                .map(|(n, v)| (format!("{}{n}", eval::CELL_KEY), v)),
        )
        .map(|(n, v)| (n, v.filter(|v| known(v))))
        .collect();
    crate::languages::python::value::begin_run();
    diagnostics.extend(out.notes.iter().cloned());
    // A returned generator that stops at an unknown value: the result is
    // unknown for that reason (its items so far are not the whole result).
    let gen_unknown = match &out.result {
        Ok(Some(Value::Gen(g))) => match &g.borrow().end {
            crate::languages::python::value::GenEnd::Unknown(r) => {
                Some(format!("the generator it returns stops: {r}"))
            }
            crate::languages::python::value::GenEnd::Done if g.borrow().returned.is_none() => {
                Some("what the generator returns at its end is not known".into())
            }
            _ => None,
        },
        _ => None,
    };
    let (status, result, reason, raw_result) = match &out.result {
        Ok(Some(_)) if gen_unknown.is_some() => {
            (RunStatus::Unknown, None, gen_unknown.clone(), Ok(None))
        }
        Ok(Some(v)) => {
            let mut t = typed(v);
            if let Some(r) = &out.result_repr {
                t.repr = r.clone();
            }
            (RunStatus::Value, Some(t), None, Ok(Some(v.clone())))
        }
        Ok(None) => (
            RunStatus::Unknown,
            None,
            out.result_reason.clone(),
            Ok(None),
        ),
        Err(Abort::Raise { exc, msg }) => (
            RunStatus::Error,
            None,
            Some(format!("{exc}: {msg}")),
            Err(format!("{exc}: {msg}")),
        ),
        Err(Abort::Budget(r)) => (RunStatus::Unknown, None, Some(r.clone()), Ok(None)),
    };
    let shown: &[eval::Cell] = match detail {
        Detail::Full => &out.cells,
        Detail::Summary => &[],
    };
    let mut cells: Vec<Cell> = shown
        .iter()
        .map(|c| Cell {
            id: c.id.clone(),
            function: c.function.clone(),
            kind: c.kind,
            label: c.label.clone(),
            status: match c.status {
                eval::CellStatus::Value => CellStatus::Value,
                eval::CellStatus::Unknown => CellStatus::Unknown,
                eval::CellStatus::Error => CellStatus::Error,
            },
            value: c.value.as_ref().map(typed),
            reason: c.reason.clone(),
            provenance: Some(provenance(c.provenance)),
            occurrence: c.occurrence,
        })
        .collect();
    // A scenario shows how its inputs were built, too.
    let built_cells = if detail == Detail::Full {
        for (function, blocked) in std::mem::take(&mut out.built_entered) {
            *out.entered.entry(function).or_insert(false) |= blocked;
        }
        0
    } else {
        out.built_cells
    };
    // Nodes of entered functions that produced no value.
    let (seen, entered): (BTreeSet<&str>, Vec<&String>) = if detail == Detail::Summary {
        Default::default()
    } else {
        (
            out.cells.iter().map(|c| c.id.as_str()).collect(),
            out.entered.keys().collect(),
        )
    };
    for (id, n) in entered.into_iter().flat_map(|f| snap.flow().nodes_of(f)) {
        let Some(blocked) = out.entered.get(n.function.as_str()) else {
            continue;
        };
        if seen.contains(id.as_str()) {
            continue;
        }
        let (status, reason) = if *blocked {
            (CellStatus::Unknown, Some("not reached: the function stopped at an unknown value or unsupported construct".to_owned()))
        } else {
            (CellStatus::NotExecuted, None)
        };
        cells.push(Cell {
            id: id.to_string(),
            function: n.function.to_string(),
            kind: n.kind,
            label: n.label.to_string(),
            status,
            value: None,
            reason,
            provenance: None,
            occurrence: 0,
        });
    }
    cells.sort_by(|a, b| {
        (&a.function, &a.id, a.occurrence).cmp(&(&b.function, &b.id, b.occurrence))
    });
    let mut built_conditions = 0;
    let known_conditions: Vec<(String, bool)> = out.cells[..out
        .assumed_at
        .unwrap_or(out.cells.len())
        .min(out.cells.len())]
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.kind == crate::model::NodeKind::Condition
                && matches!(c.status, eval::CellStatus::Value)
        })
        .filter_map(|(i, c)| match &c.value {
            Some(crate::languages::python::value::Value::Bool(b)) => Some((
                i,
                c.id.split_once(':')
                    .map_or(c.id.as_str(), |(_, rest)| rest)
                    .to_owned(),
                *b,
            )),
            _ => None,
        })
        .map(|(i, node, b)| {
            built_conditions += usize::from(i < out.built_cells);
            (node, b)
        })
        .collect();
    let stub_calls = out
        .stub_calls
        .iter()
        .map(|s| StubCallRecord {
            callsite: s.callsite.clone(),
            callee: s.callee.clone(),
            // The arguments are the run's own objects as it left them:
            // one too large to show is shown as unknown.
            // Explore does not read them.
            args: s
                .args
                .iter()
                .filter(|_| detail == Detail::Full)
                .map(|a| {
                    a.as_ref()
                        .filter(|v| {
                            crate::languages::python::value::measure(v, eval::TRACE_VALUE_ITEMS)
                                .is_ok()
                                // State a callee that stopped may have
                                // changed is not shown.
                                && crate::languages::python::value::poisoned_in(v).is_none()
                        })
                        .map(typed)
                })
                .collect(),
        })
        .collect();
    Ok(SideOutcome {
        run: SideRun {
            status,
            result,
            reason,
            bindings,
            cells,
            stub_calls,
            diagnostics,
            unknown_calls: out.unknown_calls.clone(),
            questions: out.questions.clone(),
            made_answers: out.made_answers.clone(),
            lookups: out.lookups.clone(),
            none_place: out.none_place.clone(),
            changed_ran: std::mem::take(&mut out.changed_ran),
            raised_at: out.raised_at.take(),
            on_way: std::mem::take(&mut out.on_way),
            may_raise: std::mem::take(&mut out.may_raise),
            interrupted: std::mem::take(&mut out.interrupted),
            not_set: std::mem::take(&mut out.not_set),
            followed: out.followed,
            facts: out.facts.clone(),
            known_conditions,
            built_conditions,
            assumes_nothing: out.assumed_at.is_none(),
            own_raise: out.own_raise,
            impossible: out.impossible,
            steps: out.steps,
        },
        raw: out.cells,
        entered: out.entered,
        built_cells,
        result: Some(raw_result),
        external_log: out.external_log,
        orders: out.orders,
        outside_sets: out.outside_sets,
        stopped: out.stopped,
        given_unknown: out.given_unknown,
        outside_inits: out.outside_inits,
        unplaced_calls: out.unplaced_calls,
        changed_given: out.changed_given,
        stubbed: out
            .stub_calls
            .into_iter()
            .map(|c| funcs::Stubbed {
                callee: c.callee,
                shown: c.shown,
                args: c.args,
            })
            .collect(),
        args_after,
        built_before,
        raised: out.raised,
        raised_class: out.raised_class,
        state_built,
        module_state,
        module_unknown,
    })
}

fn state_of(
    cells: &[&eval::Cell],
    k: usize,
    has_node: bool,
    entered: Option<&bool>,
) -> Option<(CellStatus, Val)> {
    if let Some(c) = cells.get(k) {
        let status = match c.status {
            eval::CellStatus::Value => CellStatus::Value,
            eval::CellStatus::Unknown => CellStatus::Unknown,
            eval::CellStatus::Error => CellStatus::Error,
        };
        return Some((status, c.value.clone()));
    }
    if !has_node {
        return None;
    }
    match entered {
        Some(true) => Some((CellStatus::Unknown, None)),
        Some(false) => Some((CellStatus::NotExecuted, None)),
        None => None,
    }
}

/// Whether a value holds a function (bound methods included) or a
/// generator that is not fully known. Functions compare by identity in
/// Python, so the two versions' are never equal: such values are not
/// compared.
pub(crate) fn holds_function(v: &Value) -> bool {
    holds_code(v, true)
}

/// `holds_function`, where an external value computed from code or objects
/// of the analyzed code (or from what it wrote into them) counts only when
/// `opaque` is set.
fn holds_code(v: &Value, opaque: bool) -> bool {
    fn walk(
        v: &Value,
        opaque: bool,
        depth: usize,
        seen: &mut crate::languages::python::value::Seen,
    ) -> bool {
        if depth > crate::languages::python::value::MAX_DEPTH
            || !crate::languages::python::value::visit(1)
        {
            return true;
        }
        let mut key = |p: usize| seen.first(p);
        match v {
            Value::Func(_) | Value::Coro(_) | Value::Module(_) => true,
            Value::Gen(g) => {
                let g = g.borrow();
                // A group of `itertools.groupby` shares its iterator.
                g.lazy.is_some()
                    || g.owner.is_some()
                    || matches!(g.end, crate::languages::python::value::GenEnd::Unknown(_))
                    || g.items[g.pos.min(g.items.len())..]
                        .iter()
                        .chain(&g.returned)
                        .any(|x| walk(x, opaque, depth + 1, seen))
            }
            Value::List(l) => {
                key(Rc::as_ptr(l) as *const u8 as usize)
                    && l.borrow().iter().any(|x| walk(x, opaque, depth + 1, seen))
            }
            Value::Tuple(items) => items.iter().any(|x| walk(x, opaque, depth + 1, seen)),
            Value::View(_, d) => walk(&Value::Dict(d.clone()), opaque, depth + 1, seen),
            Value::Set(items, _) => items
                .borrow()
                .iter()
                .any(|x| walk(x, opaque, depth + 1, seen)),
            Value::Dict(d) => {
                key(Rc::as_ptr(d) as *const u8 as usize)
                    && d.borrow().iter().any(|(k, x)| {
                        walk(k, opaque, depth + 1, seen) || walk(x, opaque, depth + 1, seen)
                    })
            }
            // An external value that came from a call with code or objects
            // of the analyzed code is compared like a function.
            Value::Object(o) if crate::languages::python::value::has_opaque_args(o) => opaque,
            Value::Object(o) => {
                key(Rc::as_ptr(o) as *const u8 as usize)
                    && o.attrs
                        .borrow()
                        .iter()
                        .any(|(_, x)| walk(x, opaque, depth + 1, seen))
            }
            _ => false,
        }
    }
    walk(v, opaque, 0, &mut Default::default())
}

/// The attributes two objects of one class from the analyzed code differ
/// in, with each version's value: set only in `b`, or set in both to values
/// that differ. An attribute only `a` sets is not a change, as in
/// `same_but_added_attrs`: the old code cannot read it. `None`: not two
/// such objects.
type AttrDiff = (String, Option<Value>, Option<Value>);
fn differing_attrs(b: &Value, a: &Value) -> Option<Vec<AttrDiff>> {
    differing_attrs_within(b, a, &[])
}

/// [`differing_attrs`] of objects held, through attributes, by the
/// objects at the addresses of `outer`.
fn differing_attrs_within(b: &Value, a: &Value, outer: &[(usize, usize)]) -> Option<Vec<AttrDiff>> {
    let (Value::Object(x), Value::Object(y)) = (b, a) else {
        return None;
    };
    use crate::languages::python::value::{
        address, assigned_attrs, is_external, is_grown, same_but_added_attrs_within,
    };
    if x.class != y.class {
        return None;
    }
    // One from outside the analyzed code: other code reads what is set in it.
    let outside = is_external(&x.class);
    // What was assigned: an attribute only read from a made-up object
    // (`dep.page` of an input built by Explore) is no change of it.
    let (xs, ys) = (assigned_attrs(x), assigned_attrs(y));
    // An attribute that holds the object itself (`AddHashes(self)` keeps
    // its controller) differs only if something else in it does.
    let mut outer = outer.to_vec();
    outer.push((address(x), address(y)));
    let mut out = Vec::new();
    for (k, vx) in xs.iter() {
        let vy = ys.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let differs = vy.is_none_or(|vy| {
            // What it gave for a read was written into
            // (`resp.headers["X"] = 1`).
            if is_grown(x, k, vx) && is_grown(y, k, vy) {
                return outer.len() < 8
                    && differing_attrs_within(vx, vy, &outer).is_some_and(|d| !d.is_empty());
            }
            compare(
                Some((CellStatus::Value, Some(vx.clone()))),
                Some((CellStatus::Value, Some(vy.clone()))),
            )
            .0 == Comparison3::Different
                && same_but_added_attrs_within(vx, vy, &outer) == Some(false)
                // An object it holds differs as this one does: a private
                // attribute renamed in it is no change (artifacts' registry
                // held by its validator).
                && !(outer.len() < 4
                    && differing_attrs_within(vx, vy, &outer).is_some_and(|d| d.is_empty()))
        });
        if differs {
            out.push((k.clone(), Some(vx.clone()), vy.cloned()));
        }
    }
    if outside {
        let new = |k: &String| !xs.iter().any(|(n, _)| n == k);
        let set = ys.iter().filter(|(k, _)| new(k));
        out.extend(set.map(|(k, v)| (k.clone(), None, Some(v.clone()))));
        return Some(out);
    }
    // A private attribute renamed inside the class (`self._data` to
    // `self._first_try_data`, with the same value): code outside the class
    // reads neither, and the methods that do are compared on their own.
    let private = |k: &str| k.starts_with('_') && !k.starts_with("__");
    let mut renamed: Vec<String> = Vec::new();
    out.retain(|(k, vx, vy)| {
        let (Some(vx), None) = (vx, vy) else {
            return true;
        };
        if !private(k) {
            return true;
        }
        let new = ys.iter().find(|(n, w)| {
            private(n)
                && !renamed.contains(n)
                && !xs.iter().any(|(m, _)| m == n)
                && compare(
                    Some((CellStatus::Value, Some(vx.clone()))),
                    Some((CellStatus::Value, Some(w.clone()))),
                )
                .0 == Comparison3::Same
        });
        match new {
            Some((n, _)) => {
                renamed.push(n.clone());
                false
            }
            None => true,
        }
    });
    Some(out)
}

/// The values the versions left in `b` and `a`, the same place `name`, that
/// may or may not be equal, with their places.
fn open_parts(name: &str, b: &Value, a: &Value) -> Vec<(String, Value, Value)> {
    use crate::languages::python::value::{assigned_attrs, is_grown};
    fn add(name: &str, b: &Value, a: &Value, depth: usize, out: &mut Vec<(String, Value, Value)>) {
        if let (Value::Object(x), Value::Object(y)) = (b, a)
            && x.class == y.class
            && depth < 8
        {
            let ys = assigned_attrs(y);
            for (k, vx) in assigned_attrs(x) {
                let Some((_, vy)) = ys.iter().find(|(n, _)| *n == k) else {
                    continue;
                };
                let dot = if k.starts_with('[') { "" } else { "." };
                let place = format!("{name}{dot}{k}");
                if is_grown(x, &k, &vx) && is_grown(y, &k, vy) {
                    add(&place, &vx, vy, depth + 1, out);
                } else if may_differ(&vx, vy) {
                    out.push((place, vx, vy.clone()));
                }
            }
        } else if may_differ(b, a) {
            out.push((name.to_owned(), b.clone(), a.clone()));
        }
    }
    fn may_differ(b: &Value, a: &Value) -> bool {
        let known = |v: &Value| Some((CellStatus::Value, Some(v.clone())));
        compare(known(b), known(a)).0 == Comparison3::NotComparable
    }
    let mut out = Vec::new();
    add(name, b, a, 0, &mut out);
    out
}

/// What differs between what each version left in an argument, for the
/// finding's text: the differing attributes of an object, at most three.
fn left_difference(name: &str, b: &Value, a: &Value, diffs: Option<&[AttrDiff]>) -> String {
    attr_difference(name, b, a, diffs, 0)
}

fn attr_difference(
    name: &str,
    b: &Value,
    a: &Value,
    diffs: Option<&[AttrDiff]>,
    depth: usize,
) -> String {
    if let Some(diffs) = diffs.filter(|d| !d.is_empty()) {
        let show = |v: &Option<Value>| {
            v.as_ref().map_or("(not set)".to_owned(), |v| {
                let r = typed(v).repr;
                match r.char_indices().nth(100) {
                    Some((i, _)) => format!("{}...", &r[..i]),
                    None => r,
                }
            })
        };
        // What both versions set says more than a new attribute.
        let mut shown: Vec<&AttrDiff> = diffs.iter().collect();
        shown.sort_by_key(|(_, x, y)| x.is_none() || y.is_none());
        let mut parts: Vec<String> = shown
            .into_iter()
            .take(3)
            .map(|(k, vx, vy)| {
                // Two objects that print alike (`<pkg.Client object>`): the
                // attributes inside them that differ.
                if depth < 3
                    && let (Some(x), Some(y)) = (vx, vy)
                    && show(vx) == show(vy)
                    && let Some(inner) = differing_attrs(x, y).filter(|d| !d.is_empty())
                {
                    return attr_difference(&format!("{name}.{k}"), x, y, Some(&inner), depth + 1);
                }
                // The hidden attribute with what a base class from outside
                // was given.
                if k == "(init)" {
                    return format!(
                        "the arguments {name} gives the constructor of its base class from outside {} vs {}",
                        show(vx),
                        show(vy)
                    );
                }
                format!("{name}.{k} {} vs {}", show(vx), show(vy))
            })
            .collect();
        if diffs.len() > 3 {
            parts.push(format!("{} more", diffs.len() - 3));
        }
        return parts.join(", ");
    }
    format!("before {} vs after {}", typed(b).repr, typed(a).repr)
}

/// Whether `v` holds a function or an unknown attribute: such a part does
/// not compare.
fn in_part_opaque(v: &Value) -> bool {
    holds_function(v) || crate::languages::python::value::holds_unknown_attr(v)
}

/// Whether two values of which some parts do not compare differ in a part
/// both versions know: `(model, 1)` against `(model, 2)`, a list of other
/// length, `None` against an object.
fn surely_differ(b: &Value, a: &Value, depth: usize) -> bool {
    use crate::languages::python::value::{
        assigned_attrs, is_placeholder, same_but_added_attrs, same_known_parts,
    };
    if !in_part_opaque(b) && !in_part_opaque(a) {
        return same_known_parts(b, a) == Some(false) && same_but_added_attrs(b, a) == Some(false);
    }
    // Too many items for the run: it stops, and this result is not used.
    if depth > 8 || !crate::languages::python::value::visit(1) {
        return false;
    }
    let plain = |v: &Value| {
        matches!(
            v,
            Value::None
                | Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::Str(_)
                | Value::Bytes(_)
                | Value::List(_)
                | Value::Tuple(_)
                | Value::Dict(_)
        )
    };
    let seq = |x: &[Value], y: &[Value]| {
        x.len() != y.len() || x.iter().zip(y).any(|(p, q)| surely_differ(p, q, depth + 1))
    };
    match (b, a) {
        (Value::List(x), Value::List(y)) if x.kind == y.kind => seq(&x.borrow(), &y.borrow()),
        (Value::Tuple(x), Value::Tuple(y)) => seq(x, y),
        (Value::Dict(x), Value::Dict(y)) => {
            let (x, y) = (x.borrow(), y.borrow());
            let named = |d: &[(Value, Value)]| {
                d.iter()
                    .all(|(k, _)| matches!(k, Value::Str(_) | Value::Int(_)))
            };
            named(&x)
                && named(&y)
                && (x.len() != y.len()
                    || x.iter().any(|(k, p)| match y.iter().find(|(n, _)| n == k) {
                        Some((_, q)) => surely_differ(p, q, depth + 1),
                        None => true,
                    }))
        }
        (Value::Object(x), Value::Object(y)) if x.class == y.class && !is_placeholder(&x.class) => {
            let (x, y) = (assigned_attrs(x), assigned_attrs(y));
            x.iter().any(|(k, p)| {
                y.iter()
                    .find(|(n, _)| n == k)
                    .is_some_and(|(_, q)| surely_differ(p, q, depth + 1))
            })
        }
        (Value::Func(_), other) | (other, Value::Func(_)) => plain(other),
        _ if crate::languages::python::value::data_and_object(b, a) => true,
        // An object of the analyzed code against plain data.
        (Value::Object(o), other) | (other, Value::Object(o)) => {
            plain(other) && !is_placeholder(&o.class) && b.type_name() != a.type_name()
        }
        _ => plain(b) && plain(a) && b.type_name() != a.type_name(),
    }
}

fn compare(b: Option<(CellStatus, Val)>, a: Option<(CellStatus, Val)>) -> (Comparison3, bool) {
    match (b, a) {
        // Function objects compare by identity in Python: two versions'
        // functions are never "equal", and a rename is not a behavior change.
        (Some((CellStatus::Value, Some(x))), Some((CellStatus::Value, Some(y))))
            if matches!(x, Value::Func(_)) && matches!(y, Value::Func(_)) =>
        {
            (Comparison3::NotComparable, false)
        }
        (Some((CellStatus::Value, Some(x))), Some((CellStatus::Value, Some(y)))) => (
            if in_part_opaque(&x) || in_part_opaque(&y) {
                if surely_differ(&x, &y, 0) {
                    Comparison3::Different
                } else {
                    Comparison3::NotComparable
                }
            } else {
                // Values from outside the analyzed code are the same when
                // they came from the same place; two different ones may or
                // may not be equal.
                match crate::languages::python::value::same_known_parts(&x, &y) {
                    Some(true) => Comparison3::Same,
                    // Attributes only the new version sets: the old code
                    // cannot read them. Equal but for those and for values
                    // from outside that may differ: not comparable.
                    Some(false) => {
                        match crate::languages::python::value::same_but_added_attrs(&x, &y) {
                            Some(true) => Comparison3::Same,
                            None => Comparison3::NotComparable,
                            Some(false) => Comparison3::Different,
                        }
                    }
                    None => Comparison3::NotComparable,
                }
            },
            false,
        ),
        (Some((CellStatus::Unknown, _)), _)
        | (_, Some((CellStatus::Unknown, _)))
        | (None, _)
        | (_, None) => (Comparison3::NotComparable, false),
        (Some((sb, _)), Some((sa, _))) if sb == sa => (Comparison3::Same, false),
        (Some(_), Some(_)) => (Comparison3::Different, true),
    }
}

pub fn run(spec: &ScenarioSpec, before: &dyn SimEnv, after: &dyn SimEnv) -> Result<ScenarioRun> {
    run_with(spec, before, after, Detail::Full)
}

/// [`run`] without the trace (`cells` is empty and the compared cells
/// carry no values): what Explore needs of each case.
pub(crate) fn run_summary(
    spec: &ScenarioSpec,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
) -> Result<ScenarioRun> {
    run_with(spec, before, after, Detail::Summary)
}

/// New code runs alone: both sides are the same version with the same
/// inputs, so its one run is both.
fn runs_alone(spec: &ScenarioSpec, before: &dyn SimEnv, after: &dyn SimEnv) -> bool {
    std::ptr::addr_eq(before as *const dyn SimEnv, after as *const dyn SimEnv)
        && spec.inputs_before == spec.inputs_after
        && spec.stubs_before == spec.stubs_after
}

/// Runs the case; one that iterates over a set whose order Python draws for
/// each process runs in several orders, the same one for both versions. What
/// it reports holds for all of them, or is the difference one of them shows.
fn run_with(
    spec: &ScenarioSpec,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    detail: Detail,
) -> Result<ScenarioRun> {
    use crate::languages::python::value::{SET_ORDERS, begin_set_order, set_order_used};
    begin_set_order(Some(0));
    let mut run = run_in_order(spec, before, after, detail)?;
    if !set_order_used() {
        return Ok(run);
    }
    if !runs_alone(spec, before, after) {
        for order in 1..SET_ORDERS {
            begin_set_order(Some(order));
            let mut other = run_in_order(spec, before, after, detail)?;
            let steps = (
                run.before.steps + other.before.steps,
                run.after.steps + other.after.steps,
            );
            if difference_shown(&other) > difference_shown(&run) {
                other.by_set_order = difference_shown(&run) == 0;
                run = other;
            }
            (run.before.steps, run.after.steps) = steps;
        }
    }
    let note = if run.by_set_order {
        "the order of a set changes from one run of Python to the next: this result is for one order, and the versions agree in another"
    } else {
        "the order of a set changes from one run of Python to the next: the case ran in several orders"
    };
    for side in [&mut run.before, &mut run.after] {
        side.diagnostics.push(note.to_owned());
    }
    Ok(run)
}

/// How much a run says against "the versions behave the same": 0 when they
/// do, then another branch, an outcome that is not known, another outcome.
fn difference_shown(run: &ScenarioRun) -> u8 {
    let exc = |r: &SideRun| {
        r.reason
            .as_deref()
            .map(|s| s.split(':').next().unwrap_or(s).to_owned())
    };
    let (b, a) = (&run.before, &run.after);
    match (b.status, a.status) {
        (RunStatus::Value, RunStatus::Value) => match run.result.comparison {
            Comparison3::Different => return 3,
            Comparison3::NotComparable => return 2,
            Comparison3::Same => {}
        },
        (RunStatus::Error, RunStatus::Error) if exc(b) == exc(a) => {}
        (RunStatus::Value | RunStatus::Error, RunStatus::Value | RunStatus::Error) => return 3,
        _ => return 2,
    }
    let split = run.comparisons.iter().any(|c| {
        (c.kind == NodeKind::Condition && c.comparison == Comparison3::Different)
            || c.status_changed
    });
    u8::from(split)
}

fn run_in_order(
    spec: &ScenarioSpec,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    detail: Detail,
) -> Result<ScenarioRun> {
    crate::languages::python::value::begin_case();
    let alone = runs_alone(spec, before, after);
    let (own_before, own_after) = if alone {
        Default::default()
    } else {
        (
            own_arguments(spec, &spec.inputs_before, before, after),
            own_arguments(spec, &spec.inputs_after, after, before),
        )
    };
    let unchanged = |symbol: &str| funcs::unchanged(before, after, symbol);
    let unchanged: Option<Same<'_>> = (!alone).then_some(&unchanged);
    let side =
        |env: &dyn SimEnv, own: Option<OwnArguments>, inputs, stubs| -> Result<SideOutcome> {
            let Some((inputs, left_out)) = own else {
                return run_side(spec, env, unchanged, inputs, stubs, detail);
            };
            let mut side = run_side(spec, env, unchanged, &inputs, stubs, detail)?;
            side.run.diagnostics.extend(left_out);
            Ok(side)
        };
    let b = side(before, own_before, &spec.inputs_before, &spec.stubs_before)?;
    let a = if alone {
        b.clone()
    } else {
        side(after, own_after, &spec.inputs_after, &spec.stubs_after)?
    };
    // A constructor that fails at other statements in the two versions
    // leaves another part of the object to outside values: what the entry
    // does with such objects says nothing about the change.
    let uneven = b.built_before.iter().find_map(|(name, before)| {
        let (_, after) = a.built_before.iter().find(|(n, _)| n == name)?;
        let attr = eval::unfinished::unevenly_built(name, before.as_ref()?, after.as_ref()?)?;
        Some(format!(
            "the constructor of input '{name}' leaves .{attr} without a value in only one of the versions"
        ))
    });
    let (b, a) = match uneven {
        Some(why) => (SideOutcome::unknown(why.clone()), SideOutcome::unknown(why)),
        None => (b, a),
    };
    // Comparing the two sides walks their values too: a panic there
    // leaves both sides unknown.
    let guarded = guard::guarded(|| {
        crate::languages::python::value::begin_run();
        let run = paired(spec, before, after, b, a, detail);
        let (_, stop) = crate::languages::python::value::end_run();
        (run, stop)
    });
    let reason = match guarded {
        Ok((run, None)) => return run,
        Ok((Err(e), _)) => return Err(e),
        Ok((Ok(_), Some(stop))) => stop.reason(),
        Err(message) => guard::internal_error(&message),
    };
    paired(
        spec,
        before,
        after,
        SideOutcome::unknown(reason.clone()),
        SideOutcome::unknown(reason),
        detail,
    )
}

/// Whether the dataclass or named tuple `class` has the field `name`;
/// `None` for another class.
fn has_field(env: &dyn SimEnv, class: &str, name: &str) -> Option<bool> {
    use crate::languages::python::enums::RecordKind;
    let def = env.enums().module_record(class)?;
    (def.kind != RecordKind::Plain).then(|| def.fields.iter().any(|f| f.name == name))
}

/// The inputs of one version, and what they leave out of the scenario's.
type OwnArguments = (BTreeMap<String, serde_json::Value>, Vec<String>);

/// The inputs of the version `env` when an object among them is built with
/// an argument its constructor there does not take, and that of the `other`
/// version cannot do without: as a parameter of the entry that one version
/// alone has, it goes to that version. So does a field a dataclass or a
/// named tuple has in the `other` version only.
///
/// An object whose constructor goes on without what it lacks, as the two
/// versions need different arguments, gets none of these in either: what
/// comes from them is the same value from outside in both.
fn own_arguments(
    spec: &ScenarioSpec,
    given: &BTreeMap<String, serde_json::Value>,
    env: &dyn SimEnv,
    other: &dyn SimEnv,
) -> Option<OwnArguments> {
    /// How an input gives an object its values: the key of its class, that
    /// of the values, and what they are.
    const FORMS: [(&str, &str, bool); 2] = [("new", "args", false), ("object", "fields", true)];
    type Given = serde_json::Map<String, serde_json::Value>;
    /// Takes them out of `v` and all it holds: the class, the argument or
    /// field, and whether it is a field.
    fn take_out(
        v: &mut serde_json::Value,
        foreign: &dyn Fn(&str, &str, bool) -> bool,
        apart: &dyn Fn(&str, &Given) -> Vec<String>,
        out: &mut BTreeSet<(String, String, bool)>,
    ) {
        for (key, held, field) in FORMS {
            let class = v.get(key).and_then(|c| c.as_str()).map(str::to_owned);
            let goes_on = v.get("unfinished").and_then(|u| u.as_bool()) == Some(true);
            if let (Some(class), Some(args)) = (
                class,
                v.get_mut(held).and_then(serde_json::Value::as_object_mut),
            ) {
                let own = match goes_on && !field {
                    true => apart(&class, args),
                    false => Vec::new(),
                };
                let theirs: Vec<String> = args
                    .keys()
                    .filter(|k| own.contains(k) || foreign(&class, k, field))
                    .cloned()
                    .collect();
                for k in theirs {
                    args.remove(&k);
                    out.insert((class.clone(), k, field));
                }
            }
        }
        match v {
            serde_json::Value::Object(o) => {
                (o.values_mut()).for_each(|v| take_out(v, foreign, apart, out));
            }
            serde_json::Value::Array(a) => {
                (a.iter_mut()).for_each(|v| take_out(v, foreign, apart, out));
            }
            _ => {}
        }
    }
    let foreign = |class: &str, k: &str, field: bool| {
        if field {
            return has_field(env, class, k) == Some(false)
                && has_field(other, class, k) == Some(true);
        }
        !explore::constructor_accepts(env, class, k)
            && explore::constructor_requires(other, class, k)
    };
    // The arguments the constructor here needs alone, when the other one
    // needs some that are not given.
    let apart = |class: &str, args: &Given| {
        let alone = |env: &dyn SimEnv, other: &dyn SimEnv| {
            let mut names = explore::objects::required_parameters(env, class);
            names.retain(|k| !explore::constructor_accepts(other, class, k));
            names
        };
        let (here, there) = (alone(env, other), alone(other, env));
        match there.iter().chain(&here).all(|k| args.contains_key(k)) {
            true => Vec::new(),
            false => here,
        }
    };
    let mut inputs = None;
    let mut left_out = Vec::new();
    for (name, v) in &spec.inputs {
        let mut own = given.get(name).unwrap_or(v).clone();
        let mut out = BTreeSet::new();
        take_out(&mut own, &foreign, &apart, &mut out);
        if out.is_empty() {
            continue;
        }
        for (class, k, field) in out {
            left_out.push(match field {
                true => format!(
                    "input {name:?} is built without '{k}', which is no field of {class} in this version"
                ),
                false if explore::constructor_accepts(env, &class, &k) => format!(
                    "input {name:?} is built without '{k}', which only the constructor of {class} in this version takes"
                ),
                false => format!(
                    "input {name:?} is built without '{k}', which the constructor of {class} does not take in this version"
                ),
            });
        }
        inputs
            .get_or_insert_with(|| given.clone())
            .insert(name.clone(), own);
    }
    Some((inputs?, left_out))
}

/// The nodes of a function in the two versions, paired (one version alone
/// when the other has no such function): the same for every case, and kept
/// for the next ones.
fn paired_nodes(
    function: &str,
    before: &crate::analysis::value::FlowGraph,
    after: &crate::analysis::value::FlowGraph,
) -> std::rc::Rc<Vec<NodePair>> {
    /// Functions kept at a time.
    const MAX_KEPT: usize = 4096;
    type Kept = HashMap<(u64, u64), HashMap<String, std::rc::Rc<Vec<NodePair>>>>;
    thread_local! {
        static KEPT: std::cell::RefCell<Kept> = std::cell::RefCell::default();
    }
    let key = (before.serial(), after.serial());
    if let Some(p) = KEPT.with(|k| k.borrow().get(&key)?.get(function).cloned()) {
        return p;
    }
    let mut pairs: Vec<NodePair> = Vec::new();
    let in_b = before.functions.contains(function);
    if in_b && after.functions.contains(function) {
        for m in diff::align_flow(function, before, after) {
            let label = m
                .after_id
                .as_ref()
                .and_then(|i| after.nodes.get(i.as_str()))
                .or_else(|| {
                    m.before_id
                        .as_ref()
                        .and_then(|i| before.nodes.get(i.as_str()))
                })
                .map(|n| n.label.clone())
                .unwrap_or_default();
            let [b, a] = [m.before_id, m.after_id].map(|i| i.map(Id::from));
            pairs.push((function.to_owned(), m.kind, label, b, a));
        }
    } else {
        let g = if in_b { before } else { after };
        for (id, n) in g.nodes_of(function) {
            let (bi, ai) = if in_b {
                (Some(id.clone()), None)
            } else {
                (None, Some(id.clone()))
            };
            pairs.push((function.to_owned(), n.kind, n.label.clone(), bi, ai));
        }
    }
    let pairs = std::rc::Rc::new(pairs);
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        if k.get(&key).is_none_or(|m| m.len() >= MAX_KEPT) {
            k.clear();
        }
        k.entry(key)
            .or_default()
            .insert(function.to_owned(), pairs.clone());
    });
    pairs
}

/// How long computing one module-level value for a comparison may take.
pub(crate) const IMPORT_LIMITS: eval::Limits = eval::Limits {
    max_steps: 20_000,
    max_depth: 60,
};

/// [`eval::value_at_import`] with [`IMPORT_LIMITS`], kept for the next
/// cases: a class body may take a hundred milliseconds. What it gives is
/// only compared, never written to.
fn kept_at_import(env: &dyn SimEnv, name: &str) -> Option<Option<Value>> {
    /// Names kept at a time.
    const MAX_KEPT: usize = 4096;
    type Kept = HashMap<u64, HashMap<String, Option<Option<Value>>>>;
    thread_local! {
        static KEPT: std::cell::RefCell<Kept> = std::cell::RefCell::default();
    }
    let version = env.flow().serial();
    if let Some(v) = KEPT.with(|k| k.borrow().get(&version)?.get(name).cloned()) {
        // As after computing it.
        crate::languages::python::watch::reset();
        crate::languages::python::value::begin_run();
        return v;
    }
    let v = eval::value_at_import(env, name, IMPORT_LIMITS);
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        // The two versions compared now.
        let new = !k.contains_key(&version);
        if new && k.len() >= 2 || k.values().any(|m| m.len() >= MAX_KEPT) {
            k.clear();
        }
        k.entry(version)
            .or_default()
            .insert(name.to_owned(), v.clone());
    });
    v
}

/// The first module-level name or class attribute that both versions have
/// alike once their modules are imported and that the runs left with
/// different values, with those values.
fn left_in_modules(
    states: (&funcs::State, &funcs::State),
    built: (&funcs::State, &funcs::State),
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    open: &mut Vec<(String, Value, Value)>,
) -> Option<(String, Value, Value)> {
    let known = |v: &Value| Some((CellStatus::Value, Some(v.clone())));
    // `m.x@12`: the value of an expression in a class body.
    let names: BTreeSet<&String> = states.0.keys().chain(states.1.keys()).collect();
    names
        .into_iter()
        .filter(|n| !n.contains('@') && !n.starts_with(eval::CELL_KEY))
        .find_map(|name| {
            let start = |env| kept_at_import(env, name);
            let (vb, va) = match (states.0.get(name), states.1.get(name)) {
                (Some(Some(b)), Some(Some(a))) => (b.clone(), a.clone()),
                (Some(Some(b)), None) => (b.clone(), start(after)??),
                (None, Some(Some(a))) => (start(before)??, a.clone()),
                _ => return None,
            };
            let differs = match compare(known(&vb), known(&va)).0 {
                Comparison3::Same => return None,
                Comparison3::Different => true,
                Comparison3::NotComparable => false,
            };
            // What the import itself gives differently is no doing of the
            // function.
            let alike = match (start(before)?, start(after)?) {
                (None, None) => true,
                (Some(b), Some(a)) => compare(known(&b), known(&a)).0 == Comparison3::Same,
                _ => false,
            };
            // Nor is what building the inputs left there differently: a
            // class counter that the constructor of `self` moves twice.
            let as_built = |of: &funcs::State, env| match of.get(name) {
                Some(v) => v.clone(),
                None => start(env).flatten(),
            };
            let given_alike = (built.0.is_empty() && built.1.is_empty())
                || match (as_built(built.0, before), as_built(built.1, after)) {
                    (Some(b), Some(a)) => compare(known(&b), known(&a)).0 != Comparison3::Different,
                    _ => true,
                };
            let alike = alike && given_alike;
            // Nor is what only the import of the names it reads does: a
            // class that keeps its objects, made where a module is imported.
            let own = || {
                let own = |of: &funcs::State, env: &dyn SimEnv, v: &Value| {
                    of.contains_key(name) && !left_by_import(of, env, name, v)
                };
                own(states.0, before, &vb) || own(states.1, after, &va)
            };
            if alike && differs && !own() {
                return None;
            }
            if alike && !differs {
                open.extend(open_parts(name, &vb, &va));
            }
            (alike && differs).then(|| (name.clone(), vb, va))
        })
}

/// What a run left at `place` (`app.loader.configs['name']`), an attribute or
/// an item the other version set in a value from outside: with the answers of
/// this case its import fails, and something else stands for `app.loader`,
/// which this run has.
fn held_at(state: &funcs::State, place: &str) -> Option<Value> {
    let goes_on = |rest: &str| rest.is_empty() || rest.starts_with(['.', '[']);
    let (name, v) = (state.iter())
        .filter(|(n, _)| place.strip_prefix(n.as_str()).is_some_and(goes_on))
        .max_by_key(|(n, _)| n.len())?;
    let (mut v, mut rest) = (v.clone()?, &place[name.len()..]);
    while !rest.is_empty() {
        (v, rest) = match (&v, rest.strip_prefix('.')) {
            (Value::Object(o), Some(attr))
                if !crate::languages::python::value::is_external(&o.class) =>
            {
                let end = attr.find(['.', '[']).unwrap_or(attr.len());
                (o.get(&attr[..end])?, &attr[end..])
            }
            (Value::Dict(d), None) => (d.quiet().iter())
                .filter_map(|(k, v)| {
                    let rest = rest.strip_prefix(&format!("[{k}]"))?;
                    goes_on(rest).then(|| (v.clone(), rest))
                })
                .next()?,
            (Value::List(l), None) => {
                let (at, rest) = rest.strip_prefix('[')?.split_once(']')?;
                (l.quiet().get(at.parse::<usize>().ok()?)?.clone(), rest)
            }
            _ => return None,
        };
    }
    Some(v)
}

/// Whether `v`, which a run left in the module-level name or class attribute
/// `name`, is what it holds once the names the run read are computed.
fn left_by_import(state: &funcs::State, env: &dyn SimEnv, name: &str, v: &Value) -> bool {
    /// Names computed at most.
    const MAX_NAMES: usize = 64;
    // Attributes the run added count, too.
    let same = |x: &Value| crate::languages::python::value::same_known_parts(x, v) == Some(true);
    if matches!(kept_at_import(env, name), Some(Some(x)) if same(&x)) {
        return true;
    }
    let names: BTreeSet<&str> = (state.keys())
        .map(|n| n.strip_prefix(eval::READ_KEY).unwrap_or(n))
        .filter(|n| !n.contains('@') && !n.starts_with(eval::CELL_KEY) && *n != name)
        .collect();
    let names: Vec<&str> = names.into_iter().take(MAX_NAMES).collect();
    let v = eval::value_after_imports(env, &names, name, IMPORT_LIMITS);
    matches!(v, Some(Some(x)) if same(&x))
}

/// The scenario run from its two sides: cells paired by node and compared.
fn paired(
    spec: &ScenarioSpec,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    b: SideOutcome,
    a: SideOutcome,
    detail: Detail,
) -> Result<ScenarioRun> {
    let shown = |v: &Value| (detail == Detail::Full).then(|| typed(v));
    // Pair nodes of every function entered on either side.
    let functions: BTreeSet<&String> = b.entered.keys().chain(a.entered.keys()).collect();
    let mut pairs: Vec<std::rc::Rc<Vec<NodePair>>> = Vec::new();
    for f in functions {
        pairs.push(paired_nodes(f, before.flow(), after.flow()));
    }
    let by_id = |side: &SideOutcome| -> HashMap<String, Vec<usize>> {
        let mut m: HashMap<String, Vec<usize>> = HashMap::default();
        for (i, c) in side.raw.iter().enumerate().skip(side.built_cells) {
            match m.get_mut(c.id.as_str()) {
                Some(v) => v.push(i),
                None => {
                    m.insert(c.id.clone(), vec![i]);
                }
            }
        }
        m
    };
    let (bm, am) = (by_id(&b), by_id(&a));
    let mut comparisons = Vec::new();
    for (function, kind, label, bid, aid) in pairs.iter().flat_map(|p| p.iter()) {
        let kind = *kind;
        let bc: Vec<&eval::Cell> = bid
            .as_ref()
            .and_then(|i| bm.get(i.as_str()))
            .map(|v| v.iter().map(|&i| &b.raw[i]).collect())
            .unwrap_or_default();
        let ac: Vec<&eval::Cell> = aid
            .as_ref()
            .and_then(|i| am.get(i.as_str()))
            .map(|v| v.iter().map(|&i| &a.raw[i]).collect())
            .unwrap_or_default();
        let n = bc.len().max(ac.len()).max(1);
        for k in 0..n {
            let sb = state_of(&bc, k, bid.is_some(), b.entered.get(function));
            let sa = state_of(&ac, k, aid.is_some(), a.entered.get(function));
            if sb.is_none() && sa.is_none() {
                continue;
            }
            let (comparison, status_changed) = compare(sb.clone(), sa.clone());
            // A summary (Explore) only reads changed conditions and
            // changed statuses.
            if detail == Detail::Summary
                && !status_changed
                && !(kind == NodeKind::Condition && comparison == Comparison3::Different)
            {
                continue;
            }
            let occurrence = if bc.len().max(ac.len()) == 0 {
                0
            } else {
                k as u32 + 1
            };
            comparisons.push(CellComparison {
                function: function.clone(),
                kind,
                label: label.to_string(),
                before_id: bid.as_ref().map(Id::to_string),
                after_id: aid.as_ref().map(Id::to_string),
                occurrence,
                before: sb.map(|(s, v)| CellState {
                    status: s,
                    value: v.as_ref().and_then(shown),
                }),
                after: sa.map(|(s, v)| CellState {
                    status: s,
                    value: v.as_ref().and_then(shown),
                }),
                comparison,
                status_changed,
            });
        }
    }
    if detail == Detail::Full {
        comparisons.sort_by(|x, y| {
            (
                &x.function,
                x.after_id.as_ref().or(x.before_id.as_ref()),
                x.occurrence,
            )
                .cmp(&(
                    &y.function,
                    y.after_id.as_ref().or(y.before_id.as_ref()),
                    y.occurrence,
                ))
        });
    }

    let result_state = |r: &Option<Result<Val, String>>| -> Option<(CellStatus, Val)> {
        match r {
            None => None,
            Some(Ok(Some(v))) => Some((CellStatus::Value, Some(v.clone()))),
            Some(Ok(None)) => Some((CellStatus::Unknown, None)),
            Some(Err(_)) => Some((CellStatus::Error, None)),
        }
    };
    let (mut rc, rs) = compare(result_state(&b.result), result_state(&a.result));
    let mut not_comparable: Option<String> = None;
    let mut cause = None;
    let mut outside_change = None;
    let states = (&b.module_state, &a.module_state);
    // New code runs alone: its one run stands on both sides, whatever its
    // result holds.
    let alone = runs_alone(spec, before, after);
    if alone && matches!(b.result, Some(Ok(Some(_)))) {
        rc = Comparison3::Same;
    }
    // Whether two results are the same, with the answers of the case about
    // values from outside that stand against plain ones.
    let (mut answered, mut open) = (Vec::new(), Vec::new());
    let same = |x: &Value,
                y: &Value,
                answered: &mut Vec<String>,
                open: &mut Vec<String>|
     -> Result<bool, funcs::Unproven> {
        let compared = |x: &Value, y: &Value| funcs::same_behavior(x, y, before, after, states);
        match settled::settle(x, y, &spec.stubs) {
            None => compared(x, y),
            Some(settled::Settled::Different(by)) => {
                answered.extend(by);
                Ok(false)
            }
            Some(settled::Settled::Rest {
                before: x,
                after: y,
                used: by,
                open: left,
            }) => {
                let r = compared(&x, &y);
                answered.extend(by);
                if !left.is_empty() && matches!(r, Ok(true)) {
                    open.extend(left);
                    return Err(funcs::Unproven::default());
                }
                r
            }
        }
    };
    // Results holding functions: the same when the code they run is
    // unchanged and what they captured is equal.
    if rc == Comparison3::NotComparable
        && let (Some(Ok(Some(x))), Some(Ok(Some(y)))) = (&b.result, &a.result)
        && (holds_function(x) || holds_function(y))
    {
        match same(x, y, &mut answered, &mut open) {
            Ok(true) => rc = Comparison3::Same,
            Ok(false) => rc = Comparison3::Different,
            Err(why) => (cause, outside_change) = (why.cause, why.outside),
        }
    }
    // Plain data around values from outside that may differ: where they
    // surely come from other calls, that is what the change does.
    else if rc == Comparison3::NotComparable
        && let (Some(Ok(Some(x))), Some(Ok(Some(y)))) = (&b.result, &a.result)
    {
        match same(x, y, &mut answered, &mut open) {
            Ok(false) => rc = Comparison3::Different,
            // Only where answers of the case say so.
            Ok(true) if !answered.is_empty() => rc = Comparison3::Same,
            Ok(true) => {}
            Err(why) => outside_change = why.outside,
        }
    }
    // A result that holds a value from outside the analyzed code depends
    // on what the run did outside before: the two versions' values are
    // the same only when both made the same outside calls and reads in
    // the same order.
    if rc == Comparison3::Same
        && !alone
        && let (Some(Ok(Some(x))), Some(Ok(Some(y)))) = (&b.result, &a.result)
        && (crate::languages::python::value::holds_external(x)
            || crate::languages::python::value::holds_external(y))
        && let Err(calls) = funcs::same_outside_accesses(
            b.external_log.as_deref(),
            a.external_log.as_deref(),
            x,
            y,
            before,
            after,
            states,
        )
    {
        rc = Comparison3::NotComparable;
        let why = "the returned values hold values from outside the analyzed code, and the versions made different outside calls before returning them";
        outside_change = calls.outside;
        not_comparable = Some(match calls.cause {
            Some(calls) => format!("{why} ({calls})"),
            None => why.to_owned(),
        });
    }
    if rc == Comparison3::NotComparable
        && not_comparable.is_none()
        && let (Some(Ok(Some(x))), Some(Ok(Some(y)))) = (&b.result, &a.result)
    {
        use crate::languages::python::value as v;
        let why = if holds_code(x, false) || holds_code(y, false) {
            "the returned values hold functions whose behavior cannot be compared"
        } else if holds_function(x) || holds_function(y) {
            "the returned values hold values from outside the analyzed code computed from code or objects of the analyzed code, or from what it wrote into them, which cannot be shown to be the same"
        } else if v::holds_unknown_attr(x) || v::holds_unknown_attr(y) {
            "the returned objects have attributes whose values are not known"
        } else {
            "the returned values hold values from outside the analyzed code that may differ"
        };
        not_comparable = Some(match cause {
            Some(cause) => format!("{why} ({cause})"),
            None => why.to_owned(),
        });
        // Values from outside that are other ones, after other calls.
        if outside_change.is_none() && funcs::other_outside_values(x, y) {
            outside_change = funcs::other_deeds(
                (b.outside_log().as_deref(), &b.stubbed, &b.stopped),
                (a.outside_log().as_deref(), &a.stubbed, &a.stopped),
                (before, after),
                states,
            );
        }
    }

    let both_returned = matches!(
        (&b.result, &a.result),
        (Some(Ok(Some(_))), Some(Ok(Some(_))))
    );
    // Both raise the same type of exception, each by a statement of the
    // code: what it holds and what the run left behind are compared, too.
    let one_class = |x: &str, y: &str| {
        raised::same_class(
            (x, b.raised_class.as_deref()),
            (y, a.raised_class.as_deref()),
        )
    };
    let raised_apart = match (&b.result, &a.result) {
        (Some(Err(x)), Some(Err(y))) => Some(!one_class(x, y)),
        _ => None,
    };
    let (raised_alike, exception_values) = match (&b.result, &a.result, &b.raised, &a.raised) {
        (Some(Err(x)), Some(Err(y)), Some(vb), Some(va)) if raised_apart == Some(false) => (
            !alone,
            raised::other_values((x, vb.as_ref()), (y, va.as_ref())),
        ),
        // Two classes of one name (`Timeout` of two packages).
        (Some(Err(x)), Some(Err(y)), ..)
            if raised_apart == Some(true)
                && x == y
                && let (Some(b), Some(a)) = (&b.raised_class, &a.raised_class) =>
        {
            let classes = format!("the exception is of another class: {b} before, {a} after");
            (false, Some(classes))
        }
        _ => (false, None),
    };
    // The object a constructor that raises was making is gone.
    let discarded = raised_alike && spec.entry.ends_with(".__init__");
    let mut assumptions = Vec::new();
    // Places the versions left values in that may differ.
    let mut left: Vec<(String, Value, Value)> = Vec::new();
    // The first place a run left a value in that is not known, with why.
    let mut unsure: Option<(String, String)> = None;
    // A function that returned in both versions: what it left in the
    // dicts, lists, sets and objects it was given is part of what it gives
    // back.
    if rc == Comparison3::Same && (both_returned || raised_alike) {
        for (name, vb) in &b.args_after {
            if discarded && name == "self" {
                continue;
            }
            let Some((_, va)) = a.args_after.iter().find(|(n, _)| n == name) else {
                continue;
            };
            // An object each version built differently (a changed
            // constructor) differs before a method runs: what the method
            // leaves in the attributes that differed then is not its own
            // change. `__init__` itself sets them, so all count there.
            let start = |s: &SideOutcome| {
                s.built_before
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v.clone())
            };
            let init = spec.entry.ends_with(".__init__");
            for (side, left) in [(&b, vb), (&a, va)] {
                // Not known already as the run started: no doing of it.
                let was: Vec<String> = match start(side) {
                    _ if init => Vec::new(),
                    Some(Some(Value::Object(o))) => {
                        unknown_attrs(&o).into_iter().map(|u| u.0).collect()
                    }
                    Some(Some(_)) => Vec::new(),
                    _ => continue,
                };
                for (attr, why) in left.unknown.iter().filter(|(k, _)| !was.contains(k)) {
                    let dot = if attr.is_empty() { "" } else { "." };
                    unsure.get_or_insert_with(|| (format!("{name}{dot}{attr}"), why.clone()));
                }
            }
            let not_known: Vec<String> = (vb.unknown.iter())
                .chain(&va.unknown)
                .map(|u| u.0.clone())
                .collect();
            let (Some(vb), Some(va)) = (&vb.value, &va.value) else {
                continue;
            };
            let mut skip: Vec<String> = match (start(&b), start(&a)) {
                _ if spec.entry.ends_with(".__init__") => Vec::new(),
                // Its state before the method ran is not known: what the
                // method changed in it is not either.
                (Some(None), _) | (_, Some(None)) => continue,
                (Some(Some(sb)), Some(Some(sa))) => {
                    match differing_attrs(&sb, &sa) {
                        Some(d) => d.into_iter().map(|(k, _, _)| k).collect(),
                        // Not objects of the analyzed code: compared whole
                        // only if they were the same before.
                        None if compare(
                            Some((CellStatus::Value, Some(sb))),
                            Some((CellStatus::Value, Some(sa))),
                        )
                        .0 != Comparison3::Same =>
                        {
                            continue;
                        }
                        None => Vec::new(),
                    }
                }
                _ => Vec::new(),
            };
            skip.extend(not_known);
            // An attribute the new class gives as a property, a method or
            // a class attribute (`self.stop` became a `cached_property`):
            // reading it still gives a value, which is not compared.
            let starts = match (start(&b), start(&a)) {
                (Some(Some(sb)), Some(Some(sa))) => open_parts(name, &sb, &sa),
                _ => Vec::new(),
            };
            let was = |p: &str| {
                starts.iter().any(|(n, ..)| n == p)
                    || skip.iter().any(|k| {
                        let at = p.strip_prefix(&format!("{name}.{k}"));
                        at.is_some_and(|r| r.is_empty() || r.starts_with(['.', '[']))
                    })
            };
            left.extend(
                open_parts(name, vb, va)
                    .into_iter()
                    .filter(|(p, ..)| !was(p)),
            );
            let provided = |k: &str| match va {
                Value::Object(o) => funcs::class_binds(after, &o.class, k),
                _ => false,
            };
            let diffs = differing_attrs(vb, va).map(|d| {
                d.into_iter()
                    .filter(|(k, _, vy)| !skip.contains(k) && (vy.is_some() || !provided(k)))
                    .collect::<Vec<_>>()
            });
            let differs = match &diffs {
                Some(d) => !d.is_empty(),
                None => {
                    compare(
                        Some((CellStatus::Value, Some(vb.clone()))),
                        Some((CellStatus::Value, Some(va.clone()))),
                    )
                    .0 == Comparison3::Different
                }
            };
            if differs {
                rc = Comparison3::Different;
                assumptions.push(format!(
                    "the function leaves its argument '{name}' different: {}",
                    left_difference(name, vb, va, diffs.as_deref())
                ));
            }
        }
    }
    // So is what it left in module-level names and class attributes.
    if rc == Comparison3::Same
        && !alone
        && (both_returned || raised_alike)
        && let Some((name, vb, va)) = left_in_modules(
            states,
            (&b.state_built, &a.state_built),
            before,
            after,
            &mut left,
        )
    {
        rc = Comparison3::Different;
        let diffs = differing_attrs(&vb, &va);
        assumptions.push(format!(
            "the function leaves '{name}' different: {}",
            left_difference(&name, &vb, &va, diffs.as_deref())
        ));
    }
    if rc == Comparison3::Same && !alone && unsure.is_none() && (both_returned || raised_alike) {
        unsure = [(&b, before), (&a, after)]
            .into_iter()
            .find_map(|(s, env)| {
                (s.module_unknown.iter())
                    .filter(|(n, _)| !n.contains('@') && !n.starts_with(eval::CELL_KEY))
                    // Not known already once the module is imported: whether the
                    // run changed it is not either.
                    .find(|(n, _)| {
                        kept_at_import(env, n)
                            .is_some_and(|v| v.is_none_or(|v| Left::of(v).unknown.is_empty()))
                    })
                    .map(|(n, why)| (n.clone(), why.clone()))
            });
    }
    // Of those left, the ones shown to differ, then the ones where the
    // versions surely use outside code differently.
    let mut left_open: Option<(String, funcs::Unproven)> = None;
    // And what it set in outside modules and objects.
    if rc == Comparison3::Same && !alone && (both_returned || raised_alike) {
        let places: BTreeSet<&String> = (b.outside_sets.keys())
            .chain(a.outside_sets.keys())
            .collect();
        for place in places {
            let (vb, va) = match (b.outside_sets.get(place), a.outside_sets.get(place)) {
                (Some(None), _) | (_, Some(None)) => continue,
                (vb, va) => (
                    vb.map_or_else(|| held_at(states.0, place), Clone::clone),
                    va.map_or_else(|| held_at(states.1, place), Clone::clone),
                ),
            };
            if let (Some(vb), Some(va)) = (&vb, &va) {
                let known = |v: &Value| Some((CellStatus::Value, Some(v.clone())));
                match compare(known(vb), known(va)).0 {
                    Comparison3::Same => continue,
                    Comparison3::Different => {}
                    Comparison3::NotComparable => {
                        left.push((place.clone(), vb.clone(), va.clone()));
                        continue;
                    }
                }
            }
            let text = left_difference(
                place,
                &Value::None,
                &Value::None,
                Some(&[(String::new(), vb, va)]),
            );
            // An object an outside call made here: whether anything reads
            // it again is not known.
            if place.contains("#") {
                let why = funcs::Unproven {
                    cause: None,
                    outside: Some(format!("sets {text}")),
                };
                left_open.get_or_insert((place.clone(), why));
                continue;
            }
            rc = Comparison3::Different;
            assumptions.push(format!("the function leaves '{place}' different: {text}"));
            break;
        }
    }
    if rc == Comparison3::Same && !alone {
        for (place, x, y) in &left {
            match same(x, y, &mut answered, &mut open) {
                Ok(true) => {}
                Ok(false) => {
                    rc = Comparison3::Different;
                    assumptions.push(format!(
                        "the function leaves '{place}' different: {}",
                        left_difference(place, x, y, None)
                    ));
                    break;
                }
                Err(why) => {
                    if left_open.as_ref().is_none_or(|(_, w)| w.outside.is_none()) {
                        left_open = Some((place.clone(), why));
                    }
                }
            }
        }
    }
    // What a scenario says about its stubs and defaults; Explore shows them
    // its own way.
    let full = detail == Detail::Full;
    let used = |s: &SideOutcome| -> BTreeMap<String, Vec<String>> {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for c in s.run.stub_calls.iter().filter(|_| full) {
            let args = c
                .args
                .iter()
                .map(|a| {
                    a.as_ref()
                        .map_or("<unknown>".to_owned(), |v| v.repr.clone())
                })
                .collect::<Vec<_>>()
                .join(", ");
            m.entry(c.callee.clone())
                .or_default()
                .push(format!("({args})"));
        }
        m
    };
    let (ub, ua) = (used(&b), used(&a));
    let stubbed: BTreeSet<&String> = ub.keys().chain(ua.keys()).collect();
    let all_stubs = values(&spec.stubs, "stub")?;
    for callee in stubbed {
        let side = match (ub.contains_key(callee), ua.contains_key(callee)) {
            (true, true) => "both versions",
            (true, false) => "before only",
            _ => "after only",
        };
        let v_after = values(&spec.stubs_after, "stub")?
            .get(callee)
            .cloned()
            .or_else(|| all_stubs.get(callee).cloned());
        let v_before = values(&spec.stubs_before, "stub")?
            .get(callee)
            .cloned()
            .or_else(|| all_stubs.get(callee).cloned());
        let shown = match (v_before, v_after) {
            (Some(x), Some(y)) if x.same(&y) => x.to_string(),
            (x, y) => format!(
                "before {} / after {}",
                x.map_or("-".into(), |v| v.to_string()),
                y.map_or("-".into(), |v| v.to_string())
            ),
        };
        assumptions.push(format!("stub: {callee} returns {shown} (called in {side}); a stubbed result is an assumption, not an observed response"));
        if let (Some(cb), Some(ca)) = (ub.get(callee), ua.get(callee))
            && cb != ca
        {
            assumptions.push(format!(
                "stub {callee} was called with different arguments: before {} vs after {}",
                cb.join(" "),
                ca.join(" ")
            ));
        }
    }
    for (side, s) in [("before", &b), ("after", &a)] {
        for bnd in s
            .run
            .bindings
            .iter()
            .filter(|x| full && x.provenance == Provenance::Default)
        {
            if let Some(v) = &bnd.value {
                assumptions.push(format!(
                    "default: parameter '{}' uses its literal default {} in {side}",
                    bnd.parameter, v.repr
                ));
            }
        }
    }
    // Of the report of a scenario; Explore does not read it.
    let input_digest = if detail == Detail::Summary {
        String::new()
    } else {
        fnv1a(&serde_json::to_string(&serde_json::json!({
            "entry": spec.entry, "id": spec.id, "inputs": spec.inputs, "inputs_after": spec.inputs_after,
            "inputs_before": spec.inputs_before, "stubs": spec.stubs, "stubs_after": spec.stubs_after, "stubs_before": spec.stubs_before,
            "limits": {"max_depth": spec.limits.max_depth, "max_steps": spec.limits.max_steps},
        }))?)
    };
    // Runs that gave the same: what they did outside on the way.
    let other_deeds = (rc == Comparison3::Same && !alone)
        .then(|| {
            funcs::other_deeds(
                (b.outside_log().as_deref(), &b.stubbed, &b.stopped),
                (a.outside_log().as_deref(), &a.stubbed, &a.stopped),
                (before, after),
                states,
            )
            .or_else(|| funcs::orders_differ(&b.orders, &a.orders, before, after, states))
            .or_else(|| {
                funcs::asked_of_others(
                    (&b.run.questions, b.external_log.as_deref()),
                    (&a.run.questions, a.external_log.as_deref()),
                    before,
                    after,
                    states,
                )
            })
        })
        .flatten();
    if rc == Comparison3::Same
        && other_deeds.is_none()
        && let Some((place, why)) = left_open
    {
        rc = Comparison3::NotComparable;
        let text = format!("the function leaves '{place}' with values that may differ");
        not_comparable = Some(match why.cause {
            Some(cause) => format!("{text} ({cause})"),
            None => text,
        });
        outside_change = why.outside;
    }
    if rc == Comparison3::Same
        && other_deeds.is_none()
        && let Some((place, why)) = unsure
    {
        rc = Comparison3::NotComparable;
        not_comparable = Some(format!(
            "the function leaves '{place}' with a value that is not known ({why})"
        ));
    }
    // What the versions do outside that no run could follow.
    if rc == Comparison3::Same && other_deeds.is_none() && !alone {
        let open = funcs::open_deeds(
            (b.outside_log().as_deref(), &b.stopped, &b.given_unknown),
            (a.outside_log().as_deref(), &a.stopped, &a.given_unknown),
            (before, after),
            states,
        );
        if let Some(why) = open {
            rc = Comparison3::NotComparable;
            not_comparable = Some(why);
        }
    }
    // Where only one version raises: the calls the other made.
    let lone = match (&b.result, &a.result) {
        (Some(Ok(_)), Some(Err(_))) => Some((&b, &a, true)),
        (Some(Err(_)), Some(Ok(_))) => Some((&a, &b, false)),
        _ => None,
    };
    let (shared_calls, lone_call) = match lone {
        Some((r, _, _)) if r.unplaced_calls => (false, None),
        Some((r, e, first)) => {
            let (r, e) = (r.all_calls(), e.all_calls());
            match funcs::calls_shared(r, e, before, after, states, first) {
                Ok(()) => (true, None),
                Err(call) => (false, call),
            }
        }
        None => (false, None),
    };
    Ok(ScenarioRun {
        scenario_id: spec.id.clone(),
        entry: spec.entry.clone(),
        input_digest,
        before: asking(b.run, &open),
        after: asking(a.run, &open),
        settled_by: answered,
        result: ResultComparison {
            comparison: rc,
            status_changed: rs,
            not_comparable,
            outside_change,
            other_deeds,
            raised_alike,
            raised_apart,
            exception_values,
        },
        comparisons,
        assumptions,
        by_set_order: false,
        shared_calls,
        lone_call,
    })
}

/// The run of one version with the questions the comparison of the results
/// leaves open.
fn asking(run: SideRun, open: &[String]) -> SideRun {
    let mut run = run;
    run.unknown_calls.extend(open.iter().cloned());
    run
}

/// A function whose body only raises, passes or is `...` (after an
/// optional docstring): an integration placeholder that needs a stub.
fn is_placeholder(s: &PythonSnapshot, symbol: &str) -> bool {
    use ruff_python_ast::{Expr, Stmt};
    let Some((def, _, _)) = s.function(symbol) else {
        return false;
    };
    let body: Vec<&Stmt> = def
        .body
        .iter()
        .filter(
            |st| !matches!(st, Stmt::Expr(e) if matches!(e.value.as_ref(), Expr::StringLiteral(_))),
        )
        .collect();
    !body.is_empty()
        && body.iter().all(|st| match st {
            Stmt::Raise(_) | Stmt::Pass(_) => true,
            Stmt::Expr(e) => matches!(e.value.as_ref(), Expr::EllipsisLiteral(_)),
            _ => false,
        })
}

/// A scenario skeleton for `entry`: its parameters (literal defaults
/// filled, others `FILL_ME`) and the boundary callees reachable from it that
/// cannot be simulated without a stub.
pub fn template(
    entry: &str,
    before: &PythonSnapshot,
    after: &PythonSnapshot,
) -> Result<serde_json::Value> {
    let params = |s: &PythonSnapshot| -> Option<BTreeMap<String, serde_json::Value>> {
        let (def, _, _) = s.function(entry)?;
        let p = &def.parameters;
        Some(
            p.posonlyargs
                .iter()
                .chain(p.args.iter())
                .chain(p.kwonlyargs.iter())
                .map(|pd| {
                    let v = match pd.default.as_deref().and_then(eval::literal_default) {
                        Some(v) => to_json(&v),
                        None => serde_json::Value::String(FILL_ME.into()),
                    };
                    (pd.parameter.name.id.to_string(), v)
                })
                .collect(),
        )
    };
    let (pb, pa) = (params(before), params(after));
    if pb.is_none() && pa.is_none() {
        return Err(InputError(format!("{entry} is not a function in either version")).into());
    }
    let mut shared = BTreeMap::new();
    let mut only_b = BTreeMap::new();
    let mut only_a = BTreeMap::new();
    let (eb, ea) = (pb.unwrap_or_default(), pa.unwrap_or_default());
    for (k, v) in &ea {
        if eb.contains_key(k) {
            shared.insert(k.clone(), v.clone());
        } else {
            only_a.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in &eb {
        if !ea.contains_key(k) {
            only_b.insert(k.clone(), v.clone());
        }
    }
    let mut stubs = BTreeMap::new();
    for s in [before, after] {
        let kinds: HashMap<&str, (NodeKind, &str)> = s
            .graph
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), (n.kind, n.symbol.as_str())))
            .collect();
        let Some(start) = s
            .graph
            .nodes
            .iter()
            .find(|n| n.symbol == entry && n.kind == NodeKind::Function)
        else {
            continue;
        };
        let mut todo = vec![start.id.clone()];
        let mut seen = BTreeSet::new();
        while let Some(cur) = todo.pop() {
            if !seen.insert(cur.clone()) {
                continue;
            }
            for e in s
                .graph
                .edges
                .iter()
                .filter(|e| e.kind == crate::model::EdgeKind::Calls && e.from == cur)
            {
                let Some((kind, symbol)) = kinds.get(e.to.as_str()) else {
                    continue;
                };
                let is_builtin_supported =
                    matches!(*symbol, "<builtin>.min" | "<builtin>.max" | "<builtin>.abs");
                let is_exception = symbol.strip_prefix("<builtin>.").is_some_and(|n| {
                    n.ends_with("Error")
                        || n.ends_with("Exception")
                        || n.ends_with("Warning")
                        || n == "StopIteration"
                });
                let fill = serde_json::Value::String(FILL_ME.into());
                match kind {
                    NodeKind::Function if s.is_method(symbol) || is_placeholder(s, symbol) => {
                        stubs.insert(symbol.to_string(), fill);
                    }
                    NodeKind::Function => todo.push(e.to.clone()),
                    _ if is_builtin_supported || is_exception => {}
                    _ => {
                        stubs.insert(symbol.to_string(), fill);
                    }
                }
            }
        }
    }
    let mut out = serde_json::Map::new();
    out.insert("scenario_version".into(), SCENARIO_VERSION.into());
    out.insert(
        "id".into(),
        entry
            .rsplit('.')
            .next()
            .unwrap_or("scenario")
            .replace(
                |c: char| !(c.is_ascii_alphanumeric() || "._-".contains(c)),
                "_",
            )
            .into(),
    );
    out.insert("entry".into(), entry.into());
    out.insert("inputs".into(), serde_json::to_value(shared)?);
    if !only_b.is_empty() {
        out.insert("inputs_before".into(), serde_json::to_value(only_b)?);
    }
    if !only_a.is_empty() {
        out.insert("inputs_after".into(), serde_json::to_value(only_a)?);
    }
    out.insert("stubs".into(), serde_json::to_value(stubs)?);
    Ok(serde_json::Value::Object(out))
}

/// Marks the changed definitions that differ only in docstrings and
/// annotations, unless some of the analyzed code reads those.
pub fn mark_same_code(
    changed: &mut [crate::model::ChangedSymbol],
    before: &crate::languages::python::PythonSnapshot,
    after: &crate::languages::python::PythonSnapshot,
) {
    let mut found: Vec<usize> = Vec::new();
    for (i, c) in changed.iter().enumerate() {
        if c.status == crate::model::ChangeStatus::Modified
            && funcs::definition_code(before, after, &c.symbol, c.kind) != funcs::Code::Changed
        {
            found.push(i);
        }
    }
    if found.is_empty() || [before, after].iter().any(|s| funcs::reads_descriptions(s)) {
        return;
    }
    for i in found {
        changed[i].same_code = true;
    }
}

/// What the change touches (see
/// [`explore::explore_with_inputs`]).
pub(crate) fn changed_members(
    changed: &[crate::model::ChangedSymbol],
    impacts: &[crate::model::Impact],
    before: &crate::languages::python::PythonSnapshot,
    after: &crate::languages::python::PythonSnapshot,
) -> ChangedMembers {
    funcs::ChangedMembers::new(changed, impacts, before, after)
}

#[cfg(all(test, panic = "unwind"))]
mod tests {
    use super::*;
    use crate::analysis::value::FlowGraph;
    use crate::languages::python::ParsedModule;
    use crate::languages::python::enums::EnumIndex;
    use ruff_python_ast::{AnyNodeRef, StmtFunctionDef};

    #[test]
    fn a_json_form_has_no_cycle_and_a_bounded_size() {
        let twice = |v: Value| Value::list(vec![v.clone(), v]);
        let nested = |n: usize| (0..n).fold(Value::Int(1), |v, _| twice(v));
        assert!(representable(&nested(10)));
        assert!(!representable(&nested(30)), "a billion values");
        let deep = (0..40).fold(Value::Int(1), |v, _| Value::list(vec![v]));
        assert!(!representable(&deep));
        // Met near the top first, and too deep on the other way.
        let part = (0..20).fold(Value::Int(1), |v, _| Value::list(vec![v]));
        let below = (0..20).fold(part.clone(), |v, _| Value::list(vec![v]));
        assert!(!representable(&Value::list(vec![part.clone(), below])));
        assert!(representable(&Value::list(vec![part.clone(), part])));
        let own = Value::list(vec![Value::Int(1)]);
        if let Value::List(l) = &own {
            l.borrow_mut().push(own.clone());
        }
        assert!(!representable(&twice(own)));
    }

    /// A snapshot whose every lookup panics, as a bug in the evaluator
    /// would.
    struct Broken;

    impl SimEnv for Broken {
        fn prefix(&self) -> &'static str {
            "b"
        }
        fn function(
            &self,
            symbol: &str,
        ) -> Option<(&StmtFunctionDef, AnyNodeRef<'_>, &ParsedModule)> {
            panic!("no function {symbol}\nsecond line")
        }
        fn is_method(&self, _: &str) -> bool {
            panic!("is_method")
        }
        fn call_targets(&self, _: &str) -> Option<&Vec<Id>> {
            panic!("call_targets")
        }
        fn flow(&self) -> &FlowGraph {
            panic!("flow")
        }
        fn enums(&self) -> &EnumIndex {
            panic!("enums")
        }
        fn module_of(&self, _: &str) -> Option<&str> {
            panic!("module_of")
        }
        fn parsed_module(&self, _: &str) -> Option<&ParsedModule> {
            panic!("parsed_module")
        }
    }

    /// Explore writes its inputs as JSON and reads them back for each
    /// version: a dict that looks like one of the markers is not one.
    #[test]
    fn values_written_as_json_read_back_as_they_were() {
        let dict = |keys: &[&str]| {
            Value::dict(
                keys.iter()
                    .map(|k| (Value::str(k), Value::str("x")))
                    .collect(),
            )
        };
        let mut all: Vec<Value> = RESERVED_KEYS.iter().map(|k| dict(&[k])).collect();
        all.extend(RESERVED_KEYS.iter().map(|k| dict(&["info", k])));
        all.extend([
            dict(&["object", "fields"]),
            dict(&["new", "args"]),
            dict(&["object"]),
        ]);
        for class in ["app.Order", ".github.scripts.check.Config"] {
            let v = serde_json::json!({ "object": class, "fields": { "new": { "a": 1 } } });
            all.push(value_of(&v).unwrap());
        }
        for v in all {
            let back = value_of(&to_json(&v)).unwrap_or_else(|e| panic!("{v}: {e}"));
            assert_eq!(back.to_string(), v.to_string());
        }
        for class in ["", ".", ".Order", "app."] {
            assert!(
                value_of(&serde_json::json!({ "object": class })).is_err(),
                "{class:?}"
            );
        }
    }

    #[test]
    fn a_panic_in_a_run_makes_its_result_unknown() {
        let spec = parse(
            r#"{"scenario_version": "0.1", "id": "s", "entry": "m.f", "inputs": {"x": 1}}"#,
            "test",
        )
        .unwrap();
        // Twice: the first panic leaves nothing behind for the next run.
        for _ in 0..2 {
            let run = run(&spec, &Broken, &Broken).unwrap();
            for side in [&run.before, &run.after] {
                assert_eq!(side.status, RunStatus::Unknown);
                let reason = side.reason.as_deref().unwrap();
                assert!(
                    reason.starts_with("the evaluator hit an internal error: no function m.f ("),
                    "{reason}"
                );
                assert!(reason.ends_with(')') && !reason.contains('\n'), "{reason}");
                assert!(side.cells.is_empty());
            }
            assert_eq!(run.result.comparison, Comparison3::NotComparable);
        }
    }

    #[test]
    fn a_panic_while_exploring_skips_that_function() {
        let explored = explore::explore(&Broken, &Broken, "m.f", &BTreeMap::new(), 8).unwrap();
        let reason = explored.skipped.as_deref().unwrap();
        assert!(
            reason.starts_with("the evaluator hit an internal error: "),
            "{reason}"
        );
        assert!(explored.cases.is_empty());
    }
}
