//! Snapshot directories removed when the run is interrupted.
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

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once};

use anyhow::{Context, Result};

/// Exit code of a run stopped by a signal.
pub const INTERRUPTED: i32 = 130;

static DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static HANDLER: Once = Once::new();

/// A private temporary directory named `ripplediff-*`, removed on drop
/// and, if the run is stopped first, by the interrupt handler.
pub struct TempDir {
    dir: tempfile::TempDir,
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
        // Held while the directory is created, so that a signal in between
        // waits for it to be registered.
        let mut dirs = registered();
        let dir = tempfile::Builder::new()
            .prefix("ripplediff-")
            .tempdir()
            .context("cannot create temporary directory")?;
        dirs.push(dir.path().to_owned());
        Ok(TempDir { dir })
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
