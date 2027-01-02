//! Page requests against real pages in `WebView2`: the same scenarios as `servo_page.rs`.
//!
//! `WebView2` can start more than once, so each group has one of its own and they run side by side.
#![cfg(windows)]
#![expect(unsafe_code, reason = "opens a window for WebView2")]

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use blitz_engine::windows::Win32::Foundation::{LPARAM, WPARAM};
use blitz_engine::windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget,
};
use blitz_engine::windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use blitz_engine::windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, VK_ESCAPE};
use blitz_engine::windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
    SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WM_KEYDOWN, WS_EX_NOREDIRECTIONBITMAP,
    WS_POPUP,
};
use blitz_engine::windows::core::w;
use blitz_engine::{EngineEvent, MouseButton, MouseInput, Stage, WebEngine, WebView2Engine};

mod scenarios;

#[allow(clippy::wildcard_imports)] // The lists below name them.
use scenarios::*;

/// Whether the engine says where a redirect leads.
const NAMES_REDIRECTS: bool = true;
/// How many pop-ups of one tab can wait at once.
const MOST_POP_UPS: usize = 1;
/// Whether a page takes a blocked request for one that was answered, with an error.
const BLOCKED_LOOKS_ANSWERED: bool = true;

type Engine = WebView2Engine;

thread_local! {
    /// Pages show for as long as this lives.
    static TARGET: RefCell<Option<IDCompositionTarget>> = const { RefCell::new(None) };
}

/// Delete the profiles of earlier runs. `WebView2` holds on to one for a while after a test ends.
fn sweep() {
    let hour = Duration::from_secs(3600);
    let left = std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten();
    for folder in left.flatten() {
        let name = folder.file_name();
        let changed = folder.metadata().and_then(|data| data.modified());
        let is_old = changed.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > hour));
        if is_old && name.to_string_lossy().starts_with("blitz-webview2-") {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}

fn start_engine() -> Engine {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    // SAFETY: plain calls, all on this thread.
    let stage = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let (width, height) = (VIEW.width.cast_signed(), VIEW.height.cast_signed());
        // One of Windows' own classes will do.
        let window = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("STATIC"),
            w!("Blitz test"),
            WS_POPUP,
            0,
            0,
            width,
            height,
            None,
            None,
            None,
            None,
        )
        .expect("a window");
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        let composition: IDCompositionDevice =
            DCompositionCreateDevice(None).expect("DirectComposition");
        let target = composition
            .CreateTargetForHwnd(window, true)
            .expect("a target");
        let pages = composition.CreateVisual().expect("a layer");
        target.SetRoot(&pages).expect("a root");
        TARGET.set(Some(target));
        Stage {
            window,
            composition,
            pages,
        }
    };
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = format!("blitz-webview2-{}-{number}", std::process::id());
    let profile = std::env::temp_dir().join(name);
    sweep();
    WebView2Engine::start(stage, &profile, Box::new(|| {})).expect("WebView2")
}

