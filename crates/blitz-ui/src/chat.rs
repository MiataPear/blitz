//! What the panel and Bolt's model say to each other, and the form that connects them.

use std::fmt;

use blitz_runtime::blitz_core::TabId;

use crate::field::TextField;
use crate::model::UiModel;

/// The connection in use, as far as the interface needs to know.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelInfo {
    pub address: String,
    pub model: String,
    pub has_key: bool,
    /// Every model the server offers. Empty until it has been asked, or if it doesn't say.
    pub models: Vec<String>,
}

/// What people typed into the connect form.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectRequest {
    pub address: String,
    pub model: String,
    /// Empty for servers that need none, or to keep the saved one.
    pub key: String,
    /// An empty key means the saved one.
    pub keep_key: bool,
}

impl fmt::Debug for ConnectRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectRequest")
            .field("address", &self.address)
            .field("model", &self.model)
            .field("has_key", &!self.key.is_empty())
            .field("keep_key", &self.keep_key)
            .finish()
    }
}

/// Requests for whoever talks to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatCommand {
    Connect(ConnectRequest),
    CancelConnect,
    Disconnect,
    ListModels,
    UseModel(String),
    Ask {
        text: String,
        tabs: Vec<TabId>,
    },
    /// Ask again for a reply to the last message.
    Retry,
    Stop,
    /// Put the current chat away and start an empty one.
    New,
    /// Go back to a saved chat. The answer is [`crate::Ui::open_chat`].
    Open(i64),
    /// Delete a saved chat for good.
    Delete(i64),
}

/// News from whoever talks to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    Connected,
    ConnectFailed(String),
    /// More of the reply.
    Text(String),
    Finished,
    Failed {
        title: String,
        detail: String,
        /// Trying again only helps once the connection is changed.
        needs_edit: bool,
    },
}

/// How a try at connecting is going.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ConnectStatus {
    #[default]
    Idle,
    Checking,
    Failed(String),
}

/// The connect form.
#[derive(Clone, Default)]
pub struct ConnectForm {
    pub address: TextField,
    pub key: TextField,
    pub model: TextField,
    pub status: ConnectStatus,
    /// Shown to change a connection that already works.
    pub editing: bool,
}

impl fmt::Debug for ConnectForm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectForm")
            .field("address", &self.address.text())
            .field("model", &self.model.text())
            .field("has_key", &!self.key.text().is_empty())
            .field("status", &self.status)
            .field("editing", &self.editing)
            .finish()
    }
}

impl ConnectForm {
    /// Whether the form takes the place of the chat.
    #[must_use]
    pub const fn is_shown(&self, model: &UiModel) -> bool {
        !model.ai_connected || self.editing
    }

    #[must_use]
    pub fn is_checking(&self) -> bool {
        self.status == ConnectStatus::Checking
    }
}
