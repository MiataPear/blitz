//! Page requests against real pages in a real, windowless Servo.
//!
//! Servo starts once per process, so there is one test with a function per scenario.

use std::rc::Rc;
use std::time::{Duration, Instant};

use blitz_core::page::{
    Choice, ControlId, PageAction, PageAnswer, PageFailure, PageKey, PageNews, PageRect,
};
use blitz_engine::servo::{
    Code, DevicePoint, EventLoopWaker, ImeEvent, InputEvent, Key, KeyState, KeyboardEvent,
    Location, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent,
    NamedKey, RenderingContext, SoftwareRenderingContext, WheelDelta, WheelEvent, WheelMode,
};
use blitz_engine::{EngineConfig, EngineEvent, IsolationMode, ServoEngine, WebEngine, dpi};

mod scenarios;

#[allow(clippy::wildcard_imports)] // The list below names them all.
use scenarios::*;

/// Whether the engine says where a redirect leads.
const NAMES_REDIRECTS: bool = false;
/// How many pop-ups of one tab can wait at once.
const MOST_POP_UPS: usize = 8;
/// Whether a page takes a blocked request for one that was answered, with an error.
const BLOCKED_LOOKS_ANSWERED: bool = false;

type Engine = ServoEngine;

/// The test spins without sleeping for long, so nothing needs waking.
struct NoWaker;

impl EventLoopWaker for NoWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Self)
    }

    fn wake(&self) {}
}

fn start_engine() -> Engine {
    let size = dpi::PhysicalSize::new(VIEW.width, VIEW.height);
    let context = SoftwareRenderingContext::new(size).expect("a software renderer");
    let config = EngineConfig {
        isolation: IsolationMode::SingleProcess,
        enable_sandbox: false,
        https_first: false,
        http_disk_cache_path: None,
    };
    let context: Rc<dyn RenderingContext> = Rc::new(context);
    ServoEngine::headless(config, context, Box::new(NoWaker))
}

/// Servo has no other loop to run.
const fn before_spin() {}

/// Servo takes clicks at once.
const fn before_a_hand() {}

fn click_at(engine: &mut Engine, at: (f32, f32)) {
    let point = DevicePoint::new(at.0, at.1).into();
    for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
        let event = MouseButtonEvent::new(action, MouseButton::Primary, point);
        engine.send_input_event(InputEvent::MouseButton(event));
    }
}

fn move_and_wheel(engine: &mut Engine, at: (f32, f32)) {
    let point = DevicePoint::new(at.0, at.1).into();
    engine.send_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point)));
    let delta = WheelDelta {
        x: 0.0,
        y: -10.0,
        z: 0.0,
        mode: WheelMode::DeltaPixel,
    };
    let wheel = WheelEvent::new(delta, point, Modifiers::empty());
    engine.send_input_event(InputEvent::Wheel(wheel));
}