/// `WebView2` runs in the message loop of this thread.
fn before_spin() {
    let mut message = MSG::default();
    // SAFETY: plain calls.
    unsafe {
        while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
}

/// Chromium drops clicks until a page is painted. Nobody can click one that soon.
fn before_a_hand() {
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(250) {
        before_spin();
        thread::sleep(Duration::from_millis(1));
    }
}

fn click_at(engine: &mut Engine, at: (f32, f32)) {
    engine.mouse_input(MouseInput::Move, at);
    engine.mouse_input(MouseInput::Press(MouseButton::Left), at);
    engine.mouse_input(MouseInput::Release(MouseButton::Left), at);
}

fn move_and_wheel(engine: &mut Engine, at: (f32, f32)) {
    engine.mouse_input(MouseInput::Move, at);
    engine.mouse_input(MouseInput::Wheel(-10), at);
}

/// The page has the keyboard itself, so Blitz only hears of it that someone typed.
fn typing_by_hand_is_noticed(browser: &mut Browser) {
    let typed = |browser: &mut Browser, time: u64| {
        let (mut tabs, started) = (Vec::new(), Instant::now());
        while tabs.is_empty() && started.elapsed() < Duration::from_millis(time) {
            before_spin();
            browser.engine.spin_event_loop();
            tabs = browser.engine.take_typed_in();
            thread::sleep(Duration::from_millis(1));
        }
        tabs
    };
    browser.open("form.html");
    before_a_hand();
    browser.engine.set_active_focused(true);
    before_a_hand();
    // SAFETY: plain calls.
    unsafe {
        let page = Some(GetFocus());
        let key = WPARAM(usize::from(b'A'));
        PostMessageW(page, WM_KEYDOWN, key, LPARAM(1)).expect("a key");
    }
    assert_eq!(typed(browser, 5000), [TAB]);
    fields_are_typed_in(browser);
    assert!(typed(browser, 500).is_empty(), "an agent typed");
}

/// A video that fills the screen, until the person presses Esc.
fn a_page_gets_and_leaves_the_whole_screen(browser: &mut Browser) {
    let told = |event: &EngineEvent| match event {
        EngineEvent::FullScreenChanged { full_screen, .. } => Some(*full_screen),
        _ => None,
    };
    browser.open("full-screen.html");
    browser.engine.set_active_focused(true);
    browser.click_by_hand("Fill the screen");
    assert!(browser.wait("full screen", told));
    before_a_hand();
    // SAFETY: plain calls.
    unsafe {
        let key = WPARAM(usize::from(VK_ESCAPE.0));
        PostMessageW(Some(GetFocus()), WM_KEYDOWN, key, LPARAM(1)).expect("a key");
    }
    assert!(!browser.wait("the end of full screen", told));
}

/// The engine hears of the size when the tab opens, and has no page to give it to yet.
fn a_page_after_the_start_page_has_its_size(browser: &mut Browser) {
    browser.engine.destroy_webview(TAB);
    let opened = browser.engine.create_webview(TAB, "about:newtab", VIEW);
    opened.expect("a tab");
    browser.open("form.html");
    let item = browser.read(0).items[0].at;
    let (_, rect) = browser.locate(item);
    assert!(rect.x >= 0.0 && rect.y >= 0.0, "{rect:?}");
}

type Scenario = (&'static str, fn(&mut Browser));

macro_rules! scenarios {
    ($($name:ident),* $(,)?) => { &[$((stringify!($name), $name as fn(&mut Browser))),*] };
}

/// Run them all, so that one run tells of every failure.
fn go_through(scenarios: &[Scenario]) {
    let mut browser = Browser::start();
    let mut failures = Vec::new();
    let only = std::env::var("BLITZ_ONLY").unwrap_or_default();
    let picked = scenarios
        .iter()
        .filter(|(name, _)| only.is_empty() || only.split(',').any(|one| one == *name));
    for (name, scenario) in picked {
        eprintln!("# {name}");
        if catch_unwind(AssertUnwindSafe(|| scenario(&mut browser))).is_err() {
            failures.push(*name);
            browser = Browser::start();
            browser.open("form.html");
        }
    }
    assert!(failures.is_empty(), "these failed: {failures:#?}");
}

#[test]
#[ignore = "starts WebView2"]
fn pages_are_read() {
    go_through(scenarios![
        a_tab_without_a_page_is_asleep,
        a_page_after_the_start_page_has_its_size,
        a_form_reads_in_order,
        a_form_item_can_be_located,
        items_and_text_can_be_found,
        odd_parts_are_read,
        shown_secrets_stay_on_the_page,
        every_listed_secret_is_known_to_the_script,
        a_long_page_is_read_in_parts,
        old_items_are_gone,
        junk_never_panics,
        liar_truncated_form_action_and_get_forms,
        a_reload_gives_up_requests,
        no_request_is_lost,
        the_last_tab_can_be_closed_and_opened_again,
    ]);
}

#[test]
#[ignore = "starts WebView2"]
fn pages_are_worked_in() {
    go_through(scenarios![
        typing_by_hand_is_noticed,
        a_page_gets_and_leaves_the_whole_screen,
        fields_are_typed_in,
        options_are_chosen,
        clicks_are_real,
        keys_are_pressed,
        pages_and_panes_scroll,
        a_hidden_tab_is_worked_in,
        secrets_are_never_typed,
        an_item_that_changed_is_left_alone,
        typing_never_lands_elsewhere,
        text_that_missed_its_field_is_no_success,
        another_site_hears_nothing,
        a_click_that_never_came_is_no_success,
        a_key_is_guarded_too,
        a_point_that_is_not_on_its_item_is_never_pressed,
        typing_goes_on_after_a_rest,
        a_sharp_screen_changes_nothing,
        a_form_too_long_to_show_is_left_alone,
        leaving_a_page_counts_as_done,
        your_click_cancels_a_running_agent_act,
        mouse_move_and_wheel_do_not_cancel_a_running_agent_act,
    ]);
}

#[test]
#[ignore = "starts WebView2"]
fn what_leaves_a_page_is_held() {
    go_through(scenarios![
        closing_an_unguarded_tab_still_sends,
        a_submission_waits_for_an_answer,
        pages_wait_for_an_answer,
        only_leaving_a_page_is_held,
        going_elsewhere_refuses_what_is_held,
        a_page_after_a_refusal_opens_once,
        a_refused_page_leaves_the_history_alone,
        a_pestering_frame_is_cut_short,
    ]);
}

#[test]
#[ignore = "starts WebView2"]
fn new_windows_and_closed_tabs_are_held_too() {
    go_through(scenarios![
        an_address_too_long_to_show_is_refused,
        other_tabs_load_while_one_waits,
        a_new_window_is_guarded_too,
        a_new_tab_is_guarded_from_its_first_page,
        closing_a_tab_refuses_what_is_held,
        a_tab_that_is_not_guarded_holds_nothing,
        adverts_are_blocked_while_an_order_waits,
    ]);
    closing_the_browser_refuses_what_is_held(Browser::start());
}

#[test]
#[ignore = "starts WebView2"]
fn pop_ups_and_addresses_are_told_truly() {
    go_through(scenarios![
        pop_ups_are_reported_and_answered,
        a_pop_up_names_the_site_that_asked,
        an_old_page_never_has_the_name_of_the_new_one,
    ]);
}

#[test]
#[ignore = "starts WebView2"]
fn strange_pages_are_told_truly() {
    go_through(scenarios![
        ordinary_browsing_shows_no_doubt,
        a_page_cannot_keep_blitz_from_leaving,
        a_page_that_never_comes_leaves_the_address,
        a_blank_page_never_has_the_address_before,
        hostile_pop_ups_are_cut_and_cleaned,
        leaving_a_page_answers_its_pop_up,
        a_pestering_page_can_be_left,
        a_waiting_pop_up_holds_up_nothing_else,
    ]);
}
