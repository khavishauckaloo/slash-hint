//! Give every candidate a score from 0 to 1 and put the best first.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::mem::swap;

use super::candidate::{Candidate, Source};
use crate::utils::config::Weights;

pub const DAY: f64 = 86400.0;

pub fn frequency(count: f64) -> f64 {
    1.0 - (-count / 4.0).exp()
}

pub fn recency(age: Option<f64>) -> f64 {
    age.map_or(0.0, |age| (-age.max(0.0) / (14.0 * DAY)).exp())
}

/// How often a line was accepted and dismissed.
pub type Verdicts = (f64, f64);

pub struct Ranker {
    weights: Weights,
    total: f64,
}

impl Ranker {
    pub fn new(weights: Weights) -> Ranker {
        Ranker { weights, total: weights.total() }
    }

    pub fn score(&self, candidate: &mut Candidate, (accepted, dismissed): Verdicts) -> f64 {
        let weights = &self.weights;
        let sum = weights.prefix * candidate.fits
            + weights.context * candidate.context
            + weights.frequency * frequency(candidate.count)
            + weights.recency * recency(candidate.age)
            + weights.directory * candidate.here
            + weights.completion * candidate.quality
            + weights.acceptance * (1.0 - (-accepted / 3.0).exp());
        candidate.score = sum / self.total;
        if !candidate.valid {
            candidate.score *= 0.3;
        }
        if dismissed > 0.0 {
            // Each dismissal counts against it, and accepting it later makes up for that.
            candidate.score *= 0.75_f64.powf((dismissed - accepted).max(0.0)).max(0.2);
        }
        candidate.score
    }

    /// Score, drop duplicates and sort. A duplicate keeps the better score and takes
    /// over a description the winner lacks.
    pub fn rank(
        &self,
        candidates: Vec<Candidate>,
        feedback: impl Fn(&str) -> Verdicts,
    ) -> Vec<Candidate> {
        let mut places: HashMap<String, usize> = HashMap::with_capacity(candidates.len());
        let mut best: Vec<Candidate> = Vec::with_capacity(candidates.len());
        for mut candidate in candidates {
            let verdicts = feedback(candidate.key());
            self.score(&mut candidate, verdicts);
            match places.entry(candidate.key().to_owned()) {
                Entry::Vacant(place) => {
                    place.insert(best.len());
                    best.push(candidate);
                }
                Entry::Occupied(place) => merge(&mut best[*place.get()], candidate),
            }
        }
        best.sort_by(order);
        best
    }
}

pub fn order(one: &Candidate, two: &Candidate) -> Ordering {
    let size = |c: &Candidate| c.text.chars().count();
    two.score
        .total_cmp(&one.score)
        .then_with(|| size(one).cmp(&size(two)))
        .then_with(|| one.text.cmp(&two.text))
}

fn merge(keep: &mut Candidate, mut drop: Candidate) {
    if drop.score > keep.score {
        swap(keep, &mut drop);
    }
    if keep.source == Source::History && drop.source != Source::History {
        // The same line twice: "script.py, a file" says more than the whole past
        // command does, and it inherits the better score.
        swap(keep, &mut drop);
        keep.score = keep.score.max(drop.score);
        keep.valid &= drop.valid;
        keep.count = keep.count.max(drop.count);
        keep.age = drop.age;
        keep.here = keep.here.max(drop.here);
        keep.ran = true;
    } else if keep.source == Source::Shell {
        // Xorez Hint knows it is a file; the shell only said it fits.
        swap(keep, &mut drop);
        keep.score = keep.score.max(drop.score);
    }
    if keep.description.is_empty() {
        keep.description = drop.description;
    }
}
