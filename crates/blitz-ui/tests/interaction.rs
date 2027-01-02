//! Drives the interface the way a person would and checks what it asks the app to do.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::page::{Choice, ControlId, DialogAnswer, DialogKind};
use blitz_runtime::blitz_core::{AddressState, TabId, TabState};
use blitz_runtime::blitz_storage::{Bookmark, Chat};
use blitz_runtime::{BrowserCommand, TabSnapshot};
use blitz_ui::geometry::Rect;
use blitz_ui::{
    Agent, AgentCommand, AgentEvent, AiNotice, AiQuote, AiStatus, Approval, Artwork, ChatCommand,
    ChatEvent, ConnectRequest, ConnectStatus, ContextMenu, CursorStyle, EXPENSES_URL, ExpensesPage,
    Key, MIN_WINDOW, Message, ModelInfo, Modifiers, NEW_TAB_URL, PageCommand, PageDialog,
    PageDropdown, PageItem, PopoverKind, Roam, StepState, Target, Task, TaskFile, TaskStatus, Ui,
    UiCommand, UiModel, VoiceCommand, WindowCommand, access_tree, default_shortcuts,
    target_for_node,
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
                address: AddressState::Confirmed,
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
                shortcuts: default_shortcuts(),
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
fn a_page_in_full_screen_has_the_window_to_itself() {
    let mut app = Harness::new(&["https://example.com/video", NEW_TAB_URL]);
    app.model.active_tab = Some(app.model.tabs[0].id);
    app.model.full_screen = true;
    app.layout();
    let scene = app.ui.scene();
    let (width, height) = scene.size;
    assert!(scene.full_screen && scene.shows_web_page());
    assert_eq!(scene.page, Rect::new(0.0, 0.0, width, height));
    assert!(scene.regions.is_empty(), "{:?}", scene.regions);
    assert!(app.ui.next_frame(Instant::now()).is_some(), "a notice ends");

    // The new tab page is Blitz's own.
    app.model.active_tab = Some(app.model.tabs[1].id);
    app.layout();
    assert!(!app.ui.scene().full_screen);
    assert!(app.ui.scene().region(Target::Menu).is_some());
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
fn enter_goes_where_the_text_says_unless_a_suggestion_completes_it() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.model.bookmarks = vec![Bookmark {
        id: 1,
        url: "https://gmail.com".to_string(),
        title: "Gmail".to_string(),
        folder: "default".to_string(),
        created_at: 0,
    }];
    // "mail" is only in the middle of the bookmark, so it is a search. The bookmark stays on offer.
    app.typing("mail");
    let suggestions = app.ui.scene().suggestions.as_ref().expect("suggestions");
    assert_eq!(suggestions.rows.len(), 2);
    assert!(suggestions.rows[0].selected);
    assert_eq!(suggestions.rows[1].title, "Gmail");
    assert_eq!(app.key(Key::Enter, PLAIN), navigate("mail"));

    // A whole address goes to that address.
    let mut app = Harness::new(&["https://servo.org"]);
    app.key(Key::Char('l'), CTRL);
    app.typing("servo.org");
    assert_eq!(app.key(Key::Enter, PLAIN), navigate("servo.org"));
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
    for paused in [true, false, true] {
        assert_eq!(
            app.click(Target::ToggleBlocking),
            [UiCommand::Browser(BrowserCommand::SetBlockingPaused(
                paused
            ))]
        );
        assert_eq!(app.ui.state.blocking_paused, paused);
    }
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
    // The connect form takes the chat bar's place, so there is nowhere to type a message.
    assert!(ai.connect.is_some());
    for target in [Target::Prompt, Target::AiMic, Target::AiAttach] {
        assert!(app.ui.scene().region(target).is_none(), "{target:?}");
    }
    app.typing("hello");
    assert!(app.ui.state.prompt.text().is_empty());
}

#[test]
fn ai_panel_shares_tabs_and_never_invents_an_answer() {
    let mut app = Harness::new(&["https://servo.org", "https://rust-lang.org"]);
    app.model.ai_connected = true;
    app.model.agents_ready = true;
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
    assert!(matches!(
        app.key(Key::Enter, PLAIN).as_slice(),
        [UiCommand::Agent(AgentCommand::Start { .. })]
    ));
    let [question] = app.ui.state.conversation.as_slice() else {
        panic!("expected only the question");
    };
    assert_eq!(question.text, "Summarize it");

    // Closing a shared tab emits a TabClosed notice.
    app.model.tabs.remove(1);
    app.layout();
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1)]);
    assert!(matches!(
        app.ui.state.ai_notices.as_slice(),
        [AiNotice::TabClosed { .. }]
    ));

    app.event(AgentEvent::Finished {
        result: "Done".to_string(),
    });
    // A new chat clears conversation and notices while keeping shared tabs.
    app.click(Target::AiNewChat);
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
        ..Message::default()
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
    // It stays for as long as the pointer does.
    for later in [0, 200, 310, 490, 510, 5000] {
        app.ui
            .tick(&app.model, shown_at + Duration::from_millis(later));
        assert_eq!(
            app.ui.scene().tooltip.as_ref().map(|t| t.label.as_str()),
            Some("More options"),
            "after {later} ms"
        );
    }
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
    // The window and the clock come on top of the controls.
    assert_eq!(update.nodes.len(), targets + 2);
    assert_eq!(target_for_node(&app.ui, update.focus), Some(Target::Search));
    for (_, node) in &update.nodes {
        assert!(node.label().is_some_and(|label| !label.is_empty()));
    }
}

#[test]
fn the_clock_is_centred_and_reads_as_plain_text() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.model.clock = "21:08".to_string();
    app.layout();
    let clock = app.ui.scene().start.as_ref().expect("start page").clock;
    assert!((clock.center().0 - 720.0).abs() <= 0.5, "{clock:?}");
    let search = app.ui.scene().region(Target::Search).expect("search").rect;
    assert!((search.y - clock.bottom() - 52.0).abs() <= 0.5, "{clock:?}");
    let update = access_tree(&app.ui, &app.model, 1.0);
    let read = update.nodes.iter().any(|(_, n)| n.value() == Some("21:08"));
    assert!(read, "the time is read as text");
}

/// A window that is painted without a GPU.
struct Window {
    canvas: Canvas<Void>,
    artwork: Artwork,
}

impl Window {
    fn new(app: &Harness) -> Self {
        let mut canvas =
            Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
        canvas.set_size(SIZE.0 as u32, SIZE.1 as u32, 1.0);
        Self {
            canvas,
            artwork: Artwork::default(),
        }
    }

    /// Paint a frame. Returns whether there was anything new in it.
    fn paint(&mut self, app: &mut Harness) -> bool {
        let Self { canvas, artwork } = self;
        let new = app.ui.paint(canvas, artwork, &app.model, 1.0, app.now);
        canvas.flush_to_output(());
        new
    }
}

#[test]
fn only_something_new_is_painted() {
    let mut app = Harness::new(&["https://servo.org"]);
    let mut window = Window::new(&app);
    assert!(window.paint(&mut app));
    assert!(!window.paint(&mut app));

    let menu = app.ui.scene().region(Target::Menu).expect("menu").rect;
    let (x, y) = menu.center();
    assert!(app.ui.pointer_moved(x, y, app.now));
    assert!(window.paint(&mut app), "the button lights up");
    assert!(!app.ui.pointer_moved(x + 1.0, y, app.now));
    assert!(!window.paint(&mut app), "nothing changes on the button");
    app.now += Duration::from_millis(600);
    assert!(window.paint(&mut app), "its tooltip shows");
    assert!(!window.paint(&mut app));

    window.artwork.repaint();
    assert!(window.paint(&mut app), "the window may have been lost");
    app.layout();
    assert!(!window.paint(&mut app), "a new layout looks the same");
}

#[test]
fn butterflies_keep_their_pace_while_other_things_move() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    let mut window = Window::new(&app);
    window.paint(&mut app);
    let next = app.ui.next_frame(app.now).expect("butterflies fly");
    for _ in 0..4 {
        app.now += Duration::from_millis(7);
        assert!(!window.paint(&mut app), "they rest between two frames");
        assert_eq!(app.ui.next_frame(app.now), Some(next));
    }
    app.now = next;
    assert!(window.paint(&mut app));
    let after = app.ui.next_frame(app.now).expect("butterflies fly on");
    assert_eq!(after - next, Duration::from_millis(50));
}

#[test]
fn every_state_paints_without_a_gpu() {
    let mut app = Harness::new(&[NEW_TAB_URL, "https://servo.org"]);
    app.model.ai_connected = true;
    app.model.assistant = Some(info());
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    for kind in [
        PopoverKind::Shield,
        PopoverKind::Downloads,
        PopoverKind::Menu,
        PopoverKind::History,
        PopoverKind::SearchEngines,
        PopoverKind::Folder(0),
        PopoverKind::MoreBookmarks,
        PopoverKind::EditStartPage,
        PopoverKind::Shortcut(None),
        PopoverKind::Shortcut(Some(0)),
        PopoverKind::TabPicker,
        PopoverKind::Assistant,
        PopoverKind::Context(ContextMenu::Tab(TabId(1))),
        PopoverKind::Context(ContextMenu::Field(Target::Address)),
        PopoverKind::Context(ContextMenu::Page),
        PopoverKind::Context(ContextMenu::StartPage),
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

// --- Bolt: tasks, voice, attachments ------------------------------------------------------------

/// A panel with one shared tab and something that can run tasks.
fn bolt() -> Harness {
    let mut app = Harness::new(&["https://servo.org", "https://rust-lang.org"]);
    app.model.ai_connected = true;
    app.model.agents_ready = true;
    app.model.voice_ready = true;
    app.click(Target::Ai);
    app.click(Target::AiTabCheck(TabId(1)));
    app
}

fn agent(name: &str, cursor: CursorStyle) -> Agent {
    Agent {
        name: name.to_string(),
        activity: "Reading".to_string(),
        cursor,
    }
}

fn approval() -> AgentEvent {
    AgentEvent::ApprovalNeeded(Approval {
        id: 1,
        title: "Submit 12 expenses?".to_string(),
        detail: "$842.50 on Brex. One is over your $400 limit.".to_string(),
        confirm: "Submit".to_string(),
    })
}

impl Harness {
    fn send(&mut self, text: &str) -> Vec<UiCommand> {
        self.ui
            .focus_on(Target::Prompt, false, &self.model, self.now);
        self.typing(text);
        self.key(Key::Enter, PLAIN)
    }

    fn event(&mut self, event: AgentEvent) {
        self.ui.agent_event(event, self.now);
        self.layout();
    }

    fn start_task(&mut self, steps: usize) {
        let commands = self.send("Check the receipts");
        assert!(matches!(
            commands.as_slice(),
            [UiCommand::Agent(AgentCommand::Start { text, tabs, .. })]
                if text == "Check the receipts" && tabs == &[TabId(1)]
        ));
        self.event(AgentEvent::Planned {
            agents: vec![
                agent("Verifier", CursorStyle::Solid),
                agent("Exporter", CursorStyle::Outlined),
            ],
            steps: (1..=steps).map(|n| format!("Step {n}")).collect(),
        });
    }

    fn status(&self) -> TaskStatus {
        self.ui.state.tasks.last().expect("a task").status()
    }

    fn header(&self) -> Vec<&'static str> {
        let ai = self.ui.scene().ai.as_ref().expect("ai panel");
        ai.header_buttons.iter().map(|b| b.label).collect()
    }
}

const fn agents(command: AgentCommand) -> UiCommand {
    UiCommand::Agent(command)
}

#[test]
fn bolt_is_the_only_name_people_see_or_hear() {
    let mut app = Harness::new(&["https://servo.org"]);
    for connected in [false, true] {
        app.model.ai_connected = connected;
        app.ui.set_ai_open(true, app.now);
        app.layout();
        let ai = app.ui.scene().ai.as_ref().expect("ai panel");
        let heading = &ai.heading.as_ref().expect("introduction").text;
        let heading = heading.lines().collect::<Vec<_>>().join(" ");
        assert_eq!(heading, "Meet Bolt, your browsing companion");
        let labels = app.ui.scene().regions.iter().map(|r| r.label.as_str());
        assert!(labels.clone().any(|label| label == "Bolt"));
        assert!(labels.into_iter().all(|label| !label.contains("Blitz AI")));
    }
}

#[test]
fn task_waits_for_a_click_before_submitting() {
    let mut app = bolt();
    app.start_task(4);
    assert_eq!(app.header(), ["Pause"]);
    app.event(approval());
    assert_eq!(app.status(), TaskStatus::NeedsApproval);
    assert!(
        app.ui
            .state
            .announcement()
            .is_some_and(|a| a.contains("OK. Submit 12"))
    );

    assert_eq!(
        app.click(Target::AiApprove(1)),
        vec![agents(AgentCommand::Approve(1))]
    );
    assert!(
        app.ui.scene().region(Target::AiApprove(1)).is_none(),
        "answered once"
    );
    app.event(AgentEvent::Finished {
        result: "Submitted.".to_string(),
    });
    assert_eq!(app.status(), TaskStatus::Finished);
    assert_eq!(app.header(), ["New chat"]);
    assert_eq!(app.ui.state.tasks[0].steps.len(), 4, "steps stay");
}

#[test]
fn pausing_during_approval_brings_the_question_back() {
    let mut app = bolt();
    app.start_task(4);
    app.event(approval());
    assert_eq!(
        app.click(Target::AiPause),
        vec![agents(AgentCommand::Pause)]
    );
    assert_eq!(app.status(), TaskStatus::Paused);
    assert_eq!(app.header(), ["Stop", "Resume"]);
    assert!(app.ui.scene().region(Target::AiApprove(1)).is_none());
    assert_eq!(
        app.click(Target::AiPause),
        vec![agents(AgentCommand::Resume)]
    );
    assert!(app.ui.scene().region(Target::AiApprove(1)).is_some());

    assert_eq!(
        app.click(Target::AiDecline(1)),
        vec![agents(AgentCommand::Decline(1))]
    );
    assert_eq!(app.status(), TaskStatus::Paused, "Not yet pauses");
    assert_eq!(app.click(Target::AiStop), vec![agents(AgentCommand::Stop)]);
    assert_eq!(app.status(), TaskStatus::Finished);
}

#[test]
fn steering_while_paused_keeps_the_task_paused() {
    let mut app = bolt();
    app.start_task(4);
    app.click(Target::AiPause);
    // Steering still works after the last shared tab is taken away.
    app.ui.state.shared_tabs.clear();
    let commands = app.send("Skip the taxi rides");
    assert!(matches!(
        commands.as_slice(),
        [UiCommand::Agent(AgentCommand::Steer { text, .. })] if text == "Skip the taxi rides"
    ));
    assert_eq!(app.status(), TaskStatus::Paused);
    assert_eq!(app.ui.state.tasks.len(), 1);
    app.event(AgentEvent::Said("Noted.".to_string()));
    let last = app.ui.state.conversation.last().expect("a reply");
    assert!(!last.from_user && last.text == "Noted.");
}

#[test]
fn closing_the_panel_pauses_work_and_closes_the_microphone() {
    let mut app = bolt();
    app.start_task(4);
    app.click(Target::AiMic);
    assert_eq!(
        app.click(Target::CloseAi),
        vec![
            UiCommand::Voice(VoiceCommand::Cancel),
            agents(AgentCommand::Pause)
        ]
    );
    assert!(app.ui.state.voice.is_none());
    assert_eq!(app.status(), TaskStatus::Paused);
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1)]);
}

#[test]
fn long_tasks_scroll_under_a_pinned_question() {
    let mut app = bolt();
    app.start_task(24);
    app.event(approval());
    app.ui.layout(820.0, 600.0, &app.model);
    let ai = app.ui.scene().ai.clone().expect("ai panel");
    let card = ai.approval.expect("approval card").rect;
    assert!(card.bottom() <= ai.composer.y && card.y >= ai.header.bottom());
    assert!(ai.conversation.bottom() <= card.y);
    assert!(ai.max_scroll > 0.0);
    assert!(
        (ai.scroll - ai.max_scroll).abs() < 0.5,
        "follows the newest"
    );

    let (x, y) = ai.conversation.center();
    app.ui.pointer_moved(x, y, app.now);
    assert!(app.ui.scroll(-120.0));
    app.ui.layout(820.0, 600.0, &app.model);
    let up = app.ui.scene().ai.as_ref().expect("ai panel").scroll;
    assert!((up - (ai.max_scroll - 120.0)).abs() < 0.5);

    // The visible part is short here, so getting back takes more than one page.
    for _ in 0..3 {
        app.ui.key(Key::PageDown, PLAIN, &app.model, app.now);
        app.ui.layout(820.0, 600.0, &app.model);
    }
    assert_eq!(app.ui.state.ai_scroll, None, "back to following");
    assert!(!app.ui.scroll(50.0), "already at the end");
}

