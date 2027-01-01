//! Xorez Hint: command suggestions for the terminal you already use.
//!
//! ARCHITECTURE.md explains how the parts fit together.

pub mod cli;
pub mod communication;
pub mod core;
pub mod doctor;
pub mod integrations;
pub mod migrate;
pub mod sources;
pub mod storage;
pub mod ui;
pub mod utils;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Save what the tests have measured, before another program takes this one's place.
#[cfg(coverage)]
pub fn keep_coverage() {
    unsafe extern "C" {
        fn __llvm_profile_write_file() -> i32;
    }
    // SAFETY: it only writes the counters to a file.
    unsafe { __llvm_profile_write_file() };
}