#[test]
#[ignore = "starts Servo"]
fn pages_in_servo() {
    let mut browser = Browser::start();
    a_tab_without_a_page_is_asleep(&mut browser);
    a_form_reads_in_order(&mut browser);
    a_form_item_can_be_located(&mut browser);
    items_and_text_can_be_found(&mut browser);
    odd_parts_are_read(&mut browser);
    shown_secrets_stay_on_the_page(&mut browser);
    every_listed_secret_is_known_to_the_script(&mut browser);
    a_long_page_is_read_in_parts(&mut browser);
    old_items_are_gone(&mut browser);
    junk_never_panics(&mut browser);
    fields_are_typed_in(&mut browser);
    options_are_chosen(&mut browser);
    clicks_are_real(&mut browser);
    keys_are_pressed(&mut browser);
    pages_and_panes_scroll(&mut browser);
    a_hidden_tab_is_worked_in(&mut browser);
    secrets_are_never_typed(&mut browser);
    an_item_that_changed_is_left_alone(&mut browser);
    typing_never_lands_elsewhere(&mut browser);
    text_that_missed_its_field_is_no_success(&mut browser);
    another_site_hears_nothing(&mut browser);
    a_click_that_never_came_is_no_success(&mut browser);
    a_key_is_guarded_too(&mut browser);
    a_point_that_is_not_on_its_item_is_never_pressed(&mut browser);
    typing_goes_on_after_a_rest(&mut browser);
    a_sharp_screen_changes_nothing(&mut browser);
    a_form_too_long_to_show_is_left_alone(&mut browser);
    leaving_a_page_counts_as_done(&mut browser);
    a_reload_gives_up_requests(&mut browser);
    no_request_is_lost(&mut browser);
    closing_an_unguarded_tab_still_sends(&mut browser);
    a_submission_waits_for_an_answer(&mut browser);
    pages_wait_for_an_answer(&mut browser);
    only_leaving_a_page_is_held(&mut browser);
    going_elsewhere_refuses_what_is_held(&mut browser);
    a_page_after_a_refusal_opens_once(&mut browser);
    a_refused_page_leaves_the_history_alone(&mut browser);
    a_pestering_frame_is_cut_short(&mut browser);
    an_address_too_long_to_show_is_refused(&mut browser);
    other_tabs_load_while_one_waits(&mut browser);
    a_new_window_is_guarded_too(&mut browser);
    a_new_tab_is_guarded_from_its_first_page(&mut browser);
    closing_a_tab_refuses_what_is_held(&mut browser);
    a_tab_that_is_not_guarded_holds_nothing(&mut browser);
    dropdowns_are_reported_and_answered(&mut browser);
    a_dropdown_is_reported_where_it_is(&mut browser);
    a_dropdown_goes_with_its_page(&mut browser);
    typed_text_stays_ahead_of_a_press(&mut browser);
    a_dropdown_opens_from_the_keyboard(&mut browser);
    agents_never_open_dropdowns(&mut browser);
    keys_on_other_things_do_as_before(&mut browser);
    a_list_opened_by_key_touches_nothing_but_its_dropdown(&mut browser);
    a_list_opened_by_key_is_dropped_when_it_is_stale(&mut browser);
    a_page_can_not_make_blitz_press_anything(&mut browser);
    pop_ups_are_reported_and_answered(&mut browser);
    a_pop_up_names_the_site_that_asked(&mut browser);
    an_old_page_never_has_the_name_of_the_new_one(&mut browser);
    a_page_that_servo_leaves_out_never_has_another_name(&mut browser);
    a_page_cannot_take_over_the_history_of_another(&mut browser);
    a_disguised_confirm_shows_nothing(&mut browser);
    an_unreported_page_never_has_the_address_before(&mut browser);
    a_page_never_has_the_address_it_took_over(&mut browser);
    ordinary_browsing_shows_no_doubt(&mut browser);
    a_page_cannot_keep_blitz_from_leaving(&mut browser);
    a_page_that_never_comes_leaves_the_address(&mut browser);
    a_blank_page_never_has_the_address_before(&mut browser);
    hostile_pop_ups_are_cut_and_cleaned(&mut browser);
    leaving_a_page_answers_its_pop_up(&mut browser);
    a_pestering_page_can_be_left(&mut browser);
    a_waiting_pop_up_holds_up_nothing_else(&mut browser);
    your_click_cancels_a_running_agent_act(&mut browser);
    mouse_move_and_wheel_do_not_cancel_a_running_agent_act(&mut browser);
    liar_truncated_form_action_and_get_forms(&mut browser);
    the_last_tab_can_be_closed_and_opened_again(&mut browser);
    adverts_are_blocked_while_an_order_waits(&mut browser);
    closing_the_browser_refuses_what_is_held(browser);
}

struct Dropdown {
    id: ControlId,
    at: PageRect,
    choices: Vec<Choice>,
    chosen: Vec<usize>,
    several: bool,
}

