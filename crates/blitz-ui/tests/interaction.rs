//! Drives the interface the way a person would and checks what it asks the app to do.

use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::{TabId, TabState};
use blitz_runtime::blitz_storage::Bookmark;
use blitz_runtime::{BrowserCommand, TabSnapshot};
use blitz_ui::{
    Artwork, Key, Modifiers, NEW_TAB_URL, PopoverKind, Target, Ui, UiCommand, UiModel,
    WindowCommand, access_tree, target_for_node,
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
fn escape_abandons_an_address_edit() {
    let mut app = Harness::new(&["https://servo.org/"]);
    app.key(Key::Char('l'), CTRL);
    app.typing("half typed");
    app.key(Key::Escape, PLAIN);
    assert_eq!(app.ui.focused(), None);
    app.key(Key::Char('l'), CTRL);
    assert_eq!(app.ui.state.address.text(), "https://servo.org/");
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
fn ai_panel_shares_tabs_and_never_invents_an_answer() {
    let mut app = Harness::new(&["https://servo.org", "https://rust-lang.org"]);
    app.click(Target::Ai);
    app.click(Target::Suggestion(0));
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1)]);
    app.click(Target::AddTab);
    app.click(Target::Row(1));
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1), TabId(2)]);

    app.ui.focus_on(Target::Prompt, false, &app.model, app.now);
    assert_eq!(app.key(Key::Enter, PLAIN), Vec::new());
    let [question, answer] = app.ui.state.conversation.as_slice() else {
        panic!("expected a question and a notice");
    };
    assert_eq!(question.text, "Summarize a page");
    assert!(answer.text.contains("isn’t connected"));

    // A closed tab must not stay shared.
    app.model.tabs.remove(1);
    app.layout();
    assert_eq!(app.ui.state.shared_tabs, vec![TabId(1)]);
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
fn reduced_motion_opens_popovers_instantly() {
    let mut app = Harness::new(&["https://servo.org"]);
    app.ui.state.reduced_motion = true;
    app.click(Target::Menu);
    assert_eq!(app.ui.next_frame(app.now), None);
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