#[test]
fn butterfly_moves_only_when_it_should() {
    let mut canvas_app = bolt();
    let mut canvas =
        Canvas::new_with_text_context(Void, canvas_app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    let mut settle = |app: &mut Harness| {
        app.ui.focus_on(Target::Send, false, &app.model, app.now);
        for _ in 0..40 {
            app.now += Duration::from_millis(100);
            app.ui
                .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
        }
        canvas.flush_to_output(());
        app.ui.next_frame(app.now)
    };
    let app = &mut canvas_app;
    app.start_task(2);
    assert!(settle(app).is_some(), "working");
    app.ui.window_focus(false, app.now);
    assert_eq!(settle(app), None, "another window has focus");
    app.ui.window_focus(true, app.now);
    app.event(approval());
    assert_eq!(settle(app), None, "asking holds still");
    app.click(Target::AiPause);
    assert_eq!(settle(app), None, "paused holds still");
    app.click(Target::AiPause);
    app.click(Target::AiApprove(1));
    app.ui.state.reduced_motion = true;
    assert_eq!(settle(app), None, "reduced motion");
}

#[test]
fn voice_adds_editable_text_and_never_sends_it() {
    let mut app = bolt();
    app.ui.focus_on(Target::Prompt, false, &app.model, app.now);
    app.typing("Check the");
    assert_eq!(
        app.click(Target::AiMic),
        vec![UiCommand::Voice(VoiceCommand::Start)]
    );
    app.ui.voice_level(0.8);
    let later = app.now + Duration::from_secs(1);
    assert!(
        app.ui.next_frame(later).is_some(),
        "waveform and timer move"
    );
    assert!(app.ui.scene().region(Target::AiMic).is_none());

    // Send has become Done, and Enter presses it.
    assert_eq!(
        app.key(Key::Enter, PLAIN),
        vec![UiCommand::Voice(VoiceCommand::Finish)]
    );
    assert_eq!(app.key(Key::Enter, PLAIN), Vec::new(), "only once");
    app.ui.voice_text(" Q4 receipts. ", app.now);
    app.layout();
    assert_eq!(app.ui.state.prompt.text(), "Check the Q4 receipts.");
    assert!(app.ui.state.conversation.is_empty());
    assert_eq!(app.ui.focused(), Some(Target::Prompt));
}

#[test]
fn cancelling_voice_keeps_typed_text_and_ignores_late_speech() {
    let mut app = bolt();
    app.ui.focus_on(Target::Prompt, false, &app.model, app.now);
    app.typing("Check the");
    for by_key in [true, false] {
        app.click(Target::AiMic);
        let commands = if by_key {
            app.key(Key::Escape, PLAIN)
        } else {
            app.click(Target::AiVoiceCancel)
        };
        assert_eq!(commands, vec![UiCommand::Voice(VoiceCommand::Cancel)]);
        app.ui.voice_text("too late", app.now);
        assert_eq!(app.ui.state.prompt.text(), "Check the");
        assert!(app.ui.state.ai_open);
    }
}

#[test]
fn voice_problems_are_explained_above_the_chat_bar() {
    let mut app = bolt();
    app.click(Target::AiMic);
    app.ui.voice_failed("No microphone found.", app.now);
    app.layout();
    assert!(app.ui.state.voice.is_none());
    let ai = app.ui.scene().ai.as_ref().expect("ai panel");
    let note = ai.note.as_ref().expect("a note");
    assert!(note.text.lines().eq(["No microphone found."]));
    assert!(note.top < ai.docked_strip.y);

    // The next try starts clean, and silence is explained too.
    app.click(Target::AiMic);
    assert!(app.ui.state.composer_note.is_none());
    app.ui.voice_text("  ", app.now);
    assert!(app.ui.state.composer_note.is_some());
    assert!(app.ui.state.prompt.text().is_empty());
}

#[test]
fn attachments_are_listed_once_scroll_and_go_with_the_message() {
    let mut app = bolt();
    assert_eq!(app.click(Target::AiAttach), vec![UiCommand::PickFiles]);
    let long = format!("C:/docs/{}.pdf", "very long name ".repeat(12));
    let mut paths: Vec<PathBuf> = vec!["C:/docs/policy.pdf".into(), long.into()];
    paths.push("C:/docs/policy.pdf".into());
    app.ui.attach(paths);
    app.layout();
    assert_eq!(app.ui.state.attachments.len(), 2, "duplicates are skipped");

    app.ui
        .attach((0..9).map(|n| format!("C:/docs/{n}.csv").into()).collect());
    app.layout();
    let ai = app.ui.scene().ai.clone().expect("ai panel");
    assert!(ai.attachment_rows > 2);
    for chip in ai.attachments.iter().filter(|chip| chip.rect.w > 0.0) {
        assert!(chip.rect.right() <= ai.composer.right() && chip.rect.y >= ai.composer.y);
        assert!(chip.rect.bottom() <= ai.prompt.y);
    }
    // Keyboard focus brings a hidden attachment into view.
    let first = Target::AiRemoveAttachment(0);
    app.ui.focus_on(first, true, &app.model, app.now);
    app.layout();
    let shown = app.ui.scene().region(first).expect("first attachment");
    assert!(shown.rect.w > 0.0);

    app.click(first);
    assert_eq!(app.ui.state.attachments.len(), 10);
    let commands = app.send("Use these");
    assert!(matches!(
        commands.as_slice(),
        [UiCommand::Agent(AgentCommand::Start { attachments, .. })] if attachments.len() == 10
    ));
    assert!(app.ui.state.attachments.is_empty());
    assert_eq!(app.ui.state.conversation[0].attachments.len(), 10);
}

#[test]
fn voice_and_attachments_wait_until_they_can_work() {
    let mut app = Harness::new(&["https://servo.org"]);
    app.model.ai_connected = true;
    app.click(Target::Ai);
    for target in [Target::AiMic, Target::AiAttach] {
        let region = app.ui.scene().region(target).expect("in the chat bar");
        assert!(!region.enabled, "{target:?}");
    }
    assert_eq!(app.click(Target::AiMic), Vec::new());
}

#[test]
fn every_bolt_state_paints_and_is_announced() {
    let mut app = bolt();
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    let mut paint = |app: &mut Harness| {
        app.layout();
        app.now += Duration::from_millis(100);
        app.ui
            .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
        canvas.flush_to_output(());
        let update = access_tree(&app.ui, &app.model, 1.0);
        let live = update.nodes.iter().filter(|(_, n)| n.live().is_some());
        assert_eq!(live.count(), 1, "one status line");
    };
    app.start_task(3);
    app.event(AgentEvent::FileReady(TaskFile {
        name: "Q4.csv".to_string(),
        detail: "12 rows".to_string(),
    }));
    app.event(AgentEvent::Step {
        index: 0,
        label: "Flagged one".to_string(),
        state: StepState::Flagged,
    });
    paint(&mut app);
    assert_eq!(
        app.click(Target::AiTaskFile(0, 0)),
        vec![agents(AgentCommand::OpenFile("Q4.csv".to_string()))]
    );
    app.event(approval());
    paint(&mut app);
    app.click(Target::AiPause);
    paint(&mut app);
    app.click(Target::AiMic);
    app.ui.voice_level(1.0);
    paint(&mut app);
    app.ui.voice_transcribing();
    paint(&mut app);
}

#[test]
fn start_view_stays_below_the_header_in_a_small_window() {
    let urls: Vec<String> = (0..8).map(|n| format!("https://site{n}.org")).collect();
    let urls: Vec<&str> = urls.iter().map(String::as_str).collect();
    let mut app = Harness::new(&urls);
    app.model.ai_connected = true;
    app.model.active_tab = Some(TabId(8));
    app.click(Target::Ai);
    app.ui.state.prompt.set("a long message ".repeat(40));
    app.ui
        .attach((0..9).map(|n| format!("C:/docs/{n}.csv").into()).collect());
    for (width, height) in [MIN_WINDOW, (820.0, 600.0), (1440.0, 900.0)] {
        app.ui.layout(width, height, &app.model);
        let ai = app.ui.scene().ai.as_ref().expect("ai panel");
        for row in &ai.check_rows {
            assert!(row.rect.y >= ai.header.bottom());
        }
        if let Some(top) = ai.question_top {
            assert!(top >= ai.header.bottom());
            assert!(ai.check_rows.iter().any(|row| row.tab_id == TabId(8)));
        }
    }
    let ai = app.ui.scene().ai.as_ref().expect("ai panel");
    assert!(ai.question_top.is_some(), "room for the list at full size");
}

// --- Agents' cursors on the page ----------------------------------------------------------------

/// A task under way on the sample page, which is tab 1.
fn on_expenses() -> Harness {
    let mut app = Harness::new(&[EXPENSES_URL, "https://rust-lang.org"]);
    app.model.ai_connected = true;
    app.model.agents_ready = true;
    app.model.expenses = Some(ExpensesPage::default());
    app.click(Target::Ai);
    app.click(Target::AiTabCheck(TabId(1)));
    app.start_task(4);
    app
}

fn point(agent: usize, tab: u64, element: &str) -> AgentEvent {
    AgentEvent::Point {
        agent,
        tab: TabId(tab),
        element: element.to_string(),
        click: true,
    }
}

/// Paint so cursors catch up with their task, then ask when the next frame is due.
fn paint_at(app: &mut Harness, millis: u64) -> Option<Instant> {
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    app.now += Duration::from_millis(millis);
    app.ui
        .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
    canvas.flush_to_output(());
    app.ui.next_frame(app.now)
}

#[test]
fn every_element_the_agents_use_is_visible_at_every_size() {
    let mut app = on_expenses();
    for (width, height) in [
        MIN_WINDOW,
        (1000.0, 700.0),
        (1440.0, 900.0),
        (2560.0, 1440.0),
    ] {
        app.ui.layout(width, height, &app.model);
        let scene = app.ui.scene();
        let visible = scene.visible_page();
        for name in [
            "export",
            "submit",
            "total",
            "receipts:0",
            "receipts:3",
            "amount:1",
            "category:2",
        ] {
            let rect = scene.page_element(TabId(1), name).expect(name);
            assert!(rect.w > 40.0 && rect.h > 20.0, "{name} at {width}");
            assert!(rect.x >= visible.x && rect.right() <= visible.right() + 0.5);
            assert!(rect.y >= visible.y && rect.bottom() <= visible.bottom());
        }
        let page = scene.expenses.as_ref().expect("sample page");
        assert!(page.export.x >= page.submit.right() || page.submit.x >= page.export.right());
        assert_eq!(scene.page_element(TabId(1), "amount:9"), None);
        assert_eq!(scene.page_element(TabId(2), "submit"), None);
    }
}

#[test]
fn cursors_travel_pause_and_leave_with_their_task() {
    let mut app = on_expenses();
    app.event(point(0, 1, "receipts:0"));
    app.event(point(1, 1, "export"));
    app.event(point(0, 1, "receipts:1"));
    assert_eq!(app.ui.cursors().len(), 2, "one each");
    app.ui.state.motion_paused = true;

    paint_at(&mut app, 200);
    let to = Some((100.0, 100.0));
    let size = (900.0, 700.0);
    app.click(Target::AiPause);
    paint_at(&mut app, 0);
    let held = app.ui.cursors()[0].position(to, size, false, app.now);
    paint_at(&mut app, 5000);
    let cursor = &app.ui.cursors()[0];
    assert!(cursor.is_held() && !cursor.arrived(app.now));
    assert_eq!(cursor.position(to, size, false, app.now), held);

    app.click(Target::AiPause);
    paint_at(&mut app, 0);
    paint_at(&mut app, 1000);
    assert!(app.ui.cursors().iter().all(|c| c.arrived(app.now)));

    app.click(Target::AiPause);
    app.click(Target::AiStop);
    paint_at(&mut app, 0);
    paint_at(&mut app, 500);
    assert!(app.ui.cursors().is_empty(), "gone once the task is over");
}

#[test]
fn cursors_only_go_where_bolt_may() {
    let mut app = on_expenses();
    app.event(point(0, 2, "submit"));
    app.event(point(7, 1, "submit"));
    assert!(app.ui.cursors().is_empty(), "unshared tab, unknown agent");
    app.event(point(0, 1, "submit"));
    app.click(Target::AiRemoveTab(TabId(1)));
    paint_at(&mut app, 0);
    paint_at(&mut app, 500);
    assert!(app.ui.cursors().is_empty(), "no longer shared");
}

#[test]
fn a_moving_cursor_changes_the_picture_and_one_that_rests_does_not() {
    let mut app = real_task();
    app.ui.state.motion_paused = true;
    app.event(approval()); // The butterfly holds still too.
    app.item(1, "9:4", Rect::new(100.0, 50.0, 80.0, 30.0));
    app.ui.focus_on(Target::Send, false, &app.model, app.now);
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    let mut paint = |app: &mut Harness, millis| {
        app.now += Duration::from_millis(millis);
        let ui = &mut app.ui;
        let changed = ui.paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
        canvas.flush_to_output(());
        changed
    };
    app.ui.window_focus(false, app.now); // No caret that blinks.
    for _ in 0..5 {
        paint(&mut app, 200);
    }
    assert!(!paint(&mut app, 20), "nothing else moves");
    app.event(point(0, 1, "9:4"));
    paint(&mut app, 200); // It has faded in.
    assert!(paint(&mut app, 20) && paint(&mut app, 20), "on its way");
    paint(&mut app, 2_000);
    assert!(!paint(&mut app, 20), "it rests");
}

#[test]
fn cursors_on_another_tab_draw_nothing() {
    let mut app = on_expenses();
    app.event(point(0, 1, "submit"));
    app.event(approval()); // The butterfly holds still too.
    app.ui.focus_on(Target::Send, false, &app.model, app.now);
    assert!(paint_at(&mut app, 10).is_some(), "travelling");
    app.model.active_tab = Some(TabId(2));
    app.layout();
    for _ in 0..5 {
        paint_at(&mut app, 100); // Let the wings settle.
    }
    app.event(point(0, 1, "total"));
    assert_eq!(paint_at(&mut app, 10), None);
}

// --- Bolt: chatting with a model ----------------------------------------------------------------

const KEY: &str = "sk-test-123";

fn info() -> ModelInfo {
    ModelInfo {
        address: "https://api.example.com/v1".to_string(),
        model: "small".to_string(),
        has_key: true,
        models: vec!["large".to_string(), "small".to_string()],
    }
}

fn chatting() -> Harness {
    let mut app = Harness::new(&["https://servo.org", "https://rust-lang.org"]);
    app.model.ai_connected = true;
    app.model.assistant = Some(info());
    app.click(Target::Ai);
    app
}

const fn chat(command: ChatCommand) -> UiCommand {
    UiCommand::Chat(command)
}

impl Harness {
    fn chat_event(&mut self, event: ChatEvent) {
        self.ui.chat_event(event, self.now);
        self.layout();
    }

    fn says(&mut self, text: &str) {
        self.chat_event(ChatEvent::Text(text.to_string()));
    }
}

#[test]
fn connecting_sends_what_was_typed_and_hides_the_key() {
    let mut app = Harness::new(&["https://servo.org"]);
    app.click(Target::Ai);
    for (target, text) in [
        (Target::ConnectAddress, " https://api.example.com/v1 "),
        (Target::ConnectKey, KEY),
        (Target::ConnectModel, "small"),
    ] {
        app.click(target);
        assert_eq!(app.ui.focused(), Some(target));
        app.typing(text);
    }

    // Nothing people, screen readers, or logs can see has the key in it.
    let nodes = format!("{:?}", access_tree(&app.ui, &app.model, 1.0));
    assert!(nodes.contains("small") && !nodes.contains(KEY));
    assert!(!format!("{:?}", app.ui.state).contains(KEY));
    app.ui
        .focus_on(Target::ConnectKey, false, &app.model, app.now);
    app.key(Key::Char('a'), CTRL);
    for key in ['c', 'x'] {
        assert_eq!(app.key(Key::Char(key), CTRL), Vec::new());
    }
    assert_eq!(app.ui.state.connect.key.text(), KEY);

    let request = ConnectRequest {
        address: "https://api.example.com/v1".to_string(),
        model: "small".to_string(),
        key: KEY.to_string(),
        keep_key: false,
    };
    assert!(!format!("{request:?}").contains(KEY));
    let commands = app.key(Key::Enter, PLAIN);
    assert_eq!(commands, [chat(ChatCommand::Connect(request))]);

    // While it is checked, the form can't change and can only be cancelled.
    assert!(app.ui.scene().region(Target::Connect).is_none());
    app.typing("!");
    assert_eq!(app.ui.state.connect.key.text(), KEY);
    let commands = app.click(Target::ConnectCancel);
    assert_eq!(commands, [chat(ChatCommand::CancelConnect)]);

    app.click(Target::Connect);
    app.chat_event(ChatEvent::ConnectFailed("Your key was refused.".into()));
    assert_eq!(
        app.ui.state.announcement().as_deref(),
        Some("Your key was refused.")
    );
    assert_eq!(
        app.ui.state.connect.address.text().trim(),
        request_address()
    );

    app.click(Target::Connect);
    app.model.ai_connected = true;
    app.model.assistant = Some(info());
    app.chat_event(ChatEvent::Connected);
    assert!(app.ui.state.connect.key.text().is_empty());
    assert_eq!(app.ui.focused(), Some(Target::Prompt));
}

const fn request_address() -> &'static str {
    "https://api.example.com/v1"
}

#[test]
fn closing_the_panel_forgets_an_unused_key_and_stops_checking() {
    let mut app = Harness::new(&["https://servo.org"]);
    app.click(Target::Ai);
    app.click(Target::ConnectKey);
    app.typing(KEY);
    app.click(Target::Connect);
    let commands = app.click(Target::CloseAi);
    assert_eq!(commands, [chat(ChatCommand::CancelConnect)]);
    assert!(app.ui.state.connect.key.text().is_empty());
    assert_eq!(app.ui.state.connect.status, ConnectStatus::Idle);
}

#[test]
fn chat_shows_the_answer_as_it_is_written() {
    let mut app = chatting();
    let ai = app.ui.scene().ai.as_ref().expect("ai panel");
    assert!(ai.chips.is_empty(), "suggestions need page text");
    app.click(Target::AiTabCheck(TabId(2)));
    let ask = ChatCommand::Ask {
        text: "Hi".to_string(),
        tabs: vec![TabId(2)],
    };
    assert_eq!(app.send("Hi"), [chat(ask)]);
    assert_eq!(app.ui.state.ai_status, AiStatus::Waiting);
    assert_eq!(app.send("Again"), Vec::new(), "one answer at a time");
    app.ui.state.prompt.clear();

    app.says("Hel");
    app.says("lo \n");
    assert_eq!(app.ui.state.ai_status, AiStatus::Writing);
    app.chat_event(ChatEvent::Finished);
    let [_, answer] = app.ui.state.conversation.as_slice() else {
        panic!("expected a question and an answer");
    };
    assert_eq!((answer.text.as_str(), answer.show_actions), ("Hello", true));
    assert_eq!(app.ui.state.announcement().as_deref(), Some("Hello"));

    // Another try replaces the answer.
    assert_eq!(app.click(Target::AiRetry(1)), [chat(ChatCommand::Retry)]);
    assert_eq!(app.ui.state.conversation.len(), 1);
    app.says("Hey");
    assert_eq!(app.click(Target::Send), [chat(ChatCommand::Stop)]);
    assert_eq!(app.ui.state.conversation[1].text, "Hey");
    app.says("!");
    assert_eq!(app.ui.state.conversation[1].text, "Hey", "too late");

    app.send("More");
    let commands = app.click(Target::CloseAi);
    assert_eq!(commands, [chat(ChatCommand::Stop)]);
    app.click(Target::Ai);
    assert_eq!(app.click(Target::AiNewChat), [chat(ChatCommand::New)]);
    assert!(app.ui.state.conversation.is_empty());
}

#[test]
fn the_butterfly_keeps_flapping_until_the_answer_is_complete() {
    let mut app = chatting();
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    let mut wakes = |app: &mut Harness| {
        for _ in 0..40 {
            app.now += Duration::from_millis(100);
            app.ui
                .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
        }
        canvas.flush_to_output(());
        app.ui.next_frame(app.now)
    };
    let shown = |app: &Harness| {
        app.ui
            .scene()
            .ai
            .as_ref()
            .is_some_and(|ai| ai.butterfly.is_some())
    };
    app.send("Hi");
    // It is the only sign of progress, so it moves even when another window has focus.
    app.ui.window_focus(false, app.now);
    assert!(shown(&app) && wakes(&mut app).is_some(), "thinking");
    app.says("Hel");
    assert!(shown(&app) && wakes(&mut app).is_some(), "writing");
    app.ui.state.reduced_motion = true;
    assert_eq!(wakes(&mut app), None, "reduced motion");
    app.ui.state.reduced_motion = false;
    app.chat_event(ChatEvent::Finished);
    assert!(!shown(&app));
    assert_eq!(wakes(&mut app), None, "done");
}

#[test]
fn a_refused_key_leads_to_the_connect_form() {
    let mut app = chatting();
    app.send("Hi");
    app.chat_event(ChatEvent::Failed {
        title: "Your key was refused".to_string(),
        detail: "Enter it again.".to_string(),
        needs_edit: true,
    });
    app.click(Target::AiNoticeAction(0, 0));
    assert_eq!(app.ui.focused(), Some(Target::ConnectKey));
    assert_eq!(app.ui.state.connect.model.text(), "small");
    let commands = app.click(Target::Connect);
    assert!(matches!(
        commands.as_slice(),
        [UiCommand::Chat(ChatCommand::Connect(request))] if request.keep_key
    ));
    app.chat_event(ChatEvent::Connected);
    assert_eq!(
        app.click(Target::AiNoticeAction(0, 1)),
        [chat(ChatCommand::Retry)]
    );
    assert!(app.ui.state.ai_notices.is_empty());
}

#[test]
fn the_menu_switches_models_and_disconnects() {
    let mut app = chatting();
    assert_eq!(app.click(Target::AiMenu), Vec::new());
    assert_eq!(
        app.click(Target::Row(0)),
        [chat(ChatCommand::UseModel("large".to_string()))]
    );
    app.model.assistant.as_mut().expect("info").models.clear();
    app.layout();
    assert_eq!(
        app.click(Target::AiMenu),
        [chat(ChatCommand::ListModels)],
        "the list is only asked for when someone wants it"
    );
    app.click(Target::Row(1));
    assert!(app.ui.state.connect.editing);
    app.click(Target::ConnectCancel);
    assert!(!app.ui.state.connect.editing);

    app.click(Target::AiMenu);
    let commands = app.click(Target::Row(2));
    assert_eq!(commands, [chat(ChatCommand::Disconnect)]);
}

#[test]
fn the_connect_form_fits_and_paints_at_every_size() {
    let mut app = Harness::new(&["https://servo.org"]);
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    app.click(Target::Ai);
    for (width, height) in [SIZE, MIN_WINDOW, (820.0, 600.0)] {
        for status in [
            ConnectStatus::Idle,
            ConnectStatus::Checking,
            ConnectStatus::Failed("The address isn’t right. ".repeat(4)),
        ] {
            app.ui.state.connect.status = status;
            app.ui.layout(width, height, &app.model);
            let ai = app.ui.scene().ai.clone().expect("ai panel");
            assert!(ai.heading.is_some(), "the form says what it is for");
            let form = ai.connect.expect("form");
            assert!(form.fields[0].rect.y > ai.close.bottom(), "{height}");
            assert!(form.status.top + 18.0 <= ai.rect.bottom());
            canvas.set_size(width as u32, height as u32, 1.0);
            app.ui
                .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
            canvas.flush_to_output(());
        }
    }
}

