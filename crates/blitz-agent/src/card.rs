//! The words on the cards that ask the person for an OK.
//!
//! Names and values come from pages, so each goes through [`quoted`] or [`shown`]: a page must not
//! be able to write a card of its own.

use blitz_core::page::{HeldWhat, Item, ItemKind, PageAction, PageKey, Seen, Submits};

use crate::rules::{Reason, shown};
use crate::sites::{Site, bare};
use crate::words::{is_consequential, is_nameless};

const MAX_NAME: usize = 80;
const MAX_VALUE: usize = 200;
const MAX_ADDRESS: usize = 200;
const MAX_FIELDS: usize = 12;

/// The most that is shown of the part of a long name that a card asks about.
const MAX_PART: usize = 100;

/// What a card says. What comes from a page or a model is in quotation marks, except addresses and
/// the names of sites.
#[derive(Debug)]
pub(crate) struct Words {
    pub title: String,
    pub detail: String,
}

fn card(title: String, detail: &[String]) -> Words {
    let detail = detail.join("\n");
    Words { title, detail }
}

/// A page's or model's words in quotation marks, which they can't close themselves.
pub(crate) fn quoted(text: &str, most: usize) -> String {
    let text = shown(text, most).replace(
        [
            '“', '”', '„', '‟', '"', '«', '»', '❝', '❞', '〝', '〞', '＂', '″', '‶', 'ˮ', 'ʺ', '״',
            '〟', '⹂',
        ],
        "'",
    );
    format!("“{text}”")
}

/// An agent inside a sentence. A model chose the name, and without the marks "nobody" or "me not"
/// would turn the sentence around.
pub(crate) fn called(name: &str) -> String {
    format!("the agent {}", quoted(name, MAX_NAME))
}

