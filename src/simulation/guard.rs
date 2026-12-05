//! Keeps a failure inside the evaluator from ending the whole analysis.
//!
//! The evaluator runs code it has never seen; a bug in it (an index out of
//! range, an overflow with checks on, an `unreachable!` that was reachable)
//! must cost one result, not the report. A guarded run that panics is
//! unwound and reported as unknown with the panic's message.
//!
//! Without unwinding (the wasm build aborts on panic) nothing is caught:
//! the trap ends the instance and the page starts a new one.

/// What a result says when its run panicked.
pub(crate) fn internal_error(message: &str) -> String {
    format!("the evaluator hit an internal error: {message}")
}

#[cfg(panic = "unwind")]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
    use std::sync::Once;

    thread_local! {
        /// A guarded run is on this thread: its panic is kept in `MESSAGE`
        /// and not printed.
        static GUARDED: Cell<bool> = const { Cell::new(false) };
        static MESSAGE: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// The first line of the panic message and where it was raised.
    fn describe(info: &PanicHookInfo<'_>) -> String {
        let text = info.payload_as_str().unwrap_or("panic");
        let line = text.lines().next().unwrap_or(text);
        match info.location() {
            Some(l) => format!("{line} ({}:{})", l.file(), l.line()),
            None => line.to_owned(),
        }
    }

    /// The hook is global: panics of guarded runs are recorded, all others
    /// go to the hook that was there before.
    fn install_hook() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let previous = panic::take_hook();
            panic::set_hook(Box::new(move |info| {
                if GUARDED.with(Cell::get) {
                    MESSAGE.with(|m| *m.borrow_mut() = Some(describe(info)));
                } else {
                    previous(info);
                }
            }));
        });
    }

    pub(crate) fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
        install_hook();
        let outer = GUARDED.with(|g| g.replace(true));
        let result = panic::catch_unwind(AssertUnwindSafe(f));
        GUARDED.with(|g| g.set(outer));
        result.map_err(|_| {
            MESSAGE
                .with(|m| m.borrow_mut().take())
                .unwrap_or_else(|| "panic".to_owned())
        })
    }
}

#[cfg(not(panic = "unwind"))]
mod imp {
    pub(crate) fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
        Ok(f())
    }
}

/// Run `f`; a panic inside it is caught and returned as its message
/// (first line and source location). The caller rebuilds any state the
/// unwound code shared with later runs.
pub(crate) use imp::guarded;

#[cfg(all(test, panic = "unwind"))]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_a_message_and_later_runs_still_work() {
        let r: Result<(), String> = guarded(|| {
            let v: Vec<u8> = Vec::new();
            let i = v.len() + 3;
            let _ = v[i];
        });
        let msg = r.unwrap_err();
        assert!(msg.contains("index out of bounds"), "{msg}");
        assert!(msg.contains("guard.rs"), "{msg}");
        assert!(!msg.contains('\n'), "{msg}");
        assert_eq!(guarded(|| 7), Ok(7));
        // Nested guards: the inner one takes its own panic.
        let outer = guarded(|| guarded(|| panic!("inner\nsecond line")).unwrap_err());
        assert!(outer.unwrap().starts_with("inner ("), "nested");
    }
}