fn with_chats(count: i64) -> Harness {
    let mut app = chatting();
    app.model.now_unix_secs = 1_800_000_000;
    app.model.chats = (0..count)
        .map(|n| Chat {
            id: 100 + n,
            title: format!("Chat {n}"),
            named: true,
            updated_at: app.model.now_unix_secs - n * 40_000,
        })
        .collect();
    app.layout();
    app
}

fn saved(text: &str) -> Vec<Message> {
    vec![Message {
        from_user: true,
        text: text.to_string(),
        ..Message::default()
    }]
}

#[test]
fn an_answer_that_says_what_a_task_did_cant_be_replaced() {
    let mut app = with_chats(1);
    let message = |from_user, is_final| Message {
        from_user,
        text: "Buy a lamp".to_string(),
        show_actions: !from_user,
        is_final,
        ..Message::default()
    };
    for is_final in [false, true] {
        let messages = vec![message(true, false), message(false, is_final)];
        app.ui.open_chat(messages.clone());
        app.layout();
        assert!(app.ui.scene().region(Target::AiCopy(1)).is_some());
        let offered = app.ui.scene().region(Target::AiRetry(1)).is_some();
        assert_eq!(offered, !is_final);
        let nodes = format!("{:?}", access_tree(&app.ui, &app.model, 1.0));
        assert_eq!(nodes.contains("Try again"), !is_final);
        if is_final {
            // Not by a press that comes late either.
            let commands = app.ui.activate(Target::AiRetry(1), &app.model, app.now);
            assert_eq!(commands, Vec::new());
            assert_eq!(app.ui.state.conversation, messages);
            assert_eq!(app.ui.state.ai_status, AiStatus::Idle);
        }
    }
}

#[test]
fn saved_chats_open_from_the_header() {
    let app = with_chats(0);
    assert!(app.ui.scene().region(Target::AiChats).is_none());
    let mut app = with_chats(3);
    app.click(Target::AiChats);
    let commands = app.click(Target::AiChat(1));
    assert_eq!(commands, [chat(ChatCommand::Open(101))]);
    app.ui.open_chat(saved("Earlier"));
    app.model.chat = Some(101);
    app.layout();
    assert!(app.ui.scene().region(Target::AiChat(1)).is_none());
    assert_eq!(app.ui.state.conversation[0].text, "Earlier");
    let ai = app.ui.scene().ai.as_ref().expect("ai panel");
    assert_eq!(ai.chat_title.as_deref(), Some("Chat 1"));

    // Looking at the list doesn't disturb an answer, and choosing the same chat goes back to it.
    app.send("Hi");
    app.click(Target::AiChats);
    app.says("Hel");
    assert_eq!(app.click(Target::AiChat(1)), Vec::new());
    assert_eq!(app.ui.state.ai_status, AiStatus::Writing);
    app.chat_event(ChatEvent::Finished);

    // Sending from the list shows the conversation.
    app.click(Target::AiChats);
    app.send("Again");
    assert!(!app.ui.state.chats_open);
    assert_eq!(app.click(Target::AiNewChat), [chat(ChatCommand::New)]);
    assert!(app.ui.state.conversation.is_empty());
}

#[test]
fn deleting_a_chat_takes_two_different_clicks() {
    let mut app = with_chats(2);
    app.ui.open_chat(saved("Earlier"));
    app.model.chat = Some(100);
    app.layout();
    app.click(Target::AiChats);
    // A double click only asks and takes it back.
    for asking in [true, false, true] {
        assert_eq!(app.click(Target::AiDeleteChat(0)), Vec::new());
        let confirm = app.ui.scene().region(Target::AiConfirmDelete(0));
        assert_eq!(confirm.is_some(), asking);
    }
    app.key(Key::Escape, PLAIN);
    assert!(app.ui.state.deleting_chat.is_none() && app.ui.state.chats_open);

    app.click(Target::AiDeleteChat(0));
    let commands = app.click(Target::AiConfirmDelete(0));
    assert_eq!(commands, [chat(ChatCommand::Delete(100))]);
    assert!(app.ui.state.conversation.is_empty(), "it was on screen");
    app.model.chats.remove(0);
    app.model.chat = None;
    app.layout();
    app.click(Target::AiDeleteChat(0));
    app.click(Target::AiConfirmDelete(0));
    assert!(!app.ui.state.chats_open, "nothing left to list");
}

#[test]
fn a_long_list_of_chats_scrolls_and_follows_the_arrow_keys() {
    let mut app = with_chats(60);
    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    canvas.set_size(1440, 900, 1.0);
    app.click(Target::AiChats);
    assert!(app.ui.scene().region(Target::AiChat(59)).is_none());
    app.ui
        .focus_on(Target::AiChat(0), true, &app.model, app.now);
    for n in 1..60 {
        app.key(Key::Down, PLAIN);
        assert_eq!(app.ui.focused(), Some(Target::AiChat(n)));
        let area = app.ui.scene().ai.as_ref().expect("ai").conversation;
        let row = app.ui.scene().region(Target::AiChat(n)).expect("in view");
        assert!(row.rect.y >= area.y - 0.5 && row.rect.bottom() <= area.bottom() + 0.5);
        assert!((row.rect.h - 44.0).abs() < 0.5, "all of it");
    }
    app.click(Target::AiDeleteChat(59));
    app.ui
        .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
    canvas.flush_to_output(());
    let (x, y) = app
        .ui
        .scene()
        .region(Target::AiChat(59))
        .expect("row")
        .rect
        .center();
    app.ui.pointer_moved(x, y, app.now);
    assert!(app.ui.scroll(-10_000.0));
    app.layout();
    assert!(app.ui.scene().region(Target::AiChat(0)).is_some());
}

// --- Right-click menus ---------------------------------------------------------------------------

const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..PLAIN
};

impl Harness {
    fn right_click(&mut self, target: Target) {
        let region = self.ui.scene().region(target).expect("target is on screen");
        let (x, y) = region.rect.center();
        self.right_click_at(x, y);
    }

    fn right_click_at(&mut self, x: f32, y: f32) {
        self.ui.pointer_moved(x, y, self.now);
        self.ui.right_click(&self.model, self.now);
        self.layout();
    }

    /// Rows of the open menu. Unavailable ones are in brackets.
    fn rows(&self) -> Vec<String> {
        let popover = self.ui.scene().popover.as_ref().expect("a menu is open");
        let rows = popover.rows.iter();
        rows.map(|row| {
            if row.enabled {
                row.label.clone()
            } else {
                format!("[{}]", row.label)
            }
        })
        .collect()
    }

    fn choose(&mut self, label: &str) -> Vec<UiCommand> {
        let popover = self.ui.scene().popover.as_ref().expect("a menu is open");
        let at = popover.rows.iter().position(|row| row.label == label);
        self.click(Target::Row(at.expect("the menu has the row")))
    }

    fn page_point(&self) -> (f32, f32) {
        let page = self.ui.scene().page;
        (page.x + 40.0, page.y + 40.0)
    }
}

fn browser(commands: impl IntoIterator<Item = BrowserCommand>) -> Vec<UiCommand> {
    commands.into_iter().map(UiCommand::Browser).collect()
}

fn bookmark(url: &str) -> Bookmark {
    Bookmark {
        id: 1,
        url: url.to_string(),
        title: "Servo".to_string(),
        folder: "default".to_string(),
        created_at: 0,
    }
}

const FOUR: [&str; 4] = [
    "https://a.example",
    "https://b.example",
    "https://c.example",
    "https://d.example",
];

#[test]
fn a_tab_menu_closes_exactly_the_tabs_it_says() {
    let mut app = Harness::new(&FOUR);
    app.right_click(Target::Tab(TabId(2)));
    assert_eq!(app.model.active_tab, Some(TabId(1)), "does not switch tabs");
    assert_eq!(
        app.rows(),
        [
            "Reload",
            "Duplicate",
            "Close tab",
            "Close other tabs",
            "Close tabs to the right"
        ]
    );
    let close = |id| BrowserCommand::CloseTab(TabId(id));
    let show = |id| BrowserCommand::ActivateTab(TabId(id));
    // The active tab is among the closed ones, so the kept one shows first.
    assert_eq!(
        app.choose("Close other tabs"),
        browser([show(2), close(1), close(3), close(4)])
    );
    assert!(app.ui.context_menu().is_none(), "choosing closes the menu");
    app.right_click(Target::Tab(TabId(2)));
    assert_eq!(
        app.choose("Close tabs to the right"),
        browser([close(3), close(4)])
    );
    app.right_click(Target::Tab(TabId(2)));
    assert_eq!(app.choose("Close tab"), browser([close(2)]));
    app.right_click(Target::Tab(TabId(3)));
    assert_eq!(
        app.choose("Reload"),
        browser([BrowserCommand::Reload(TabId(3))])
    );
    app.right_click(Target::Tab(TabId(3)));
    assert_eq!(
        app.choose("Duplicate"),
        browser([BrowserCommand::OpenTab {
            url: FOUR[2].to_string(),
            title: Some("c.example".to_string()),
            activate: true,
        }])
    );

    app.right_click(Target::Tab(TabId(4)));
    assert!(
        app.rows()
            .contains(&"[Close tabs to the right]".to_string())
    );
    assert!(app.choose("Close tabs to the right").is_empty());
    assert!(app.ui.context_menu().is_some(), "a gray row does nothing");

    let mut app = Harness::new(&FOUR[..1]);
    app.right_click(Target::Tab(TabId(1)));
    assert!(app.rows().contains(&"[Close other tabs]".to_string()));
}

#[test]
fn a_menu_closes_when_its_tab_does() {
    let mut app = Harness::new(&FOUR);
    app.right_click(Target::Tab(TabId(4)));
    app.model.tabs.pop();
    app.layout();
    assert!(app.ui.context_menu().is_none());
    assert!(app.ui.scene().popover.is_none());
}

#[test]
fn bookmark_and_shortcut_menus() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.model.bookmarks = vec![bookmark("https://servo.org")];
    app.layout();
    app.right_click(Target::Bookmark(0));
    assert_eq!(
        app.rows(),
        ["Open", "Open in new tab", "Copy address", "Remove bookmark"]
    );
    assert_eq!(app.choose("Open"), navigate("https://servo.org"));
    app.right_click(Target::Bookmark(0));
    assert_eq!(
        app.choose("Open in new tab"),
        browser([BrowserCommand::OpenTab {
            url: "https://servo.org".to_string(),
            title: None,
            activate: false,
        }])
    );
    app.right_click(Target::Bookmark(0));
    assert_eq!(
        app.choose("Copy address"),
        vec![UiCommand::Copy("https://servo.org".to_string())]
    );
    app.right_click(Target::Bookmark(0));
    assert_eq!(
        app.choose("Remove bookmark"),
        browser([BrowserCommand::ToggleBookmark {
            url: "https://servo.org".to_string(),
            title: "Servo".to_string(),
            folder: "default".to_string(),
        }])
    );
    app.right_click(Target::Shortcut(0));
    assert_eq!(
        app.rows(),
        [
            "Open",
            "Open in new tab",
            "Copy address",
            "Edit shortcut",
            "Remove shortcut"
        ]
    );
}

#[test]
fn shortcuts_are_added_changed_and_removed() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    let set = |app: &mut Harness, commands: Vec<UiCommand>| {
        let [UiCommand::SetShortcuts(shortcuts)] = commands.as_slice() else {
            panic!("{commands:?}");
        };
        app.model.shortcuts.clone_from(shortcuts);
        app.layout();
        let last = shortcuts.last().expect("a shortcut");
        (shortcuts.len(), last.name.clone(), last.url.clone())
    };
    app.click(Target::AddShortcut);
    assert_eq!(app.ui.focused(), Some(Target::ShortcutName));
    app.key(Key::Tab, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::ShortcutAddress));
    for wrong in ["servo", "github.com/"] {
        app.typing(wrong);
        assert!(app.key(Key::Enter, PLAIN).is_empty(), "{wrong}");
    }
    // What was wrong is selected, so typing replaces it. Without a name, the site gives one.
    app.typing("www.servo.org");
    let added = app.click(Target::SaveShortcut);
    let servo = |name: &str, url: &str| (6, name.to_string(), url.to_string());
    let expected = servo("servo.org", "https://www.servo.org");
    assert_eq!(set(&mut app, added), expected);
    assert!(app.ui.state.open_popover().is_none());

    app.right_click(Target::Shortcut(5));
    assert!(app.choose("Edit shortcut").is_empty());
    app.typing("Servo");
    let changed = app.key(Key::Enter, PLAIN);
    let expected = servo("Servo", "https://www.servo.org");
    assert_eq!(set(&mut app, changed), expected);

    app.right_click(Target::Shortcut(5));
    let removed = app.choose("Remove shortcut");
    assert_eq!(set(&mut app, removed).0, 5);

    app.click(Target::AddShortcut);
    app.click(Target::AddShortcut);
    assert!(
        app.ui.state.open_popover().is_none(),
        "its button closes it"
    );
}

#[test]
fn a_page_menu_follows_the_page() {
    let mut app = Harness::new(&["https://servo.org"]);
    let (x, y) = app.page_point();
    app.right_click_at(x, y);
    assert_eq!(
        app.rows(),
        [
            "[Back]",
            "[Forward]",
            "Reload",
            "Bookmark this page",
            "Copy address"
        ]
    );
    app.model.tabs[0].can_go_back = true;
    app.model.bookmarks = vec![bookmark("https://servo.org")];
    app.model.ai_connected = true;
    app.layout();
    assert_eq!(
        app.rows(),
        [
            "Back",
            "[Forward]",
            "Reload",
            "Remove bookmark",
            "Copy address",
            "Share with Bolt"
        ]
    );
    assert_eq!(
        app.choose("Back"),
        browser([BrowserCommand::GoBack(TabId(1))])
    );
}

#[test]
fn an_address_in_doubt_is_said_in_words_and_never_kept() {
    let mut app = Harness::new(&["https://servo.org", "https://example.com"]);
    app.model.tabs[0].url = String::new();
    app.model.tabs[0].address = AddressState::Doubtful;
    // Even if a bookmark has no address.
    app.model.bookmarks = vec![bookmark("")];
    app.layout();
    let label = |app: &Harness, target| {
        let region = app.ui.scene().region(target).expect("on screen");
        region.label.clone()
    };
    assert_eq!(label(&app, Target::Address), "Address can’t be confirmed");
    assert_eq!(
        label(&app, Target::Tab(TabId(1))),
        "Address can’t be confirmed"
    );
    // The star does nothing, and nor do its keys.
    assert!(app.ui.scene().region(Target::Star).is_none());
    assert!(app.key(Key::Char('d'), CTRL).is_empty());

    let (x, y) = app.page_point();
    app.right_click_at(x, y);
    assert_eq!(
        app.rows(),
        [
            "[Back]",
            "[Forward]",
            "Reload",
            "[Bookmark this page]",
            "[Copy address]"
        ]
    );
    assert_eq!(
        app.choose("Reload"),
        browser([BrowserCommand::Reload(TabId(1))])
    );
    app.right_click(Target::Tab(TabId(1)));
    assert!(app.rows().contains(&"[Duplicate]".to_string()));
    app.key(Key::Escape, PLAIN);

    // There is nothing to edit, but a new address can be typed.
    app.click(Target::Address);
    assert_eq!(app.ui.state.address.text(), "");
    app.typing("rust-lang.org");
    assert_eq!(app.key(Key::Enter, PLAIN), navigate("rust-lang.org"));
}

#[test]
fn sharing_from_a_menu_opens_bolt_and_sends_nothing() {
    let mut app = Harness::new(&["https://servo.org", NEW_TAB_URL]);
    app.model.ai_connected = true;
    app.model.assistant = Some(info());
    app.right_click(Target::Tab(TabId(1)));
    assert!(app.choose("Share with Bolt").is_empty());
    assert!(app.ui.state.ai_open);
    assert_eq!(app.ui.state.shared_tabs, [TabId(1)]);
    app.right_click(Target::Tab(TabId(1)));
    assert!(app.choose("Stop sharing with Bolt").is_empty());
    assert!(app.ui.state.shared_tabs.is_empty() && app.ui.state.ai_open);
    app.right_click(Target::Tab(TabId(2)));
    assert!(!app.rows().iter().any(|row| row.contains("Bolt")));
}

#[test]
fn the_new_tab_page_menu() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    let (x, y) = app.page_point();
    app.right_click_at(x, y);
    assert_eq!(
        app.rows(),
        [
            "Add shortcut",
            "Edit new tab page",
            "Pause motion",
            "Bookmarks bar"
        ]
    );
    assert_eq!(
        app.choose("Bookmarks bar"),
        vec![UiCommand::ShowBookmarksBar(false)]
    );
    assert!(app.ui.context_menu().is_some(), "switches keep it open");
    app.choose("Pause motion");
    assert!(app.ui.state.motion_paused);
    app.right_click_at(x, y);
    assert_eq!(app.rows()[2], "Play motion");
    app.choose("Edit new tab page");
    assert_eq!(
        app.ui.state.open_popover(),
        Some(PopoverKind::EditStartPage)
    );
}

#[test]
fn field_menus_edit_text() {
    let mut app = Harness::new(&["https://servo.org/"]);
    // The first right-click selects the address, so Copy works at once.
    app.right_click(Target::Address);
    assert_eq!(
        app.rows(),
        ["Cut", "Copy", "Paste", "Paste and go", "Select all"]
    );
    assert_eq!(
        app.choose("Copy"),
        vec![UiCommand::Copy("https://servo.org/".to_string())]
    );
    assert_eq!(app.ui.focused(), Some(Target::Address));

    // An edit in progress survives a trip through the menu by keyboard.
    app.typing("half typed");
    app.key(Key::ContextMenu, PLAIN);
    assert_eq!(
        app.rows(),
        ["[Cut]", "[Copy]", "Paste", "Paste and go", "Select all"]
    );
    assert_eq!(app.ui.focused(), Some(Target::Row(2)), "skips gray rows");
    app.typing("x");
    app.key(Key::Escape, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::Address));
    assert_eq!(app.ui.state.address.text(), "half typed");
    app.key(Key::ContextMenu, PLAIN);
    app.key(Key::Up, PLAIN);
    app.key(Key::Down, PLAIN);
    app.key(Key::Down, PLAIN);
    app.key(Key::Down, PLAIN);
    app.key(Key::Enter, PLAIN);
    assert_eq!(app.ui.state.address.selected_text(), "half typed");
    app.right_click(Target::Address);
    assert_eq!(
        app.choose("Cut"),
        vec![UiCommand::Copy("half typed".to_string())]
    );
    assert_eq!(app.ui.state.address.text(), "");

    app.right_click(Target::Address);
    assert_eq!(app.choose("Paste"), vec![UiCommand::Paste { go: false }]);
    app.typing("pasted");
    assert_eq!(app.ui.state.address.text(), "pasted");
    app.right_click(Target::Address);
    assert_eq!(
        app.choose("Paste and go"),
        vec![UiCommand::Paste { go: true }]
    );
    let go = app.ui.paste_and_go(" rust-lang.org\n", &app.model, app.now);
    assert_eq!(go, navigate("rust-lang.org"));

    app.ui.state.can_paste = false;
    app.layout();
    app.right_click(Target::Address);
    assert!(app.rows().contains(&"[Paste]".to_string()));
}

