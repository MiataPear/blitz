//! What may happen on a page, what needs the person's OK, and what is refused.

use blitz_core::page::{Item, ItemKind, PageAction, PageKey, Seen, Submits, plain_words};

use crate::sites::{Site, site};
use crate::words::{is_consequential, visible};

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
/// [`Reason::Words`], [`Reason::SendsMessage`], [`Reason::AgentSaid`]. After an OK for a new
/// site, add it to `known` and judge again, as the other reasons still count. After an OK for any
/// other, act: the card has shown what the item is called and what its form holds.
#[must_use]
pub fn on_item(seen: &Seen, action: &PageAction, agent_says: bool, known: &[Site]) -> Verdict {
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
        if submits(item, action) {
            return Verdict::Ask(Reason::Submits);
        }
        let option = match action {
            PageAction::Choose(option) => Some(option),
            _ => None,
        };
        if let Some(words) = option
            .into_iter()
            .chain([&item.name])
            .find(|words| is_consequential(words))
            // In a message box, that Enter sends it says more than what the box is called.
            .filter(|_| effect == Effect::Uses || item.submits == Submits::Search)
        {
            return Verdict::Ask(Reason::Words(shown(words, MAX_NAME)));
        }
        if effect == Effect::Enters && item.submits == Submits::No {
            return Verdict::Ask(Reason::SendsMessage);
        }
    }
    if agent_says {
        return Verdict::Ask(Reason::AgentSaid);
    }
    Verdict::Allow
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
    let is_script = destination
        .split_once(':')
        .is_some_and(|(scheme, _)| scheme.trim().eq_ignore_ascii_case("javascript"));
    if is_script {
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

fn refusal(item: &Item, action: &PageAction) -> Option<&'static str> {
    if matches!(action, PageAction::Scroll { .. }) {
        return None;
    }
    if item.secret {
        return Some(
            "This field is secret. Use ask_user to have the user fill it in on the page. Never ask \
             for what goes in it.",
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
        // Enter can send the form these are in, and the page script doesn't say whether it does.
        ItemKind::Checkbox | ItemKind::Radio => is_enter || item.submits == Submits::Form,
        _ => item.submits == Submits::Form,
    }
}

/// A page's or model's words as one line for a card: cut at `most` characters, and without anything
/// that can't be seen or could rearrange what is around it.
#[must_use]
pub fn shown(text: &str, most: usize) -> String {
    let seen: String = plain_words(text, usize::MAX)
        .chars()
        .filter_map(visible)
        .collect();
    let line = seen.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let cut: String = line.chars().take(most).collect();
    format!("{}…", cut.trim_end())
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
                value: None,
                options: Vec::new(),
                secret: false,
                submits,
                destination: None,
            },
            form: Vec::new(),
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
            let seen = item(kind, "Next", Submits::Form);
            for action in [Click, Press(PageKey::Enter), Press(PageKey::Space)] {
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
        // Enter in a checkbox sends its form too, and the page script doesn't say so.
        for kind in [Checkbox, Radio] {
            let seen = item(kind, "Blue", Submits::No);
            assert_eq!(
                judge(&seen, &Press(PageKey::Enter)),
                Verdict::Ask(Reason::Submits)
            );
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
        let share = item(Dropdown, "Share with", Submits::No);
        assert_eq!(
            judge(&share, &Choose("Everyone".into())),
            words("Share with")
        );
    }

    #[test]
    fn harmless_words_do_not() {
        for name in ["Border", "Payload docs", "Next page", ""] {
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
                assert!(why.contains("ask_user"));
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
                PageKey::Backspace,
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
        let long = item(Button, &"buy ".repeat(5_000), Submits::No);
        let Verdict::Ask(Reason::Words(text)) = judge(&long, &Click) else {
            panic!("it buys");
        };
        assert!(text.chars().count() <= 121);
    }
}