/// The same at the start of a sentence.
pub(crate) fn called_first(name: &str) -> String {
    format!("The agent {}", quoted(name, MAX_NAME))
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
    name: &str,
    seen: &Seen,
    action: &PageAction,
    reason: &Reason,
    site: &str,
    again: bool,
) -> Words {
    let agent = called(name);
    let item = &seen.item;
    let (deed, _) = deed(item, action);
    let mut detail = Vec::new();
    if again {
        detail.push("This changed since you were asked.".to_string());
    }
    if let Reason::NewSite(to) = reason {
        detail.push(format!("{} wants to {deed} on {site}.", called_first(name)));
        if let Some(vis) = &item.visible_name {
            let vis_shown = shown(vis, MAX_NAME);
            if !vis_shown.is_empty() && vis_shown != shown(&item.name, MAX_NAME) {
                detail.push(format!("Visible text: {}", quoted(vis, MAX_NAME)));
            }
        }
        if item.name_truncated {
            detail
                .push("Its name was cut short, so Blitz can’t tell all that it says.".to_string());
        }
        if let Some(to_url) = item.destination.as_deref() {
            detail.push(whole_address(to_url));
        } else if let Some(action_url) = seen.form_action.as_deref().filter(|s| !s.is_empty()) {
            detail.push(format!(
                "Form goes to: {}",
                shown(&bare(action_url), MAX_ADDRESS)
            ));
        }
        return card(format!("Let {agent} go to {to}?"), &detail);
    }
    match reason {
        Reason::Submits => detail.push("This sends a form.".to_string()),
        Reason::SendsMessage => detail.push("This can send what is written there.".to_string()),
        Reason::AgentSaid => {
            detail.push(format!(
                "{} says that this has consequences.",
                called_first(name)
            ));
        }
        Reason::Words(_) => {
            let part = asked_item_part(item, action);
            detail.extend(part.map(|part| format!("It also says: {}", quoted(&part, MAX_PART))));
        }
        _ => {}
    }
    if let Some(vis) = &item.visible_name {
        let vis_shown = shown(vis, MAX_NAME);
        if !vis_shown.is_empty() && vis_shown != shown(&item.name, MAX_NAME) {
            detail.push(format!("Visible text: {}", quoted(vis, MAX_NAME)));
        }
    }
    if item.name_truncated {
        detail.push("Its name was cut short, so Blitz can’t tell all that it says.".to_string());
    }
    if (*reason == Reason::Submits || item.submits == Submits::Form)
        && let Some(action_url) = seen.form_action.as_deref().filter(|s| !s.is_empty())
    {
        detail.push(format!(
            "Form goes to: {}",
            shown(&bare(action_url), MAX_ADDRESS)
        ));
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
    for (field, value) in filled.take(MAX_FIELDS) {
        let field = if shown(field, MAX_NAME).is_empty() {
            "A field without a name".to_string()
        } else {
            quoted(field, MAX_NAME)
        };
        detail.push(format!("{field}: {}", quoted(value, MAX_VALUE)));
    }
    if more > 0 {
        detail.push(format!("And {more} more."));
    }
    card(format!("Let {agent} {deed} on {site}?"), &detail)
}

/// The part of an item's name (or visible text, or chosen option) that says what the card asks about.
fn asked_item_part(item: &Item, action: &PageAction) -> Option<String> {
    if let PageAction::Choose(option) = action {
        return asked_part(option, MAX_VALUE);
    }
    let (name_match, name_tail) = asked_part_or_tail(&item.name, MAX_NAME);
    let (vis_match, vis_tail) = item
        .visible_name
        .as_deref()
        .map_or((None, None), |v| asked_part_or_tail(v, MAX_NAME));
    name_match.or(vis_match).or(name_tail).or(vis_tail)
}

/// The part of a name that says what the card asks about, if it is cut off after `most`.
fn asked_part(name: &str, most: usize) -> Option<String> {
    let (matched, tail) = asked_part_or_tail(name, most);
    matched.or(tail)
}

/// Splits a truncated-name lookup into `(consequential_match, fallback_tail)` so a consequential
/// word in `visible_name` is never shadowed by a harmless tail of `item.name`.
fn asked_part_or_tail(name: &str, most: usize) -> (Option<String>, Option<String>) {
    let name: Vec<char> = shown(name, usize::MAX).chars().collect();
    if name.len() <= most {
        return (None, None);
    }
    // Without the halves of words at its ends: "payroll" isn't "pay".
    let part = |start: usize, end: usize| -> String {
        let end = end.min(name.len());
        let mut part = &name[start..end];
        if start > 0
            && name[start - 1] != ' '
            && let Some(space) = part.iter().position(|c| *c == ' ')
        {
            part = &part[space..];
        }
        if end < name.len()
            && name[end] != ' '
            && let Some(space) = part.iter().rposition(|c| *c == ' ')
        {
            part = &part[..space];
        }
        part.iter().collect()
    };
    if is_consequential(&part(0, most)) {
        return (None, None);
    }
    let matched = (0..name.len())
        .step_by(MAX_PART / 2)
        .map(|start| part(start, start + MAX_PART))
        .find(|part| is_consequential(part));
    if matched.is_some() {
        return (matched, None);
    }
    (
        None,
        Some(part(name.len().saturating_sub(MAX_PART), name.len())),
    )
}

/// Ask about using the page that is in place, whose site is new to the task.
pub(crate) fn site(name: &str, site: &Site) -> Words {
    let agent = called(name);
    card(
        format!("Let {agent} use this page on {site}?"),
        &["It can then click and type on this site.".to_string()],
    )
}

fn whole_address(url: &str) -> String {
    format!("Address: {}", shown(url, MAX_ADDRESS))
}

/// Ask about going to an address.
pub(crate) fn go(name: &str, url: &str, reason: &Reason) -> Words {
    let agent = called(name);
    let to = match reason {
        Reason::NewSite(site) => site.to_string(),
        _ => "another page".to_string(),
    };
    card(format!("Let {agent} go to {to}?"), &[whole_address(url)])
}

/// Ask about a load that Blitz holds. `site` is where the tab is.
pub(crate) fn load(
    name: &str,
    what: &HeldWhat,
    reason: &Reason,
    target: Option<&str>,
    site: &str,
) -> Words {
    let agent = called(name);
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
pub(crate) fn dialog(name: &str, site: &str, words: &str) -> Words {
    let agent = called(name);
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

pub(crate) fn more_replies(name: &str, used: usize) -> Words {
    let agent = called(name);
    card(
        format!("Let {agent} keep going?"),
        &[format!("It has used {used} replies of your model.")],
    )
}
