//! The words on the cards that ask the person for an OK.
//!
//! Names and values come from pages, so each goes through [`quoted`] or [`shown`]: a page must not
//! be able to write a card of its own.

use blitz_core::page::{HeldWhat, Item, ItemKind, PageAction, PageKey, Seen, Submits};

use crate::rules::{Reason, shown};
use crate::task::Shown;
use crate::words::is_nameless;

const MAX_NAME: usize = 80;
const MAX_VALUE: usize = 200;
const MAX_ADDRESS: usize = 200;
const MAX_FIELDS: usize = 12;

fn card(title: String, detail: &[String]) -> Shown {
    Shown::Approval {
        title,
        detail: detail.join("\n"),
        confirm: "Allow".to_string(),
    }
}

/// A page's or model's words in quotation marks, which they can't close themselves.
pub(crate) fn quoted(text: &str, most: usize) -> String {
    let text = shown(text, most).replace(
        [
            '“', '”', '„', '‟', '"', '«', '»', '❝', '❞', '〝', '〞', '＂',
        ],
        "'",
    );
    format!("“{text}”")
}

fn item_name(item: &Item) -> String {
    if !is_nameless(&item.name) {
        return quoted(&item.name, MAX_NAME);
    }
    let kind = match item.kind {
        ItemKind::Link => "link",
        ItemKind::Button => "button",
        ItemKind::Field | ItemKind::Area => "field",
        ItemKind::Checkbox => "checkbox",
        ItemKind::Radio => "option",
        ItemKind::Dropdown => "list",
        ItemKind::Other => "item",
    };
    format!("a {kind} without a name")
}

const fn key_name(key: &PageKey) -> &'static str {
    match key {
        PageKey::Enter => "Enter",
        PageKey::Tab => "Tab",
        PageKey::Escape => "Escape",
        PageKey::Space => "Space",
        PageKey::Backspace => "Backspace",
        PageKey::Up => "Up",
        PageKey::Down => "Down",
        PageKey::Left => "Left",
        PageKey::Right => "Right",
        PageKey::PageUp => "Page Up",
        PageKey::PageDown => "Page Down",
        PageKey::Home => "Home",
        PageKey::End => "End",
    }
}

/// What an action does, in its plain form and as something going on.
pub(crate) fn deed(item: &Item, action: &PageAction) -> (String, String) {
    let name = item_name(item);
    let (now, going, rest) = match action {
        PageAction::Click => ("click", "Clicking", name),
        PageAction::Type { .. } => ("type in", "Typing in", name),
        PageAction::Choose(option) => {
            let option = if shown(option, MAX_NAME).is_empty() {
                "an option without a name".to_string()
            } else {
                quoted(option, MAX_VALUE)
            };
            ("choose", "Choosing", format!("{option} in {name}"))
        }
        PageAction::Press(key) => ("press", "Pressing", format!("{} on {name}", key_name(key))),
        PageAction::Scroll { .. } => ("scroll", "Scrolling", name),
    };
    (format!("{now} {rest}"), format!("{going} {rest}"))
}

