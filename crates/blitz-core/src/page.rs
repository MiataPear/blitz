//! Words for web pages, shared by the engine and the agents: items, readings, requests and answers.

use crate::TabId;

/// Names one [`PageRequest`], so its answer can be matched to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(pub u64);

/// Names a load that Blitz is holding until it is allowed or cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeldId(pub u64);

/// Names a dropdown or pop-up that is waiting for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ControlId(pub u64);

/// An item on a page. `document` changes with every new page, so old numbers stop working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ItemRef {
    pub document: u64,
    pub number: u32,
}

/// Where something is, in logical pixels from the page's top left.
#[derive(Debug, Clone, PartialEq)]
pub struct PageRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// What sort of thing an [`Item`] is.
#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    Link,
    Button,
    Field,
    Area,
    Checkbox,
    Radio,
    Dropdown,
    Other,
}

/// Whether using an item sends a form, and what sort.
#[derive(Debug, Clone, PartialEq)]
pub enum Submits {
    No,
    Search,
    Form,
}

/// Something on a page that can be acted on.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub at: ItemRef,
    pub kind: ItemKind,
    pub name: String,
    /// Visible text when it differs from `name` (for example, `aria-label` vs button text).
    pub visible_name: Option<String>,
    /// Whether `name` or `visible_name` was cut short before reaching Blitz.
    pub name_truncated: bool,
    /// `None` for secret fields.
    pub value: Option<String>,
    pub options: Vec<String>,
    pub secret: bool,
    pub submits: Submits,
    /// Where a link leads.
    pub destination: Option<String>,
}

/// What a decision was based on. An action runs only if this is still true.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub item: Item,
    pub form: Vec<(String, String)>,
    /// Where the item's form submits, without `?` or `#`, if it is in a form.
    pub form_action: Option<String>,
}

/// One part of a page, as text with its items.
#[derive(Debug, Clone, PartialEq)]
pub struct PageReading {
    pub document: u64,
    /// Empty if it is not certain that the page is from there.
    pub url: String,
    pub title: String,
    /// Items appear in place, as `[12 button] Save`.
    pub text: String,
    pub items: Vec<Item>,
    /// Where to read from next, if there is more.
    pub next: Option<usize>,
    pub hidden_frames: Vec<String>,
}

/// A key that can be pressed on an item.
#[derive(Debug, Clone, PartialEq)]
pub enum PageKey {
    Enter,
    Tab,
    Escape,
    Space,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Something to do to an item.
#[derive(Debug, Clone, PartialEq)]
pub enum PageAction {
    Click,
    Type {
        text: String,
        replace: bool,
    },
    Choose(String),
    Press(PageKey),
    /// In screens; negative goes up.
    Scroll {
        down: f32,
    },
}

/// Something asked of the page in a tab.
#[derive(Debug, Clone, PartialEq)]
pub enum PageRequest {
    Read { from: usize },
    Find(String),
    Locate(ItemRef),
    Act { seen: Seen, action: PageAction },
    ScrollPage { down: f32 },
}

/// The page's reply to a [`PageRequest`].
#[derive(Debug, Clone, PartialEq)]
pub enum PageAnswer {
    Read(PageReading),
    Found(Vec<Item>),
    Located { seen: Seen, rect: PageRect },
    Acted,
    Failed(PageFailure),
}

/// Why a [`PageRequest`] could not be carried out.
#[derive(Debug, Clone, PartialEq)]
pub enum PageFailure {
    Asleep,
    NotReady,
    Gone,
    Changed,
    Hidden,
    Covered(String),
    NoSuchOption,
    Secret,
    Broken,
}

/// The kind of load being held. `url` is the whole address, or empty if it isn't known: after a
/// redirect the engine can't tell where the load goes.
#[derive(Debug, Clone, PartialEq)]
pub enum HeldWhat {
    Page { url: String },
    Submission { url: String },
}

/// Which pop-up a page raised.
#[derive(Debug, Clone, PartialEq)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt { value: String },
}

/// The longest message or suggested answer of a pop-up that is shown, in characters. A page decides
/// how long it is.
pub const MAX_DIALOG_CHARS: usize = 1_000;

/// A page's words, cut short and without anything that could rearrange what is around them.
#[must_use]
pub fn plain_words(text: &str, most: usize) -> String {
    text.chars()
        .filter_map(|c| match c {
            // Line and paragraph separators.
            '\n' | '\u{85}' | '\u{2028}' | '\u{2029}' => Some('\n'),
            '\t' => Some(' '),
            // Marks that change the direction of text.
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => None,
            _ if c.is_control() => None,
            _ => Some(c),
        })
        .take(most)
        .collect()
}

/// The reply to a pop-up.
#[derive(Debug, Clone, PartialEq)]
pub enum DialogAnswer {
    Ok(Option<String>),
    Cancel,
}

/// One entry in a dropdown.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub id: usize,
    pub label: String,
    pub group: Option<String>,
    pub enabled: bool,
}

/// Something the engine has to tell the app about a page.
#[derive(Debug, Clone, PartialEq)]
pub enum PageNews {
    Answer {
        tab: TabId,
        request: RequestId,
        answer: PageAnswer,
    },
    /// An agent's mouse is about to press this item, in the middle of `rect`.
    Pressing {
        tab: TabId,
        item: ItemRef,
        rect: PageRect,
    },
    Held {
        tab: TabId,
        id: HeldId,
        what: HeldWhat,
    },
    Dialog {
        tab: TabId,
        id: ControlId,
        /// The host that asks, with its port if that is unusual. Empty if there is none, or if it is
        /// not certain.
        site: String,
        kind: DialogKind,
        message: String,
    },
    Dropdown {
        tab: TabId,
        id: ControlId,
        at: PageRect,
        choices: Vec<Choice>,
        chosen: Vec<usize>,
        several: bool,
    },
    ControlGone {
        tab: TabId,
        id: ControlId,
    },
    Opened {
        tab: TabId,
        opener: TabId,
    },
}

#[cfg(test)]
mod tests {
    use super::plain_words;

    #[test]
    fn words_of_a_page_are_only_words() {
        assert_eq!(
            plain_words("\u{202e}kO\u{202c}\u{7}\ta\r\u{2028}b\u{85}c", 100),
            "kO a\nb\nc"
        );
        assert_eq!(plain_words("\u{200f}\u{2066}\u{61c}\0", 100), "");
        assert_eq!(plain_words(&"é".repeat(5_000), 1_000), "é".repeat(1_000));
    }
}
