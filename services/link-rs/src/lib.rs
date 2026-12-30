//! The part of the plugin system that is the same in every Apothecary app. A plugin with `"does": ["link"]`
//! hears what happens in the app and does things in it; README.md has the wire format.
//!
//! This is the app's side. The app names what can happen and what can be done ([`Offers`]), says what happened
//! ([`Link::emit`]) and does what a plugin asks ([`Host::act`]). Everything between is here: which plugin may what,
//! keeping events until they arrive, and never doing one thing twice.
//!
//! **This folder is a copy.** It is the same in every app and comes from Vine (`services/link-rs`). Change it there,
//! then run Vine's `scripts/share-link.sh`. If you can't open Vine's repository, tell this app's what is wrong.

#[cfg(feature = "fake")]
pub mod fake;
mod host;
mod keep;
mod wire;

pub use host::{Answer, Host, Link, Options, Program, Programs, Status};
pub use wire::*;
