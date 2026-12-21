//! Snapshot directories removed when the run is interrupted, and those of
//! runs that died.
//!
//! A signal that stops the process (SIGINT, SIGTERM or SIGHUP; Ctrl-C or
//! Ctrl-Break on Windows) runs no destructors, so without this every run
//! stopped by Ctrl-C, `timeout` or a cancelled CI job would leave a copy of
//! the `.py` files of each commit it read in the temporary directory. The
//! handler, installed with the first directory, removes the directories
//! still registered and exits with [`INTERRUPTED`]. Files are written into
//! them under the same lock, which the handler keeps until the process
//! ends: a write in progress finishes first, and none starts after the
//! removal to make the directory again.
//!
//! A run the system kills outright (out of memory, `SIGKILL`) leaves its
//! directories behind. Each run holds a lock on a file in each of its
//! directories for as long as it lives, and the system releases it when
//! the process ends, however it ends. The first directory a run makes
//! removes the `ripplediff-*` directories whose lock nobody holds.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::Duration;

use anyhow::{Context, Result};

/// Exit code of a run stopped by a signal.
pub const INTERRUPTED: i32 = 130;

/// The file a run holds locked in each of its directories.
const LOCK: &str = ".ripplediff-lock";
/// Where the lock file is made and locked before it gets its name, so that
/// a run looking for dead directories never finds it unlocked.
const NEW_LOCK: &str = ".ripplediff-lock.new";
/// A directory without a lock file this old is removed too: one from a
/// version before the lock, or one whose run could not lock (a file system
/// without locks). Younger ones may be still being made.
const UNLOCKED_AGE: Duration = Duration::from_secs(24 * 3600);

static DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static HANDLER: Once = Once::new();
static SWEEP: Once = Once::new();

/// A private temporary directory named `ripplediff-*`, removed on drop
/// and, if the run is stopped first, by the interrupt handler.
pub struct TempDir {
    dir: tempfile::TempDir,
    /// Locked while the run lives (see [`LOCK`]).
    _lock: Option<File>,
}

impl TempDir {
    pub fn new() -> Result<TempDir> {
        HANDLER.call_once(|| {
            // Fails only when the program already has a handler of its own,
            // which then decides what happens; the directories are still
            // removed on drop.
            let _ = ctrlc::set_handler(|| {
                let dirs = registered();
                for dir in dirs.iter() {
                    let _ = std::fs::remove_dir_all(dir);
                }
                std::process::exit(INTERRUPTED);
            });
        });
        SWEEP.call_once(|| {
            remove_dead(&std::env::temp_dir());
        });
        // Held while the directory is created, so that a signal in between
        // waits for it to be registered.
        let mut dirs = registered();
        let dir = tempfile::Builder::new()
            .prefix("ripplediff-")
            .tempdir()
            .context("cannot create temporary directory")?;
        dirs.push(dir.path().to_owned());
        let lock = hold_lock(dir.path());
        Ok(TempDir { dir, _lock: lock })
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Writes `content` at `rel` (a checked relative path), making the
    /// directories on the way.
    pub fn write(&self, rel: &Path, content: &[u8]) -> std::io::Result<()> {
        let _dirs = registered();
        let target = self.dir.path().join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(target, content)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        registered().retain(|d| d != self.dir.path());
    }
}

fn registered() -> MutexGuard<'static, Vec<PathBuf>> {
    DIRS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Locks a new file in `dir` and names it [`LOCK`]: it is locked before
/// anyone can find it. `None` where the file system has no locks.
fn hold_lock(dir: &Path) -> Option<File> {
    let new = dir.join(NEW_LOCK);
    let held = File::create(&new)
        .ok()
        .filter(|f| f.lock().is_ok())
        .filter(|_| std::fs::rename(&new, dir.join(LOCK)).is_ok());
    if held.is_none() {
        let _ = std::fs::remove_file(&new);
    }
    held
}

/// Removes the `ripplediff-*` directories in `tmp` of runs that ended
/// without removing them: their lock is free, or, without a lock, they are
/// older than [`UNLOCKED_AGE`]. Gives the number removed. A directory of
/// another user, or one whose lock cannot be tried, is left alone.
pub fn remove_dead(tmp: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("ripplediff-") {
            continue;
        }
        // Not a symbolic link: `file_type` does not follow it.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = entry.path();
        let dead = match File::open(dir.join(LOCK)) {
            // Free: the run that held it has ended. The lock taken here is
            // released when the file is closed.
            Ok(f) => f.try_lock().is_ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > UNLOCKED_AGE),
            Err(_) => false,
        };
        if dead && std::fs::remove_dir_all(&dir).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_of_ended_runs_are_removed_and_live_ones_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let d = tmp.path().join(name);
            std::fs::create_dir(&d).unwrap();
            std::fs::write(d.join("m.py"), b"x = 1\n").unwrap();
            d
        };
        // A live run: its lock is held.
        let live = make("ripplediff-live");
        let held = hold_lock(&live).expect("locks work on the test file system");
        // An ended run: its lock file is there and free.
        let ended = make("ripplediff-ended");
        drop(hold_lock(&ended));
        // A directory being made: no lock file yet, and new.
        let young = make("ripplediff-young");
        // Not a run's directory.
        let other = make("other-dir");
        // A process another test starts holds a copy of every open file
        // between its fork and its exec, locks included: an ended run's
        // directory goes once that copy is closed.
        let sweep = |gone: &std::path::Path| {
            let mut removed = 0;
            for _ in 0..200 {
                removed += remove_dead(tmp.path());
                if !gone.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            removed
        };
        assert_eq!(sweep(&ended), 1);
        assert!(live.exists() && young.exists() && other.exists());
        assert!(!ended.exists());
        drop(held);
        assert_eq!(sweep(&live), 1);
        assert!(!live.exists() && young.exists());
    }
}
