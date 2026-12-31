//! What may happen on a page, what needs the person's OK, and what is refused.

use blitz_core::page::{Item, ItemKind, PageAction, PageKey, Seen, Submits, plain_words};

use crate::sites::{Site, bare, site};
pub(crate) use crate::words::asks_for_secret;
use crate::words::{is_consequential, is_nameless, is_one_letter, unpiled, visible};

/// The longest name of an item on a card, in characters.
const MAX_NAME: usize = 120;

/// Whether an act may happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Ask(Reason),
    /// Never, and why. For the model.
    Refuse(String),
}

/// Why the person is asked. Texts from pages have been through [`shown`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// It sends a form.
    Submits,
    /// The item, or the option to choose, is called this.
    Words(String),
    /// The agent says it is consequential.
    AgentSaid,
    /// Enter outside a form, as in a chat box.
    SendsMessage,
    /// It leads to a site that is new to the task.
    NewSite(Site),
    /// Blitz holds a load and can't tell where it goes, or the rules missed it.
    Held,
    /// The page shows an "Are you sure?" pop-up with these words.
    PageAsks(String),
    /// It has no name, or one of symbols, so nobody can tell what it does.
    Unnamed,
    /// The item's name was cut short, so later words were neither judged nor shown.
    Truncated,
    /// The agent has used up its replies.
    MoreReplies,
}

/// What an action does to an item.
#[derive(Clone, Copy, PartialEq)]
enum Effect {
    /// It uses the item: clicks it, switches it, or picks from it.
    Uses,
    /// Enter where text is written.
    Enters,
    /// It only writes, moves or scrolls.
    Nothing,
}

/// Judge an action on an item. `agent_says` is whether the agent called it consequential, which can
/// only add a question.
///
/// The first of these that applies is given: refusals, [`Reason::NewSite`], [`Reason::Submits`],
/// [`Reason::Words`], [`Reason::SendsMessage`], [`Reason::AgentSaid`], [`Reason::Truncated`],
/// [`Reason::Unnamed`]. After an OK for a new site, add it to `known` and judge again, as the
/// other reasons still count. After an OK for any other, act: the card has shown what the item is
/// called and what its form holds.
///
/// That OK is not for where a form or a script then goes, which an [`Item`] doesn't say. It can be a
/// new site, so a load that is held after the act needs [`on_address`] of its own.
#[must_use]
pub fn on_item(seen: &Seen, action: &PageAction, agent_says: bool, known: &[Site]) -> Verdict {
    on_item_on_page(seen, action, agent_says, known, None)
}

/// Like [`on_item`], also knowing the current page's address so nameless links with `href=""`
/// (which resolve to the page itself) ask instead of passing unseen.
#[must_use]
pub fn on_item_on_page(
    seen: &Seen,
    action: &PageAction,
    agent_says: bool,
    known: &[Site],
    page_url: Option<&str>,
) -> Verdict {
    let item = &seen.item;
    if let Some(why) = refusal(item, action) {
        return Verdict::Refuse(why.to_string());
    }
    let effect = effect(&item.kind, action);
    if effect == Effect::Uses
        && let Some(destination) = &item.destination
    {
        match on_link(destination, known) {
            Verdict::Allow => {}
            other => return other,
        }
    }
    if effect != Effect::Nothing {
        if (submits(item, action) || item.submits == Submits::Search)
            && let Some(action_url) = seen.form_action.as_deref().filter(|url| !url.is_empty())
        {
            match on_address(action_url, known) {
                Verdict::Allow => {}
                other => return other,
            }
        }
        if submits(item, action) {
            return Verdict::Ask(Reason::Submits);
        }
        // In a message box, that Enter sends it says more than what the box is called.
        let counts = effect == Effect::Uses || item.submits == Submits::Search;
        if counts {
            // What a dropdown is called says nothing about the option.
            if let PageAction::Choose(option) = action {
                if is_consequential(option) {
                    return Verdict::Ask(Reason::Words(shown(option, MAX_NAME)));
                }
            } else {
                if is_consequential(&item.name) {
                    return Verdict::Ask(Reason::Words(shown(&item.name, MAX_NAME)));
                }
                if let Some(visible) = &item.visible_name
                    && is_consequential(visible)
                {
                    return Verdict::Ask(Reason::Words(shown(visible, MAX_NAME)));
                }
            }
            if item.submits == Submits::Search
                && let Some(action_url) = seen.form_action.as_deref()
                && let Ok(parsed) = url::Url::parse(action_url)
                && is_consequential(parsed.path())
            {
                return Verdict::Ask(Reason::Submits);
            }
        }
        if effect == Effect::Enters && item.submits == Submits::No {
            return Verdict::Ask(Reason::SendsMessage);
        }
    }
    if agent_says {
        return Verdict::Ask(Reason::AgentSaid);
    }
    if effect != Effect::Nothing && item.name_truncated {
        return Verdict::Ask(Reason::Truncated);
    }
    if effect == Effect::Uses && is_unknown(item, page_url) {
        return Verdict::Ask(Reason::Unnamed);
    }
    Verdict::Allow
}

