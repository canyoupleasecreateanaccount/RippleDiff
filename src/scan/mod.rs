//! Scans of every file a change touches, not only the Python the rest of
//! the analysis reads: secrets on the lines it adds (`secrets`) and the
//! deployment configuration it changes in YAML (`config`).

pub mod config;
pub mod secrets;