impl Browser {
    /// Click an item by hand, on a screen with `scale` device pixels to each logical one.
    fn press(&mut self, name: &str, scale: f32) -> (PageRect, Dropdown) {
        let at = named(&self.read(0).items, name).at;
        let rect = self.locate(at).1;
        let point = DevicePoint::new(
            (rect.x + rect.w / 2.0) * scale,
            (rect.y + rect.h / 2.0) * scale,
        );
        for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
            let event = MouseButtonEvent::new(action, MouseButton::Primary, point.into());
            self.engine.send_input_event(InputEvent::MouseButton(event));
        }
        (rect, self.next_dropdown())
    }

    fn next_dropdown(&mut self) -> Dropdown {
        self.wait("a dropdown", |event| match event {
            EngineEvent::Page(PageNews::Dropdown {
                tab: TAB,
                id,
                at,
                choices,
                chosen,
                several,
            }) => Some(Dropdown {
                id: *id,
                at: at.clone(),
                choices: choices.clone(),
                chosen: chosen.clone(),
                several: *several,
            }),
            _ => None,
        })
    }

    fn wait_until_gone(&mut self, id: ControlId) {
        self.wait("the dropdown to go", |event| {
            let gone = EngineEvent::Page(PageNews::ControlGone { tab: TAB, id });
            (*event == gone).then_some(())
        });
    }

    fn expect_value(&mut self, name: &str, wanted: &str) {
        let started = Instant::now();
        while self.value(name) != wanted {
            assert!(started.elapsed() < PATIENCE, "{name} is not {wanted}");
            self.spin();
        }
    }
}

fn assert_close(one: &PageRect, other: &PageRect) {
    let off = [
        one.x - other.x,
        one.y - other.y,
        one.w - other.w,
        one.h - other.h,
    ];
    assert!(off.iter().all(|by| by.abs() <= 1.5), "{one:?} {other:?}");
}

fn dropdowns_are_reported_and_answered(browser: &mut Browser) {
    browser.engine.set_active_tab(Some(TAB));
    browser.open("form.html");
    let (rect, first) = browser.press("Country", 1.0);
    assert_close(&first.at, &rect);
    let labels: Vec<&str> = first.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["France", "Japan", "Peru"]);
    assert_eq!((first.chosen.as_slice(), first.several), (&[0][..], false));
    // It stays open while Blitz takes the keyboard, as for its own list, and the page gets the
    // keyboard back right after the answer.
    browser.engine.set_active_focused(false);
    let events = browser.spin_for(QUIET);
    let gone =
        |event: &EngineEvent| matches!(event, EngineEvent::Page(PageNews::ControlGone { .. }));
    assert!(!events.iter().any(gone), "{events:?}");

    browser.engine.answer_dropdown(first.id, Some(vec![2]));
    browser.engine.set_active_focused(true);
    browser.expect_value("Country", "Peru");
    // Once only.
    browser.engine.answer_dropdown(first.id, Some(vec![1]));
    browser.stay_quiet();
    assert_eq!(browser.value("Country"), "Peru");

    // Nothing, a choice that isn't there, and no choice at all keep the value.
    for answer in [None, Some(vec![9]), Some(Vec::new())] {
        let (_, next) = browser.press("Country", 1.0);
        assert_ne!(next.id, first.id);
        assert_eq!(next.chosen, [2]);
        browser.engine.answer_dropdown(next.id, answer);
        browser.stay_quiet();
        assert_eq!(browser.value("Country"), "Peru");
    }
}

