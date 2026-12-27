//! RippleDiff: behavioral diff of two Git commits.
//!
//! With the default `cli` feature: immutable snapshots, call graph and
//! value flow, scenario simulation, `analysis.json` and `report.html`.
//! Without it, the library builds for wasm32 and simulates scenarios on a
//! slice bundle embedded in the report. Static analysis never imports or
//! executes the analyzed code.
#![cfg_attr(not(feature = "cli"), allow(dead_code, unused_imports))]

pub mod analysis;
#[cfg(feature = "cli")]
pub mod cli;
pub mod diff;
pub mod error;
pub mod fast;
#[cfg(feature = "cli")]
pub mod git;
pub mod languages;
pub mod model;
#[cfg(feature = "cli")]
pub mod report;
#[cfg(feature = "cli")]
pub mod scan;
pub mod simulation;

#[cfg(feature = "cli")]
pub use cli::*;