#[test]
fn a_right_click_beside_the_selection_moves_the_caret() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.typing("one two");
    app.key(Key::Char('a'), CTRL);
    app.right_click(Target::Search);
    assert_eq!(app.ui.state.search.selected_text(), "one two");
    app.key(Key::Escape, PLAIN);
    app.key(Key::End, PLAIN);
    app.key(Key::Left, SHIFT);
    let search = app.ui.scene().region(Target::Search).expect("search").rect;
    app.right_click_at(search.x + 51.0, search.y + 20.0);
    assert_eq!(app.ui.state.search.selected_text(), "");
    assert_eq!(app.ui.state.search.caret(), 0);
}

#[test]
fn a_key_cannot_be_copied_from_its_menu() {
    let mut app = Harness::new(&["https://servo.org"]);
    app.click(Target::Ai);
    app.ui
        .focus_on(Target::ConnectKey, false, &app.model, app.now);
    app.typing("secret");
    app.key(Key::Char('a'), CTRL);
    app.right_click(Target::ConnectKey);
    assert_eq!(app.rows(), ["Paste", "Select all"]);
}

#[test]
fn menus_stay_inside_the_smallest_window() {
    let (w, h) = MIN_WINDOW;
    for url in [NEW_TAB_URL, "https://servo.org"] {
        let mut app = Harness::new(&[url]);
        app.model.ai_connected = true;
        app.ui.layout(w, h, &app.model);
        let page = app.ui.scene().page;
        for x in [page.x + 1.0, page.right() - 1.0] {
            for y in [page.y + 1.0, page.center().1, page.bottom() - 1.0] {
                app.ui.pointer_moved(x, y, app.now);
                app.ui.right_click(&app.model, app.now);
                app.ui.layout(w, h, &app.model);
                let rect = app.ui.scene().popover.as_ref().expect("menu").rect;
                assert!(rect.x >= 8.0 && rect.right() <= w - 8.0, "{rect:?}");
                assert!(rect.y >= 8.0 && rect.bottom() <= h - 8.0, "{rect:?}");
                app.ui.key(Key::Escape, PLAIN, &app.model, app.now);
            }
        }
    }
}

#[test]
fn right_click_menus_close_like_menus() {
    let mut app = Harness::new(&FOUR);
    let (x, y) = app.page_point();
    let open = |app: &mut Harness| {
        app.layout();
        app.right_click_at(x, y);
        assert_eq!(app.ui.context_menu(), Some(ContextMenu::Page));
    };
    open(&mut app);
    app.click_at(x + 600.0, y + 500.0);
    assert!(app.ui.context_menu().is_none(), "click outside");
    open(&mut app);
    assert!(app.ui.scroll(40.0));
    assert!(app.ui.context_menu().is_none(), "scroll");
    open(&mut app);
    app.ui.layout(1200.0, 800.0, &app.model);
    assert!(app.ui.context_menu().is_none(), "resize");
    app.layout();
    open(&mut app);
    app.ui.window_focus(false, app.now);
    assert!(app.ui.context_menu().is_none(), "another window");
    app.ui.window_focus(true, app.now);
    open(&mut app);
    app.right_click(Target::Tab(TabId(3)));
    assert_eq!(app.ui.context_menu(), Some(ContextMenu::Tab(TabId(3))));
    app.right_click(Target::Back);
    assert!(app.ui.context_menu().is_none(), "nothing to offer there");
    // From the keyboard, focus goes back to the tab.
    app.ui
        .focus_on(Target::Tab(TabId(3)), true, &app.model, app.now);
    app.key(Key::ContextMenu, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::Row(0)));
    app.key(Key::ContextMenu, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::Tab(TabId(3))));
}

#[test]
fn screen_readers_hear_a_menu_with_its_items() {
    let mut app = Harness::new(&FOUR);
    app.right_click(Target::Tab(TabId(1)));
    let update = access_tree(&app.ui, &app.model, 1.0);
    let menu = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Tab menu"));
    let (_, menu) = menu.expect("the menu is announced");
    assert_eq!(menu.children().len(), app.rows().len());
}

#[test]
fn nothing_moves_while_a_menu_is_open() {
    let mut app = Harness::new(&["https://servo.org"]);
    let (x, y) = app.page_point();
    app.right_click_at(x, y);
    assert_eq!(app.ui.next_frame(app.now + Duration::from_secs(2)), None);
}

#[test]
fn mac_window_controls_sit_on_top_left_and_shift_tabs_right() {
    let mut app = Harness::new(&[NEW_TAB_URL, "https://www.google.com"]);
    app.model.window_controls = blitz_ui::WindowControlsStyle::MacOs;
    app.layout();

    let close = app
        .ui
        .scene()
        .region(Target::CloseWindow)
        .expect("mac close button")
        .rect;
    let minimize = app
        .ui
        .scene()
        .region(Target::Minimize)
        .expect("mac minimize button")
        .rect;
    let maximize = app
        .ui
        .scene()
        .region(Target::Maximize)
        .expect("mac maximize button")
        .rect;
    let first_tab = app.ui.scene().tabs[0].rect;

    assert!(close.x < minimize.x && minimize.x < maximize.x);
    assert!(maximize.right() < first_tab.x);
}

#[test]
fn mac_layout_allows_adding_tabs_going_back_reloading_and_returning_to_start_page() {
    let mut app = Harness::new(&["https://www.google.com/search?q=hello+world"]);
    app.model.window_controls = blitz_ui::WindowControlsStyle::MacOs;
    app.model.tabs[0].can_go_back = true;
    app.layout();

    // Clicking `+` opens a new Start Page tab.
    assert!(matches!(
        app.click(Target::NewTab).as_slice(),
        [UiCommand::Browser(BrowserCommand::OpenTab { url, activate: true, .. })]
            if url == NEW_TAB_URL
    ));

    // Clicking Back and Cmd+[ both trigger GoBack.
    assert_eq!(
        app.click(Target::Back),
        vec![UiCommand::Browser(BrowserCommand::GoBack(TabId(1)))]
    );
    assert_eq!(
        app.key(Key::Char('['), CTRL),
        vec![UiCommand::Browser(BrowserCommand::GoBack(TabId(1)))]
    );

    // Clicking Reload triggers Reload and plays a brief spin animation that returns to idle.
    assert_eq!(
        app.click(Target::Reload),
        vec![UiCommand::Browser(BrowserCommand::Reload(TabId(1)))]
    );
    assert!(app.ui.next_frame(app.now).is_some());
    assert_eq!(app.ui.next_frame(app.now + Duration::from_secs(1)), None);

    // Cmd+Shift+H and Menu -> Start page both return directly to `about:newtab`.
    let shift_ctrl = Modifiers {
        primary: true,
        shift: true,
        alt: false,
        ctrl: false,
    };
    assert_eq!(app.key(Key::Char('h'), shift_ctrl), navigate(NEW_TAB_URL));

    app.click(Target::Menu);
    assert_eq!(app.click(Target::Row(1)), navigate(NEW_TAB_URL));
}

#[test]
fn menu_switches_search_engine_between_google_and_duckduckgo() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    assert_eq!(app.model.search_engine, blitz_ui::SearchEngine::Google);

    // Open menu -> click "Search engine" row -> opens SearchEngines picker.
    app.click(Target::Menu);
    app.layout();
    let search_row = app
        .ui
        .scene()
        .popover
        .as_ref()
        .expect("menu popover")
        .rows
        .iter()
        .position(|r| r.label == "Search engine")
        .expect("Search engine row");
    assert!(app.click(Target::Row(search_row)).is_empty());
    app.layout();
    assert_eq!(
        app.ui.state.open_popover(),
        Some(PopoverKind::SearchEngines)
    );

    // Click DuckDuckGo (row 1) -> emits UiCommand::SetSearchEngine(DuckDuckGo).
    assert_eq!(
        app.click(Target::Row(1)),
        vec![UiCommand::SetSearchEngine(
            blitz_ui::SearchEngine::DuckDuckGo
        )]
    );
    app.model.search_engine = blitz_ui::SearchEngine::DuckDuckGo;
    app.layout();

    // Click Google (row 0) -> switches back to Google.
    assert_eq!(
        app.click(Target::Row(0)),
        vec![UiCommand::SetSearchEngine(blitz_ui::SearchEngine::Google)]
    );
}

#[test]
fn the_reload_button_stops_a_page_that_is_still_loading() {
    let mut app = Harness::new(&["https://servo.org/"]);
    let on_tab = |make: fn(TabId) -> BrowserCommand| vec![UiCommand::Browser(make(TabId(1)))];
    app.model.loading_tabs = vec![TabId(1)];
    app.layout();
    assert_eq!(app.click(Target::Reload), on_tab(BrowserCommand::Stop));
    // The key always means reload, also when a page is stuck.
    assert_eq!(app.key(Key::F5, PLAIN), on_tab(BrowserCommand::Reload));
    app.model.loading_tabs.clear();
    app.layout();
    assert_eq!(app.click(Target::Reload), on_tab(BrowserCommand::Reload));
}

#[test]
fn a_web_page_gets_every_key_that_is_not_a_browser_shortcut() {
    let mut app = Harness::new(&["https://servo.org/"]);
    let mut shortcut = |key, mods| app.ui.browser_shortcut(key, mods, &app.model, app.now);
    for key in [Key::Enter, Key::Escape, Key::Tab, Key::Down, Key::PageDown] {
        assert_eq!(shortcut(key, PLAIN), None, "{key:?}");
    }
    // Copying, and Ctrl+B for bold, belong to the page.
    for key in ['a', 'b', 'c'] {
        assert_eq!(shortcut(Key::Char(key), CTRL), None, "{key}");
    }
    let close = vec![UiCommand::Browser(BrowserCommand::CloseTab(TabId(1)))];
    assert_eq!(shortcut(Key::Char('w'), CTRL), Some(close));
    assert_eq!(shortcut(Key::Char('l'), CTRL), Some(Vec::new()));
    assert_eq!(app.ui.focused(), Some(Target::Address));
}

#[test]
fn only_real_pages_leave_the_page_area_to_the_engine() {
    let mut app = Harness::new(&["https://servo.org/"]);
    assert!(app.ui.scene().shows_web_page());
    app.model.tabs[0].url = NEW_TAB_URL.to_string();
    app.layout();
    assert!(!app.ui.scene().shows_web_page());
    app.model.tabs[0].url = EXPENSES_URL.to_string();
    app.model.expenses = Some(ExpensesPage::default());
    app.layout();
    assert!(!app.ui.scene().shows_web_page());
}

#[test]
fn a_page_dropdown_does_not_take_the_keyboard_from_a_field() {
    let mut app = Harness::new(&[NEW_TAB_URL]);
    app.click(Target::Address);
    app.typing("blitz");
    app.open_dropdown(countries(), &[0], false);
    assert!(!app.dropdown_is_open());
    assert_eq!(app.ui.focused(), Some(Target::Address));
    let commands = app.key(Key::Enter, PLAIN);
    assert!(
        !commands.iter().any(|c| matches!(c, UiCommand::Page(_))),
        "{commands:?}"
    );
}

fn choice(id: usize, label: &str) -> Choice {
    Choice {
        id,
        label: label.to_string(),
        group: None,
        enabled: true,
    }
}

fn countries() -> Vec<Choice> {
    ["France", "Japan", "Peru"]
        .into_iter()
        .enumerate()
        .map(|(id, label)| choice(id, label))
        .collect()
}

const FIELD: Rect = Rect::new(400.0, 300.0, 240.0, 28.0);

impl Harness {
    /// A page raises a dropdown, as the app would report it.
    fn open_dropdown(&mut self, choices: Vec<Choice>, chosen: &[usize], several: bool) {
        self.model.dropdown = Some(PageDropdown {
            id: ControlId(7),
            at: FIELD,
            choices,
            chosen: chosen.to_vec(),
            several,
        });
        self.ui.open_dropdown(&self.model, self.now);
        self.layout();
    }

    fn dropdown_is_open(&self) -> bool {
        self.ui.state.open_popover() == Some(PopoverKind::PageDropdown)
    }

    fn focused_label(&self) -> String {
        let target = self.ui.focused().expect("something is focused");
        let region = self.ui.scene().region(target).expect("on screen");
        region.label.clone()
    }

    fn row(&self, label: &str) -> Target {
        let regions = &self.ui.scene().regions;
        let region = regions.iter().find(|region| region.label == label);
        region.and_then(|r| r.target).expect("a row")
    }
}

fn chose(chosen: Option<&[usize]>) -> Vec<UiCommand> {
    vec![UiCommand::Page(PageCommand::Choose {
        id: ControlId(7),
        chosen: chosen.map(<[usize]>::to_vec),
    })]
}

#[test]
fn a_page_dropdown_opens_at_its_field_with_the_current_choice_focused() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.open_dropdown(countries(), &[1], false);
    assert!(app.dropdown_is_open());
    let popover = app.ui.scene().popover.as_ref().expect("the list");
    assert_eq!((popover.rect.x, popover.rect.y), (FIELD.x, FIELD.bottom()));
    assert!(popover.rect.w >= FIELD.w);
    assert_eq!(app.focused_label(), "Japan");

    let tree = access_tree(&app.ui, &app.model, 1.0);
    let list = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == accesskit::Role::ListBox)
        .expect("a list for screen readers");
    assert_eq!(list.1.children().len(), 3);
}

#[test]
fn arrows_and_enter_choose_and_escape_keeps_the_value() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.open_dropdown(countries(), &[0], false);
    assert!(app.key(Key::Down, PLAIN).is_empty());
    assert_eq!(app.key(Key::Enter, PLAIN), chose(Some(&[1])));
    assert!(!app.dropdown_is_open());
    assert_eq!(app.ui.focused(), None, "the page gets the keyboard back");

    app.open_dropdown(countries(), &[0], false);
    app.key(Key::Down, PLAIN);
    assert_eq!(app.key(Key::Escape, PLAIN), chose(None));
    assert!(!app.dropdown_is_open());
    assert_eq!(app.ui.focused(), None);

    app.open_dropdown(countries(), &[0], false);
    let peru = app.row("Peru");
    assert_eq!(app.click(peru), chose(Some(&[2])));

    app.open_dropdown(countries(), &[0], false);
    assert_eq!(app.click_at(100.0, 600.0), chose(None), "a click outside");
}

#[test]
fn disabled_choices_and_group_names_can_not_be_chosen() {
    let mut app = Harness::new(&["https://servo.org/"]);
    let mut choices = countries();
    choices[0].enabled = false;
    choices[2].enabled = false;
    choices.push(choice(3, "Kenya"));
    choices.push(choice(4, "Chad"));
    choices[3].group = Some("Africa".to_string());
    choices[4].group = Some("Africa".to_string());
    choices[4].enabled = false;
    app.open_dropdown(choices, &[1], false);

    let labels: Vec<String> = app
        .ui
        .scene()
        .regions
        .iter()
        .filter(|r| matches!(r.target, Some(Target::Row(_))))
        .map(|r| r.label.clone())
        .collect();
    assert_eq!(labels, ["France", "Japan", "Peru", "Kenya", "Chad"]);
    let france = app.row("France");
    assert!(app.click(france).is_empty());
    assert!(app.dropdown_is_open());

    app.key(Key::Down, PLAIN);
    assert_eq!(app.focused_label(), "Kenya", "Peru is skipped");
    app.key(Key::Down, PLAIN);
    assert_eq!(app.focused_label(), "Kenya");
    app.key(Key::Up, PLAIN);
    app.key(Key::Up, PLAIN);
    assert_eq!(app.focused_label(), "Japan");
    app.key(Key::End, PLAIN);
    assert_eq!(app.focused_label(), "Kenya");
    app.key(Key::Home, PLAIN);
    assert_eq!(app.focused_label(), "Japan");
}

#[test]
fn a_long_dropdown_scrolls_and_stays_in_the_window() {
    let mut app = Harness::new(&["https://servo.org/"]);
    let choices: Vec<Choice> = (0..300)
        .map(|i| choice(i, &format!("Choice {i}")))
        .collect();
    let fits = |app: &Harness| {
        let popover = app.ui.scene().popover.as_ref().expect("the list");
        let rect = popover.rect;
        assert!(rect.y >= 0.0 && rect.bottom() <= SIZE.1, "{rect:?}");
        assert!(popover.rows.len() <= 10, "only what shows is laid out");
        for row in &popover.rows {
            assert!(row.rect.y >= rect.y && row.rect.bottom() <= rect.bottom());
        }
    };
    app.open_dropdown(choices.clone(), &[0], false);
    fits(&app);
    app.key(Key::End, PLAIN);
    fits(&app);
    assert_eq!(app.focused_label(), "Choice 299");
    app.key(Key::PageUp, PLAIN);
    fits(&app);
    assert_ne!(app.focused_label(), "Choice 299");
    app.key(Key::Home, PLAIN);
    assert_eq!(app.focused_label(), "Choice 0");
    for _ in 0..15 {
        app.key(Key::Down, PLAIN);
    }
    assert_eq!(app.focused_label(), "Choice 15");
    assert_eq!(app.key(Key::Enter, PLAIN), chose(Some(&[15])));

    // The current choice is in view from the start, and the wheel reaches the rest.
    app.open_dropdown(choices, &[200], false);
    assert_eq!(app.focused_label(), "Choice 200");
    let center = app.ui.scene().popover.as_ref().expect("the list").rect;
    let (x, y) = center.center();
    app.ui.pointer_moved(x, y, app.now);
    assert!(app.ui.scroll(100_000.0));
    app.layout();
    fits(&app);
    let last = app.row("Choice 299");
    assert_eq!(app.click(last), chose(Some(&[299])));
}

#[test]
fn choosing_several_stays_open_until_closed() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.open_dropdown(countries(), &[0], true);
    let japan = app.row("Japan");
    assert!(app.click(japan).is_empty());
    assert!(app.dropdown_is_open());
    let france = app.row("France");
    assert!(app.click(france).is_empty());
    app.key(Key::Down, PLAIN);
    app.key(Key::Down, PLAIN);
    assert!(app.key(Key::Space, PLAIN).is_empty());
    let checked: Vec<Option<bool>> = app
        .ui
        .scene()
        .popover
        .iter()
        .flat_map(|p| p.rows.iter().map(|row| row.checkbox))
        .collect();
    assert_eq!(checked, [Some(false), Some(true), Some(true)]);
    assert_eq!(app.click_at(100.0, 600.0), chose(Some(&[1, 2])));
    assert!(!app.dropdown_is_open());

    app.open_dropdown(countries(), &[0], true);
    app.key(Key::Down, PLAIN);
    app.key(Key::Space, PLAIN);
    assert_eq!(app.key(Key::Enter, PLAIN), chose(Some(&[0, 1])));

    app.open_dropdown(countries(), &[0], true);
    app.key(Key::Space, PLAIN);
    assert_eq!(app.key(Key::Escape, PLAIN), chose(None));
}

#[test]
fn a_dropdown_closes_when_what_it_was_for_goes() {
    let mut app = Harness::new(&["https://servo.org/", "https://rust-lang.org/"]);
    // The page takes its field away.
    app.open_dropdown(countries(), &[0], false);
    app.model.dropdown = None;
    app.layout();
    assert!(!app.dropdown_is_open());
    assert_eq!(app.ui.focused(), None);

    // Another tab is shown.
    app.open_dropdown(countries(), &[0], false);
    app.model.active_tab = Some(TabId(2));
    app.layout();
    assert!(!app.dropdown_is_open());

    // The page moves under it.
    app.open_dropdown(countries(), &[0], false);
    app.model.show_bookmarks_bar = false;
    app.layout();
    assert!(!app.dropdown_is_open());

    // Another popover takes its place.
    app.open_dropdown(countries(), &[0], true);
    app.click(Target::Menu);
    assert_eq!(app.ui.state.open_popover(), Some(PopoverKind::Menu));
}

// --- Pop-ups of web pages -----------------------------------------------------------------------

fn prompt(value: &str) -> DialogKind {
    DialogKind::Prompt {
        value: value.to_string(),
    }
}

impl Harness {
    /// The page in tab 1 raises a pop-up, as the app would show it.
    fn raise(&mut self, id: u64, kind: DialogKind, message: &str) {
        self.model.dialog = Some(PageDialog {
            id: ControlId(id),
            tab: TabId(1),
            site: "servo.org".to_string(),
            kind,
            message: message.to_string(),
        });
        self.layout();
    }

