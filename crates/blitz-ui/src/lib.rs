//! Native browser chrome for Blitz.
//!
//! The crate knows nothing about windows or OpenGL contexts. An app feeds it input and a
//! [`UiModel`], runs the [`UiCommand`]s it returns against `blitz-runtime`, and hands it a
//! `FemtoVG` canvas to paint on. See `docs/ui.md`.

// Layout and painting code is dominated by short coordinate names and long drawing sequences.
#![allow(
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines
)]

pub mod access;
pub mod agent;
pub mod butterfly;
pub mod chat;
pub mod cursor;
pub mod expenses;
pub mod field;
mod flock;
pub mod geometry;
pub mod icons;
pub mod model;
pub mod motion;
pub mod paint;
pub mod rich;
pub mod scene;
pub mod state;
pub mod text;
pub mod theme;
pub mod voice;
mod wings;

pub use access::{access_tree, target_for_node};
pub use agent::{
    Agent, AgentCommand, AgentEvent, Approval, CursorStyle, StepState, Task, TaskFile, TaskStatus,
};
pub use blitz_runtime::blitz_config::{SearchEngine, Shortcut};
pub use chat::{ChatCommand, ChatEvent, ConnectForm, ConnectRequest, ConnectStatus, ModelInfo};
pub use cursor::{PageCursor, Roam, TRAVEL};
pub use expenses::{EXPENSES_URL, ExpensesPage};
pub use model::{
    DownloadItem, DownloadState, NEW_TAB_URL, PageDialog, PageDropdown, PageError, PageItem,
    Protection, UiModel, WindowControlsStyle, default_shortcuts,
};
pub use paint::Artwork;
pub use scene::{ContextMenu, FieldAction, MIN_WINDOW, Target};
pub use state::{
    AiNotice, AiQuote, AiStatus, Key, Message, Modifiers, PageCommand, PopoverKind, Ui, UiCommand,
    UiState, WindowCommand,
};
pub use voice::{Attachment, VoiceCommand, VoiceInput, VoicePhase};
pub use wings::warm_up;