fn a_dropdown_is_reported_where_it_is(browser: &mut Browser) {
    for scale in [1.0, 2.0] {
        browser.engine.set_scale_factor(scale);
        browser.open("choices.html");
        // Finding the item scrolls the page to it.
        let (rect, list) = browser.press("Toppings", scale);
        assert_close(&list.at, &rect);
        let choice = |id, label: &str, group: Option<&str>, enabled| Choice {
            id,
            label: label.to_string(),
            group: group.map(str::to_string),
            enabled,
        };
        assert_eq!(
            list.choices,
            [
                choice(0, "Basil", None, true),
                choice(1, "Brie", Some("Cheese"), true),
                choice(2, "Feta", Some("Cheese"), false),
                choice(3, "Olives", None, true),
            ]
        );
        assert_eq!((list.chosen.as_slice(), list.several), (&[0][..], true));
        browser.engine.answer_dropdown(list.id, Some(vec![1, 3]));
        browser.stay_quiet();
        let (_, again) = browser.press("Toppings", scale);
        assert_eq!(again.chosen, [1, 3]);
        browser.engine.answer_dropdown(again.id, None);

        let (rect, framed) = browser.press("Framed", scale);
        assert_close(&framed.at, &rect);
        browser.engine.answer_dropdown(framed.id, None);
    }
    browser.engine.set_scale_factor(1.0);

    // A page decides how much there is to show, so it is cut short.
    let (_, many) = browser.press("Many", 1.0);
    assert_eq!(many.choices.len(), 2000);
    assert_eq!(many.choices[0].label.chars().count(), 200);
    assert!(many.choices[0].label.starts_with("A very long "));
    assert_eq!(many.chosen, [0usize; 0], "the current one is not shown");
    browser.engine.answer_dropdown(many.id, None);
    browser.stay_quiet();
    let (_, after) = browser.press("Many", 1.0);
    assert_eq!(after.chosen, [0usize; 0]);
    browser.engine.answer_dropdown(after.id, Some(vec![5]));
    browser.expect_value("Many", "Number 5");
}

fn a_dropdown_goes_with_its_page(browser: &mut Browser) {
    browser.open("form.html");
    let (_, list) = browser.press("Country", 1.0);
    let url = format!("{}/choices.html", browser.site);
    browser.engine.navigate(TAB, &url).expect("a navigation");
    browser.wait_until_gone(list.id);
    browser.engine.answer_dropdown(list.id, Some(vec![1]));

    browser.open("form.html");
    let (_, list) = browser.press("Country", 1.0);
    browser.engine.destroy_webview(TAB);
    browser.wait_until_gone(list.id);
    browser.engine.answer_dropdown(list.id, Some(vec![1]));
    browser.stay_quiet();
    browser.open("form.html");
    assert_eq!(browser.value("Country"), "France");
}

impl Browser {
    /// Press a key down and let it up, as the app does for a person.
    fn key(&mut self, key: &Key, code: Code, modifiers: Modifiers) {
        for state in [KeyState::Down, KeyState::Up] {
            let event = KeyboardEvent::new_without_event(
                state,
                key.clone(),
                code,
                Location::Standard,
                modifiers,
                false,
                false,
            );
            self.engine.send_input_event(InputEvent::Keyboard(event));
        }
    }

    fn assert_no_dropdown(&mut self) {
        let events = self.spin_for(QUIET);
        let dropdown =
            |event: &EngineEvent| matches!(event, EngineEvent::Page(PageNews::Dropdown { .. }));
        assert!(!events.iter().any(dropdown), "{events:?}");
    }
}

fn typed_text_stays_ahead_of_a_press(browser: &mut Browser) {
    browser.open("form.html");
    browser.click_by_hand("Name");
    browser.stay_quiet();
    let at = named(&browser.read(0).items, "Country").at;
    let rect = browser.locate(at).1;
    let point = DevicePoint::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0).into();
    // Text and a press with no time between them.
    let text = "abcdefghij";
    for letter in text.chars() {
        let commit = ImeEvent::Commit(letter.to_string());
        browser.engine.send_input_event(InputEvent::Ime(commit));
    }
    for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
        let event = MouseButtonEvent::new(action, MouseButton::Primary, point);
        browser
            .engine
            .send_input_event(InputEvent::MouseButton(event));
    }
    let list = browser.next_dropdown();
    browser.engine.answer_dropdown(list.id, None);
    browser.expect_value("Name", text);
}

