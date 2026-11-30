//! Disposable R1 spike: paired scenario evaluation of the checkout fixture
//! with two candidate engines, compared against the trusted CPython oracle.
//!
//!   sim-spike fixture <before-dir> <before-pycg.json> <after-dir> <after-pycg.json>
//!   sim-spike probe <file.py> <module> <entry> '<args json>' '<stubs json>'
//!
//! Only trusted synthetic fixtures are evaluated.

mod eval;
mod monty_run;
mod slice;
mod trace;
mod value;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use slice::Slice;
use trace::Run;
use value::{Flow, Value};

const ENTRY: &str = "shop.api.checkout";
const STUB: &str = "shop.external.get_fee";

/// (discount input, before [amount, total, shipping, final], after [...]) from
/// fixtures/checkout/check_oracle.py; price 100, fee stub 2.
const CASES: [(f64, [f64; 4], [f64; 4]); 4] = [
    (0.30, [30.0, 70.0, 10.0, 82.0], [20.0, 80.0, 0.0, 82.0]),
    (0.40, [40.0, 60.0, 10.0, 72.0], [20.0, 80.0, 0.0, 82.0]),
    (0.10, [10.0, 90.0, 0.0, 92.0], [10.0, 90.0, 0.0, 92.0]),
    (0.25, [25.0, 75.0, 10.0, 87.0], [20.0, 80.0, 0.0, 82.0]),
];

fn limits() -> eval::Limits {
    eval::Limits { max_steps: 10_000, max_depth: 64 }
}

fn monty_limits() -> monty_run::MontyLimits {
    monty_run::MontyLimits { turn_duration: Some(Duration::from_millis(500)), max_recursion_depth: 64, max_suspensions: 10_000 }
}

fn json(v: &Value) -> serde_json::Value {
    serde_json::json!({"type": v.type_name(), "repr": v.to_string()})
}

fn outcome_json(run: &Run) -> serde_json::Value {
    match &run.outcome {
        Flow::Value(v) => serde_json::json!({"status": "VALUE", "value": json(v)}),
        Flow::Raise { exc, msg } => serde_json::json!({"status": "ERROR", "exc": exc, "msg": msg}),
        Flow::Unknown(r) => serde_json::json!({"status": "UNKNOWN", "reason": r}),
    }
}

/// Same events (by key) with identical values and types, in the same order.
fn traces_agree(a: &Run, b: &Run) -> Result<(), String> {
    if a.events.len() != b.events.len() {
        return Err(format!("{} vs {} events", a.events.len(), b.events.len()));
    }
    for (x, y) in a.events.iter().zip(&b.events) {
        if x.key() != y.key() || x.label != y.label || !x.value.same(y.value) {
            return Err(format!("{:?}={} vs {:?}={}", x.key(), x.value, y.key(), y.value));
        }
    }
    Ok(())
}