    /// Raise a pop-up, and take the time to see it.
    fn show(&mut self, kind: DialogKind, message: &str) {
        self.raise(3, kind, message);
        self.look();
    }

    fn look(&mut self) {
        self.now = Instant::now() + Duration::from_secs(1);
    }

    fn dialog_is_open(&self) -> bool {
        self.ui.scene().region(Target::DialogOk).is_some()
    }

    /// Heading and text of the pop-up, as screen readers get them.
    fn dialog_text(&self) -> (String, String) {
        let tree = access_tree(&self.ui, &self.model, 1.0);
        let dialog = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == accesskit::Role::AlertDialog)
            .expect("a pop-up for screen readers");
        let text = |text: Option<&str>| text.unwrap_or_default().to_string();
        (text(dialog.1.label()), text(dialog.1.description()))
    }
}

fn answered(answer: DialogAnswer) -> Vec<UiCommand> {
    vec![UiCommand::Page(PageCommand::Answer {
        id: ControlId(3),
        answer,
    })]
}

#[test]
fn a_page_question_names_its_site_and_waits() {
    let mut app = Harness::new(&["https://servo.org/", "https://rust-lang.org/"]);
    app.show(DialogKind::Confirm, "Delete it?");
    assert_eq!(
        app.dialog_text(),
        ("servo.org says".to_string(), "Delete it?".to_string())
    );
    assert_eq!(app.ui.focused(), Some(Target::DialogOk));
    // A click beside it neither answers it nor reaches the page.
    let page = app.ui.scene().page;
    let (x, y) = (page.x + 5.0, page.bottom() - 5.0);
    assert!(app.ui.scene().hit(x, y).is_some(), "the page is covered");
    assert!(app.click_at(x, y).is_empty());
    assert!(app.dialog_is_open());
    // Only the page is covered.
    let tab = app.click(Target::Tab(TabId(2)));
    assert_eq!(
        tab,
        [UiCommand::Browser(BrowserCommand::ActivateTab(TabId(2)))]
    );
    let close = app.click(Target::CloseTab(TabId(1)));
    assert_eq!(
        close,
        [UiCommand::Browser(BrowserCommand::CloseTab(TabId(1)))]
    );
    app.click(Target::Address);
    assert_eq!(app.ui.focused(), Some(Target::Address));

    // It belongs to its own tab.
    app.model.active_tab = Some(TabId(2));
    app.layout();
    assert!(!app.dialog_is_open());
    app.model.active_tab = Some(TabId(1));
    app.layout();
    app.look();
    assert_eq!(
        app.click(Target::DialogCancel),
        answered(DialogAnswer::Cancel)
    );
    assert_eq!(
        app.click(Target::DialogOk),
        answered(DialogAnswer::Ok(None))
    );

    // There is nothing to cancel in an alert, and some pages have no site.
    app.raise(4, DialogKind::Alert, "Done");
    assert!(app.ui.scene().region(Target::DialogCancel).is_none());
    assert!(app.ui.scene().region(Target::DialogField).is_none());
    if let Some(dialog) = &mut app.model.dialog {
        dialog.id = ControlId(5);
        dialog.site.clear();
    }
    app.layout();
    assert_eq!(app.dialog_text().0, "This page says");
}

#[test]
fn enter_answers_ok_and_escape_answers_cancel() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.show(DialogKind::Confirm, "Delete it?");
    assert_eq!(app.key(Key::Enter, PLAIN), answered(DialogAnswer::Ok(None)));
    assert_eq!(app.key(Key::Escape, PLAIN), answered(DialogAnswer::Cancel));
    app.key(Key::Tab, PLAIN);
    while app.ui.focused() != Some(Target::DialogCancel) {
        app.key(Key::Tab, PLAIN);
    }
    assert_eq!(
        app.key(Key::Enter, PLAIN),
        answered(DialogAnswer::Cancel),
        "the button that has the focus"
    );
}

#[test]
fn a_prompt_sends_back_the_edited_text() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.show(prompt("Ada"), "Your name?");
    assert_eq!(app.ui.focused(), Some(Target::DialogField));
    app.typing("!");
    let ada = answered(DialogAnswer::Ok(Some("Ada!".to_string())));
    assert_eq!(app.key(Key::Enter, PLAIN), ada);
    assert_eq!(app.click(Target::DialogOk), ada);
    assert_eq!(app.key(Key::Escape, PLAIN), answered(DialogAnswer::Cancel));
}

#[test]
fn closing_the_tab_removes_its_pop_up() {
    let mut app = Harness::new(&["https://servo.org/", "https://rust-lang.org/"]);
    app.show(prompt("Ada"), "Your name?");
    app.model.tabs.remove(0);
    app.model.active_tab = Some(TabId(2));
    app.layout();
    assert!(!app.dialog_is_open());
    assert_eq!(app.ui.focused(), None);
    let commands = app.key(Key::Enter, PLAIN);
    assert!(commands.is_empty(), "{commands:?}");
}

#[test]
fn a_pop_up_does_not_take_the_keyboard_from_a_field() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.click(Target::Address);
    app.typing("rust-lang.org");
    app.show(DialogKind::Confirm, "Delete it?");
    assert_eq!(app.ui.focused(), Some(Target::Address));
    assert_eq!(app.key(Key::Enter, PLAIN), navigate("rust-lang.org"));
    // With the field done, the pop-up has the keyboard, but not for a key that comes at once.
    assert_eq!(app.ui.focused(), Some(Target::DialogOk));
    app.now = Instant::now();
    assert!(app.key(Key::Enter, PLAIN).is_empty());
    app.look();
    assert_eq!(app.key(Key::Enter, PLAIN), answered(DialogAnswer::Ok(None)));

    // An open menu keeps the keyboard too.
    app.model.dialog = None;
    app.layout();
    app.click(Target::Menu);
    app.show(DialogKind::Confirm, "Delete it?");
    assert!(app.key(Key::Escape, PLAIN).is_empty());
    assert_eq!(app.ui.state.open_popover(), None);
}

#[test]
fn what_was_on_its_way_does_not_answer_a_pop_up() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.raise(3, prompt("Ada"), "Your name?");
    app.now = Instant::now();
    for key in [Key::Enter, Key::Escape, Key::Space] {
        assert!(app.key(key, PLAIN).is_empty(), "{key:?}");
    }
    app.typing("for the page");
    assert!(app.click(Target::DialogOk).is_empty());
    assert!(app.click(Target::DialogCancel).is_empty());
    // Someone who goes on typing still means the page.
    app.now += Duration::from_millis(400);
    assert!(app.key(Key::Space, PLAIN).is_empty());
    app.now += Duration::from_millis(400);
    assert!(app.key(Key::Enter, PLAIN).is_empty());
    app.now += Duration::from_secs(1);
    let untouched = answered(DialogAnswer::Ok(Some("Ada".to_string())));
    assert_eq!(app.key(Key::Enter, PLAIN), untouched);

    // The answer to one pop-up doesn't answer the next.
    app.raise(4, DialogKind::Confirm, "And this?");
    app.now = Instant::now();
    assert!(app.key(Key::Enter, PLAIN).is_empty());
}

#[test]
fn a_long_or_hostile_message_stays_in_its_place() {
    let mut app = Harness::new(&["https://servo.org/"]);
    let hostile = format!(
        "\u{202e}kO\u{202c}\u{7}a\u{2028}b\tc\n{}",
        "word\n".repeat(5_000)
    );
    app.show(DialogKind::Confirm, &hostile);
    let (_, shown) = app.dialog_text();
    assert!(shown.starts_with("kOa\nb c\nword\n"), "{shown:?}");
    assert!(shown.chars().count() <= 1_000);
    if let Some(dialog) = &mut app.model.dialog {
        dialog.id = ControlId(5);
        dialog.site = format!("bank.example.{}evil.example", "a".repeat(200));
    }

    let mut canvas = Canvas::new_with_text_context(Void, app.ui.text_context()).expect("canvas");
    let mut artwork = Artwork::default();
    for size in [SIZE, MIN_WINDOW] {
        for bolt in [false, true] {
            app.ui.state.ai_open = bolt;
            app.ui.layout(size.0, size.1, &app.model);
            let scene = app.ui.scene();
            let page = scene.visible_page();
            for target in [Target::DialogOk, Target::DialogCancel] {
                let rect = scene.region(target).expect("a button").rect;
                assert!(rect.h >= 44.0, "{rect:?}");
                assert!(
                    page.contains(rect.x, rect.y) && page.contains(rect.right(), rect.bottom()),
                    "{rect:?} in {page:?}"
                );
            }
            let dialog = scene.dialog.as_ref().expect("the pop-up");
            assert!(dialog.heading.ends_with("evil.example says"));
            assert!(dialog.max_scroll > 0.0);
            canvas.set_size(size.0 as u32, size.1 as u32, 1.0);
            app.ui
                .paint(&mut canvas, &mut artwork, &app.model, 1.0, app.now);
            canvas.flush_to_output(());
        }
    }

    // It scrolls under the pointer and by key, and no further than its end.
    app.ui.state.ai_open = false;
    app.layout();
    let scrolled = |app: &Harness| app.ui.scene().dialog.as_ref().map(|one| one.scroll);
    let (x, y) = app.ui.scene().dialog.as_ref().expect("it").message.center();
    app.ui.pointer_moved(x, y, app.now);
    assert!(app.ui.scroll(60.0));
    app.layout();
    assert_eq!(scrolled(&app), Some(60.0));
    app.key(Key::PageDown, PLAIN);
    assert!(scrolled(&app) > Some(60.0));
    app.ui.scroll(1_000_000.0);
    app.layout();
    let end = app.ui.scene().dialog.as_ref().expect("it").max_scroll;
    assert_eq!(scrolled(&app), Some(end));
}

// --- Bolt: real tasks ---------------------------------------------------------------------------

/// A panel with a connected model that can use pages, and nothing shared yet.
fn with_pages() -> Harness {
    let mut app = chatting();
    app.model.pages_ready = true;
    app.layout();
    app
}

fn card(id: u64, title: &str, detail: &str) -> AgentEvent {
    AgentEvent::ApprovalNeeded(Approval {
        id,
        title: title.to_string(),
        detail: detail.to_string(),
        confirm: "Allow".to_string(),
    })
}

#[test]
fn closing_words_come_as_a_message_of_their_own() {
    let mut app = real_task();
    app.event(AgentEvent::Said("I found it.".to_string()));
    app.event(AgentEvent::Finished {
        result: "Bought it.".to_string(),
    });
    app.ui.await_reply();
    app.layout();
    app.ui
        .chat_event(ChatEvent::Text("The tea ".to_string()), app.now);
    app.ui
        .chat_event(ChatEvent::Text("is on its way.".to_string()), app.now);
    app.ui.chat_event(ChatEvent::Finished, app.now);
    let said: Vec<&str> = app
        .ui
        .state
        .conversation
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    let all = ["Buy the green tea", "I found it.", "The tea is on its way."];
    assert_eq!(said, all);
    assert_eq!(app.ui.state.ai_status, AiStatus::Idle);

    // While a task runs, nothing else is being written.
    let mut app = real_task();
    app.ui.await_reply();
    assert_eq!(app.ui.state.ai_status, AiStatus::Idle);
}

/// A chat that became a task with one agent on tab 1.
fn real_task() -> Harness {
    let mut app = with_pages();
    app.click(Target::AiTabCheck(TabId(1)));
    app.send("Buy the green tea");
    assert_eq!(app.ui.start_task(app.now), Vec::new());
    app.event(AgentEvent::Planned {
        agents: vec![agent("Buyer", CursorStyle::Solid)],
        steps: vec!["Find the tea".to_string(), "Buy it".to_string()],
    });
    app
}

impl Harness {
    fn question(&self) -> blitz_ui::scene::ApprovalView {
        let ai = self.ui.scene().ai.as_ref().expect("ai panel");
        ai.approval.clone().expect("a card")
    }

    fn asks(&self) -> bool {
        let ai = self.ui.scene().ai.as_ref();
        ai.is_some_and(|ai| ai.approval.is_some())
    }

    fn item(&mut self, tab: u64, element: &str, rect: Rect) {
        self.model.page_items = vec![PageItem {
            tab: TabId(tab),
            element: element.to_string(),
            rect,
        }];
        self.layout();
    }
}

#[test]
fn with_pages_ready_a_message_still_goes_to_the_chat() {
    let mut app = with_pages();
    app.typing("");
    app.ui.state.prompt.set("What is tea?");
    app.layout();
    let send = app.ui.scene().region(Target::Send).expect("send");
    assert!(send.enabled, "no tab has to be shared");
    app.ui.state.prompt.clear();
    let ask = ChatCommand::Ask {
        text: "What is tea?".to_string(),
        tabs: Vec::new(),
    };
    assert_eq!(app.send("What is tea?"), [chat(ask)]);
    assert!(app.ui.state.tasks.is_empty());
}

#[test]
fn a_message_steers_once_the_chat_became_a_task() {
    let mut app = with_pages();
    app.send("Buy the green tea");
    app.says("I will look for it.");
    assert_eq!(app.ui.start_task(app.now), Vec::new());
    app.layout();
    assert_eq!(app.status(), TaskStatus::Working);
    assert_eq!(app.ui.state.ai_status, AiStatus::Idle);
    let asked = |app: &Harness| {
        let messages = app.ui.state.conversation.iter();
        messages.filter(|m| m.from_user).count()
    };
    assert_eq!(asked(&app), 1, "the request is not shown again");
    assert_eq!(app.ui.state.tasks[0].after, 2, "below what was said");
    let ai = app.ui.scene().ai.as_ref().expect("ai panel");
    assert_eq!(ai.placeholder, "Steer Bolt");
    assert_eq!(app.header(), ["Pause"]);

    assert_eq!(app.ui.start_task(app.now), Vec::new());
    assert_eq!(app.ui.state.tasks.len(), 1, "one task at a time");
    let commands = app.send("The small box");
    assert!(matches!(
        commands.as_slice(),
        [UiCommand::Agent(AgentCommand::Steer { text, .. })] if text == "The small box"
    ));
    assert_eq!(asked(&app), 2);
    assert_eq!(app.click_retry(), Vec::new(), "no other answer meanwhile");

    app.event(AgentEvent::Finished {
        result: "Bought it.".to_string(),
    });
    let commands = app.send("Thanks");
    assert!(matches!(
        commands.as_slice(),
        [UiCommand::Chat(ChatCommand::Ask { text, .. })] if text == "Thanks"
    ));
}

impl Harness {
    fn click_retry(&mut self) -> Vec<UiCommand> {
        let commands = self.ui.activate(Target::AiRetry(0), &self.model, self.now);
        self.layout();
        commands
    }
}

#[test]
fn the_approval_button_says_what_it_does() {
    let mut demo = bolt();
    demo.start_task(1);
    demo.event(approval());
    let mut real = real_task();
    real.event(card(
        7,
        "Let the agent “Buyer” go to news.org?",
        "Address: x",
    ));
    for (app, id, confirm) in [(&demo, 1, "Submit"), (&real, 7, "Allow")] {
        assert_eq!(app.question().confirm, confirm);
        let region = app.ui.scene().region(Target::AiApprove(id));
        let label = &region.expect("the button").label;
        assert!(label.starts_with(&format!("{confirm}. ")), "{label}");
    }
    let nodes = format!("{:?}", access_tree(&real.ui, &real.model, 1.0));
    assert!(nodes.contains("Allow. Let the agent “Buyer” go to news.org? Address: x"));
    let decline = real.ui.scene().region(Target::AiDecline(7)).expect("no");
    assert!(!decline.label.contains("submits"), "{}", decline.label);
}

#[test]
fn a_cursor_follows_its_item_on_a_real_page() {
    let mut app = real_task();
    app.item(1, "9:4", Rect::new(100.0, 50.0, 80.0, 30.0));
    app.event(point(0, 1, "9:4"));
    let page = app.ui.scene().page;
    let place = |app: &Harness| app.ui.scene().page_element(TabId(1), "9:4");
    let first = Rect::new(page.x + 100.0, page.y + 50.0, 80.0, 30.0);
    assert_eq!(place(&app), Some(first));
    assert!(paint_at(&mut app, 10).is_some(), "travelling");
    let start = app.ui.cursors()[0].position(Some((0.0, 0.0)), (900.0, 700.0), false, app.now);
    let start = start.expect("somewhere");
    assert!(start.0 > 500.0, "from Bolt’s side: {start:?}");

    app.item(1, "9:4", Rect::new(100.0, 250.0, 80.0, 30.0));
    assert_eq!(place(&app).map(|rect| rect.y), Some(page.y + 250.0));

    app.model.page_items.clear();
    app.layout();
    assert_eq!(place(&app), None);
    assert!(!app.ui.cursors().is_empty(), "it is only hidden");
    paint_at(&mut app, 10);
}

#[test]
fn a_cursor_sets_off_although_its_item_is_not_laid_out_yet() {
    let mut app = real_task();
    app.model.page_items = vec![PageItem {
        tab: TabId(1),
        element: "9:4".to_string(),
        rect: Rect::new(100.0, 50.0, 80.0, 30.0),
    }];
    app.event(point(0, 1, "9:4"));
    assert!(!app.ui.cursors()[0].arrived(app.now));
    let at = app.ui.cursors()[0].position(Some((0.0, 0.0)), (900.0, 700.0), false, app.now);
    let at = at.expect("somewhere");
    assert!(at.0 > 500.0, "{at:?}");
}

#[test]
fn a_cursor_shows_only_while_its_tab_does() {
    let mut app = real_task();
    app.item(1, "9:4", Rect::new(100.0, 50.0, 80.0, 30.0));
    app.event(point(0, 1, "9:4"));
    let shows = |app: &Harness| app.ui.scene().page_element(TabId(1), "9:4").is_some();
    assert!(shows(&app));
    app.model.active_tab = Some(TabId(2));
    app.layout();
    assert!(!shows(&app));
    assert_eq!(app.ui.scene().page_element(TabId(2), "9:4"), None);

    // Nor over something that Blitz draws itself.
    app.model.active_tab = Some(TabId(1));
    app.model.tabs[0].url = NEW_TAB_URL.to_string();
    app.layout();
    assert!(!shows(&app));
}

#[test]
fn odd_places_of_items_stay_on_the_page() {
    let mut app = real_task();
    app.event(point(0, 1, "9:4"));
    let (nan, inf, huge) = (f32::NAN, f32::INFINITY, f32::MAX);
    for hidden in [
        Rect::new(nan, 0.0, 10.0, 10.0),
        Rect::new(0.0, inf, 10.0, 10.0),
        Rect::new(0.0, 0.0, inf, 10.0),
        Rect::new(0.0, 0.0, 10.0, nan),
        Rect::new(50.0, 50.0, -20.0, 10.0),
        Rect::new(50.0, 50.0, 0.0, 10.0),
        Rect::new(-500.0, 10.0, 100.0, 10.0),
        Rect::new(10.0, huge, 100.0, huge),
        Rect::new(-huge, -huge, 10.0, 10.0),
    ] {
        app.item(1, "9:4", hidden);
        let place = app.ui.scene().page_element(TabId(1), "9:4");
        assert_eq!(place, None, "{hidden:?}");
        paint_at(&mut app, 100);
    }
    for (w, h) in [SIZE, MIN_WINDOW] {
        for partly in [
            Rect::new(-huge, -huge, huge, huge),
            Rect::new(-1000.0, -1000.0, 1e9, 1e9),
            Rect::new(-30.0, 20.0, 50.0, 20.0),
            Rect::new(400.0, 300.0, 9000.0, 9000.0),
        ] {
            app.item(1, "9:4", partly);
            app.ui.layout(w, h, &app.model);
            let page = app.ui.scene().visible_page();
            let Some(place) = app.ui.scene().page_element(TabId(1), "9:4") else {
                assert!(partly.x < -huge / 2.0, "{partly:?}");
                continue;
            };
            assert!(place.x >= page.x && place.right() <= page.right() + 0.1);
            assert!(place.y >= page.y && place.bottom() <= page.bottom() + 0.1);
            assert!(place.w > 0.0 && place.h > 0.0);
            paint_at(&mut app, 100);
        }
    }
}

