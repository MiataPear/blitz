//! Drives the interface the way a person would and checks what it asks the app to do.

use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::{TabId, TabState};
use blitz_runtime::blitz_storage::Bookmark;
use blitz_runtime::{BrowserCommand, TabSnapshot};
use blitz_ui::{
    AiNotice, AiQuote, Artwork, Key, Message, Modifiers, NEW_TAB_URL, PopoverKind, Target, Ui,
    UiCommand, UiModel, WindowCommand, access_tree, target_for_node,
};
use femtovg::Canvas;
use femtovg::renderer::Void;

const SIZE: (f32, f32) = (1440.0, 900.0);
const CTRL: Modifiers = Modifiers {
    primary: true,
    shift: false,
    alt: false,
    ctrl: true,
};
const PLAIN: Modifiers = Modifiers {
    primary: false,
    shift: false,
    alt: false,
    ctrl: false,
};

struct Harness {
    ui: Ui,
    model: UiModel,
    now: Instant,
}

impl Harness {
    fn new(urls: &[&str]) -> Self {
        let tabs = urls
            .iter()
            .zip(1..)
            .map(|(url, id)| TabSnapshot {
                id: TabId(id),
                url: (*url).to_string(),
                title: String::new(),
                state: TabState::Background,
                pinned: false,
                can_go_back: false,
                can_go_forward: false,
            })
            .collect();
        let mut harness = Self {
            ui: Ui::new(),
            model: UiModel {
                tabs,
                active_tab: Some(TabId(1)),
                show_bookmarks_bar: true,
                ..UiModel::default()
            },
            now: Instant::now(),
        };
        harness.layout();
        harness
    }

    fn layout(&mut self) {
        self.ui.layout(SIZE.0, SIZE.1, &self.model);
    }

    fn click(&mut self, target: Target) -> Vec<UiCommand> {
        let region = self.ui.scene().region(target).expect("target is on screen");
        let (x, y) = region.rect.center();
        self.click_at(x, y)
    }

    fn click_at(&mut self, x: f32, y: f32) -> Vec<UiCommand> {
        self.ui.pointer_moved(x, y, self.now);
        let mut commands = self.ui.pointer_down(1, false, &self.model, self.now);
        self.layout();
        commands.extend(self.ui.pointer_up(&self.model, self.now));
        self.layout();
        commands
    }

    fn key(&mut self, key: Key, mods: Modifiers) -> Vec<UiCommand> {
        let commands = self.ui.key(key, mods, &self.model, self.now);
        self.layout();
        commands
    }

    fn typing(&mut self, text: &str) {
        self.ui.text_input(text, &self.model, self.now);
        self.layout();
    }
}

fn navigate(input: &str) -> Vec<UiCommand> {
    vec![UiCommand::Browser(BrowserCommand::Navigate {
        tab_id: TabId(1),
        input: input.to_string(),
    })]
}

#[test]
fn typing_on_a_new_tab_searches_without_clicking_first() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.typing("rust browser");
    assert_eq!(app.ui.focused(), Some(Target::Search));
    assert_eq!(app.key(Key::Enter, PLAIN), navigate("rust browser"));
    assert_eq!(app.ui.focused(), None);
}

#[test]
fn clicking_the_address_selects_the_url_so_typing_replaces_it() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.click(Target::Address);
    assert_eq!(app.ui.state.address.selected_text(), "https://servo.org/");
    app.typing("rust-lang.org");
    assert_eq!(app.key(Key::Enter, PLAIN), navigate("rust-lang.org"));
}

