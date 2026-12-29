//! The filter lists Blitz uses, and their compiled form.

use std::fmt;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
use thiserror::Error;

/// Returned when compiled filters cannot be used, for example after an `adblock` upgrade.
#[derive(Debug, Error)]
#[error("compiled {list} filters are unusable: {reason}")]
pub struct FilterError {
    pub list: FilterList,
    reason: String,
}

/// A filter list, named after what it blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterList {
    /// `EasyList`.
    Ads,
    /// `EasyPrivacy`.
    Trackers,
}

impl FilterList {
    /// Every list, in the order requests are checked.
    pub const ALL: [Self; 2] = [Self::Ads, Self::Trackers];

    /// Where the list is published.
    #[must_use]
    pub const fn url(self) -> &'static str {
        match self {
            Self::Ads => "https://easylist.to/easylist/easylist.txt",
            Self::Trackers => "https://easylist.to/easylist/easyprivacy.txt",
        }
    }

    pub(crate) const fn file_stem(self) -> &'static str {
        match self {
            Self::Ads => "easylist",
            Self::Trackers => "easyprivacy",
        }
    }

    pub(crate) const fn index(self) -> usize {
        self as usize
    }
}

impl fmt::Display for FilterList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ads => "ad",
            Self::Trackers => "tracker",
        })
    }
}

/// A list turned into the engine's binary form.
///
/// Compiling is slow and the engine cannot move between threads, so a background thread produces
/// these bytes and the main thread only loads them.
#[derive(Clone, PartialEq, Eq)]
pub struct CompiledList {
    pub(crate) list: FilterList,
    pub(crate) data: Vec<u8>,
}

impl CompiledList {
    /// Compile the text of a list. Lines that are not valid rules are skipped.
    #[must_use]
    pub fn compile(list: FilterList, text: String) -> Self {
        let mut rules = FilterSet::new(false);
        let options = ParseOptions {
            // Rules that hide page elements would take memory without being used.
            rule_types: RuleTypes::NetworkOnly,
            ..ParseOptions::default()
        };
        rules.add_filter_list(text, options);
        Self {
            list,
            data: Engine::new_with_filter_set(rules).serialize(),
        }
    }

    /// The list these filters came from.
    #[must_use]
    pub const fn list(&self) -> FilterList {
        self.list
    }

    pub(crate) fn engine(&self) -> Result<Engine, FilterError> {
        let mut engine = Engine::default();
        engine
            .deserialize(&self.data)
            .map_err(|error| FilterError {
                list: self.list,
                reason: error.to_string(),
            })?;
        Ok(engine)
    }
}

impl fmt::Debug for CompiledList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledList")
            .field("list", &self.list)
            .field("bytes", &self.data.len())
            .finish()
    }
}