fn a_dropdown_opens_from_the_keyboard(browser: &mut Browser) {
    let space = Key::Character(" ".to_string());
    let enter = Key::Named(NamedKey::Enter);
    let down = Key::Named(NamedKey::ArrowDown);

    // In a text field the keys do what they always did.
    browser.open("form.html");
    browser.click_by_hand("Name");
    browser.stay_quiet();
    browser.key(
        &Key::Character("a".to_string()),
        Code::KeyA,
        Modifiers::empty(),
    );
    browser.key(&space, Code::Space, Modifiers::empty());
    browser.key(
        &Key::Character("b".to_string()),
        Code::KeyB,
        Modifiers::empty(),
    );
    browser.key(&down, Code::ArrowDown, Modifiers::ALT);
    browser.assert_no_dropdown();
    assert_eq!(browser.value("Name"), "a b");

    // Reached with the keyboard alone.
    browser.log.lock().expect("the log").clear();
    let tab = Key::Named(NamedKey::Tab);
    browser.key(&tab, Code::Tab, Modifiers::empty());
    browser.key(&tab, Code::Tab, Modifiers::empty());
    for (key, code, modifiers, index, value) in [
        (&space, Code::Space, Modifiers::empty(), 1, "Japan"),
        (&enter, Code::Enter, Modifiers::empty(), 2, "Peru"),
        (&down, Code::ArrowDown, Modifiers::ALT, 0, "France"),
    ] {
        // It is as wide as what is chosen.
        let at = named(&browser.read(0).items, "Country").at;
        let rect = browser.locate(at).1;
        browser.key(key, code, modifiers);
        let list = browser.next_dropdown();
        assert_close(&list.at, &rect);
        browser.engine.answer_dropdown(list.id, Some(vec![index]));
        browser.expect_value("Country", value);
    }
    assert!(!browser.read(0).text.contains("Thank"), "nothing was sent");
    assert!(browser.asked("/sent").is_empty());

    browser.open("choices.html");
    // A page that takes the key for itself keeps it.
    let (_, kept) = browser.press("Kept", 1.0);
    browser.engine.answer_dropdown(kept.id, None);
    browser.stay_quiet();
    for (key, code) in [(&space, Code::Space), (&enter, Code::Enter)] {
        browser.key(key, code, Modifiers::empty());
        browser.assert_no_dropdown();
    }
    // In a frame, and on a page that has scrolled, where Space must not scroll it further.
    for name in ["Framed", "Toppings"] {
        let (rect, first) = browser.press(name, 1.0);
        browser.engine.answer_dropdown(first.id, None);
        browser.stay_quiet();
        browser.key(&space, Code::Space, Modifiers::empty());
        let list = browser.next_dropdown();
        assert_close(&list.at, &rect);
        browser.engine.answer_dropdown(list.id, None);
    }
}

fn agents_never_open_dropdowns(browser: &mut Browser) {
    browser.open("form.html");
    for action in [
        PageAction::Click,
        PageAction::Press(PageKey::Space),
        PageAction::Press(PageKey::Enter),
    ] {
        assert_eq!(browser.act("Country", action), failed(PageFailure::Broken));
    }
    browser.assert_no_dropdown();
    assert_eq!(browser.act("Country", choose("Peru")), PageAnswer::Acted);
}

impl Browser {
    fn tab_forward(&mut self, times: usize) {
        for _ in 0..times {
            self.key(&Key::Named(NamedKey::Tab), Code::Tab, Modifiers::empty());
        }
    }

    fn press_space(&mut self) {
        let space = Key::Character(" ".to_string());
        self.key(&space, Code::Space, Modifiers::empty());
    }

    fn logged(&mut self, what: &str) -> usize {
        self.read(0).text.matches(what).count()
    }
}

fn keys_on_other_things_do_as_before(browser: &mut Browser) {
    let enter = Key::Named(NamedKey::Enter);
    browser.open("keys.html");
    browser.tab_forward(1);
    browser.key(&enter, Code::Enter, Modifiers::empty());
    browser.wait_to_read("submitted;");
    browser.tab_forward(1);
    browser.key(&enter, Code::Enter, Modifiers::empty());
    browser.press_space();
    browser.assert_no_dropdown();
    assert_eq!(browser.logged("tapped;"), 2);
    assert_eq!(browser.logged("submitted;"), 1);
}

