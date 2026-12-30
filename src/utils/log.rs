//! Log to stderr, which systemd keeps in the journal.
//!
//! What you type is never logged. Code that handles command text logs counts and
//! kinds of errors, not the text.

use std::sync::atomic::{AtomicBool, Ordering};

static VERBOSE: AtomicBool = AtomicBool::new(false);

pub fn setup(verbose: bool) {
    VERBOSE.store(verbose, Ordering::Relaxed);
}

pub fn verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

#[macro_export]
macro_rules! info {
    ($($part:tt)*) => { eprintln!("INFO {}", format_args!($($part)*)) };
}

#[macro_export]
macro_rules! warning {
    ($($part:tt)*) => { eprintln!("WARNING {}", format_args!($($part)*)) };
}

#[macro_export]
macro_rules! debug {
    ($($part:tt)*) => {
        if $crate::utils::log::verbose() { eprintln!("DEBUG {}", format_args!($($part)*)) }
    };
}