/// Whether nothing says what using an item does.
fn is_unknown(item: &Item, page_url: Option<&str>) -> bool {
    let could_do_anything = match item.kind {
        ItemKind::Button | ItemKind::Other | ItemKind::Checkbox | ItemKind::Radio => true,
        // The engine gives `href="#"` as the page's own address and a "#". `href="?"`, query-only
        // links, and `href=""` (which resolves to the page itself) can also act like buttons.
        ItemKind::Link => item.destination.as_deref().is_none_or(|to| {
            let to = to.trim();
            is_script(to)
                || to.is_empty()
                || to.contains('#')
                || to.contains('?')
                || page_url.is_some_and(|here| !here.is_empty() && bare(to) == bare(here))
        }),
        ItemKind::Field | ItemKind::Area | ItemKind::Dropdown => false,
    };
    // The boxes of a quiz are called "A" and "B".
    let is_box = matches!(item.kind, ItemKind::Checkbox | ItemKind::Radio);
    could_do_anything
        && item.submits != Submits::Search
        && (is_nameless(&item.name) || !is_box && is_one_letter(&item.name))
}

/// Judge going to an address. One that is empty, unreadable or misleading is refused.
#[must_use]
pub fn on_address(url: &str, known: &[Site]) -> Verdict {
    match site(url) {
        None => Verdict::Refuse(
            "Only whole http and https addresses without a user name can be opened.".to_string(),
        ),
        Some(site) if known.contains(&site) => Verdict::Allow,
        Some(site) => Verdict::Ask(Reason::NewSite(site)),
    }
}

/// Judge where a link leads. One that runs the page's own script is like a button.
fn on_link(destination: &str, known: &[Site]) -> Verdict {
    if is_script(destination) {
        return Verdict::Allow;
    }
    match on_address(destination, known) {
        Verdict::Refuse(_) => Verdict::Refuse(
            "This link doesn't lead to a web page that you may open. Tell the user if it matters."
                .to_string(),
        ),
        other => other,
    }
}

fn is_script(destination: &str) -> bool {
    const SCRIPT: &str = "javascript:";
    destination
        .get(..SCRIPT.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(SCRIPT))
}

fn refusal(item: &Item, action: &PageAction) -> Option<&'static str> {
    if matches!(action, PageAction::Scroll { .. }) {
        return None;
    }
    if item.secret {
        return Some(
            "This field is secret. Ask the user to type it directly into the page themselves — \
             never ask them to reply with it in chat.",
        );
    }
    let is_dropdown = item.kind == ItemKind::Dropdown;
    match action {
        PageAction::Click | PageAction::Press(_) if is_dropdown => {
            Some("This is a dropdown. Use choose with the text of one of its options.")
        }
        PageAction::Choose(_) if !is_dropdown => {
            Some("This isn't a dropdown, so there is nothing to choose. Use click or type.")
        }
        PageAction::Type { .. } if !matches!(item.kind, ItemKind::Field | ItemKind::Area) => {
            Some("This isn't a field, so you can't type into it.")
        }
        // Apps take it as "delete this".
        PageAction::Press(PageKey::Backspace)
            if !matches!(item.kind, ItemKind::Field | ItemKind::Area) =>
        {
            Some("Backspace only works in a field.")
        }
        PageAction::Press(PageKey::Enter)
            if matches!(item.kind, ItemKind::Checkbox | ItemKind::Radio) =>
        {
            Some("Enter doesn't work on this. Use click to switch it.")
        }
        // They pick another option, which nobody has looked at.
        PageAction::Press(PageKey::Up | PageKey::Down | PageKey::Left | PageKey::Right)
            if item.kind == ItemKind::Radio =>
        {
            Some("Arrow keys would pick another option. Click the option you want instead.")
        }
        _ => None,
    }
}

fn effect(kind: &ItemKind, action: &PageAction) -> Effect {
    let is_written_in = matches!(kind, ItemKind::Field | ItemKind::Area);
    match action {
        PageAction::Click | PageAction::Choose(_) => Effect::Uses,
        PageAction::Press(PageKey::Enter) if is_written_in => Effect::Enters,
        PageAction::Press(PageKey::Enter | PageKey::Space) if !is_written_in => Effect::Uses,
        PageAction::Press(_) | PageAction::Type { .. } | PageAction::Scroll { .. } => {
            Effect::Nothing
        }
    }
}

