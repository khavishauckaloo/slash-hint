//! Decide how sure a prediction is, so that a weak one is never shown inline.
//!
//! The score says which candidate is best. Confidence says whether the best one is
//! good enough: a lone match for four typed letters is, one of forty matches for a
//! single letter is not.

use super::candidate::{Candidate, Source};
use super::ranking::{frequency, recency};

/// `rivals`: how many candidates of the same source fit equally well.
/// `typed`: how many letters of the current word are there already.
pub fn confidence(candidate: &Candidate, rivals: usize, typed: usize) -> f64 {
    let mut value = if candidate.source == Source::History || candidate.ran {
        0.45 + 0.35 * frequency(candidate.count)
            + 0.2 * recency(candidate.age)
            + 0.1 * candidate.here
    } else {
        let sure = match typed {
            0 => 0.0,
            1 => 0.5,
            2 => 0.85,
            _ => 1.0,
        };
        sure * (0.35 + 0.55 / rivals.max(1) as f64 + 0.35 * frequency(candidate.count))
    };
    if !candidate.valid {
        value *= 0.2;
    }
    rounded(value.clamp(0.0, 1.0))
}

/// Three decimals are plenty for people.
pub fn rounded(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}
