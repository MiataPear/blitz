//! Core browser domain logic: bounded memory caches and automatic tab hibernation.

pub mod cache;
pub mod page;
pub mod secrets;
pub mod tabs;

pub use cache::{BoundedCache, MemoryFootprint};
pub use tabs::{AddressState, Tab, TabActivation, TabId, TabManager, TabPolicy, TabState};
