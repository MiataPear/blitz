//! What Bolt's agents may do on web pages.
//!
//! [`tools`] turns a model's calls into [`Tool`]s, and [`rules`] says whether each act may happen,
//! needs the person's OK, or is refused. [`Task`] runs the agents: it takes [`Input`]s and answers
//! with [`Output`]s. Everything a page or a model says is taken as hostile.
//! There is no window, network or engine code here.

mod card;
mod names;
pub mod rules;
pub mod sites;
pub mod talk;
pub mod task;
pub mod tools;
mod turn;
mod words;

pub use rules::{Reason, Verdict, on_address, on_item, on_item_on_page, shown};
pub use sites::{Site, bare, named_in, site};
pub use task::{Browse, Call, Input, Output, Roam, Setup, Shown, TabInfo, Task};
pub use tools::{Entry, Job, Plan, StepMark, Tool, Travel, definitions, parse, plan, start_task};