#[test]
fn escape_dismisses_suggestions_then_blurs_then_closes_ai() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.model.bookmarks = vec![Bookmark {
        id: 1,
        url: "https://servo.org/docs".to_string(),
        title: "Servo Docs".to_string(),
        folder: "default".to_string(),
        created_at: 0,
    }];
    app.click(Target::Ai);
    app.ui.state.shared_tabs.push(TabId(1));
    app.key(Key::Char('l'), CTRL);
    app.typing("ser");
    assert!(app.ui.scene().suggestions.is_some());

    // First Esc hides the suggestions dropdown.
    app.key(Key::Escape, PLAIN);
    assert!(app.ui.scene().suggestions.is_none());
    assert_eq!(app.ui.focused(), Some(Target::Address));

    // Second Esc blurs the address field.
    app.key(Key::Escape, PLAIN);
    assert_eq!(app.ui.focused(), None);
    assert!(app.ui.state.ai_open);

    // Third Esc closes the AI panel and clears shared tabs.
    app.key(Key::Escape, PLAIN);
    assert!(!app.ui.state.ai_open);
    assert!(app.ui.state.shared_tabs.is_empty());
}

#[test]
fn escape_abandons_an_address_edit() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.key(Key::Char('l'), CTRL);
    app.typing("half typed");
    // Dismiss suggestions first, then blur.
    app.key(Key::Escape, PLAIN);
    app.key(Key::Escape, PLAIN);
    assert_eq!(app.ui.focused(), None);
    app.key(Key::Char('l'), CTRL);
    assert_eq!(app.ui.state.address.text(), "https://servo.org/");
}

#[test]
fn arrow_keys_navigate_suggestions_and_inline_completion() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.model.bookmarks = vec![
        Bookmark {
            id: 1,
            url: "https://github.com".to_string(),
            title: "GitHub".to_string(),
            folder: "default".to_string(),
            created_at: 0,
        },
        Bookmark {
            id: 2,
            url: "https://git.example.org".to_string(),
            title: "Git Mirror".to_string(),
            folder: "default".to_string(),
            created_at: 0,
        },
    ];
    app.typing("git");
    let suggestions = app.ui.scene().suggestions.as_ref().expect("suggestions");
    assert_eq!(suggestions.inline_completion.as_deref(), Some("hub.com"));
    assert_eq!(suggestions.rows.len(), 3);
    assert!(suggestions.rows[0].selected);

    app.key(Key::Down, PLAIN);
    assert_eq!(app.ui.state.selected_suggestion, 1);
    app.key(Key::Up, PLAIN);
    assert_eq!(app.ui.state.selected_suggestion, 0);
    assert_eq!(app.key(Key::Enter, PLAIN), navigate("https://github.com"));
}

#[test]
fn arrow_keys_navigate_popover_rows_and_escape_restores_trigger_focus() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.ui.focus_on(Target::Menu, true, &app.model, app.now);
    app.key(Key::Enter, PLAIN);
    assert_eq!(app.ui.state.open_popover(), Some(PopoverKind::Menu));

    app.key(Key::Down, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::Row(0)));
    app.key(Key::Down, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::Row(1)));
    app.key(Key::Up, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::Row(0)));

    app.key(Key::Escape, PLAIN);
    assert_eq!(app.ui.state.open_popover(), None);
    assert_eq!(app.ui.focused(), Some(Target::Menu));
}

#[test]
fn ctrl_j_opens_downloads_panel() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.key(Key::Char('j'), CTRL);
    assert_eq!(app.ui.state.open_popover(), Some(PopoverKind::Downloads));
}

#[test]
fn tabs_open_close_and_switch() {
    let mut app = Harness::new(&[NEW_TAB_URL, "https://servo.org"]);
    let activate = |id| vec![UiCommand::Browser(BrowserCommand::ActivateTab(TabId(id)))];
    let close = |id| vec![UiCommand::Browser(BrowserCommand::CloseTab(TabId(id)))];
    assert_eq!(app.click(Target::Tab(TabId(2))), activate(2));
    assert_eq!(app.click(Target::CloseTab(TabId(2))), close(2));
    assert_eq!(app.key(Key::Tab, CTRL), activate(2));
    assert_eq!(app.key(Key::Char('9'), CTRL), activate(2));
    assert_eq!(app.key(Key::Char('w'), CTRL), close(1));
    assert!(matches!(
        app.key(Key::Char('t'), CTRL).as_slice(),
        [UiCommand::Browser(BrowserCommand::OpenTab { url, activate: true, .. })]
            if url == NEW_TAB_URL
    ));
}