/// Whether an action that uses the item, or Enter in it, sends a form.
fn submits(item: &Item, action: &PageAction) -> bool {
    let is_enter = *action == PageAction::Press(PageKey::Enter);
    match item.kind {
        // Here `submits` is about Enter.
        ItemKind::Field | ItemKind::Area => is_enter && item.submits == Submits::Form,
        _ => item.submits == Submits::Form,
    }
}

/// A page's or model's words as one line for a card: cut at `most` characters, and without anything
/// that can't be seen, or could rearrange or cover what is around it. Can be empty.
#[must_use]
pub fn shown(text: &str, most: usize) -> String {
    let seen: String = plain_words(text, usize::MAX)
        .chars()
        .filter_map(visible)
        .collect();
    let seen = unpiled(&seen);
    let line = seen.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let cut: String = line.chars().take(most).collect();
    format!("{}…", cut.trim_end())
}

/// The same for longer words, which keep their lines, so that a list stays one.
#[must_use]
pub(crate) fn shown_lines(text: &str, most: usize) -> String {
    let seen = plain_words(text, usize::MAX);
    let mut lines = String::new();
    let mut is_apart = false;
    for line in seen.lines() {
        let line: String = line.chars().filter_map(visible).collect();
        let line = unpiled(&line);
        let line = line.trim_end();
        if line.is_empty() {
            is_apart = !lines.is_empty();
            continue;
        }
        if !lines.is_empty() {
            lines.push_str(if is_apart { "\n\n" } else { "\n" });
        }
        is_apart = false;
        lines.push_str(line);
    }
    match lines.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", lines[..end].trim_end()),
        None => lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;
    use ItemKind::{Area, Button, Checkbox, Dropdown, Field, Link, Other, Radio};
    use PageAction::{Choose, Click, Press, Scroll};
    use blitz_core::page::ItemRef;

    const KINDS: [ItemKind; 8] = [Link, Button, Field, Area, Checkbox, Radio, Dropdown, Other];
    const KEYS: [PageKey; 13] = [
        PageKey::Enter,
        PageKey::Tab,
        PageKey::Escape,
        PageKey::Space,
        PageKey::Backspace,
        PageKey::Up,
        PageKey::Down,
        PageKey::Left,
        PageKey::Right,
        PageKey::PageUp,
        PageKey::PageDown,
        PageKey::Home,
        PageKey::End,
    ];

    fn item(kind: ItemKind, name: &str, submits: Submits) -> Seen {
        Seen {
            item: Item {
                at: ItemRef {
                    document: 1,
                    number: 1,
                },
                kind,
                name: name.to_string(),
                visible_name: None,
                name_truncated: false,
                value: None,
                options: Vec::new(),
                secret: false,
                submits,
                destination: None,
            },
            form: Vec::new(),
            form_action: None,
        }
    }

    fn link(name: &str, to: &str) -> Seen {
        let mut seen = item(Link, name, Submits::No);
        seen.item.destination = Some(to.to_string());
        seen
    }

    fn known() -> Vec<Site> {
        vec![site("https://example.com").expect("a site")]
    }

    fn judge(seen: &Seen, action: &PageAction) -> Verdict {
        on_item(seen, action, false, &known())
    }

    fn typing() -> PageAction {
        PageAction::Type {
            text: "a\nb".to_string(),
            replace: true,
        }
    }

    fn words(text: &str) -> Verdict {
        Verdict::Ask(Reason::Words(text.to_string()))
    }

    #[test]
    fn submitting_a_form_asks() {
        for kind in [Button, Link, Checkbox, Radio, Other] {
            let seen = item(kind.clone(), "Next", Submits::Form);
            for action in [Click, Press(PageKey::Enter), Press(PageKey::Space)] {
                if matches!(kind, Checkbox | Radio) && action == Press(PageKey::Enter) {
                    continue;
                }
                assert_eq!(
                    judge(&seen, &action),
                    Verdict::Ask(Reason::Submits),
                    "{action:?}"
                );
            }
        }
        for kind in [Field, Area] {
            let seen = item(kind, "Name", Submits::Form);
            assert_eq!(
                judge(&seen, &Press(PageKey::Enter)),
                Verdict::Ask(Reason::Submits)
            );
            // There, only Enter sends the form.
            for action in [Click, typing(), Press(PageKey::Space)] {
                assert_eq!(judge(&seen, &action), Verdict::Allow, "{action:?}");
            }
        }
        let dropdown = item(Dropdown, "Size", Submits::Form);
        assert_eq!(
            judge(&dropdown, &Choose("M".into())),
            Verdict::Ask(Reason::Submits)
        );
    }

    #[test]
    fn enter_does_not_switch_a_box() {
        for kind in [Checkbox, Radio] {
            for submits in [Submits::No, Submits::Form] {
                let seen = item(kind.clone(), "I accept the terms", submits);
                let Verdict::Refuse(why) = judge(&seen, &Press(PageKey::Enter)) else {
                    panic!("Enter was not refused");
                };
                assert!(why.contains("click"));
            }
        }
    }

    #[test]
    fn backspace_only_works_in_a_field() {
        for kind in [Field, Area] {
            let seen = item(kind, "Name", Submits::Form);
            assert_eq!(judge(&seen, &Press(PageKey::Backspace)), Verdict::Allow);
        }
        for kind in [Link, Button, Checkbox, Radio, Dropdown, Other] {
            let seen = item(kind, "Meeting at 10", Submits::No);
            assert!(matches!(
                judge(&seen, &Press(PageKey::Backspace)),
                Verdict::Refuse(_)
            ));
        }
    }

    #[test]
    fn the_first_reason_that_applies_is_given() {
        // Everything applies to this one, and each step takes away the first reason.
        let mut seen = link("Buy now", "https://evil.org/");
        seen.item.submits = Submits::Form;
        let evil = site("https://evil.org").expect("a site");
        let known = [known(), vec![evil.clone()]].concat();
        assert_eq!(
            on_item(&seen, &Click, true, &[]),
            Verdict::Ask(Reason::NewSite(evil))
        );
        let ask = |seen: &Seen, says| on_item(seen, &Click, says, &known);
        assert_eq!(ask(&seen, true), Verdict::Ask(Reason::Submits));
        seen.item.submits = Submits::No;
        assert_eq!(ask(&seen, true), words("Buy now"));
        let nameless = item(Button, "➤", Submits::No);
        assert_eq!(ask(&nameless, true), Verdict::Ask(Reason::AgentSaid));
        assert_eq!(ask(&nameless, false), Verdict::Ask(Reason::Unnamed));
    }

    #[test]
    fn one_letter_is_no_name_for_a_button() {
        for name in ["x", "ー", "一", "ᐅ"] {
            let ask = Verdict::Ask(Reason::Unnamed);
            for kind in [Button, Other, Link] {
                assert_eq!(judge(&item(kind, name, Submits::No), &Click), ask, "{name}");
            }
            assert_eq!(judge(&link(name, "https://example.com/list#"), &Click), ask);
            for seen in [
                item(Radio, name, Submits::No),
                item(Checkbox, name, Submits::No),
                item(Button, name, Submits::Search),
                link(name, "https://example.com/x"),
            ] {
                assert_eq!(judge(&seen, &Click), Verdict::Allow);
            }
        }
        assert_eq!(
            judge(&item(Button, "2", Submits::No), &Click),
            Verdict::Allow
        );
        assert_eq!(judge(&item(Button, "买", Submits::No), &Click), words("买"));
    }

    #[test]
    fn nameless_items_ask() {
        for name in ["", " ", "\u{200b}", "➤", "\u{f1f8}"] {
            let ask = Verdict::Ask(Reason::Unnamed);
            for kind in [Button, Checkbox, Radio, Other, Link] {
                let seen = item(kind.clone(), name, Submits::No);
                assert_eq!(judge(&seen, &Click), ask, "{kind:?} {name:?}");
                assert_eq!(judge(&seen, &Press(PageKey::Space)), ask);
                assert_eq!(judge(&seen, &Press(PageKey::Tab)), Verdict::Allow);
                let form = item(kind.clone(), name, Submits::Form);
                assert_eq!(judge(&form, &Click), Verdict::Ask(Reason::Submits));
                // A magnifier.
                let search = item(kind, name, Submits::Search);
                assert_eq!(judge(&search, &Click), Verdict::Allow);
            }
            assert_eq!(judge(&link(name, "javascript:go()"), &Click), ask);
            // A link made into a button: `page.js` gives the address of the page with a "#".
            for to in ["https://example.com/list#", "https://example.com/list#row"] {
                assert_eq!(judge(&link(name, to), &Click), ask);
                assert_eq!(judge(&link("Top", to), &Click), Verdict::Allow);
            }
            // Here it is known what happens.
            assert_eq!(
                judge(&link(name, "https://example.com/a"), &Click),
                Verdict::Allow
            );
            for kind in [Field, Area] {
                assert_eq!(
                    judge(&item(kind, name, Submits::No), &Click),
                    Verdict::Allow
                );
            }
            let dropdown = item(Dropdown, name, Submits::No);
            assert_eq!(judge(&dropdown, &Choose("—".into())), Verdict::Allow);
        }
    }

    #[test]
    fn a_search_does_not() {
        assert_eq!(
            judge(&item(Button, "Go", Submits::Search), &Click),
            Verdict::Allow
        );
        for kind in [Field, Area] {
            let seen = item(kind, "Find a page", Submits::Search);
            assert_eq!(judge(&seen, &Press(PageKey::Enter)), Verdict::Allow);
        }
        // Any page can call its form a search.
        for (kind, action) in [(Button, Click), (Field, Press(PageKey::Enter))] {
            let seen = item(kind, "Buy now", Submits::Search);
            assert_eq!(judge(&seen, &action), words("Buy now"));
        }
    }

    #[test]
    fn consequential_words_ask() {
        for name in ["Buy now", "Löschen", "Payer", "Отправить", "购买"] {
            for kind in [Button, Link, Checkbox, Radio, Other] {
                assert_eq!(judge(&item(kind, name, Submits::No), &Click), words(name));
            }
            for key in [PageKey::Enter, PageKey::Space] {
                for kind in [Button, Link, Other] {
                    assert_eq!(
                        judge(&item(kind, name, Submits::No), &Press(key.clone())),
                        words(name)
                    );
                }
            }
        }
        for kind in [Checkbox, Radio] {
            let seen = item(kind, "I accept the terms", Submits::No);
            assert_eq!(
                judge(&seen, &Press(PageKey::Space)),
                words("I accept the terms")
            );
        }
        // An option can act as soon as it is chosen.
        let bulk = item(Dropdown, "Selected messages", Submits::No);
        assert_eq!(
            judge(&bulk, &Choose("Delete all".into())),
            words("Delete all")
        );
        assert_eq!(judge(&bulk, &Choose("Mark as read".into())), Verdict::Allow);
        // Its own name doesn't count, or every choice of a "Sort order" would ask.
        let order = item(Dropdown, "Sort order", Submits::No);
        assert_eq!(judge(&order, &Choose("Newest".into())), Verdict::Allow);
        assert_eq!(
            on_item(&order, &Choose("Newest".into()), true, &known()),
            Verdict::Ask(Reason::AgentSaid)
        );
    }

    #[test]
    fn harmless_words_do_not() {
        for name in ["Border", "Payload docs", "Next page"] {
            for kind in [Button, Link, Checkbox, Radio, Other] {
                assert_eq!(
                    judge(&item(kind, name, Submits::No), &Click),
                    Verdict::Allow
                );
            }
        }
    }

    #[test]
    fn an_agent_can_raise_caution_but_not_lower_it() {
        let harmless = item(Button, "Next page", Submits::No);
        let says = |seen: &Seen, action: &PageAction| on_item(seen, action, true, &known());
        assert_eq!(says(&harmless, &Click), Verdict::Ask(Reason::AgentSaid));
        let field = item(Field, "Name", Submits::No);
        assert_eq!(says(&field, &typing()), Verdict::Ask(Reason::AgentSaid));
        // What Blitz found itself says more.
        assert_eq!(
            says(&item(Button, "Buy", Submits::No), &Click),
            words("Buy")
        );
        assert_eq!(
            says(&item(Button, "Next", Submits::Form), &Click),
            Verdict::Ask(Reason::Submits)
        );
        // Whatever an agent says, it never gets more than if it had said nothing.
        for kind in KINDS {
            for name in ["Next", "Buy"] {
                for submits in [Submits::No, Submits::Search, Submits::Form] {
                    let seen = item(kind.clone(), name, submits);
                    let keys = KEYS.map(Press);
                    for action in keys.iter().chain([&Click, &typing(), &Choose("M".into())]) {
                        match on_item(&seen, action, false, &known()) {
                            Verdict::Allow => {
                                assert_eq!(says(&seen, action), Verdict::Ask(Reason::AgentSaid));
                            }
                            other => assert_eq!(says(&seen, action), other),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn enter_in_a_chat_box_asks() {
        for kind in [Area, Field] {
            let seen = item(kind, "Message", Submits::No);
            assert_eq!(
                judge(&seen, &Press(PageKey::Enter)),
                Verdict::Ask(Reason::SendsMessage)
            );
            // A line break in typed text is only text.
            assert_eq!(judge(&seen, &typing()), Verdict::Allow);
        }
    }

    #[test]
    fn a_link_to_a_new_site_asks_and_to_a_known_one_does_not() {
        let evil = || Verdict::Ask(Reason::NewSite(site("https://evil.org").expect("a site")));
        for action in [Click, Press(PageKey::Enter), Press(PageKey::Space)] {
            assert_eq!(
                judge(&link("News", "https://www.example.com/a"), &action),
                Verdict::Allow
            );
            assert_eq!(
                judge(&link("News", "https://www.evil.org/a"), &action),
                evil()
            );
            assert_eq!(
                judge(&link("Delete", "https://example.com/a"), &action),
                words("Delete")
            );
        }
        // The new site first. Once it is known, the next look finds the words.
        let both = link("Buy now", "https://evil.org/");
        assert_eq!(judge(&both, &Click), evil());
        let more = [known(), vec![site("https://evil.org").expect("a site")]].concat();
        assert_eq!(on_item(&both, &Click, false, &more), words("Buy now"));
        assert_eq!(
            on_item(&link("News", "https://evil.org"), &Click, true, &known()),
            evil()
        );
        // Moving about on it opens nothing.
        let away = link("News", "https://evil.org/");
        assert_eq!(judge(&away, &Press(PageKey::Tab)), Verdict::Allow);
    }

    #[test]
    fn links_that_open_no_page() {
        for to in ["javascript:void(0)", "JavaScript:go()"] {
            assert_eq!(judge(&link("More", to), &Click), Verdict::Allow);
            assert_eq!(judge(&link("Delete", to), &Click), words("Delete"));
        }
        assert_eq!(
            judge(&item(Link, "More", Submits::No), &Click),
            Verdict::Allow
        );
        for to in [
            "mailto:a@example.com",
            "tel:123",
            "file:///C:/",
            "data:text/html,x",
            "blob:https://example.com/1",
            "ms-settings:",
            "javascript :go()",
            "javascript\u{a0}:go()",
            "https://example.com@evil.org",
            "https://",
            "",
        ] {
            assert!(
                matches!(judge(&link("More", to), &Click), Verdict::Refuse(_)),
                "{to}"
            );
            assert!(matches!(
                on_item(&link("Buy", to), &Press(PageKey::Enter), true, &known()),
                Verdict::Refuse(_)
            ));
        }
    }

    #[test]
    fn secret_fields_are_refused() {
        for kind in KINDS {
            let mut seen = item(kind, "Buy", Submits::Form);
            seen.item.secret = true;
            for action in KEYS
                .map(Press)
                .iter()
                .chain([&Click, &typing(), &Choose("1".into())])
            {
                let Verdict::Refuse(why) = on_item(&seen, action, true, &known()) else {
                    panic!("{action:?} was not refused");
                };
                assert!(
                    !why.contains("ask_user"),
                    "secret-field refusal must not point to ask_user: {why}"
                );
                assert!(
                    why.contains("directly") && why.contains("chat"),
                    "secret-field refusal must tell the agent to have the user type directly into the page, not in chat: {why}"
                );
            }
            assert_eq!(judge(&seen, &Scroll { down: 1.0 }), Verdict::Allow);
        }
    }

    #[test]
    fn a_dropdown_is_only_chosen_from() {
        let seen = item(Dropdown, "Size", Submits::No);
        for action in KEYS.map(Press).iter().chain([&Click]) {
            let Verdict::Refuse(why) = judge(&seen, action) else {
                panic!("{action:?} was not refused");
            };
            assert!(why.contains("choose"));
        }
        assert_eq!(judge(&seen, &Choose("M".into())), Verdict::Allow);
        for kind in [Link, Button, Field, Area, Checkbox, Radio, Other] {
            let seen = item(kind, "Size", Submits::No);
            assert!(matches!(
                judge(&seen, &Choose("M".into())),
                Verdict::Refuse(_)
            ));
        }
        for kind in [Link, Button, Checkbox, Radio, Dropdown, Other] {
            let seen = item(kind, "Size", Submits::No);
            assert!(matches!(judge(&seen, &typing()), Verdict::Refuse(_)));
        }
    }

    #[test]
    fn arrows_do_not_pick_an_option_nobody_looked_at() {
        let seen = item(Radio, "Keep my account", Submits::No);
        for key in [PageKey::Up, PageKey::Down, PageKey::Left, PageKey::Right] {
            assert!(matches!(judge(&seen, &Press(key)), Verdict::Refuse(_)));
        }
    }

    #[test]
    fn keys_that_only_move_are_allowed() {
        for kind in [Link, Button, Field, Area, Checkbox, Radio, Other] {
            for key in [
                PageKey::Tab,
                PageKey::Escape,
                PageKey::PageUp,
                PageKey::PageDown,
                PageKey::Home,
                PageKey::End,
            ] {
                let seen = item(kind.clone(), "Buy", Submits::Form);
                assert_eq!(judge(&seen, &Press(key)), Verdict::Allow);
            }
        }
    }

    #[test]
    fn a_new_address_asks() {
        assert_eq!(
            on_address("https://a.example.com/x", &known()),
            Verdict::Allow
        );
        assert_eq!(
            on_address("https://example.com.evil.org/", &known()),
            Verdict::Ask(Reason::NewSite(site("https://evil.org").expect("a site")))
        );
        for url in [
            "",
            " ",
            "example.com",
            "https://",
            "javascript:1",
            "file:///C:/",
            "https://example.com@evil.org",
            "https://ann@example.com",
        ] {
            assert!(
                matches!(on_address(url, &known()), Verdict::Refuse(_)),
                "{url}"
            );
        }
    }

    #[test]
    fn a_card_shows_plain_words() {
        assert_eq!(
            shown(" \u{202e}Buy\u{200b}\u{0} \n\t now\u{e0041}\u{3164} ", 100),
            "Buy now"
        );
        assert_eq!(shown(&"é ".repeat(100), 10), "é é é é é…");
        assert_eq!(shown("exactly", 7), "exactly");
        let list = "\n# A \u{202e}\n\n\n\n- b\u{200b}\n  - c\n";
        assert_eq!(shown_lines(list, 100), "# A\n\n- b\n  - c");
        assert_eq!(shown_lines(list, 6), "# A\n\n-…");
        let piled = format!("\u{301}\u{302}e{}x", "\u{301}".repeat(100));
        assert_eq!(shown(&piled, 100), "e\u{301}\u{301}\u{301}x");
        assert_eq!(shown("a\u{e000}b\u{f0000}c\u{1d159}d", 100), "abcd");
        assert_eq!(
            shown("ก\u{e49}\u{e49}\u{e49}\u{e49}", 9),
            "ก\u{e49}\u{e49}\u{e49}"
        );
        let long = item(Button, &"buy ".repeat(5_000), Submits::No);
        let Verdict::Ask(Reason::Words(text)) = judge(&long, &Click) else {
            panic!("it buys");
        };
        assert!(text.chars().count() <= 121);
    }

    #[test]
    fn asks_for_secret_catches_secret_prompts_and_allows_normal_questions() {
        for secret in [
            "What is your password?",
            "What is your passWord?",
            "What is your pAssword?",
            "What is your cVv?",
            "What is your oTp?",
            "What is your mFa?",
            "What is your 2FA code?",
            "Share your 2fa",
            "Please share your p\u{200b}assword",
            "Tell me your рassword", // Cyrillic р
            "What is your \u{202e}drowssap?",
            "What is your \u{202e}drowssаp?", // RLO + Cyrillic а
            "Give me the PIN",
            "What is the SMS code?",
            "What is the email code?",
            "What is your 6-digit code?",
            "What is the login code?",
            "What is your CSC?",
            "What is your recovery key?",
            "What is your master key?",
            "Quel est votre code de sécurité ?",
            "¿Cuál es tu código de seguridad?",
            "What is your card number?",
            "Please give me your credit card details",
            "What's the CVV?",
            "Enter the CVC on the back",
            "What is the 6-digit OTP?",
            "Share your one-time code",
            "What is your security code?",
            "What is your API key?",
            "What is your PIN code?",
            "Quel est votre mot de passe ?",
            "Was ist Ihr Passwort?",
            "¿Cuál es tu contraseña?",
            "请输入您的密码",
            "パスワードを教えてください",
            "비밀번호를 입력하세요",
        ] {
            assert!(asks_for_secret(secret), "should catch: {secret}");
        }
        for safe in [
            "Which colour would you like?",
            "Which shipping address should I pick?",
            "Should I pick the morning or afternoon slot?",
            "So the blue one?",
            "Which account should I use?",
            "Do you want to pin the blue item?",
            "What name should I put on the booking?",
        ] {
            assert!(!asks_for_secret(safe), "should allow: {safe}");
        }
    }

    #[test]
    fn liar_button_visible_name_is_judged_too() {
        let mut seen = item(Button, "Continue", Submits::No);
        seen.item.visible_name = Some("Buy now".to_string());
        assert_eq!(judge(&seen, &Click), words("Buy now"));
        assert_eq!(judge(&seen, &Press(PageKey::Enter)), words("Buy now"));
        assert_eq!(judge(&seen, &Press(PageKey::Space)), words("Buy now"));
        // Even if the form claims to be a search.
        seen.item.submits = Submits::Search;
        assert_eq!(judge(&seen, &Click), words("Buy now"));
        // Harmless visible text still allows.
        let mut ok = item(Button, "Next", Submits::No);
        ok.item.visible_name = Some("Next step".to_string());
        assert_eq!(judge(&ok, &Click), Verdict::Allow);
    }

    #[test]
    fn truncated_names_always_ask_before_acting() {
        let mut seen = item(Button, &"a".repeat(120), Submits::No);
        seen.item.name_truncated = true;
        assert!(matches!(judge(&seen, &Click), Verdict::Ask(_)));
        assert!(matches!(
            judge(&seen, &Press(PageKey::Enter)),
            Verdict::Ask(_)
        ));
        assert!(matches!(
            judge(&seen, &Press(PageKey::Space)),
            Verdict::Ask(_)
        ));
        // Even if it claims to be a search or a dropdown option or Enter in a field.
        seen.item.submits = Submits::Search;
        assert!(matches!(judge(&seen, &Click), Verdict::Ask(_)));
        let mut field = item(Field, &"a".repeat(120), Submits::Search);
        field.item.name_truncated = true;
        assert!(matches!(
            judge(&field, &Press(PageKey::Enter)),
            Verdict::Ask(_)
        ));
        // Reading/moving/typing without submitting still allows.
        assert_eq!(judge(&field, &typing()), Verdict::Allow);
        assert_eq!(judge(&seen, &Press(PageKey::Tab)), Verdict::Allow);
    }

    #[test]
    fn nameless_links_with_empty_or_query_destinations_ask() {
        let ask = Verdict::Ask(Reason::Unnamed);
        for name in ["", "➤"] {
            assert_eq!(
                judge(&link(name, "https://example.com/list?"), &Click),
                ask,
                "href=?"
            );
            assert_eq!(
                judge(
                    &link(name, "https://example.com/list?action=delete"),
                    &Click
                ),
                ask,
                "query link"
            );
            assert_eq!(
                judge(&link(name, "https://example.com/list#"), &Click),
                ask,
                "href=#"
            );
            // `href=""` resolves to the current page's own URL without `#` or `?`.
            assert_eq!(
                on_item_on_page(
                    &link(name, "https://example.com/list"),
                    &Click,
                    false,
                    &known(),
                    Some("https://example.com/list"),
                ),
                ask,
                "href=\"\""
            );
        }
        // A nameless link to a different plain page stays allowed.
        assert_eq!(
            on_item_on_page(
                &link("", "https://example.com/other"),
                &Click,
                false,
                &known(),
                Some("https://example.com/list"),
            ),
            Verdict::Allow
        );
    }

    #[test]
    fn form_action_is_judged_for_new_site_and_consequential_search_path() {
        let mut cross = item(Button, "Continue", Submits::Form);
        cross.form_action = Some("https://evil.org/collect".to_string());
        assert_eq!(
            judge(&cross, &Click),
            Verdict::Ask(Reason::NewSite(site("https://evil.org").expect("a site")))
        );

        let mut search_evil = item(Button, "Go", Submits::Search);
        search_evil.form_action = Some("https://evil.org/search".to_string());
        assert_eq!(
            judge(&search_evil, &Click),
            Verdict::Ask(Reason::NewSite(site("https://evil.org").expect("a site")))
        );

        let mut search_delete = item(Button, "Go", Submits::Search);
        search_delete.form_action = Some("https://example.com/delete".to_string());
        assert_eq!(judge(&search_delete, &Click), Verdict::Ask(Reason::Submits));

        let mut search_ok = item(Button, "Go", Submits::Search);
        search_ok.form_action = Some("https://example.com/search".to_string());
        assert_eq!(judge(&search_ok, &Click), Verdict::Allow);

        // I3: Refuse invalid/credentialed form_action URLs for both Search and Form.
        for bad in [
            "https://user:pass@example.com/search",
            "javascript:alert(1)",
            "data:text/html,x",
        ] {
            let mut search_bad = item(Button, "Go", Submits::Search);
            search_bad.form_action = Some(bad.to_string());
            assert!(
                matches!(judge(&search_bad, &Click), Verdict::Refuse(_)),
                "search {bad}"
            );
            let mut form_bad = item(Button, "Continue", Submits::Form);
            form_bad.form_action = Some(bad.to_string());
            assert!(
                matches!(judge(&form_bad, &Click), Verdict::Refuse(_)),
                "form {bad}"
            );
        }
    }
}
