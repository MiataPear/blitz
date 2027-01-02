//! How an agent's click or key reaches an item, for every engine: which step comes when, and what the
//! page script is asked in between. An engine only runs the scripts and sends the input.

use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_core::page::{
    ItemKind, ItemRef, PageAction, PageAnswer, PageFailure, PageKey, PageRect, PageRequest,
    RequestId, Seen,
};
use serde_json::{Value, json};

use crate::page;

/// How long an item has to keep the keyboard before a key or text goes there. A page often moves
/// it a moment after getting it.
pub const KEYBOARD_REST: Duration = Duration::from_millis(50);

/// Input on its way to an item. It takes several steps, and the page has its say after each.
pub struct Act {
    pub tab: TabId,
    pub request: RequestId,
    /// What the item has to look like, for the page script.
    pub seen: Value,
    pub action: PageAction,
    pub step: Step,
    /// Where the mouse goes, in logical pixels from the top left.
    pub point: (f32, f32),
    /// The box of the item that is pressed there.
    pub item: ItemRef,
    pub rect: PageRect,
    /// The size of the web view, in the same.
    pub view: (f32, f32),
    /// What to type, once the script has said.
    pub text: String,
    /// Whether the mouse button is down.
    pub holding: bool,
    /// When [`Step::Rest`] is over.
    pub rests_until: Option<Instant>,
}

/// What an [`Act`] waits for: an answer from the page script, or a page to have handled input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The script finds where to click.
    Target,
    Move,
    /// The script checks the item under the mouse, and sets a guard.
    Aim,
    Down,
    /// The script checks that the mouse went down on the item.
    Pressed,
    Up,
    /// The script tells whether the click was for the item.
    Clicked,
    /// The script puts the cursor in the field.
    Select,
    Commit,
    /// The script reads the field back.
    Typed,
    /// The script gives the item keyboard focus.
    Focus,
    /// The script checks that the item has kept the keyboard.
    Ready,
    /// Nothing is done for [`KEYBOARD_REST`].
    Rest,
    /// The script checks that once more, right before a key or text goes there.
    StillReady,
    Key,
    /// The script tells whether the key was for the item.
    Keyed,
    KeyUp,
}

/// Real input for a page. Places are in logical pixels from the web view's top left.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Move((f32, f32)),
    Down((f32, f32)),
    Up((f32, f32)),
    Text(String),
    KeyDown(PageKey),
    KeyUp(PageKey),
}

/// How a [`PageRequest`] is carried out.
pub enum Ask {
    /// By this call to the page script.
    Script(&'static str, Value),
    /// By real input, which takes an [`Act`].
    Input(Seen, PageAction),
}

pub fn ask(what: &PageRequest) -> Ask {
    let fresh = page::fresh_document();
    let (call, argument) = match what {
        PageRequest::Read { from } => ("read", json!({ "fresh": fresh, "from": from })),
        PageRequest::Find(text) => ("find", json!({ "fresh": fresh, "text": text })),
        PageRequest::Locate(at) => (
            "locate",
            json!({ "document": at.document, "number": at.number }),
        ),
        PageRequest::Act { seen, action } => match action {
            PageAction::Choose(option) => (
                "choose",
                json!({ "seen": page::seen(seen), "option": option }),
            ),
            PageAction::Scroll { down } => {
                ("scroll", json!({ "seen": page::seen(seen), "down": down }))
            }
            PageAction::Click | PageAction::Type { .. } | PageAction::Press(_) => {
                let action = typable(action.clone(), &seen.item.kind);
                return Ask::Input(seen.clone(), action);
            }
        },
        PageRequest::ScrollPage { down } => ("scrollPage", json!({ "down": down })),
    };
    Ask::Script(call, argument)
}

impl Step {
    /// Whether this step's input is what carries `action` out.
    pub fn is_last_input(self, action: &PageAction) -> bool {
        match self {
            Self::Up => *action == PageAction::Click,
            Self::Commit | Self::Key => true,
            _ => false,
        }
    }
}

impl Act {
    pub fn new(
        tab: TabId,
        request: RequestId,
        seen: &Seen,
        action: PageAction,
        view: (f32, f32),
    ) -> Self {
        Self {
            tab,
            request,
            seen: page::seen(seen),
            step: match action {
                PageAction::Press(_) => Step::Focus,
                _ => Step::Target,
            },
            action,
            item: seen.item.at,
            point: (0.0, 0.0),
            rect: PageRect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            view,
            text: String::new(),
            holding: false,
            rests_until: None,
        }
    }

    /// The input that the current step sends, or `None` if it asks the script something.
    pub fn input(&self) -> Option<Input> {
        Some(match (self.step, &self.action) {
            (Step::Move, _) => Input::Move(self.point),
            (Step::Down, _) => Input::Down(self.point),
            (Step::Up, _) => Input::Up(self.point),
            (Step::Commit, _) => Input::Text(self.text.clone()),
            (Step::Key, PageAction::Press(key)) => Input::KeyDown(key.clone()),
            (Step::KeyUp, PageAction::Press(key)) => Input::KeyUp(key.clone()),
            _ => return None,
        })
    }

