//! Ad and tracker blocking for Blitz, built on Brave's `adblock` engine.
//!
//! The web engine asks [`ContentBlocker::check`] before every network request. [`FilterUpdater`]
//! keeps the filter lists fresh on a background thread and [`FilterStore`] keeps them on disk.
//! See `docs/adblock.md` for how the pieces connect.

mod blocker;
mod list;
mod store;
mod update;

pub use blocker::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
pub use list::{CompiledList, FilterError, FilterList};
pub use store::FilterStore;
pub use update::{FilterUpdate, FilterUpdater, HttpSource, ListSource, UpdateError};
