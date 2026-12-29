//! What Bolt's agents may do on web pages.
//!
//! [`tools`] turns a model's calls into [`Tool`]s, and [`rules`] says whether each act may happen,
//! needs the person's OK, or is refused. Everything a page or a model says is taken as hostile.
//! There is no window, network or engine code here.

pub mod rules;
pub mod sites;
pub mod tools;
mod words;

pub use rules::{Reason, Verdict, on_address, on_item, shown};
pub use sites::{Site, bare, named_in, site};
pub use tools::{Entry, Job, Plan, StepMark, Tool, Travel, definitions, parse, plan, start_task};