#[test]
fn sharing_says_what_bolt_will_see() {
    let words = |app: &Harness| {
        let ai = app.ui.scene().ai.as_ref().expect("ai panel");
        let hint = ai.hint.as_ref().expect("a hint");
        assert!(hint.top >= ai.hint_rect.expect("its place").y);
        let below = hint.top + hint.text.ranges.len() as f32 * 18.0;
        assert!(below <= ai.docked_strip.y, "clear of the shared tabs");
        let intro = ai.intro.as_ref().expect("an introduction");
        (
            intro.text.lines().collect::<Vec<_>>().join(" "),
            hint.text.lines().collect::<Vec<_>>().join(" "),
        )
    };
    let mut app = chatting();
    let without = (
        "Ask it anything. This model can’t use web pages, so paste in any text it should see."
            .to_string(),
        "It gets only their titles and addresses.".to_string(),
    );
    assert_eq!(words(&app), without);
    app.model.pages_ready = true;
    app.layout();
    let with = (
        "Ask it anything, or hand it something to do on a page you share. Watch it on sites that \
         matter, and stop it at any time."
            .to_string(),
        "Bolt can read and use these pages. What it reads goes to your model’s endpoint."
            .to_string(),
    );
    assert_eq!(words(&app), with);
    app.click(Target::AiTabCheck(TabId(1)));
    assert_eq!(words(&app), with, "also once a tab is shared");
}

#[test]
fn an_answer_is_only_for_the_card_that_was_pressed() {
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", ""));
    let old = access_tree(&app.ui, &app.model, 1.0);
    let old = old.nodes.iter().find(|(_, node)| {
        node.label()
            .is_some_and(|label| label.starts_with("Allow. "))
    });
    let old = old.expect("the button").0;
    // Handled before the next frame, so the old card is still the one on screen.
    let event = card(5, "Let it click “B”?", "");
    app.ui.agent_event(event, app.now);
    for stale in [Target::AiApprove(4), Target::AiDecline(4)] {
        assert_eq!(app.ui.activate(stale, &app.model, app.now), Vec::new());
        assert_eq!(app.status(), TaskStatus::NeedsApproval, "{stale:?}");
    }
    app.layout();
    assert_eq!(app.question().id, 5, "the newer card still asks");
    assert_eq!(target_for_node(&app.ui, old), None);
    assert_eq!(
        app.click(Target::AiApprove(5)),
        [agents(AgentCommand::Approve(5))]
    );
    assert!(!app.asks());

    app.event(card(6, "Let it click “C”?", ""));
    assert_eq!(
        app.click(Target::AiDecline(6)),
        [agents(AgentCommand::Decline(6))]
    );
    assert_eq!(app.status(), TaskStatus::Paused);
}

#[test]
fn a_press_that_spans_two_cards_counts_for_neither() {
    for frame_between in [false, true] {
        for which in [Target::AiApprove, Target::AiDecline] {
            let mut app = real_task();
            app.event(card(4, "Let it click “A”?", ""));
            let place = app.ui.scene().region(which(4)).expect("a button").rect;
            let (x, y) = place.center();
            app.ui.pointer_moved(x, y, app.now);
            app.ui.pointer_down(1, false, &app.model, app.now);
            app.ui
                .agent_event(card(5, "Let it click “B”?", ""), app.now);
            if frame_between {
                app.layout();
                let now = app.ui.scene().region(which(5)).expect("a button").rect;
                assert_eq!(now, place, "in the same place");
            }
            assert_eq!(app.ui.pointer_up(&app.model, app.now), Vec::new());
            app.layout();
            assert_eq!(app.status(), TaskStatus::NeedsApproval);
            assert_eq!(app.question().id, 5);
        }
    }
}

#[test]
fn a_card_that_comes_again_stays_as_it_is() {
    let mut app = real_task();
    let detail = "A line of details.\n".repeat(40);
    let same = || card(4, "Let it click “A”?", &detail);
    app.event(same());
    let allow = Target::AiApprove(4);
    app.ui.focus_on(allow, true, &app.model, app.now);
    app.key(Key::PageDown, PLAIN);
    let before = app.question();
    assert!(before.scroll > 0.0);
    app.event(same());
    let after = app.question();
    assert_eq!((after.rect, after.scroll), (before.rect, before.scroll));
    assert_eq!(app.ui.focused(), Some(allow));

    // It comes again after an answer that was too early, too.
    let commands = app.ui.key(Key::Enter, PLAIN, &app.model, app.now);
    assert_eq!(commands, [agents(AgentCommand::Approve(4))]);
    app.event(same());
    assert_eq!(app.ui.focused(), Some(allow));
    assert_eq!(app.question().rect, before.rect);

    // A press that began before counts, as the question is the same.
    let (x, y) = before.submit.center();
    app.ui.pointer_moved(x, y, app.now);
    app.ui.pointer_down(1, false, &app.model, app.now);
    app.event(same());
    let commands = app.ui.pointer_up(&app.model, app.now);
    assert_eq!(commands, [agents(AgentCommand::Approve(4))]);
}

#[test]
fn a_new_card_never_takes_the_keyboard() {
    // While a message is being written.
    let mut app = real_task();
    app.ui.focus_on(Target::Prompt, false, &app.model, app.now);
    app.typing("Take the");
    app.event(card(4, "Let it click “A”?", ""));
    assert_eq!(app.ui.focused(), Some(Target::Prompt));
    assert_eq!(app.key(Key::Space, PLAIN), Vec::new());
    app.typing(" small one");
    assert!(matches!(
        app.key(Key::Enter, PLAIN).as_slice(),
        [UiCommand::Agent(AgentCommand::Steer { text, .. })] if text == "Take the small one"
    ));
    assert_eq!(app.status(), TaskStatus::NeedsApproval);

    // While the page has the keyboard.
    app.ui.clear_approval();
    app.key(Key::Escape, PLAIN);
    app.event(card(5, "Let it click “B”?", ""));
    assert_eq!(app.ui.focused(), None);
    for key in [Key::Enter, Key::Space] {
        assert_eq!(app.key(key, PLAIN), Vec::new());
        assert_eq!(
            app.ui.browser_shortcut(key, PLAIN, &app.model, app.now),
            None
        );
    }

    // While the card before has it.
    app.ui
        .focus_on(Target::AiApprove(5), true, &app.model, app.now);
    app.ui
        .agent_event(card(6, "Let it click “C”?", ""), app.now);
    let commands = app.ui.key(Key::Enter, PLAIN, &app.model, app.now);
    assert_eq!(commands, Vec::new(), "before the next frame");
    app.layout();
    assert_eq!(app.key(Key::Enter, PLAIN), Vec::new(), "and after it");
    assert_eq!(app.question().id, 6);
    assert_eq!(app.status(), TaskStatus::NeedsApproval);
}

#[test]
fn a_card_goes_when_the_agents_pause_or_no_longer_ask() {
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", ""));
    app.event(AgentEvent::Paused);
    assert_eq!(app.status(), TaskStatus::Paused);
    assert_eq!(app.header(), ["Stop", "Resume"]);
    assert_eq!(app.click(Target::AiPause), [agents(AgentCommand::Resume)]);
    assert!(!app.asks(), "it does not come back by itself");
    assert_eq!(app.status(), TaskStatus::Working);

    app.ui.clear_approval();
    assert_eq!(app.status(), TaskStatus::Working, "nothing to clear");
    app.event(card(5, "Let it click “B”?", ""));
    app.ui.clear_approval();
    app.layout();
    assert!(!app.asks());
    assert_eq!(app.status(), TaskStatus::Working);
}