/// Ask about an action on an item. `again` is whether the item changed after an earlier card.
pub(crate) fn act(
    agent: &str,
    seen: &Seen,
    action: &PageAction,
    reason: &Reason,
    site: &str,
    again: bool,
) -> Shown {
    let item = &seen.item;
    let (deed, _) = deed(item, action);
    let mut detail = Vec::new();
    if again {
        detail.push("This changed since you were asked.".to_string());
    }
    if let Reason::NewSite(to) = reason {
        detail.push(format!("{agent} wants to {deed} on {site}."));
        detail.extend(item.destination.as_deref().map(whole_address));
        return card(format!("Let {agent} go to {to}?"), &detail);
    }
    match reason {
        Reason::Submits => detail.push("This sends a form.".to_string()),
        Reason::SendsMessage => detail.push("This can send what is written there.".to_string()),
        Reason::AgentSaid => {
            detail.push(format!("{agent} says that this has consequences."));
        }
        _ => {}
    }
    if is_nameless(&item.name) {
        detail.push("It has no name, so Blitz can’t tell what it does.".to_string());
    } else if *reason == Reason::Unnamed {
        detail.push("Its name doesn’t say what it does.".to_string());
    }
    let is_enter = *action == PageAction::Press(PageKey::Enter);
    let holds = item.value.as_deref().filter(|value| !value.is_empty());
    if is_enter
        && item.submits != Submits::Form
        && matches!(item.kind, ItemKind::Field | ItemKind::Area)
        && let Some(value) = holds
    {
        detail.push(format!("It says: {}", quoted(value, MAX_VALUE * 2)));
    }
    if let PageAction::Type { text, .. } = action {
        detail.push(format!("Text: {}", quoted(text, MAX_VALUE)));
    }
    let filled = seen.form.iter().filter(|(_, value)| !value.is_empty());
    let more = filled.clone().count().saturating_sub(MAX_FIELDS);
    for (name, value) in filled.take(MAX_FIELDS) {
        let name = shown(name, MAX_NAME);
        let name = if name.is_empty() { "No name" } else { &name };
        detail.push(format!("{name}: {}", shown(value, MAX_VALUE)));
    }
    if more > 0 {
        detail.push(format!("And {more} more."));
    }
    card(format!("Let {agent} {deed} on {site}?"), &detail)
}

fn whole_address(url: &str) -> String {
    format!("Address: {}", shown(url, MAX_ADDRESS))
}

/// Ask about going to an address.
pub(crate) fn go(agent: &str, url: &str, reason: &Reason) -> Shown {
    let to = match reason {
        Reason::NewSite(site) => site.to_string(),
        _ => "another page".to_string(),
    };
    card(format!("Let {agent} go to {to}?"), &[whole_address(url)])
}

/// Ask about a load that Blitz holds. `site` is where the tab is.
pub(crate) fn load(
    agent: &str,
    what: &HeldWhat,
    reason: &Reason,
    target: Option<&str>,
    site: &str,
) -> Shown {
    let (HeldWhat::Page { url } | HeldWhat::Submission { url }) = what;
    let is_form = matches!(what, HeldWhat::Submission { .. });
    let mut detail = vec![if is_form {
        format!("A page on {site} is sending a form.")
    } else {
        format!("A page on {site} is opening this.")
    }];
    if url.is_empty() {
        detail.push("Blitz can’t tell where it goes.".to_string());
    } else {
        detail.push(whole_address(url));
    }
    let to = match (reason, target) {
        (Reason::NewSite(to), _) => Some(to.to_string()),
        (_, to) => to.map(ToString::to_string),
    };
    let title = match (is_form, to) {
        (true, Some(to)) => format!("Let {agent} send a form to {to}?"),
        (true, None) => format!("Let {agent} send a form to an unknown site?"),
        (false, Some(to)) => format!("Let {agent} go to {to}?"),
        (false, None) => format!("Let {agent} go to an unknown site?"),
    };
    card(title, &detail)
}

/// Ask what to answer to a page's "Are you sure?". `words` have been through [`shown`].
pub(crate) fn dialog(agent: &str, site: &str, words: &str) -> Shown {
    let site = shown(site, MAX_NAME);
    let title = if site.is_empty() {
        format!("Let {agent} answer OK to this page?")
    } else {
        format!("Let {agent} answer OK on {site}?")
    };
    let words = if words.is_empty() {
        "The page asks without saying what.".to_string()
    } else {
        format!("The page asks: {}", quoted(words, usize::MAX))
    };
    card(title, &[words])
}

pub(crate) fn more_replies(agent: &str, used: usize) -> Shown {
    card(
        format!("Let {agent} keep going?"),
        &[format!("It has used {used} replies of your model.")],
    )
}