#[test]
fn releasing_away_from_a_button_cancels_it() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    let (x, y) = app
        .ui
        .scene()
        .region(Target::NewTab)
        .expect("button")
        .rect
        .center();
    app.ui.pointer_moved(x, y, app.now);
    app.ui.pointer_down(1, false, &app.model, app.now);
    app.ui.pointer_moved(700.0, 700.0, app.now);
    assert_eq!(app.ui.pointer_up(&app.model, app.now), Vec::new());
}

#[test]
fn empty_title_bar_drags_and_double_click_maximizes() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.ui.pointer_moved(900.0, 20.0, app.now);
    let drag = app.ui.pointer_down(1, false, &app.model, app.now);
    assert_eq!(drag, vec![UiCommand::Window(WindowCommand::Drag)]);
    let double = app.ui.pointer_down(2, false, &app.model, app.now);
    assert_eq!(
        double,
        vec![UiCommand::Window(WindowCommand::ToggleMaximize)]
    );
}

#[test]
fn shield_popover_toggles_and_closes_on_outside_click() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.click(Target::Shield);
    assert_eq!(app.ui.state.open_popover(), Some(PopoverKind::Shield));
    app.click(Target::ToggleBlocking);
    assert!(app.ui.state.blocking_paused);
    assert_eq!(app.ui.state.open_popover(), Some(PopoverKind::Shield));

    // The same button closes it again instead of reopening it.
    app.click(Target::Shield);
    assert_eq!(app.ui.state.open_popover(), None);
    app.click(Target::Shield);
    app.click_at(40.0, 600.0);
    assert_eq!(app.ui.state.open_popover(), None);
}

#[test]
fn popover_blocks_clicks_to_what_is_underneath() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.click(Target::Shield);
    let rect = app.ui.scene().popover.as_ref().expect("popover").rect;
    assert_eq!(
        app.click_at(rect.x + 180.0, rect.bottom() - 6.0),
        Vec::new()
    );
    assert_eq!(app.ui.state.open_popover(), Some(PopoverKind::Shield));
}

#[test]
fn keyboard_can_reach_and_use_every_enabled_control() {
    let mut app = Harness::new(&[NEW_TAB_URL, "https://servo.org"]);
    let expected = app
        .ui
        .scene()
        .regions
        .iter()
        .filter(|r| r.enabled && r.target.is_some())
        .count();
    let mut reached = Vec::new();
    for _ in 0..expected {
        app.key(Key::Tab, PLAIN);
        reached.push(app.ui.focused().expect("something is focused"));
    }
    reached.dedup();
    assert_eq!(reached.len(), expected);

    app.ui.focus_on(Target::Shield, true, &app.model, app.now);
    app.key(Key::Enter, PLAIN);
    app.key(Key::Tab, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::ClosePopover));
    app.key(Key::Tab, PLAIN);
    app.key(Key::Space, PLAIN);
    assert!(app.ui.state.blocking_paused);
}

#[test]
fn bookmarking_uses_the_page_and_folders_list_their_links() {
    let mut app = Harness::new(&["https://servo.org"]);
    app.model.bookmarks = vec![Bookmark {
        id: 1,
        url: "https://vinuni.edu.vn".to_string(),
        title: "VinUniversity".to_string(),
        folder: "University".to_string(),
        created_at: 0,
    }];
    app.layout();
    assert!(matches!(
        app.click(Target::Star).as_slice(),
        [UiCommand::Browser(BrowserCommand::ToggleBookmark { url, title, .. })]
            if url == "https://servo.org" && title == "servo.org"
    ));
    app.click(Target::Folder(0));
    assert_eq!(app.click(Target::Row(0)), navigate("https://vinuni.edu.vn"));
}