/// Lines a card shows, or would show after scrolling, without the spaces between them.
fn letters(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn a_long_card_keeps_its_buttons_and_loses_nothing() {
    let name = "Ein-unglaublich-langes-Wort-".repeat(7);
    let long_title = format!("Let the agent “Buyer” choose “{name}” in “{name}” on shop.com?");
    let mut detail = String::from("This sends a form.\r\nThis can’t be undone.\u{2028}After it.");
    for n in 0..30 {
        let value = "Straße 東京都 שלום สวัสดี ".repeat(4);
        detail.extend(["\n“Field ", &n.to_string(), "”: “", &value, "”"]);
    }
    let titles = [
        "Let the agent “Buyer” click “Buy now” on shop.com?",
        &long_title,
    ];
    for (width, height) in [SIZE, (1000.0, 700.0), MIN_WINDOW] {
        for title in titles {
            for crowded in [false, true] {
                let mut app = real_task();
                if crowded {
                    app.ui.state.prompt.set("a long message ".repeat(60));
                    app.ui.show_note("Something to say. ".repeat(12));
                    app.ui
                        .attach((0..9).map(|n| format!("C:/docs/{n}.csv").into()).collect());
                }
                app.event(card(4, title, &detail));
                app.ui.layout(width, height, &app.model);
                let ai = app.ui.scene().ai.clone().expect("ai panel");
                let view = app.question();
                let at = format!("{width}x{height}, crowded: {crowded}, {title}");

                assert!(view.rect.y >= ai.header.bottom(), "{at}");
                assert!(view.rect.bottom() <= ai.composer.y, "{at}");
                for button in [view.submit, view.decline] {
                    assert!(button.bottom() <= view.rect.bottom(), "{at}");
                    assert!(button.right() <= view.rect.right(), "{at}");
                    assert!(button.y >= view.text.bottom(), "{at}");
                }
                assert!(view.text.h >= 40.0, "{} px: {at}", view.text.h);
                assert!(view.max_scroll > 0.0, "{at}");
                if !view.title_scrolls {
                    let below = view.title.top + view.title.text.ranges.len() as f32 * 21.0;
                    assert!(below <= view.text.y + 0.5, "{at}");
                }
                // Only the longest title in the smallest window has to scroll too.
                if !crowded && (title.len() < 100 || height > 600.0) {
                    assert!(!view.title_scrolls, "{at}");
                }
                assert_eq!(
                    letters(&view.title.text.lines().collect::<String>()),
                    letters(title)
                );
                assert_eq!(
                    letters(&view.detail.text.lines().collect::<String>()),
                    letters(&detail)
                );
                let end = view.detail.top + view.detail.text.ranges.len() as f32 * 21.0;
                assert!(
                    (end - view.max_scroll - view.text.bottom()).abs() < 1.0,
                    "{at}"
                );

                // The wheel reaches the end, and only moves the card.
                let (x, y) = view.text.center();
                app.ui.pointer_moved(x, y, app.now);
                assert!(app.ui.scroll(1e6));
                app.ui.layout(width, height, &app.model);
                let after = app.question();
                assert!((after.scroll - after.max_scroll).abs() < 0.5, "{at}");
                let below = app.ui.scene().ai.as_ref().expect("ai panel").scroll;
                assert!((below - ai.scroll).abs() < 0.5);
                assert!(!app.ui.scroll(50.0), "already at the end");
                paint_at(&mut app, 10);
            }
        }
    }
}

#[test]
fn a_long_card_scrolls_with_the_keys() {
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", &"More to read.\n".repeat(60)));
    for target in [Target::AiApprove(4), Target::AiDecline(4)] {
        app.ui.focus_on(target, true, &app.model, app.now);
        app.key(Key::Down, PLAIN);
        let line = app.question().scroll;
        assert!(line > 0.0);
        app.key(Key::PageDown, PLAIN);
        assert!(app.question().scroll > line);
        app.key(Key::Up, PLAIN);
        app.key(Key::PageUp, PLAIN);
        assert!(app.question().scroll < 0.5);
        assert_eq!(app.ui.focused(), Some(target));
    }
    // The next question starts at its beginning.
    app.key(Key::PageDown, PLAIN);
    app.event(card(5, "Let it click “B”?", &"More to read.\n".repeat(60)));
    assert!(app.question().scroll < 0.5);
}

#[test]
fn a_question_is_said_before_anything_else() {
    let mut app = real_task();
    app.ui.show_note("No microphone found.");
    app.event(card(4, "Let it click “A”?", "Its name is odd."));
    let said = app.ui.state.announcement().expect("something");
    assert_eq!(
        said,
        "Bolt needs your OK. Let it click “A”? Its name is odd."
    );
}

#[test]
fn words_of_agents_stay_short_and_on_one_line() {
    let mut app = with_pages();
    app.send("Buy the green tea");
    assert_eq!(app.ui.start_task(app.now), Vec::new());
    let long = "very\nlong \u{202e}name\t".repeat(400);
    app.event(AgentEvent::Planned {
        agents: vec![Agent {
            name: long.clone(),
            activity: long.clone(),
            cursor: CursorStyle::Solid,
        }],
        steps: vec![long.clone()],
    });
    app.event(AgentEvent::Activity {
        agent: 0,
        text: format!("Reading\r\n{long}"),
    });
    app.event(AgentEvent::FileReady(TaskFile {
        name: long.clone(),
        detail: long.clone(),
    }));
    app.item(1, "9:4", Rect::new(100.0, 50.0, 80.0, 30.0));
    app.ui.state.shared_tabs = vec![TabId(1)];
    app.event(point(0, 1, "9:4"));
    paint_at(&mut app, 1000);
    let task = &app.ui.state.tasks[0];
    let (agent, file) = (&task.agents[0], &task.files[0]);
    for words in [
        &agent.name,
        &agent.activity,
        &task.steps[0].label,
        &file.name,
        &file.detail,
    ] {
        assert!(!words.contains(['\n', '\r', '\t', '\u{202e}']), "{words:?}");
        assert!(words.chars().count() <= 201 && words.ends_with('…'));
    }
    assert!(agent.activity.starts_with("Reading very long name"));

    app.event(AgentEvent::Said("word ".repeat(20_000)));
    app.event(AgentEvent::Finished {
        result: format!("One\nTwo\u{202e} {long}{long}"),
    });
    let said = &app.ui.state.conversation.last().expect("a message").text;
    let result = app.ui.state.tasks[0].result.as_ref().expect("a result");
    assert!(result.starts_with("One\nTwo very"), "its lines stay");
    for words in [said, result] {
        assert!(words.chars().count() <= 8_001 && words.ends_with('…'));
    }
}

#[test]
fn agents_never_work_on_after_their_chat_is_left() {
    let working = || {
        let mut app = real_task();
        app.model.chats = with_chats(2).model.chats;
        app.model.chat = Some(100);
        app.layout();
        app
    };
    let stop = || agents(AgentCommand::Stop);

    let mut app = working();
    app.click(Target::AiChats);
    let commands = app.click(Target::AiChat(1));
    assert_eq!(commands, [stop(), chat(ChatCommand::Open(101))]);
    assert_eq!(app.status(), TaskStatus::Finished);

    let mut app = working();
    app.click(Target::AiChats);
    app.click(Target::AiDeleteChat(0));
    let commands = app.click(Target::AiConfirmDelete(0));
    assert_eq!(commands, [stop(), chat(ChatCommand::Delete(100))]);

    // Another chat can go without ending the task.
    let mut app = working();
    app.click(Target::AiChats);
    app.click(Target::AiDeleteChat(1));
    let commands = app.click(Target::AiConfirmDelete(1));
    assert_eq!(commands, [chat(ChatCommand::Delete(101))]);
    assert_eq!(app.status(), TaskStatus::Working);

    let row = |app: &Harness, label: &str| {
        let rows = &app.ui.scene().popover.as_ref().expect("a menu").rows;
        let at = rows.iter().position(|row| row.label == label);
        Target::Row(at.expect("the row"))
    };
    let mut app = working();
    app.click(Target::AiMenu);
    let disconnect = row(&app, "Disconnect");
    let commands = app.click(disconnect);
    assert_eq!(commands, [stop(), chat(ChatCommand::Disconnect)]);

    // The form takes the place of the task and of its questions.
    let mut app = working();
    app.click(Target::AiMenu);
    let edit = row(&app, "Edit connection");
    assert_eq!(app.click(edit), [agents(AgentCommand::Pause)]);
    assert_eq!(app.status(), TaskStatus::Paused);
}

#[test]
fn stopping_a_real_task_claims_nothing_about_what_was_sent() {
    let mut app = real_task();
    app.click(Target::AiPause);
    assert_eq!(app.click(Target::AiStop), [agents(AgentCommand::Stop)]);
    let result = app.ui.state.tasks[0].result.as_deref();
    assert_eq!(result, Some("You stopped this task."));
}

// --- Bolt: where the keyboard goes after a card -------------------------------------------------

/// Where a key press ended up.
#[derive(Debug, PartialEq)]
enum Went {
    ToPage,
    ToBlitz(Vec<UiCommand>),
    Nowhere,
}

impl Harness {
    /// Press or hold a key the way the app does while a web page is on screen.
    fn press(&mut self, key: Key, repeat: bool) -> Went {
        if self.ui.key_is_spent(key, repeat) {
            return Went::Nowhere;
        }
        if self.ui.leaves_keyboard_to_page() {
            return Went::ToPage;
        }
        Went::ToBlitz(self.key(key, PLAIN))
    }

    fn focus(&mut self, target: Target) {
        self.ui.focus_on(target, true, &self.model, self.now);
        self.layout();
    }
}

fn nothing() -> Went {
    Went::ToBlitz(Vec::new())
}

#[test]
fn the_keyboard_stays_in_the_panel_when_a_focused_answer_goes() {
    type Leave = fn(&mut Harness);
    let ways: [(&str, Leave); 9] = [
        ("allowed", |app| {
            app.click(Target::AiApprove(4));
        }),
        ("declined", |app| {
            app.click(Target::AiDecline(4));
        }),
        ("replaced", |app| {
            app.event(card(5, "Let it click “B”?", ""));
        }),
        ("cleared", |app| {
            app.ui.clear_approval();
            app.layout();
        }),
        ("paused by the agents", |app| app.event(AgentEvent::Paused)),
        ("paused by the person", |app| {
            app.click(Target::AiPause);
        }),
        ("stopped", |app| {
            app.click(Target::AiPause);
            app.click(Target::AiStop);
        }),
        ("finished", |app| {
            app.event(AgentEvent::Finished {
                result: "Done.".to_string(),
            });
        }),
        ("another chat", |app| {
            app.ui.open_chat(Vec::new());
            app.layout();
        }),
    ];
    for (way, leave) in ways {
        for button in [Target::AiApprove(4), Target::AiDecline(4)] {
            let mut app = real_task();
            app.event(card(4, "Let it click “A”?", ""));
            app.focus(button);
            leave(&mut app);
            assert_eq!(app.ui.focused(), Some(Target::AiPanel), "{way}");
            let status = app.ui.state.tasks.last().map(Task::status);
            for key in [Key::Enter, Key::Space] {
                for repeat in [false, true] {
                    assert_ne!(app.press(key, repeat), Went::ToPage, "{way}");
                }
                assert_eq!(app.press(key, false), nothing(), "{way}");
            }
            app.typing("x");
            assert_eq!(app.ui.state.prompt.text(), "", "{way}");
            let after = app.ui.state.tasks.last().map(Task::status);
            assert_eq!(after, status, "{way}");
            assert_eq!(app.ui.focused(), Some(Target::AiPanel), "{way}");
            let tree = access_tree(&app.ui, &app.model, 1.0);
            assert!(
                tree.nodes.iter().any(|(id, _)| *id == tree.focus),
                "{way}: screen readers know where the focus is"
            );
            paint_at(&mut app, 10);

            // Tab goes on from where the card was.
            app.key(Key::Tab, PLAIN);
            let next = app.ui.focused();
            let expected = if way == "replaced" {
                Target::AiApprove(5)
            } else {
                Target::Prompt
            };
            assert_eq!(next, Some(expected), "{way}");
        }
    }
}

#[test]
fn tab_passes_the_panel_itself_and_the_pointer_cannot_hit_it() {
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", ""));
    let mut seen = Vec::new();
    for _ in 0..80 {
        app.key(Key::Tab, PLAIN);
        seen.push(app.ui.focused());
    }
    assert!(seen.contains(&Some(Target::AiApprove(4))));
    assert!(!seen.contains(&Some(Target::AiPanel)));
    let ai = app.ui.scene().ai.as_ref().expect("ai panel").rect;
    for x in 0..20 {
        for y in 0..40 {
            let at = (ai.x + ai.w * x as f32 / 20.0, ai.y + ai.h * y as f32 / 40.0);
            let hit = app.ui.scene().hit(at.0, at.1);
            assert!(hit.is_some_and(|region| region.target != Some(Target::AiPanel)));
        }
    }
}

#[test]
fn a_page_or_a_field_gets_the_keyboard_by_a_click_as_usual() {
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", ""));
    app.focus(Target::AiDecline(4));
    app.press(Key::Enter, false);
    app.click(Target::Prompt);
    assert_eq!(app.ui.focused(), Some(Target::Prompt));

    app.focus(Target::AiPanel);
    let (x, y) = app.ui.scene().page.center();
    app.click_at(x, y);
    assert_eq!(app.ui.focused(), None);
    assert!(app.ui.leaves_keyboard_to_page());

    // Closing the panel is a way to leave it, too.
    app.click(Target::AiPause);
    app.event(card(5, "Let it click “B”?", ""));
    app.focus(Target::AiApprove(5));
    app.click(Target::CloseAi);
    assert!(app.ui.leaves_keyboard_to_page());
}

#[test]
fn a_key_that_answered_does_nothing_more_until_it_is_released() {
    for (button, key) in [
        (Target::AiApprove(4), Key::Enter),
        (Target::AiDecline(4), Key::Enter),
        (Target::AiDecline(4), Key::Space),
    ] {
        let mut app = real_task();
        app.ui.state.prompt.set("A draft");
        app.event(card(4, "Let it click “A”?", ""));
        app.focus(button);
        assert!(matches!(app.press(key, false), Went::ToBlitz(commands) if commands.len() == 1));
        assert_eq!(app.press(key, true), Went::Nowhere);

        // Wherever the keyboard goes meanwhile.
        app.click(Target::Prompt);
        assert_eq!(app.press(key, true), Went::Nowhere, "no draft is sent");
        let (x, y) = app.ui.scene().page.center();
        app.click_at(x, y);
        assert_eq!(app.press(key, true), Went::Nowhere, "nor a form");
        assert!(app.ui.key_released(key), "the page never saw it go down");

        assert_eq!(app.press(key, false), Went::ToPage, "a new press counts");
        assert_eq!(app.press(key, true), Went::ToPage);
        assert!(!app.ui.key_released(key));
    }

    // Its release can be missed, while another window is in front.
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", ""));
    app.focus(Target::AiApprove(4));
    app.press(Key::Enter, false);
    app.click(Target::Prompt);
    app.typing("Hi");
    assert!(matches!(app.press(Key::Enter, false), Went::ToBlitz(c) if c.len() == 1));
}

#[test]
fn a_key_held_from_before_never_answers() {
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", &"More to read.\n".repeat(60)));
    app.focus(Target::AiApprove(4));
    for key in [Key::Enter, Key::Space] {
        assert_eq!(app.press(key, true), Went::Nowhere);
    }
    assert_eq!(app.status(), TaskStatus::NeedsApproval);
    // Holding an arrow still scrolls.
    app.press(Key::Down, true);
    assert!(app.question().scroll > 0.0);
}

#[test]
fn the_keyboard_never_answers_behind_a_menu() {
    for open in [Target::AiMenu, Target::Menu, Target::AddTab] {
        for button in [Target::AiApprove(4), Target::AiDecline(4)] {
            let mut app = real_task();
            app.event(card(4, "Let it click “A”?", &"More to read.\n".repeat(60)));
            app.focus(button);
            app.click(open);
            assert!(app.ui.state.open_popover().is_some());
            for key in [Key::Enter, Key::Space] {
                assert_eq!(app.key(key, PLAIN), Vec::new(), "{open:?}");
            }
            assert_eq!(app.status(), TaskStatus::NeedsApproval);
            app.key(Key::Down, PLAIN);
            assert!(app.question().scroll < 0.5, "arrows are the menu's");
        }
    }
}

#[test]
fn a_task_that_starts_unseen_waits_and_its_question_is_not_said() {
    let form = |app: &mut Harness| {
        app.click(Target::AiMenu);
        let rows = &app.ui.scene().popover.as_ref().expect("a menu").rows;
        let at = rows.iter().position(|row| row.label == "Edit connection");
        app.click(Target::Row(at.expect("the row")));
    };
    let close = |app: &mut Harness| {
        app.click(Target::CloseAi);
    };
    let hides = [(true, form as fn(&mut Harness)), (false, close)];
    for (is_form, hide) in hides {
        let mut app = with_pages();
        app.send("Buy the green tea");
        hide(&mut app);
        let commands = app.ui.start_task(app.now);
        assert_eq!(commands, [agents(AgentCommand::Pause)]);
        app.event(card(4, "Let it click “A”?", ""));
        assert_eq!(app.status(), TaskStatus::Paused);
        assert!(!app.asks());
        let said = app.ui.state.announcement().unwrap_or_default();
        assert!(!said.contains("OK"), "{said}");

        // It can be resumed once it can be seen.
        app.click(if is_form {
            Target::ConnectCancel
        } else {
            Target::Ai
        });
        assert_eq!(app.header(), ["Stop", "Resume"]);
        app.click(Target::AiPause);
        assert!(app.asks());
        let said = app.ui.state.announcement().unwrap_or_default();
        assert!(said.starts_with("Bolt needs your OK"), "{said}");
    }

    // Whatever else takes the place of the card.
    let mut app = real_task();
    app.event(card(4, "Let it click “A”?", ""));
    app.model.ai_connected = false;
    app.layout();
    let said = app.ui.state.announcement().unwrap_or_default();
    assert!(!app.asks() && !said.contains("OK"), "{said}");
}

#[test]
fn a_cut_line_and_words_say_that_a_card_goes_on() {
    let titles = [
        "Let it click “A”?",
        &"Let it click “A long name”? ".repeat(3),
    ];
    let mut cut = 0;
    for (width, height) in [SIZE, MIN_WINDOW] {
        for title in titles {
            for crowded in [false, true] {
                for lines in 0..40 {
                    let mut app = real_task();
                    if crowded {
                        app.ui.state.prompt.set("a long message ".repeat(60));
                    }
                    let detail = vec!["One line."; lines].join("\n");
                    app.event(card(4, title, &detail));
                    app.ui.layout(width, height, &app.model);
                    let mut view = app.question();
                    let at = format!("{width}x{height}, {crowded}, {lines} lines, {title}");
                    let (x, y) = view.text.center();
                    app.ui.pointer_moved(x, y, app.now);
                    // From the top to the end, in uneven steps.
                    for _ in 0..200 {
                        let last = view.detail.top + view.detail.text.ranges.len() as f32 * 21.0;
                        let goes_on = last > view.text.bottom() + 0.5;
                        assert_eq!(view.more_below.is_some(), goes_on, "{at}");
                        if goes_on {
                            cut += 1;
                            let shown = (view.text.bottom() - view.detail.top).rem_euclid(21.0);
                            assert!((7.0..=14.0).contains(&shown), "{shown} px: {at}");
                            let words = view.more_below.expect("its place");
                            assert!(words.x >= view.decline.right() + 8.0, "{at}");
                            assert!(words.right() <= view.rect.right() - 8.0, "{at}");
                            assert!(words.y >= view.text.bottom(), "{at}");
                        } else {
                            assert!((last - view.text.bottom()).abs() < 0.5, "{at}");
                        }
                        if !app.ui.scroll(7.0) {
                            assert!(!goes_on, "{at}");
                            break;
                        }
                        app.ui.layout(width, height, &app.model);
                        view = app.question();
                    }
                }
            }
        }
    }
    assert!(cut > 100);
}

#[test]
fn a_long_word_on_the_button_leaves_room_for_the_rest() {
    let mut app = real_task();
    app.event(AgentEvent::ApprovalNeeded(Approval {
        id: 4,
        title: "Let it click “A”?".to_string(),
        detail: "More to read.\n".repeat(60),
        confirm: "Allow\nthis and everything that may come after it".to_string(),
    }));
    let view = app.question();
    assert!(view.confirm.ends_with('…') && !view.confirm.contains('\n'));
    let words = view.more_below.expect("more");
    assert!(view.submit.right() < view.decline.x && view.decline.right() < words.x);
    assert!(words.right() <= view.text.right() + 0.5);
}

#[test]
fn nothing_in_a_card_can_hide_or_turn_its_words_around() {
    let mut app = real_task();
    app.event(card(
        4,
        "Let it click “\u{202e}yaP\u{2066}”?\u{7}",
        "“Name”: “A\u{200f}da\u{0}”\r\nThis sends\u{2028}a form.\n\n",
    ));
    let view = app.question();
    assert_eq!(
        view.title.text.lines().collect::<String>(),
        "Let it click “yaP”?"
    );
    assert_eq!(
        view.detail.text.lines().collect::<Vec<_>>(),
        ["“Name”: “Ada”", "This sends", "a form."]
    );
    let allow = app.ui.scene().region(Target::AiApprove(4)).expect("allow");
    assert_eq!(
        allow.label,
        "Allow. Let it click “yaP”? “Name”: “Ada” This sends a form."
    );
}

#[test]
fn an_empty_answer_is_not_left_above_the_task() {
    let mut app = with_pages();
    app.send("Buy the green tea");
    app.says(" \n");
    assert_eq!(app.ui.start_task(app.now), Vec::new());
    assert_eq!(app.ui.state.conversation.len(), 1);
    assert_eq!(app.ui.state.tasks[0].after, 1);
}

#[test]
fn a_card_that_is_not_on_screen_yet_does_not_scroll() {
    let mut app = real_task();
    let detail = "More to read.\n".repeat(60);
    app.event(card(4, "Let it click “A”?", &detail));
    let (x, y) = app.question().text.center();
    app.ui.pointer_moved(x, y, app.now);
    app.ui
        .agent_event(card(5, "Let it click “B”?", &detail), app.now);
    app.ui.scroll(100.0);
    app.layout();
    assert_eq!(app.question().id, 5);
    assert!(app.question().scroll < 0.5);
}

#[test]
fn shared_tabs_make_way_for_a_card_in_a_crowded_panel() {
    let mut app = real_task();
    app.ui.state.prompt.set("a long message ".repeat(60));
    app.ui.show_note("Something to say. ".repeat(12));
    let long = "Let it click “A long name”? ".repeat(12);
    app.event(card(4, &long, "This sends a form."));
    app.ui.layout(MIN_WINDOW.0, MIN_WINDOW.1, &app.model);
    let ai = app.ui.scene().ai.as_ref().expect("ai panel");
    let card = ai.approval.as_ref().expect("a card").rect;
    assert!(ai.docked_tabs.is_empty() && ai.add_tab.is_none() && ai.note.is_none());
    assert!(ai.butterfly.is_none());
    assert!((ai.composer.y - 8.0 - card.bottom()).abs() < 0.5);
}

/// The node that assistive technology finds at a point: the last one first, children before their
/// parent, as `AccessKit` does it.
fn node_at(tree: &accesskit::TreeUpdate, x: f32, y: f32) -> Option<accesskit::NodeId> {
    fn find(
        tree: &accesskit::TreeUpdate,
        id: accesskit::NodeId,
        at: (f64, f64),
    ) -> Option<accesskit::NodeId> {
        let node = &tree.nodes.iter().find(|(one, _)| *one == id)?.1;
        let mut children = node.children().iter().rev();
        children
            .find_map(|child| find(tree, *child, at))
            .or_else(|| {
                let bounds = node.bounds()?;
                let inside = (bounds.x0..bounds.x1).contains(&at.0)
                    && (bounds.y0..bounds.y1).contains(&at.1);
                inside.then_some(id)
            })
    }
    let root = tree.tree.as_ref().expect("a whole tree").root;
    find(tree, root, (f64::from(x), f64::from(y)))
}

#[test]
fn every_control_of_the_panel_is_found_by_where_it_is() {
    type Stage = fn() -> Harness;
    fn asking() -> Harness {
        let mut app = real_task();
        app.event(card(4, "Let it click “A”?", &"More to read.\n".repeat(60)));
        app
    }
    let stages: [(&str, Stage, &[Target]); 8] = [
        ("start", with_pages, &[Target::AiTabCheck(TabId(1))]),
        (
            "chat",
            || {
                let mut app = with_chats(3);
                app.send("What is tea?");
                app.says("A drink.");
                app.chat_event(ChatEvent::Finished);
                app
            },
            &[Target::AiNewChat, Target::AiChats, Target::AiCopy(1)],
        ),
        (
            "saved chats",
            || {
                let mut app = with_chats(3);
                app.click(Target::AiChats);
                app
            },
            &[Target::AiChat(1), Target::AiDeleteChat(1)],
        ),
        ("running", real_task, &[Target::AiPause, Target::AddTab]),
        (
            "paused",
            || {
                let mut app = real_task();
                app.click(Target::AiPause);
                app
            },
            &[Target::AiPause, Target::AiStop],
        ),
        (
            "card",
            asking,
            &[Target::AiPause, Target::AiApprove(4), Target::AiDecline(4)],
        ),
        (
            "answered by keyboard",
            || {
                let mut app = asking();
                app.focus(Target::AiDecline(4));
                app.press(Key::Enter, false);
                app
            },
            &[Target::AiPause, Target::AiStop],
        ),
        (
            "connect",
            || {
                let mut app = Harness::new(&["https://servo.org"]);
                app.click(Target::Ai);
                app
            },
            &[Target::ConnectAddress, Target::Connect],
        ),
    ];
    for (name, stage, expected) in stages {
        let mut app = stage();
        for (width, height) in [SIZE, MIN_WINDOW] {
            app.ui.layout(width, height, &app.model);
            let tree = access_tree(&app.ui, &app.model, 1.0);
            let scene = app.ui.scene();
            let panel = scene.ai.as_ref().expect("ai panel").rect;
            let mut found = Vec::new();
            for region in &scene.regions {
                let (x, y) = region.rect.center();
                let Some(target) = region.target.filter(|t| *t != Target::AiPanel) else {
                    continue;
                };
                if !panel.contains(x, y) {
                    continue;
                }
                let id = node_at(&tree, x, y);
                let node = tree.nodes.iter().find(|(one, _)| Some(*one) == id);
                let label = node.and_then(|(_, node)| node.label());
                assert_eq!(label, Some(region.label.as_str()), "{name}, {target:?}");
                found.push(target);
            }
            assert!(found.contains(&Target::CloseAi), "{name}");
            if (width, height) == SIZE {
                for target in expected {
                    assert!(found.contains(target), "{name}, {target:?}");
                }
            }
        }
        if name == "answered by keyboard" {
            // It can still have the focus, and be said.
            let tree = access_tree(&app.ui, &app.model, 1.0);
            let focus = tree.nodes.iter().find(|(id, _)| *id == tree.focus);
            let focus = &focus.expect("the focus is in the tree").1;
            assert_eq!(focus.label(), Some("Bolt"));
            assert!(focus.supports_action(accesskit::Action::Focus));
        }
    }
}

#[test]
fn a_pop_up_never_takes_a_key_meant_for_a_card() {
    type Leave = fn(&mut Harness);
    let declined: Leave = |app| {
        app.focus(Target::AiDecline(4));
        assert_eq!(
            app.press(Key::Enter, false),
            Went::ToBlitz(vec![agents(AgentCommand::Decline(4))])
        );
        assert!(app.ui.key_released(Key::Enter));
    };
    let replaced: Leave = |app| {
        app.focus(Target::AiApprove(4));
        app.event(card(5, "Let it click “B”?", ""));
    };
    for (way, leave) in [("declined", declined), ("replaced", replaced)] {
        for kind in [DialogKind::Confirm, prompt("Ada")] {
            for (before, stays) in [(true, true), (true, false), (false, true), (false, false)] {
                let at = format!("{way}, there before: {before}, stays: {stays}");
                let mut app = real_task();
                app.event(card(4, "Let it answer OK on servo.org?", ""));
                app.focus(Target::AiApprove(4));
                if before {
                    app.raise(3, kind.clone(), "Sure?");
                }
                leave(&mut app);
                if !before {
                    app.raise(3, kind.clone(), "Sure?");
                }
                assert_eq!(app.ui.focused(), Some(Target::AiPanel), "{at}");
                let status = app.status();
                if !stays {
                    app.model.dialog = None;
                    app.layout();
                }
                app.look();
                for key in [Key::Enter, Key::Space] {
                    assert_eq!(app.press(key, false), nothing(), "{at}");
                }
                assert_eq!(app.ui.focused(), Some(Target::AiPanel), "{at}");
                assert_eq!(app.status(), status, "{at}");
                assert_eq!(app.dialog_is_open(), stays, "{at}");
            }
        }
    }
}

#[test]
fn a_pop_up_can_be_reached_from_the_panel() {
    let beside_a_pop_up = || {
        let mut app = real_task();
        app.event(card(4, "Let it answer OK on servo.org?", ""));
        app.focus(Target::AiDecline(4));
        app.raise(3, DialogKind::Confirm, "Sure?");
        app.press(Key::Enter, false);
        assert_eq!(app.ui.focused(), Some(Target::AiPanel));
        app.look();
        app
    };
    let ok = || answered(DialogAnswer::Ok(None));

    // Escape leaves the panel for it.
    let mut app = beside_a_pop_up();
    app.key(Key::Escape, PLAIN);
    assert_eq!(app.ui.focused(), Some(Target::DialogOk));
    app.look();
    assert_eq!(app.press(Key::Enter, false), Went::ToBlitz(ok()));

    // Tab gets there in its turn.
    let mut app = beside_a_pop_up();
    let stops = app.ui.scene().regions.len();
    let reached = (0..stops).any(|_| {
        app.key(Key::Tab, PLAIN);
        app.ui.focused() == Some(Target::DialogOk)
    });
    assert!(reached);
    app.look();
    assert_eq!(app.press(Key::Enter, false), Went::ToBlitz(ok()));

    // And the mouse.
    let mut app = beside_a_pop_up();
    assert_eq!(app.click(Target::DialogOk), ok());
}

fn three_agent_task(urls: &[&str]) -> Harness {
    let mut app = Harness::new(urls);
    app.model.ai_connected = true;
    app.model.pages_ready = true;
    app.ui.set_ai_open(true, app.now);
    app.layout();
    for id in 1..=urls.len() as u64 {
        app.ui.state.shared_tabs.push(TabId(id));
    }
    app.send("Compare these pages");
    assert_eq!(app.ui.start_task(app.now), Vec::new());
    app.event(AgentEvent::Planned {
        agents: vec![
            agent("Verifier", CursorStyle::Solid),
            agent("Exporter", CursorStyle::Outlined),
            agent("Reviewer", CursorStyle::Half),
        ],
        steps: vec![
            "Read receipts".to_string(),
            "Compare totals".to_string(),
            "Summarize".to_string(),
        ],
    });
    app
}

#[test]
fn the_pill_counts_agents_on_this_page() {
    let mut app = three_agent_task(&[
        "https://a.example",
        "https://b.example",
        "https://c.example",
    ]);
    assert!(app.ui.scene().page_pill.is_none());
    assert!(app.ui.scene().region(Target::PagePause).is_none());

    app.event(point(0, 1, "1:1"));
    let pill = app
        .ui
        .scene()
        .page_pill
        .as_ref()
        .expect("pill with 1 agent");
    assert_eq!(pill.count, 1);
    assert_eq!(pill.label, "1 agent on this page");
    assert_eq!(pill.button_label, "Pause");
    let page = app.ui.scene().visible_page();
    assert!(
        (pill.rect.center().0 - page.center().0).abs() < 1.0,
        "pill centred horizontally"
    );
    assert!(
        (pill.rect.bottom() - (page.bottom() - 24.0)).abs() < 1.0,
        "pill 24 px above bottom edge"
    );

    // Second agent on tab 1, third agent on tab 2 (hidden).
    app.event(point(1, 1, "1:2"));
    app.event(point(2, 2, "2:1"));
    let pill = app
        .ui
        .scene()
        .page_pill
        .as_ref()
        .expect("pill with 2 agents");
    assert_eq!(pill.count, 2);
    assert_eq!(pill.label, "2 agents on this page");

    // Switching to tab 2 counts only the agent on tab 2.
    app.model.active_tab = Some(TabId(2));
    app.layout();
    let pill = app.ui.scene().page_pill.as_ref().expect("pill on tab 2");
    assert_eq!(pill.count, 1);
    assert_eq!(pill.label, "1 agent on this page");

    // Switching to tab 3 (no cursors) hides the pill.
    app.model.active_tab = Some(TabId(3));
    app.layout();
    assert!(app.ui.scene().page_pill.is_none());
    assert!(app.ui.scene().region(Target::PagePause).is_none());

    // Back on tab 1, finishing the task hides the pill.
    app.model.active_tab = Some(TabId(1));
    app.layout();
    assert!(app.ui.scene().page_pill.is_some());
    app.event(AgentEvent::Finished {
        result: "Done.".to_string(),
    });
    assert!(app.ui.scene().page_pill.is_none());
}

#[test]
fn pause_on_the_page_pauses_the_task() {
    let mut app = three_agent_task(&["https://a.example"]);
    app.event(point(0, 1, "1:1"));
    assert_eq!(app.status(), TaskStatus::Working);

    // Mouse click on the pill pauses, then resumes.
    assert_eq!(
        app.click(Target::PagePause),
        vec![agents(AgentCommand::Pause)]
    );
    assert_eq!(app.status(), TaskStatus::Paused);
    let pill = app.ui.scene().page_pill.as_ref().expect("paused pill");
    assert_eq!(pill.button_label, "Resume");
    assert!(pill.paused);

    assert_eq!(
        app.click(Target::PagePause),
        vec![agents(AgentCommand::Resume)]
    );
    assert_eq!(app.status(), TaskStatus::Working);
    let pill = app.ui.scene().page_pill.as_ref().expect("running pill");
    assert_eq!(pill.button_label, "Pause");

    // Keyboard Enter and Space toggle pause on the pill.
    app.ui
        .focus_on(Target::PagePause, true, &app.model, app.now);
    assert_eq!(
        app.key(Key::Enter, PLAIN),
        vec![agents(AgentCommand::Pause)]
    );
    assert_eq!(app.status(), TaskStatus::Paused);
    assert_eq!(
        app.key(Key::Space, PLAIN),
        vec![agents(AgentCommand::Resume)]
    );
    assert_eq!(app.status(), TaskStatus::Working);

    // Closing Bolt's panel pauses the task, keeps the pill visible, and Resume works from it.
    assert_eq!(
        app.click(Target::CloseAi),
        vec![agents(AgentCommand::Pause)]
    );
    assert_eq!(app.status(), TaskStatus::Paused);
    let pill = app
        .ui
        .scene()
        .page_pill
        .as_ref()
        .expect("pill stays with panel closed");
    assert_eq!(pill.button_label, "Resume");
    assert_eq!(
        app.click(Target::PagePause),
        vec![agents(AgentCommand::Resume)]
    );
    assert_eq!(app.status(), TaskStatus::Working);

    // Reopen panel; a page pop-up blocks mouse clicks onto the pill and takes Enter itself.
    app.click(Target::Ai);
    let pill_btn = app
        .ui
        .scene()
        .region(Target::PagePause)
        .expect("pill button")
        .rect
        .center();
    app.raise(1, DialogKind::Confirm, "Are you sure?");
    let hit = app.ui.scene().hit(pill_btn.0, pill_btn.1);
    assert_ne!(
        hit.and_then(|r| r.target),
        Some(Target::PagePause),
        "dialog surface blocks the pill"
    );

    // Answering an approval card by keyboard keeps focus in the panel, never on the page pill.
    app.model.dialog = None;
    app.event(card(9, "Let “Verifier” click “Buy”?", "This sends a form."));
    app.focus(Target::AiDecline(9));
    app.press(Key::Enter, false);
    assert_eq!(app.ui.focused(), Some(Target::AiPanel));
}

#[test]
fn three_agents_have_three_cursors() {
    let mut app = three_agent_task(&["https://a.example"]);
    app.model.page_items = vec![
        PageItem {
            tab: TabId(1),
            element: "1:1".to_string(),
            rect: Rect::new(80.0, 120.0, 160.0, 36.0),
        },
        PageItem {
            tab: TabId(1),
            element: "1:2".to_string(),
            rect: Rect::new(320.0, 220.0, 160.0, 36.0),
        },
        PageItem {
            tab: TabId(1),
            element: "1:3".to_string(),
            rect: Rect::new(560.0, 320.0, 160.0, 36.0),
        },
    ];
    app.event(point(0, 1, "1:1"));
    app.event(point(1, 1, "1:2"));
    app.event(point(2, 1, "1:3"));

    assert_eq!(app.ui.cursors().len(), 3);
    let styles: Vec<CursorStyle> = app.ui.state.tasks[0]
        .agents
        .iter()
        .map(|a| a.cursor)
        .collect();
    assert_eq!(
        styles,
        vec![CursorStyle::Solid, CursorStyle::Outlined, CursorStyle::Half]
    );
    let pill = app.ui.scene().page_pill.as_ref().expect("pill");
    assert_eq!(pill.count, 3);
    assert_eq!(pill.label, "3 agents on this page");

    // Painting all three cursors (Solid, Outlined, Half) + pill works cleanly.
    paint_at(&mut app, 1000);
}

#[test]
fn cursors_are_there_as_soon_as_agents_work() {
    let mut app = three_agent_task(&["https://a.example", "https://b.example"]);
    let roam = |agent, tab, how| AgentEvent::Roam {
        agent,
        tab: TabId(tab),
        how,
    };
    app.event(roam(0, 1, Roam::Thinking));
    app.event(roam(1, 2, Roam::Reading));
    app.event(roam(2, 9, Roam::Reading));
    let tabs: Vec<TabId> = app.ui.cursors().iter().map(|one| one.tab).collect();
    assert_eq!(tabs, [TabId(1), TabId(2)], "only in tabs that Bolt may use");
    assert_eq!(app.ui.scene().page_pill.as_ref().expect("pill").count, 1);
    assert!(paint_at(&mut app, 100).is_some());

    // Reading goes on while the model takes it in, and then the cursor sets off from where it is.
    app.event(roam(0, 1, Roam::Reading));
    app.event(roam(0, 1, Roam::Thinking));
    let first = |app: &Harness| {
        let mut cursors = app.ui.cursors().iter();
        cursors.find(|one| one.agent == 0).expect("it").clone()
    };
    assert_eq!(first(&app).roams(), Some(Roam::Reading));
    paint_at(&mut app, 400);
    let size = (app.ui.scene().page.w, app.ui.scene().page.h);
    let before = first(&app).position(None, size, false, app.now);
    app.item(1, "9:4", Rect::new(100.0, 50.0, 80.0, 30.0));
    app.event(point(0, 1, "9:4"));
    let goal = Some((140.0, 65.0));
    assert_eq!(first(&app).position(goal, size, false, app.now), before);
    paint_at(&mut app, 1_200);
    // It doesn't vanish when a new page takes the item away.
    app.model.page_items.clear();
    app.layout();
    paint_at(&mut app, 10);
    assert_eq!(first(&app).position(None, size, false, app.now), goal);

    // An agent that is done takes its cursor along. The others stay.
    app.event(AgentEvent::Left { agent: 0 });
    paint_at(&mut app, 500);
    let left: Vec<usize> = app.ui.cursors().iter().map(|one| one.agent).collect();
    assert_eq!(left, [1]);
}

#[test]
fn the_pill_moves_off_an_item_in_use() {
    let mut app = three_agent_task(&["https://a.example"]);
    let page = app.ui.scene().visible_page();
    let default_bottom = page.bottom() - 24.0;

    // Item far to the left does not overlap the centred pill.
    app.item(1, "1:1", Rect::new(10.0, page.h - 60.0, 100.0, 36.0));
    app.event(point(0, 1, "1:1"));
    let pill = app.ui.scene().page_pill.as_ref().expect("pill");
    assert!(
        (pill.rect.bottom() - default_bottom).abs() < 1.0,
        "stays put when item is off to the side"
    );

    // Item directly under the centred pill pushes the pill up above it.
    let under_y = page.h - 64.0;
    let under = Rect::new(page.w / 2.0 - 80.0, under_y, 160.0, 36.0);
    app.item(1, "1:1", under);
    let pill = app.ui.scene().page_pill.as_ref().expect("pill");
    assert!(
        pill.rect.bottom() <= page.y + under_y,
        "pill ({}) moved above item ({})",
        pill.rect.bottom(),
        page.y + under_y
    );
    assert!(pill.rect.y >= page.y, "pill stays inside page top");

    // Two stacked items: pill moves above both.
    let stacked_y = pill.rect.y - 10.0;
    app.model.page_items.push(PageItem {
        tab: TabId(1),
        element: "1:2".to_string(),
        rect: Rect::new(page.w / 2.0 - 60.0, stacked_y, 120.0, 32.0),
    });
    app.event(point(1, 1, "1:2"));
    let pill = app.ui.scene().page_pill.as_ref().expect("pill");
    assert!(
        pill.rect.bottom() <= page.y + stacked_y,
        "pill ({}) moved above stacked item ({})",
        pill.rect.bottom(),
        page.y + stacked_y
    );

    // Giant full-height item keeps pill clamped inside the page.
    app.model.page_items = vec![PageItem {
        tab: TabId(1),
        element: "1:1".to_string(),
        rect: Rect::new(0.0, 0.0, page.w, page.h),
    }];
    app.layout();
    let pill = app.ui.scene().page_pill.as_ref().expect("pill");
    assert!(pill.rect.y >= page.y && pill.rect.bottom() <= page.bottom());
}

#[test]
fn agent_progress_reaches_screen_readers() {
    let mut app = three_agent_task(&["https://a.example"]);
    app.event(AgentEvent::Activity {
        agent: 0,
        text: "Matching receipts".to_string(),
    });
    app.event(AgentEvent::Step {
        index: 0,
        label: "Read receipts".to_string(),
        state: StepState::Running,
    });
    app.event(point(0, 1, "1:1"));
    app.event(point(1, 1, "1:2"));

    let tree = access_tree(&app.ui, &app.model, 1.0);
    let live_count = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.live().is_some())
        .count();
    assert_eq!(live_count, 1, "still exactly one live status region");

    let dump = format!("{tree:?}");
    assert!(
        dump.contains("2 agents on this page"),
        "pill count in access tree: {dump}"
    );
    assert!(
        dump.contains("Verifier") && dump.contains("Matching receipts"),
        "agent progress in access tree: {dump}"
    );
    assert!(
        dump.contains("Read receipts"),
        "step progress in access tree: {dump}"
    );
    let said = app.ui.state.announcement().expect("announcement");
    assert!(
        said.contains("Read receipts") && said.contains("Matching receipts"),
        "live announcement includes step and agent progress: {said}"
    );

    // Paused state reaches screen readers even when the Bolt panel is closed.
    app.click(Target::PagePause);
    let tree = access_tree(&app.ui, &app.model, 1.0);
    let dump = format!("{tree:?}");
    assert!(dump.contains("Resume"), "button label updates: {dump}");
    assert!(
        dump.contains("2 agents on this page, paused"),
        "pill reports paused state: {dump}"
    );
    app.click(Target::CloseAi);
    let tree = access_tree(&app.ui, &app.model, 1.0);
    let dump = format!("{tree:?}");
    assert!(
        dump.contains("2 agents on this page, paused") && dump.contains("Resume"),
        "pill still readable with panel closed: {dump}"
    );
}

