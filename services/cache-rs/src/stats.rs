//! How often Mint answered from what it keeps, for the Health page.
//!
//! Counts are for the whole process and by plain name ("Artists", "Pictures"). [`take`] hands them over
//! and starts again at zero, so whoever saves them adds them up.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
};

#[derive(Clone, Copy, Debug)]
pub enum Outcome {
    /// Answered from here.
    Hit,
    /// Answered from here at once, while a newer copy was fetched.
    Stale,
    /// Had to be fetched first.
    Miss,
    /// Had to be fetched, and that didn't work.
    Failed,
    /// Fetched again in the background because people use it.
    Refreshed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub hits: i64,
    pub stale: i64,
    pub misses: i64,
    pub failed: i64,
    pub refreshed: i64,
}

static COUNTS: Mutex<BTreeMap<&'static str, Counts>> = Mutex::new(BTreeMap::new());

fn counts() -> MutexGuard<'static, BTreeMap<&'static str, Counts>> {
    COUNTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn count(name: &'static str, outcome: Outcome) {
    let mut counts = counts();
    let entry = counts.entry(name).or_default();
    match outcome {
        Outcome::Hit => entry.hits += 1,
        Outcome::Stale => entry.stale += 1,
        Outcome::Miss => entry.misses += 1,
        Outcome::Failed => entry.failed += 1,
        Outcome::Refreshed => entry.refreshed += 1,
    }
}

/// Everything counted since the last call.
pub fn take() -> BTreeMap<&'static str, Counts> {
    std::mem::take(&mut counts())
}

/// Puts back what couldn't be saved.
pub fn put_back(unsaved: BTreeMap<&'static str, Counts>) {
    let mut counts = counts();
    for (name, more) in unsaved {
        let entry = counts.entry(name).or_default();
        entry.hits += more.hits;
        entry.stale += more.stale;
        entry.misses += more.misses;
        entry.failed += more.failed;
        entry.refreshed += more.refreshed;
    }
}