#[test]
fn ai_disconnected_state_blocks_typing_and_shows_no_checklist() {
    let mut app = Harness::new(&["https://servo.org"]);
    app.model.ai_connected = false;
    app.click(Target::Ai);
    let ai = app.ui.scene().ai.as_ref().expect("ai panel");
    assert!(!ai.connected);
    assert!(ai.check_rows.is_empty());
    assert!(ai.chips.is_empty());
    let prompt_region = app.ui.scene().region(Target::Prompt).expect("prompt");
    assert!(!prompt_region.enabled);
}

#[test]
fn ai_panel_shares_tabs_and_never_invents_an_answer() {
    let mut app = Harness::new(&["https://servo.org", "https://rust-lang.org"]);
    app.model.ai_connected = true;
    app.click(Target::Ai);
    assert!(app.ui.state.shared_tabs.is_empty());

    // Inline tab checklist checks tabs directly.
    app.click(Target::AiTabCheck(TabId(1)));
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1)]);

    // Suggestion fills prompt without sending or adding tabs.
    app.click(Target::AiSuggestion(0));
    assert_eq!(app.ui.state.prompt.text(), "Summarize it");
    assert!(app.ui.state.conversation.is_empty());

    // Add a second tab via the picker popover.
    app.click(Target::AddTab);
    app.click(Target::Row(1));
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1), TabId(2)]);

    app.ui.focus_on(Target::Prompt, false, &app.model, app.now);
    assert_eq!(app.key(Key::Enter, PLAIN), Vec::new());
    let [question, answer] = app.ui.state.conversation.as_slice() else {
        panic!("expected a question and a notice");
    };
    assert_eq!(question.text, "Summarize it");
    assert!(answer.text.contains("No model is connected"));

    // Closing a shared tab emits a TabClosed notice.
    app.model.tabs.remove(1);
    app.layout();
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1)]);
    assert!(matches!(
        app.ui.state.ai_notices.as_slice(),
        [AiNotice::TabClosed { .. }]
    ));

    // Clear chat clears conversation and notices while keeping shared tabs.
    app.click(Target::AiClearChat);
    assert!(app.ui.state.conversation.is_empty());
    assert!(app.ui.state.ai_notices.is_empty());
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1)]);
}

#[test]
fn ai_copy_quote_and_notice_actions_are_clickable() {
    let mut app = Harness::new(&["https://servo.org", "https://rust-lang.org"]);
    app.model.ai_connected = true;
    app.click(Target::Ai);
    app.ui.state.shared_tabs = vec![TabId(1)];
    app.ui.state.conversation = vec![Message {
        from_user: false,
        text: "Answer body.".to_string(),
        quote: Some(AiQuote {
            quote: "Quoted passage.".to_string(),
            tab_id: Some(TabId(2)),
            tab_title: "rust-lang.org".to_string(),
            url: "https://rust-lang.org".to_string(),
        }),
        follow_up: None,
        show_actions: true,
    }];
    app.ui.state.ai_notices = vec![AiNotice::TabClosed {
        title: "Old tab".to_string(),
        url: "https://example.com".to_string(),
    }];
    app.layout();

    assert_eq!(
        app.click(Target::AiQuote(0)),
        vec![UiCommand::Browser(BrowserCommand::ActivateTab(TabId(2)))]
    );
    let copied = app.click(Target::AiCopy(0));
    assert!(matches!(copied.as_slice(), [UiCommand::Copy(text)] if text.contains("Answer body.")));
    assert!(app.ui.next_frame(app.now).is_some());
    app.ui.tick(&app.model, app.now + Duration::from_secs(3));
    assert_eq!(app.ui.next_frame(app.now + Duration::from_secs(3)), None);

    let reopen = app.click(Target::AiNoticeAction(0, 0));
    assert!(matches!(
        reopen.as_slice(),
        [UiCommand::Browser(BrowserCommand::OpenTab { url, .. })] if url == "https://example.com"
    ));
}