#[test]
fn untrusted_page_rectangles_are_clipped_and_safe() {
    let mut app = three_agent_task(&["https://a.example"]);
    let bad_rects = [
        Rect::new(f32::NAN, 10.0, 50.0, 50.0),
        Rect::new(10.0, f32::INFINITY, 50.0, 50.0),
        Rect::new(10.0, 10.0, f32::NEG_INFINITY, 50.0),
        Rect::new(10.0, 10.0, -40.0, 50.0),
        Rect::new(f32::MAX, f32::MAX, f32::MAX, f32::MAX),
        Rect::new(-1e30, -1e30, 1e30, 1e30),
        Rect::new(-50.0, -40.0, 120.0, 90.0),
        Rect::new(5000.0, 5000.0, 200.0, 200.0),
    ];
    app.model.page_items = bad_rects
        .into_iter()
        .enumerate()
        .map(|(i, rect)| PageItem {
            tab: TabId(1),
            element: format!("1:{i}"),
            rect,
        })
        .collect();
    app.layout();
    let page = app.ui.scene().visible_page();
    for item in &app.ui.scene().page_items {
        let r = item.rect;
        assert!(
            r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite(),
            "non-finite rect leaked: {r:?}"
        );
        assert!(r.w > 0.0 && r.h > 0.0, "non-positive rect leaked: {r:?}");
        assert!(
            r.x >= page.x - 0.01
                && r.y >= page.y - 0.01
                && r.right() <= page.right() + 0.01
                && r.bottom() <= page.bottom() + 0.01,
            "rect escaped page {page:?}: {r:?}"
        );
    }
    // Point at clipped/invalid rects and paint without panicking.
    app.event(point(0, 1, "1:0"));
    app.event(point(1, 1, "1:6"));
    app.event(point(2, 1, "1:4"));
    paint_at(&mut app, 1000);
    let pill = app.ui.scene().page_pill.as_ref().expect("pill");
    assert!(pill.rect.x >= page.x && pill.rect.right() <= page.right());
    assert!(pill.rect.y >= page.y && pill.rect.bottom() <= page.bottom());
}

#[test]
fn cursors_only_drawn_for_the_showing_tab() {
    let mut app = three_agent_task(&["https://a.example", "https://b.example"]);
    app.model.page_items = vec![
        PageItem {
            tab: TabId(1),
            element: "1:1".to_string(),
            rect: Rect::new(100.0, 100.0, 120.0, 32.0),
        },
        PageItem {
            tab: TabId(2),
            element: "2:1".to_string(),
            rect: Rect::new(150.0, 150.0, 120.0, 32.0),
        },
    ];
    app.event(point(0, 1, "1:1"));
    app.event(point(1, 2, "2:1"));

    assert!(app.ui.scene().page_element(TabId(1), "1:1").is_some());
    assert!(app.ui.scene().page_element(TabId(2), "2:1").is_none());
    assert_eq!(app.ui.scene().page_pill.as_ref().expect("pill").count, 1);

    app.model.active_tab = Some(TabId(2));
    app.layout();
    assert!(app.ui.scene().page_element(TabId(1), "1:1").is_none());
    assert!(app.ui.scene().page_element(TabId(2), "2:1").is_some());
    assert_eq!(app.ui.scene().page_pill.as_ref().expect("pill").count, 1);
    paint_at(&mut app, 1000);
}

#[test]
fn page_pause_is_discoverable_by_position_in_access_tree() {
    for (width, height) in [SIZE, MIN_WINDOW] {
        for panel_open in [true, false] {
            let mut app = three_agent_task(&["https://a.example"]);
            app.event(point(0, 1, "1:1"));
            app.event(point(1, 1, "1:2"));
            if !panel_open {
                app.click(Target::CloseAi);
            }
            app.ui.layout(width, height, &app.model);
            let tree = access_tree(&app.ui, &app.model, 1.0);
            let pill = app.ui.scene().page_pill.as_ref().expect("pill");
            let (bx, by) = pill.button.center();
            let id = node_at(&tree, bx, by).expect("button node at center");
            assert_eq!(
                target_for_node(&app.ui, id),
                Some(Target::PagePause),
                "{width}x{height} panel_open={panel_open}"
            );
            let node = tree.nodes.iter().find(|(one, _)| *one == id).expect("node");
            assert_eq!(
                node.1.label(),
                Some(pill.button_label),
                "{width}x{height} panel_open={panel_open}"
            );

            // Text area of the pill resolves to the pill status node, not an empty void.
            let tx = pill.rect.x + 18.0;
            let ty = pill.rect.center().1;
            let tid = node_at(&tree, tx, ty).expect("pill node at text");
            let tnode = tree
                .nodes
                .iter()
                .find(|(one, _)| *one == tid)
                .expect("status node");
            assert_eq!(
                tnode.1.label(),
                Some(pill.status_label.as_str()),
                "{width}x{height} panel_open={panel_open}"
            );
        }
    }
}

// --- Bolt: opening it by keyboard ---------------------------------------------------------------

impl Harness {
    /// Press Ctrl+I the way the app does, which asks the browser's shortcuts first if the page has
    /// the keyboard.
    fn ctrl_i(&mut self) -> Vec<UiCommand> {
        let key = Key::Char('i');
        if !self.ui.leaves_keyboard_to_page() {
            return self.key(key, CTRL);
        }
        let commands = self
            .ui
            .browser_shortcut(key, CTRL, &self.model, self.now)
            .expect("a shortcut");
        self.layout();
        commands
    }
}

#[test]
fn ctrl_i_takes_the_keyboard_into_the_panel_and_then_closes_it() {
    let mut app = with_pages();
    app.ui.set_ai_open(false, app.now);
    app.layout();
    assert!(app.ui.leaves_keyboard_to_page());
    app.ctrl_i();
    assert!(app.ui.state.ai_open);
    assert_eq!(app.ui.focused(), Some(Target::Prompt));
    app.typing("Hello");
    assert_eq!(app.ui.state.prompt.text(), "Hello");

    app.ctrl_i();
    assert!(!app.ui.state.ai_open);
    assert!(app.ui.leaves_keyboard_to_page());

    // Opened with the mouse, the keyboard stays where it was. The keys then go in, and close it
    // from anywhere in there.
    app.click(Target::Ai);
    assert!(app.ui.leaves_keyboard_to_page());
    app.ctrl_i();
    assert!(app.ui.state.ai_open);
    assert_eq!(app.ui.focused(), Some(Target::Prompt));
    app.focus(Target::CloseAi);
    app.ctrl_i();
    assert!(!app.ui.state.ai_open);
}

#[test]
fn ctrl_i_goes_to_the_address_while_no_model_is_connected() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.ctrl_i();
    assert_eq!(app.ui.focused(), Some(Target::ConnectAddress));
    // Nothing can be typed while it is being checked.
    app.ui.state.connect.status = ConnectStatus::Checking;
    app.key(Key::Char('l'), CTRL);
    app.ctrl_i();
    assert!(app.ui.state.ai_open);
    assert_eq!(app.ui.focused(), Some(Target::ConnectCancel));
}

#[test]
fn ctrl_i_never_goes_to_an_answer() {
    let mut app = real_task();
    app.key(Key::Escape, PLAIN);
    app.event(card(4, "Let it click “A”?", ""));
    assert!(app.ui.leaves_keyboard_to_page());
    app.ctrl_i();
    assert!(app.asks());
    assert_eq!(app.ui.focused(), Some(Target::Prompt));
    assert_eq!(app.press(Key::Enter, false), nothing());
    assert!(app.asks());
}

#[test]
fn bookmarking_a_page_animates_the_star_once() {
    let mut app = Harness::new(&["https://servo.org/"]);
    let star = |app: &Harness| {
        let region = app.ui.scene().region(Target::Star).expect("star");
        region.selected
    };
    assert_eq!(star(&app), Some(false));
    paint_at(&mut app, 1000);

    let commands = app.key(Key::Char('d'), CTRL);
    assert!(matches!(
        commands.as_slice(),
        [UiCommand::Browser(BrowserCommand::ToggleBookmark { url, .. })] if url == "https://servo.org/"
    ));
    app.model.bookmarks = vec![Bookmark {
        id: 1,
        url: "https://servo.org/".to_string(),
        title: String::new(),
        folder: "default".to_string(),
        created_at: 0,
    }];
    app.now = Instant::now();
    app.layout();
    assert_eq!(star(&app), Some(true));
    assert!(paint_at(&mut app, 0).is_some());
    let done = paint_at(&mut app, 300);
    assert!(done.is_none(), "filled in under 300 ms");
}