    /// The call that the current step makes to the page script.
    pub fn script(&self) -> (&'static str, Value) {
        let seen = &self.seen;
        let (text, replace) = match &self.action {
            PageAction::Type { text, replace } => (text.as_str(), *replace),
            _ => ("", false),
        };
        let action = match self.action {
            PageAction::Type { .. } => "type",
            _ => "click",
        };
        let point = json!({ "x": self.point.0, "y": self.point.1 });
        let act = self.request.0;
        match self.step {
            Step::Target => ("target", json!({ "seen": seen, "action": action })),
            Step::Aim => (
                "aim",
                json!({ "act": act, "seen": seen, "action": action, "point": point }),
            ),
            Step::Pressed => (
                "pressed",
                json!({ "seen": seen, "action": action, "point": point }),
            ),
            Step::Select => (
                "select",
                json!({ "act": act, "seen": seen, "text": text, "replace": replace }),
            ),
            Step::Typed => (
                "typed",
                json!({
                    "document": seen["document"], "number": seen["number"],
                    "text": text, "replace": replace,
                }),
            ),
            Step::Focus => ("focus", json!({ "act": act, "seen": seen })),
            Step::Ready | Step::StillReady => ("ready", json!({ "seen": seen, "action": action })),
            _ => ("landed", json!({ "document": seen["document"] })),
        }
    }

    /// The step after a script has answered, or `None` when all is done.
    pub fn after_script(
        &mut self,
        result: Result<Value, PageFailure>,
    ) -> Result<Option<Step>, PageFailure> {
        let value = match result {
            Ok(value) => value,
            Err(why) => return self.after_failure(why),
        };
        Ok(match self.step {
            Step::Target => {
                (self.point, self.rect) = page::target(&value, self.view)?;
                Some(Step::Move)
            }
            Step::Aim => Some(Step::Down),
            Step::Pressed => Some(Step::Up),
            Step::Clicked if self.action != PageAction::Click => Some(Step::Select),
            Step::Select => {
                self.text = page::typed(&value)?;
                Some(Step::Ready)
            }
            Step::Focus => Some(Step::Ready),
            Step::Ready => Some(Step::Rest),
            Step::StillReady if matches!(self.action, PageAction::Press(_)) => Some(Step::Key),
            Step::StillReady => Some(Step::Commit),
            Step::Keyed => Some(Step::KeyUp),
            _ => None,
        })
    }

    pub fn has_rested(&self, now: Instant) -> bool {
        self.step == Step::Rest && self.rests_until.is_some_and(|until| now >= until)
    }

    /// What it means that a script has failed. After the last input, only the page saying that it
    /// went wrong counts: often it can't say more because of that input.
    pub fn after_failure(&self, why: PageFailure) -> Result<Option<Step>, PageFailure> {
        let is_wrong = match self.step {
            Step::Clicked if self.action != PageAction::Click => true,
            Step::Clicked | Step::Keyed => why == PageFailure::Changed,
            Step::Typed => matches!(why, PageFailure::Changed | PageFailure::Broken),
            _ => true,
        };
        match why {
            _ if !is_wrong => Ok(None),
            // The item was there a moment ago.
            PageFailure::Gone if !matches!(self.step, Step::Target | Step::Focus) => {
                Err(PageFailure::Changed)
            }
            why => Err(why),
        }
    }

    /// The step after a page has handled input, or `None` when all is done.
    pub fn after_input(&self) -> Result<Option<Step>, PageFailure> {
        Ok(Some(match self.step {
            Step::Move => Step::Aim,
            Step::Down => Step::Pressed,
            Step::Up => Step::Clicked,
            Step::Commit => Step::Typed,
            Step::Key => Step::Keyed,
            Step::KeyUp => return Ok(None),
            _ => return Err(PageFailure::Broken),
        }))
    }
}

/// Whether an action makes sense for what was seen.
pub fn check_action(seen: &Seen, action: &PageAction) -> Result<(), PageFailure> {
    let kind = &seen.item.kind;
    match action {
        PageAction::Scroll { .. } => Ok(()),
        _ if seen.item.secret => Err(PageFailure::Secret),
        PageAction::Type { .. } if !matches!(kind, ItemKind::Field | ItemKind::Area) => {
            Err(PageFailure::Broken)
        }
        PageAction::Choose(_) if *kind != ItemKind::Dropdown => Err(PageFailure::Broken),
        // Only people open a dropdown's list; `Choose` picks without one.
        PageAction::Click | PageAction::Press(_) if *kind == ItemKind::Dropdown => {
            Err(PageFailure::Broken)
        }
        _ => Ok(()),
    }
}

/// What to type, with line breaks as the item takes them: a field holds one line.
pub fn typable(action: PageAction, kind: &ItemKind) -> PageAction {
    match action {
        PageAction::Type { text, replace } => {
            let text = if *kind == ItemKind::Field {
                text.replace(['\r', '\n'], "")
            } else {
                text.replace("\r\n", "\n").replace('\r', "\n")
            };
            PageAction::Type { text, replace }
        }
        other => other,
    }
}

/// Check what the page script returned for `what`.
pub fn page_answer(what: &PageRequest, value: &Value) -> Result<PageAnswer, PageFailure> {
    match what {
        PageRequest::Read { .. } => page::reading(value).map(PageAnswer::Read),
        PageRequest::Find(_) => page::found(value).map(PageAnswer::Found),
        PageRequest::Locate(at) => {
            let (seen, rect) = page::located(value)?;
            // A page could answer with another item than the one asked for.
            if seen.item.at == *at {
                Ok(PageAnswer::Located { seen, rect })
            } else {
                Err(PageFailure::Broken)
            }
        }
        PageRequest::Act { .. } | PageRequest::ScrollPage { .. } => Ok(PageAnswer::Acted),
    }
}