#[test]
fn tooltip_waits_500ms_and_switches_instantly_while_warm() {
    let mut app = Harness::new(&["https://servo.org"]);
    let shield_center = app
        .ui
        .scene()
        .region(Target::Shield)
        .expect("shield")
        .rect
        .center();
    app.ui
        .pointer_moved(shield_center.0, shield_center.1, app.now);
    app.ui.tick(&app.model, app.now);
    assert!(app.ui.scene().tooltip.is_none());

    let shown_at = app.now + Duration::from_millis(520);
    app.ui.tick(&app.model, shown_at);
    assert_eq!(
        app.ui.scene().tooltip.as_ref().map(|t| t.label.as_str()),
        Some("Ad blocker")
    );

    // Moving straight to Menu switches the tooltip instantly.
    let menu_center = app
        .ui
        .scene()
        .region(Target::Menu)
        .expect("menu")
        .rect
        .center();
    app.ui.pointer_moved(menu_center.0, menu_center.1, shown_at);
    app.ui.tick(&app.model, shown_at);
    assert_eq!(
        app.ui.scene().tooltip.as_ref().map(|t| t.label.as_str()),
        Some("More options")
    );
}

#[test]
fn interface_goes_idle_when_nothing_moves() {
    let mut app = Harness::new(&["https://servo.org"]);
    assert_eq!(app.ui.next_frame(app.now), None);
    app.click(Target::Shield);
    assert!(app.ui.next_frame(app.now).is_some());
    let later = app.now + Duration::from_secs(1);
    assert_eq!(app.ui.next_frame(later), None);

    let mut start = Harness::new(&[NEW_TAB_URL]);
    assert!(start.ui.next_frame(start.now).is_some(), "wallpaper plays");
    start.click(Target::ToggleMotion);
    assert_eq!(
        start.ui.next_frame(start.now + Duration::from_secs(1)),
        None
    );
    start.click(Target::ToggleMotion);
    start.ui.window_focus(false, start.now);
    assert_eq!(
        start.ui.next_frame(start.now + Duration::from_secs(1)),
        None
    );
}

#[test]
fn reduced_motion_keeps_fade_and_stops_movement() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.ui.state.reduced_motion = true;
    app.layout();
    assert!(!app.ui.wallpaper_playing());
    app.click(Target::Menu);
    // Fades still animate for 180 ms under reduced motion, then stop.
    assert!(app.ui.next_frame(app.now).is_some());
    assert_eq!(
        app.ui.next_frame(app.now + Duration::from_millis(200)),
        None
    );
}

#[test]
fn screen_readers_see_the_same_controls() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.ui.focus_on(Target::Search, false, &app.model, app.now);
    let update = access_tree(&app.ui, &app.model, 1.0);
    let targets = app
        .ui
        .scene()
        .regions
        .iter()
        .filter(|r| r.target.is_some())
        .count();
    assert_eq!(update.nodes.len(), targets + 1);
    assert_eq!(target_for_node(&app.ui, update.focus), Some(Target::Search));
    for (_, node) in &update.nodes {
        assert!(node.label().is_some_and(|label| !label.is_empty()));
    }
}

#[test]
fn every_state_paints_without_a_gpu() {
    let mut app = Harness::new(&[NEW_TAB_URL, "https://servo.org"]);
    app.model.ai_connected = true;
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    for kind in [
        PopoverKind::Shield,
        PopoverKind::Downloads,
        PopoverKind::Menu,
        PopoverKind::History,
        PopoverKind::Folder(0),
        PopoverKind::MoreBookmarks,
        PopoverKind::EditStartPage,
        PopoverKind::TabPicker,
    ] {
        for tab in [1, 2] {
            app.model.active_tab = Some(TabId(tab));
            app.ui.state.ai_open = tab == 1;
            app.ui.open_popover(kind, app.now);
            app.layout();
            app.ui
                .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
            canvas.flush_to_output(());
        }
    }
}