fn fixture(args: &[String]) {
    let load = |dir: &str, pycg: &str| {
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pycg).expect("read pycg")).expect("pycg json");
        Slice::from_pycg(Path::new(dir), &json)
    };
    let slices = [("before", load(&args[0], &args[1])), ("after", load(&args[2], &args[3]))];
    let stubs: HashMap<String, Value> = [(STUB.to_owned(), Value::Int(2))].into();
    let mut report = Vec::new();
    let mut all_ok = true;
    for (discount, before, after) in CASES {
        let mut runs: BTreeMap<&str, BTreeMap<&str, Run>> = BTreeMap::new();
        let mut timings = BTreeMap::new();
        for ((version, slice), expected) in slices.iter().zip([before, after]) {
            let t = Instant::now();
            let ev = eval::Evaluator::run(slice, &stubs, limits(), ENTRY, vec![Value::Float(100.0), Value::Float(discount)]);
            let t_eval = t.elapsed();
            let t = Instant::now();
            let (mo, _code) = monty_run::run(slice, &stubs, &monty_limits(), ENTRY, vec![Value::Float(100.0), Value::Float(discount)]);
            let t_monty = t.elapsed();
            timings.insert(*version, (t_eval, t_monty));
            for (engine, run) in [("evaluator", &ev), ("monty", &mo)] {
                let cells = [
                    run.find("shop.pricing.calculate_discount", "return", ""),
                    run.find("shop.orders.calculate_total", "return", ""),
                    run.find("shop.orders.create_order", "assign", "shipping"),
                    match run.outcome { Flow::Value(v) => Some(v), _ => None },
                ];
                let want = [Value::Float(expected[0]), Value::Float(expected[1]), Value::Int(expected[2] as i64), Value::Float(expected[3])];
                let ok = cells.iter().zip(want).all(|(c, w)| c.is_some_and(|c| c.same(w)));
                all_ok &= ok;
                println!("{discount:.2} {version:<6} {engine:<9} amount={:<6} total={:<6} shipping={:<3} branch={:<5} final={:<6} stub_calls={} events={} {}",
                    cells[0].map_or("?".into(), |v| v.to_string()), cells[1].map_or("?".into(), |v| v.to_string()),
                    cells[2].map_or("?".into(), |v| v.to_string()),
                    run.find("shop.orders.create_order", "cond", "if").map_or("?".into(), |v| v.to_string()),
                    cells[3].map_or("?".into(), |v| v.to_string()), run.stub_calls.len(), run.events.len(),
                    if ok { "ORACLE OK" } else { "ORACLE MISMATCH" });
            }
            let agree = traces_agree(&ev, &mo);
            if let Err(e) = &agree {
                all_ok = false;
                println!("    traces differ: {e}");
            }
            runs.entry(version).or_default().insert("evaluator", ev);
            runs.entry(version).or_default().insert("monty", mo);
        }
        // Paired comparison of the evaluator traces, before vs after (SDD §9.3).
        let (b, a) = (&runs["before"]["evaluator"], &runs["after"]["evaluator"]);
        let mut paired = Vec::new();
        for e in &a.events {
            let other = b.events.iter().find(|x| x.func == e.func && x.kind == e.kind && x.label == e.label);
            let cmp = match other { Some(o) if o.value.same(e.value) => "SAME", Some(_) => "DIFFERENT", None => "NOT_COMPARABLE" };
            paired.push(serde_json::json!({"func": e.func, "kind": e.kind, "label": e.label,
                "before": other.map(|o| o.value.to_string()), "after": e.value.to_string(), "comparison": cmp}));
        }
        report.push(serde_json::json!({
            "discount": discount,
            "before": {"evaluator": outcome_json(&runs["before"]["evaluator"]), "monty": outcome_json(&runs["before"]["monty"])},
            "after": {"evaluator": outcome_json(&runs["after"]["evaluator"]), "monty": outcome_json(&runs["after"]["monty"])},
            "paired": paired,
            "micros": timings.iter().map(|(k, (e, m))| (k.to_string(), serde_json::json!({"evaluator": e.as_micros() as u64, "monty": m.as_micros() as u64}))).collect::<serde_json::Map<_, _>>(),
        }));
    }
    let (_, code) = monty_run::run(&slices[1].1, &stubs, &monty_limits(), ENTRY, vec![Value::Float(100.0), Value::Float(0.3)]);
    std::fs::write("instrumented-after.py", &code).expect("write instrumented source");
    std::fs::write("fixture-report.json", serde_json::to_string_pretty(&report).expect("json") + "\n").expect("write report");
    println!("{}", if all_ok { "PASS: both engines match the oracle and each other" } else { "FAIL" });
    if !all_ok {
        std::process::exit(1);
    }
}

fn parse_value(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::None,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) if n.is_i64() => Value::Int(n.as_i64().expect("i64")),
        serde_json::Value::Number(n) => Value::Float(n.as_f64().expect("f64")),
        other => panic!("unsupported probe value {other}"),
    }
}

fn probe(args: &[String]) {
    let slice = Slice::from_single_module(Path::new(&args[0]), &args[1]);
    let entry = format!("{}.{}", args[1], args[2]);
    let inputs: Vec<Value> = serde_json::from_str::<Vec<serde_json::Value>>(&args[3]).expect("args").iter().map(parse_value).collect();
    let stubs: HashMap<String, Value> = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&args[4]).expect("stubs")
        .iter().map(|(k, v)| (format!("{}.{k}", args[1]), parse_value(v))).collect();
    let ev = eval::Evaluator::run(&slice, &stubs, limits(), &entry, inputs.clone());
    let t = Instant::now();
    let (mo, _) = monty_run::run(&slice, &stubs, &monty_limits(), &entry, inputs);
    let out = serde_json::json!({
        "evaluator": {"outcome": outcome_json(&ev), "stub_calls": ev.stub_calls.len()},
        "monty": {"outcome": outcome_json(&mo), "stub_calls": mo.stub_calls.len(), "micros": t.elapsed().as_micros() as u64},
    });
    println!("{out}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("fixture") if args.len() == 5 => fixture(&args[1..]),
        Some("probe") if args.len() == 6 => probe(&args[1..]),
        _ => {
            eprintln!("usage: sim-spike fixture <before-dir> <before-pycg> <after-dir> <after-pycg>\n       sim-spike probe <file.py> <module> <entry> <args-json> <stubs-json>");
            std::process::exit(2);
        }
    }
}
