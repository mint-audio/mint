//! Songs for imports from plugins that bring music of their own. The API knows those plugins and
//! mintd introduces the two, so nothing here depends on either.

use std::fs::File;

use anyhow::Result;
use futures_util::future::BoxFuture;
use mint_plugin::download::ProgressFn;
use sqlx::{Postgres, Transaction};

use super::offers::{Outcome, Plan, Wanted};

/// A song that a plugin has and Mint could add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub seconds: i32,
    pub explicit: bool,
    pub thumbnail_url: Option<String>,
}

/// What the plugins had for some words: the first plugin's songs first, the best ones first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offers {
    pub songs: Vec<Offer>,
    /// How many plugins answered, and how many didn't.
    pub answered: usize,
    pub failed: usize,
}

/// A whole file from a source, not yet looked at. It has no name on the disk.
pub struct Supplied {
    pub file: File,
    pub bytes: u64,
    /// Until the first byte and from there to the last.
    pub start_ms: u64,
    pub fetch_ms: u64,
}

pub trait Suppliers: Send + Sync {
    /// Whether there is a plugin that could supply a song.
    fn any(&self) -> BoxFuture<'_, bool>;

    fn search<'a>(&'a self, words: &'a str) -> BoxFuture<'a, Offers>;

    /// Puts a song into the member's library as part of `tx` and gives its track. None when it
    /// can't be had any more.
    fn admit<'a>(
        &'a self,
        tx: &'a mut Transaction<'_, Postgres>,
        member_id: &'a str,
        offer: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>>>;

    /// Starts fetching what was admitted, once its transaction is through.
    fn fetch(&self);

    /// Asks the other sources whether they have the song. None when there is nothing to choose
    /// from, which takes no time.
    fn compare<'a>(&'a self, _: &'a Wanted) -> BoxFuture<'a, Option<Plan>> {
        Box::pin(async { None })
    }

    /// Fetches one of the plan's offers. The reason of a failure is for administrators.
    fn download<'a>(&'a self, _: &'a Wanted, _: &'a Plan, _: usize, _: ProgressFn) -> BoxFuture<'a, Result<Supplied, String>> {
        Box::pin(async { Err("Nothing supplies songs here.".to_owned()) })
    }

    /// Writes down how it went, for the figures and for "Why this one?".
    fn settled<'a>(&'a self, _: Outcome<'a>) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}