fn a_list_opened_by_key_touches_nothing_but_its_dropdown(browser: &mut Browser) {
    browser.open("keys.html");
    browser.tab_forward(3);
    browser.press_space();
    let list = browser.next_dropdown();
    let labels: Vec<&str> = list.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["One", "Two", "Three"]);
    assert_eq!((list.chosen.as_slice(), list.several), (&[0][..], false));
    browser.assert_no_dropdown();
    assert_eq!(browser.logged("saw-"), 0);
    assert_eq!(browser.logged("input;"), 0);

    browser.engine.answer_dropdown(list.id, Some(vec![1]));
    browser.expect_value("Pick", "Two");
    browser.engine.answer_dropdown(list.id, Some(vec![2]));
    browser.stay_quiet();
    assert_eq!(browser.value("Pick"), "Two");
    assert_eq!(browser.logged("input;"), 1);
    assert_eq!(browser.logged("change;"), 1);
    assert_eq!(browser.logged("saw-"), 0);
}

fn a_list_opened_by_key_is_dropped_when_it_is_stale(browser: &mut Browser) {
    for button in ["Grow", "Shut", "Take away"] {
        browser.open("keys.html");
        browser.tab_forward(3);
        browser.press_space();
        let list = browser.next_dropdown();
        browser.click_by_hand(button);
        browser.stay_quiet();
        browser.engine.answer_dropdown(list.id, Some(vec![2]));
        browser.stay_quiet();
        assert_eq!(browser.logged("input;"), 0, "{button}");
        assert_eq!(browser.logged("change;"), 0, "{button}");
    }

    browser.open("keys.html");
    browser.tab_forward(3);
    browser.press_space();
    let list = browser.next_dropdown();
    browser.open("keys.html");
    browser.engine.answer_dropdown(list.id, Some(vec![2]));
    browser.stay_quiet();
    assert_eq!(browser.value("Pick"), "One");
    assert_eq!(browser.logged("input;"), 0);
}

fn a_page_can_not_make_blitz_press_anything(browser: &mut Browser) {
    let target = format!("{}/forge-target.html", browser.other_site);
    // Over the frame of another site, and over the page's own button.
    for x in [200, 500] {
        browser.open(&format!("forge.html?x={x}&wait=0&other={target}"));
        browser.stay_quiet();
        browser.log.lock().expect("the log").clear();
        // An ordinary click on nothing, then a key.
        let blank = DevicePoint::new(20.0, 500.0).into();
        for action in [MouseButtonAction::Down, MouseButtonAction::Up] {
            let event = MouseButtonEvent::new(action, MouseButton::Primary, blank);
            browser
                .engine
                .send_input_event(InputEvent::MouseButton(event));
        }
        browser.assert_no_dropdown();
        browser.press_space();
        // All it can do is list what it likes for itself, within limits.
        let list = browser.next_dropdown();
        assert_eq!(list.choices.len(), 2000);
        assert!(list.choices[0].label.chars().count() <= 200);
        assert_eq!(list.chosen, [0]);
        let at = list.at;
        assert!(at.x >= 0.0 && at.y >= 0.0, "{at:?}");
        assert!(at.x + at.w <= 1000.0 && at.y + at.h <= 800.0, "{at:?}");
        browser.engine.answer_dropdown(list.id, Some(vec![1]));
        browser.stay_quiet();
        let log = browser.log.lock().expect("the log").clone();
        assert!(
            !log.iter().any(|entry| entry.contains("/clicked")),
            "{log:?}"
        );
    }

    // An answer that comes late is not shown.
    browser.open(&format!("forge.html?x=200&wait=1500&other={target}"));
    browser.press_space();
    let events = browser.spin_for(Duration::from_secs(5));
    let dropdown =
        |event: &EngineEvent| matches!(event, EngineEvent::Page(PageNews::Dropdown { .. }));
    assert!(!events.iter().any(dropdown), "{events:?}");
}
