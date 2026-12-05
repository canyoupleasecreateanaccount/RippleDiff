//! wasm32 entry points for report.html (no imports, plain C ABI).
//!
//! The page loads the two slice bundles once (`load`) and then runs
//! scenarios (`simulate`) as the reviewer edits inputs, or generates cases
//! for one function (`explore`). Input and output are
//! UTF-8 JSON in linear memory: the caller writes with `alloc`, reads the
//! result at `output_ptr()` / `output_len()`. Nothing here can reach the
//! host: the module imports no functions.

use std::cell::RefCell;

use ripplediff::languages::python::bundle::{BundleData, SimBundle};
use ripplediff::simulation;

thread_local! {
    static BUNDLES: RefCell<Option<(SimBundle, SimBundle)>> = const { RefCell::new(None) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn set_output(text: String) {
    OUTPUT.with(|o| *o.borrow_mut() = text.into_bytes());
}

fn error(msg: impl std::fmt::Display) -> i32 {
    set_output(serde_json::json!({ "error": msg.to_string() }).to_string());
    1
}

/// This build cannot unwind: a panic in the evaluator ends in a trap, and
/// the page replaces the worker. The hook runs first and leaves the
/// message as the output (marked `"panic": true`), so the page can show
/// why the simulation stopped.
fn report_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let text = info.payload_as_str().unwrap_or("panic");
            let line = text.lines().next().unwrap_or(text);
            let message = match info.location() {
                Some(l) => format!("{line} ({}:{})", l.file(), l.line()),
                None => line.to_owned(),
            };
            let json = serde_json::json!({
                "error": format!("the evaluator hit an internal error: {message}"),
                "panic": true,
            });
            OUTPUT.with(|o| {
                if let Ok(mut o) = o.try_borrow_mut() {
                    *o = json.to_string().into_bytes();
                }
            });
        }));
    });
}

fn take_input(ptr: *mut u8, len: usize) -> Result<String, String> {
    // SAFETY: `ptr` comes from `alloc(len)` and the caller wrote `len` bytes.
    let bytes = unsafe { Vec::from_raw_parts(ptr, len, len) };
    String::from_utf8(bytes).map_err(|_| "input is not UTF-8".to_owned())
}

#[unsafe(no_mangle)]
pub extern "C" fn abi() -> u32 {
    simulation::SIM_ABI
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    OUTPUT.with(|o| o.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    OUTPUT.with(|o| o.borrow().len())
}

/// Input: `{"before": <bundle>, "after": <bundle>}`. Returns 0 on success.
#[unsafe(no_mangle)]
pub extern "C" fn load(ptr: *mut u8, len: usize) -> i32 {
    report_panics();
    let text = match take_input(ptr, len) {
        Ok(t) => t,
        Err(e) => return error(e),
    };
    #[derive(serde::Deserialize)]
    struct Pair {
        before: BundleData,
        after: BundleData,
    }
    let pair: Pair = match serde_json::from_str(&text) {
        Ok(p) => p,
        Err(e) => return error(format!("invalid bundles: {e}")),
    };
    match (SimBundle::from_data(pair.before), SimBundle::from_data(pair.after)) {
        (Ok(b), Ok(a)) => {
            BUNDLES.with(|s| *s.borrow_mut() = Some((b, a)));
            set_output("{}".into());
            0
        }
        (Err(e), _) | (_, Err(e)) => error(e),
    }
}

/// Input: a scenario (docs/schema/scenario.schema.json). Output: a scenario
/// run as in analysis.json, or `{"error": ...}`. Returns 0 on success.
#[unsafe(no_mangle)]
pub extern "C" fn simulate(ptr: *mut u8, len: usize) -> i32 {
    let text = match take_input(ptr, len) {
        Ok(t) => t,
        Err(e) => return error(e),
    };
    let spec = match simulation::parse(&text, "from the report") {
        Ok(s) => s,
        Err(e) => return error(format!("{e:#}")),
    };
    BUNDLES.with(|s| {
        let guard = s.borrow();
        let Some((b, a)) = guard.as_ref() else { return error("bundles are not loaded") };
        match simulation::run(&spec, b, a) {
            Ok(run) => match serde_json::to_string(&run) {
                Ok(json) => {
                    set_output(json);
                    0
                }
                Err(e) => error(e),
            },
            Err(e) => error(format!("{e:#}")),
        }
    })
}

/// Input: a scenario whose `entry` is the function to explore; its `stubs`
/// stay fixed and its inputs are ignored. Output: an exploration as in
/// analysis.json, or `{"error": ...}`. Returns 0 on success.
#[unsafe(no_mangle)]
pub extern "C" fn explore(ptr: *mut u8, len: usize) -> i32 {
    let text = match take_input(ptr, len) {
        Ok(t) => t,
        Err(e) => return error(e),
    };
    let spec = match simulation::parse(&text, "from the report") {
        Ok(s) => s,
        Err(e) => return error(format!("{e:#}")),
    };
    let mut fixed = std::collections::BTreeMap::new();
    for (k, v) in &spec.stubs {
        match simulation::value_of(v) {
            Ok(val) => {
                fixed.insert(k.clone(), val);
            }
            Err(e) => return error(format!("stub {k}: {e:#}")),
        }
    }
    BUNDLES.with(|s| {
        let guard = s.borrow();
        let Some((b, a)) = guard.as_ref() else { return error("bundles are not loaded") };
        let max = spec
            .limits
            .max_cases
            .unwrap_or(simulation::explore::DEFAULT_MAX_CASES)
            .min(simulation::explore::HARD_MAX_CASES);
        let samples = a.samples().get(&spec.entry);
        match simulation::explore::explore_with_samples(b, a, &spec.entry, &fixed, max, samples) {
            Ok(ex) => match serde_json::to_string(&ex) {
                Ok(json) => {
                    set_output(json);
                    0
                }
                Err(e) => error(e),
            },
            Err(e) => error(format!("{e:#}")),
        }
    })
}
