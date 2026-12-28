//! Interface state and input handling. Input goes in, [`UiCommand`]s for the app come out.

use std::time::{Duration, Instant};

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_core::TabId;

use crate::field::{Motion, TextField};
use crate::model::{BOOKMARKS_BAR_FOLDER, NEW_TAB_URL, SHORTCUTS, UiModel, site_icon, tab_title};
use crate::motion::{self, Easing, RollingCounter, TabFlight, Transition};
use crate::scene::{PROMPT_TEXT, RowAction, Scene, Target, ai_chips};
use crate::text::TextEngine;

/// Wallpaper frame interval. The motion is slow, so 30 fps is smooth and halves the GPU work.
const WALLPAPER_FRAME: Duration = Duration::from_millis(33);
const CARET_BLINK: Duration = Duration::from_millis(530);
const MAX_PROMPT_BYTES: usize = 32 * 1024;

/// Popovers the chrome can show. Only one is open at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Shield,
    Downloads,
    Menu,
    History,
    Folder(usize),
    MoreBookmarks,
    EditStartPage,
    TabPicker,
}

/// Window operations the app performs on the UI's behalf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
    Drag,
}

/// Requests from the interface to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    Browser(BrowserCommand),
    Window(WindowCommand),
    Copy(String),
    ShowBookmarksBar(bool),
    CancelDownload(u64),
    OpenDownload(u64),
    RetryDownload(u64),
}

/// Keys the interface understands. Text arrives separately through [`Ui::text_input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    F5,
    /// A letter or digit pressed together with the shortcut modifier, in lower case.
    Char(char),
}

/// Held modifier keys. `primary` is Ctrl, or Command on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)] // One flag per physical modifier.
pub struct Modifiers {
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
    /// Ctrl on every platform, for Ctrl+Tab.
    pub ctrl: bool,
}

/// Current state of Blitz AI generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiStatus {
    #[default]
    Idle,
    Reading,
    Writing,
    Stopped,
}

/// Inline quote card attached to an AI answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiQuote {
    pub quote: String,
    pub tab_id: Option<TabId>,
    pub tab_title: String,
    pub url: String,
}

/// One entry in the AI conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub from_user: bool,
    pub text: String,
    pub quote: Option<AiQuote>,
    pub follow_up: Option<String>,
    pub show_actions: bool,
}

/// Recoverable notice card shown inside the Blitz AI panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiNotice {
    TabClosed { title: String, url: String },
    SignedOut { tab_id: TabId, title: String },
    ConnectionLost,
}

/// Interface state that layout depends on.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // Independent switches, each visible in the interface.
pub struct UiState {
    pub ai_open: bool,
    pub ai_status: AiStatus,
    pub blocking_paused: bool,
    pub motion_paused: bool,
    pub reduced_motion: bool,
    pub wallpaper: bool,
    pub minimal_shortcuts: bool,
    pub shared_tabs: Vec<TabId>,
    pub conversation: Vec<Message>,
    pub ai_notices: Vec<AiNotice>,
    pub address: TextField,
    pub search: TextField,
    pub prompt: TextField,
    pub selected_suggestion: usize,
    pub suggestions_dismissed: bool,
    pub(crate) address_active: bool,
    pub(crate) search_active: bool,
    pub(crate) popover: Option<PopoverKind>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            ai_open: false,
            ai_status: AiStatus::Idle,
            blocking_paused: false,
            motion_paused: false,
            reduced_motion: false,
            wallpaper: true,
            minimal_shortcuts: false,
            shared_tabs: Vec::new(),
            conversation: Vec::new(),
            ai_notices: Vec::new(),
            address: TextField::default(),
            search: TextField::default(),
            prompt: TextField::default(),
            selected_suggestion: 0,
            suggestions_dismissed: false,
            address_active: false,
            search_active: false,
            popover: None,
        }
    }
}

impl UiState {
    #[must_use]
    pub const fn open_popover(&self) -> Option<PopoverKind> {
        self.popover
    }

    #[must_use]
    pub const fn address_focused(&self) -> bool {
        self.address_active
    }

    #[must_use]
    pub const fn search_focused(&self) -> bool {
        self.search_active
    }
}

/// The Blitz chrome: state, layout, and input. Painting lives in `paint/`.
#[derive(Debug)]
pub struct Ui {
    pub state: UiState,
    pub(crate) text: TextEngine,
    pub(crate) scene: Scene,
    pub(crate) hovered: Option<Target>,
    pub(crate) pressed: Option<Target>,
    pub(crate) focus: Option<Target>,
    /// Focus came from the keyboard, so it needs a visible outline.
    pub(crate) focus_visible: bool,
    popover_trigger: Option<Target>,
    pub(crate) press: Transition,
    pub(crate) popover_motion: Transition,
    /// The last popover's layout, kept while it animates out.
    pub(crate) closing: Option<crate::scene::PopoverView>,
    pub(crate) ai_motion: Transition,
    pub(crate) switch_motion: Transition,
    pub(crate) ads_counter: RollingCounter,
    pub(crate) trackers_counter: RollingCounter,
    pub(crate) tab_flight: Option<TabFlight>,
    pub(crate) ai_suggestion_stagger: Option<Instant>,
    pub(crate) copied_until: Option<(usize, Instant)>,
    tooltip_target: Option<Target>,
    tooltip_since: Option<Instant>,
    tooltip_warm_until: Option<Instant>,
    pub(crate) wallpaper_time: f32,
    wallpaper_tick: Option<Instant>,
    pub(crate) caret_since: Instant,
    window_focused: bool,
    selecting: bool,
    pointer: (f32, f32),
    last_shared_metadata: Vec<(TabId, String, String)>,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: UiState::default(),
            text: TextEngine::new(),
            scene: Scene::default(),
            hovered: None,
            pressed: None,
            focus: None,
            focus_visible: false,
            popover_trigger: None,
            press: Transition::at(1.0),
            popover_motion: Transition::at(0.0),
            closing: None,
            ai_motion: Transition::at(0.0),
            switch_motion: Transition::at(1.0),
            ads_counter: RollingCounter::default(),
            trackers_counter: RollingCounter::default(),
            tab_flight: None,
            ai_suggestion_stagger: None,
            copied_until: None,
            tooltip_target: None,
            tooltip_since: None,
            tooltip_warm_until: None,
            wallpaper_time: 0.0,
            wallpaper_tick: None,
            caret_since: Instant::now(),
            window_focused: true,
            selecting: false,
            pointer: (-1.0, -1.0),
            last_shared_metadata: Vec::new(),
        }
    }

    /// Text context to create the canvas with.
    #[must_use]
    pub fn text_context(&self) -> femtovg::TextContext {
        self.text.context()
    }

    #[must_use]
    pub const fn scene(&self) -> &Scene {
        &self.scene
    }

    #[must_use]
    pub const fn focused(&self) -> Option<Target> {
        self.focus
    }

    /// Recompute the layout. Call after the model, state, or window size changes.
    pub fn layout(&mut self, width: f32, height: f32, model: &UiModel) {
        self.state.address_active = self.focus == Some(Target::Address);
        self.state.search_active = self.focus == Some(Target::Search);

        // Emit a notice if a shared tab was closed while a conversation is active.
        let mut closed_notices = Vec::new();
        self.state.shared_tabs.retain(|id| {
            if model.tab(*id).is_some() {
                true
            } else {
                if !self.state.conversation.is_empty()
                    && let Some((_, title, url)) = self
                        .last_shared_metadata
                        .iter()
                        .find(|(tid, _, _)| tid == id)
                {
                    closed_notices.push(AiNotice::TabClosed {
                        title: title.clone(),
                        url: url.clone(),
                    });
                }
                false
            }
        });
        for notice in closed_notices {
            if !self.state.ai_notices.contains(&notice) {
                self.state.ai_notices.push(notice);
            }
        }
        self.last_shared_metadata = self
            .state
            .shared_tabs
            .iter()
            .filter_map(|id| {
                let tab = model.tab(*id)?;
                Some((*id, tab_title(tab).to_string(), tab.url.clone()))
            })
            .collect();

        let now = Instant::now();
        self.ads_counter.set(
            model.protection.ads_blocked,
            !self.state.reduced_motion,
            now,
        );
        self.trackers_counter.set(
            model.protection.trackers_blocked,
            !self.state.reduced_motion,
            now,
        );

        self.scene = Scene::build(width, height, model, &self.state, &mut self.text);
        // Focus must not linger on something that is no longer there.
        if self.focus.is_some_and(|t| self.scene.region(t).is_none()) {
            self.focus = None;
            self.state.address_active = false;
            self.state.search_active = false;
        }
        let (x, y) = self.pointer;
        self.hovered = self.hit(x, y);
        self.update_tooltip(model, now);
    }

    fn hit(&self, x: f32, y: f32) -> Option<Target> {
        self.scene
            .hit(x, y)
            .filter(|region| region.enabled)
            .and_then(|region| region.target)
    }

    fn motion_duration(&self, normal: Duration) -> Duration {
        if self.state.reduced_motion {
            Duration::ZERO
        } else {
            normal
        }
    }

    fn fade_duration(&self, normal: Duration) -> Duration {
        if self.state.reduced_motion {
            motion::ENTER
        } else {
            normal
        }
    }

    /// `true` when the wallpaper should be moving right now.
    #[must_use]
    pub fn wallpaper_playing(&self) -> bool {
        self.window_focused
            && self.scene.start.is_some()
            && self.state.wallpaper
            && !self.state.motion_paused
            && !self.state.reduced_motion
    }

    /// Advance the wallpaper clock. Time spent paused or hidden does not count.
    pub(crate) fn advance_wallpaper(&mut self, now: Instant) {
        if self.wallpaper_playing() {
            if let Some(last) = self.wallpaper_tick {
                let step = now.saturating_duration_since(last).as_secs_f32();
                self.wallpaper_time += step.min(0.1);
            }
            self.wallpaper_tick = Some(now);
        } else {
            self.wallpaper_tick = None;
        }
    }

    pub(crate) fn is_tooltip_visible(&self, target: Target, now: Instant) -> bool {
        if self.tooltip_target != Some(target) || self.state.popover.is_some() {
            return false;
        }
        let Some(since) = self.tooltip_since else {
            return false;
        };
        if self.tooltip_warm_until.is_some_and(|until| now <= until) {
            return true;
        }
        now.saturating_duration_since(since) >= motion::TOOLTIP_DELAY
    }

    fn update_tooltip(&mut self, model: &UiModel, now: Instant) {
        let candidate = self.hovered.filter(|t| {
            matches!(
                t,
                Target::Back
                    | Target::Forward
                    | Target::Reload
                    | Target::Star
                    | Target::Shield
                    | Target::Ai
                    | Target::Downloads
                    | Target::Menu
                    | Target::NewTab
                    | Target::AiDockedTab(_)
            )
        });
        if candidate != self.tooltip_target {
            if let Some(prev) = self.tooltip_target
                && self.is_tooltip_visible(prev, now)
            {
                self.tooltip_warm_until = Some(now + motion::TOOLTIP_GRACE);
            }
            self.tooltip_target = candidate;
            self.tooltip_since = candidate.map(|_| now);
        }
        self.scene.tooltip = candidate
            .filter(|&t| self.is_tooltip_visible(t, now))
            .and_then(|t| {
                self.scene
                    .build_tooltip(t, model, &self.state, &mut self.text)
            });
    }

    /// Force-show a tooltip for testing or capture scenes.
    pub fn show_tooltip_now(&mut self, target: Target, model: &UiModel, now: Instant) {
        self.tooltip_target = Some(target);
        self.tooltip_since = now.checked_sub(motion::TOOLTIP_DELAY);
        self.scene.tooltip = self
            .scene
            .build_tooltip(target, model, &self.state, &mut self.text);
    }

    /// Refresh transient timers (copied badge, tooltip delay) at `now`.
    pub fn tick(&mut self, model: &UiModel, now: Instant) {
        if self.copied_until.is_some_and(|(_, until)| now >= until) {
            self.copied_until = None;
        }
        if self
            .tab_flight
            .as_ref()
            .is_some_and(|flight| !flight.is_active(now))
        {
            self.tab_flight = None;
        }
        if self
            .ai_suggestion_stagger
            .is_some_and(|start| now.saturating_duration_since(start) >= motion::STAGGER_MAX)
        {
            self.ai_suggestion_stagger = None;
        }
        self.update_tooltip(model, now);
    }

    /// When the next frame is needed, or `None` if the interface is at rest.
    #[must_use]
    pub fn next_frame(&self, now: Instant) -> Option<Instant> {
        let transitions = [
            &self.press,
            &self.popover_motion,
            &self.ai_motion,
            &self.switch_motion,
        ];
        let spinner_active = self.scene.tabs.iter().any(|t| t.loading)
            || matches!(self.state.ai_status, AiStatus::Reading | AiStatus::Writing);
        if transitions.iter().any(|t| t.is_active(now))
            || self.closing.is_some()
            || self.ads_counter.is_active(now)
            || self.trackers_counter.is_active(now)
            || self.tab_flight.as_ref().is_some_and(|f| f.is_active(now))
            || self
                .ai_suggestion_stagger
                .is_some_and(|s| now.saturating_duration_since(s) < motion::STAGGER_MAX)
            || spinner_active
        {
            return Some(now);
        }

        let mut next: Option<Instant> = None;
        let mut consider = |t: Instant| {
            next = Some(next.map_or(t, |cur| cur.min(t)));
        };

        if self.wallpaper_playing() {
            consider(now + WALLPAPER_FRAME);
        }
        if self.focused_field().is_some() && self.window_focused {
            let elapsed = now.saturating_duration_since(self.caret_since).as_millis();
            let blinks = elapsed / CARET_BLINK.as_millis() + 1;
            consider(self.caret_since + CARET_BLINK * u32::try_from(blinks).unwrap_or(1));
        }
        if let Some((_, until)) = self.copied_until
            && now < until
        {
            consider(until);
        }
        if let (Some(target), Some(since)) = (self.tooltip_target, self.tooltip_since)
            && !self.is_tooltip_visible(target, now)
            && self.state.popover.is_none()
        {
            consider(since + motion::TOOLTIP_DELAY);
        }
        next
    }

    pub(crate) fn caret_visible(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.caret_since).as_millis();
        self.window_focused && (elapsed / CARET_BLINK.as_millis()) % 2 == 0
    }

    /// The window gained or lost focus.
    pub fn window_focus(&mut self, focused: bool, now: Instant) {
        self.window_focused = focused;
        self.caret_since = now;
        if !focused {
            self.release(now);
        }
    }

    // --- Pointer -------------------------------------------------------------------------------

    /// Move the pointer. Returns `true` when something changed on screen.
    pub fn pointer_moved(&mut self, x: f32, y: f32, now: Instant) -> bool {
        self.pointer = (x, y);
        if self.selecting
            && let Some(target) = self.focused_field()
        {
            let byte = self.byte_under_pointer(target);
            self.field_mut(target).place(byte, true);
            self.caret_since = now;
            return true;
        }
        let hovered = self.hit(x, y);
        let changed = hovered != self.hovered;
        self.hovered = hovered;
        if changed {
            if let Some(prev) = self.tooltip_target
                && self.is_tooltip_visible(prev, now)
            {
                self.tooltip_warm_until = Some(now + motion::TOOLTIP_GRACE);
            }
            self.tooltip_target = hovered.filter(|t| {
                matches!(
                    t,
                    Target::Back
                        | Target::Forward
                        | Target::Reload
                        | Target::Star
                        | Target::Shield
                        | Target::Ai
                        | Target::Downloads
                        | Target::Menu
                        | Target::NewTab
                        | Target::AiDockedTab(_)
                )
            });
            self.tooltip_since = self.tooltip_target.map(|_| now);
        }
        changed
    }

    pub fn pointer_left(&mut self) {
        self.pointer = (-1.0, -1.0);
        self.hovered = None;
        self.tooltip_target = None;
        self.tooltip_since = None;
        self.scene.tooltip = None;
    }

    /// Whether the pointer is over editable text.
    #[must_use]
    pub fn wants_text_cursor(&self) -> bool {
        self.hovered.is_some_and(Target::is_field)
    }

    /// Press the primary button. `clicks` counts rapid clicks in the same spot.
    pub fn pointer_down(
        &mut self,
        clicks: u32,
        shift: bool,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        let (x, y) = self.pointer;
        let region = self.scene.hit(x, y).cloned();
        let target = region.as_ref().filter(|r| r.enabled).and_then(|r| r.target);

        // A press outside an open popover closes it. Its own button toggles it in `activate`.
        let inside = self
            .scene
            .popover
            .as_ref()
            .is_some_and(|p| p.rect.contains(x, y));
        if self.state.popover.is_some() && !inside && target.is_none_or(|t| !opens_popover(t)) {
            self.close_popover(now);
        }

        if let Some(field) = target.filter(|t| t.is_field()) {
            let already = self.focus == Some(field);
            self.focus_on(field, false, model, now);
            if field == Target::Address && !already {
                return Vec::new();
            }
            let byte = self.byte_under_pointer(field);
            let field_mut = self.field_mut(field);
            match clicks {
                1 => field_mut.place(byte, shift),
                2 => {
                    field_mut.place(byte, false);
                    field_mut.go(Motion::WordLeft, false);
                    field_mut.go(Motion::WordRight, true);
                }
                _ => field_mut.select_all(),
            }
            self.selecting = clicks == 1;
            return Vec::new();
        }

        if region.is_none() {
            self.blur();
            if self.scene.title_bar.contains(x, y) {
                return vec![UiCommand::Window(if clicks == 2 {
                    WindowCommand::ToggleMaximize
                } else {
                    WindowCommand::Drag
                })];
            }
            return Vec::new();
        }

        if let Some(target) = target {
            self.pressed = Some(target);
            let press = self.motion_duration(motion::PRESS);
            self.press.go(motion::PRESS_SCALE, press, Easing::Out, now);
            // Tabs switch on press, which feels faster than waiting for the release.
            if let Target::Tab(_) = target {
                return self.activate(target, model, now);
            }
        }
        Vec::new()
    }

    /// Release the primary button, activating the control if it is still under the pointer.
    pub fn pointer_up(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        self.selecting = false;
        let (x, y) = self.pointer;
        let pressed = self.pressed;
        self.release(now);
        match pressed {
            Some(Target::Tab(_)) | None => Vec::new(),
            Some(target) if self.hit(x, y) == Some(target) => self.activate(target, model, now),
            Some(_) => Vec::new(),
        }
    }

    /// Middle click closes a tab, or opens a link in a background tab.
    pub fn middle_click(&mut self, model: &UiModel) -> Vec<UiCommand> {
        let open = |url: &str| open_tab(url, None, false);
        let command = match self.hovered {
            Some(Target::Tab(id) | Target::CloseTab(id)) => Some(BrowserCommand::CloseTab(id)),
            Some(Target::Shortcut(i)) => SHORTCUTS.get(i).map(|s| open(s.url)),
            Some(Target::Bookmark(i)) => model.bar_bookmarks().nth(i).map(|b| open(&b.url)),
            Some(Target::Row(i)) => match self.row_action(i) {
                Some(RowAction::Open(url)) => Some(open(&url)),
                _ => None,
            },
            _ => None,
        };
        command.map(UiCommand::Browser).into_iter().collect()
    }

    fn release(&mut self, now: Instant) {
        self.selecting = false;
        if self.pressed.is_some() {
            let press = self.motion_duration(motion::PRESS);
            self.press.go(1.0, press, Easing::Out, now);
        }
        self.pressed = None;
    }

    // --- Focus and text ------------------------------------------------------------------------

    /// The focused text field, if any.
    #[must_use]
    pub fn focused_field(&self) -> Option<Target> {
        self.focus.filter(|t| t.is_field())
    }

    fn field_mut(&mut self, target: Target) -> &mut TextField {
        match target {
            Target::Address => &mut self.state.address,
            Target::Search => &mut self.state.search,
            _ => &mut self.state.prompt,
        }
    }

    pub(crate) const fn field(&self, target: Target) -> &TextField {
        match target {
            Target::Address => &self.state.address,
            Target::Search => &self.state.search,
            _ => &self.state.prompt,
        }
    }

    /// Focus a control. Entering the address bar loads and selects the current URL.
    pub fn focus_on(&mut self, target: Target, visible: bool, model: &UiModel, now: Instant) {
        if target == Target::Address && self.focus != Some(target) {
            let url = model
                .active()
                .map(|tab| tab.url.as_str())
                .filter(|url| *url != NEW_TAB_URL)
                .unwrap_or_default();
            self.state.address.set(url);
            self.state.address.select_all();
            self.state.suggestions_dismissed = false;
            self.state.selected_suggestion = 0;
        }
        if target == Target::Search {
            self.state.suggestions_dismissed = false;
        }
        self.focus = Some(target);
        self.state.address_active = target == Target::Address;
        self.state.search_active = target == Target::Search;
        self.focus_visible = visible;
        self.caret_since = now;
    }

    fn blur(&mut self) {
        self.focus = None;
        self.state.address_active = false;
        self.state.search_active = false;
        self.focus_visible = false;
    }

    /// Horizontal scroll that keeps the caret inside a single-line field `room` pixels wide.
    pub(crate) fn scroll_for(caret_x: f32, room: f32) -> f32 {
        (caret_x - room + 2.0).max(0.0)
    }

    fn byte_under_pointer(&mut self, target: Target) -> usize {
        let (x, y) = self.pointer;
        if target == Target::Prompt {
            let Some(area) = self.scene.ai.as_ref().map(|ai| ai.prompt) else {
                return 0;
            };
            let text = self.state.prompt.text().to_string();
            let lines = self.text.wrap(&text, PROMPT_TEXT, area.w);
            let caret_line = line_of(&lines, self.state.prompt.caret());
            let first = first_visible_line(caret_line);
            let row = ((y - area.y) / PROMPT_LINE).max(0.0) as usize;
            let range = lines[(first + row).min(lines.len() - 1)].clone();
            let line = self.text.line(&text[range.clone()], PROMPT_TEXT);
            return range.start + line.byte_at(x - area.x);
        }
        let (left, room, style) = self.scene.field_text(target);
        let field = self.field(target);
        let (text, caret) = (field.text().to_string(), field.caret());
        let line = self.text.line(&text, style);
        let scroll = Self::scroll_for(line.caret_x(caret), room);
        line.byte_at(x - left + scroll)
    }

    /// Insert typed or pasted text. On the new tab page, typing with nothing focused searches.
    pub fn text_input(&mut self, text: &str, model: &UiModel, now: Instant) {
        if text.chars().all(char::is_control) {
            return;
        }
        if self.focus.is_none() && self.state.popover.is_none() && self.scene.start.is_some() {
            self.focus_on(Target::Search, false, model, now);
        }
        let Some(target) = self.focused_field() else {
            return;
        };
        if target == Target::Prompt && !model.ai_connected {
            return;
        }
        let field = self.field_mut(target);
        if field.text().len() + text.len() <= MAX_PROMPT_BYTES {
            field.insert(text);
        }
        if matches!(target, Target::Address | Target::Search) {
            self.state.suggestions_dismissed = false;
            self.state.selected_suggestion = 0;
        }
        self.caret_since = now;
    }

    /// Show in-progress IME composition.
    pub fn preedit(&mut self, text: &str, now: Instant) {
        if let Some(target) = self.focused_field() {
            self.field_mut(target).set_preedit(text);
            self.caret_since = now;
        }
    }

    // --- Keyboard ------------------------------------------------------------------------------

    /// Handle a key press. Paste is handled by the app, which owns the clipboard.
    pub fn key(
        &mut self,
        key: Key,
        mods: Modifiers,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        if let Some(commands) = self.shortcut(key, mods, model, now) {
            return commands;
        }
        if let Some(target) = self.focused_field()
            && let Some(commands) = self.edit(target, key, mods, model, now)
        {
            return commands;
        }
        match key {
            Key::Tab => {
                self.move_focus(mods.shift, model, now);
                Vec::new()
            }
            Key::Up | Key::Down => {
                self.move_arrow(key == Key::Down, model, now);
                Vec::new()
            }
            Key::Escape => {
                if self.state.popover.is_some() {
                    let trigger = self.popover_trigger;
                    self.close_popover(now);
                    if let Some(t) = trigger {
                        self.focus_on(t, true, model, now);
                    }
                } else if self.scene.suggestions.is_some() {
                    self.state.suggestions_dismissed = true;
                } else if self.focus.is_some() {
                    self.blur();
                } else if self.state.ai_open {
                    self.set_ai_open(false, now);
                }
                Vec::new()
            }
            Key::Enter | Key::Space => match self.focus {
                Some(target) if !target.is_field() => self.activate(target, model, now),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn move_arrow(&mut self, down: bool, model: &UiModel, now: Instant) {
        if self.state.popover.is_some() {
            let count = self.scene.popover.as_ref().map_or(0, |p| p.rows.len());
            if count == 0 {
                return;
            }
            let current = match self.focus {
                Some(Target::Row(i)) => Some(i),
                _ => None,
            };
            let next = match (current, down) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(i), true) => (i + 1).min(count - 1),
                (Some(i), false) => i.saturating_sub(1),
            };
            self.focus_on(Target::Row(next), true, model, now);
        } else if let Some(ai) = &self.scene.ai
            && !ai.check_rows.is_empty()
        {
            let ids: Vec<TabId> = ai.check_rows.iter().map(|r| r.tab_id).collect();
            let current = match self.focus {
                Some(Target::AiTabCheck(id)) => ids.iter().position(|t| *t == id),
                _ => None,
            };
            let next = match (current, down) {
                (None, true) => 0,
                (None, false) => ids.len() - 1,
                (Some(i), true) => (i + 1).min(ids.len() - 1),
                (Some(i), false) => i.saturating_sub(1),
            };
            self.focus_on(Target::AiTabCheck(ids[next]), true, model, now);
        }
    }

    fn shortcut(
        &mut self,
        key: Key,
        mods: Modifiers,
        model: &UiModel,
        now: Instant,
    ) -> Option<Vec<UiCommand>> {
        let active = model.active_tab;
        let on_active = |make: fn(TabId) -> BrowserCommand| {
            Some(
                active
                    .map(|id| UiCommand::Browser(make(id)))
                    .into_iter()
                    .collect(),
            )
        };
        match key {
            Key::Tab if mods.ctrl => {
                let count = model.tabs.len();
                let index = model.tabs.iter().position(|t| Some(t.id) == active)?;
                let next = if mods.shift {
                    index + count - 1
                } else {
                    index + 1
                } % count;
                Some(self.activate(Target::Tab(model.tabs[next].id), model, now))
            }
            Key::F5 => on_active(BrowserCommand::Reload),
            Key::Left if mods.alt => on_active(BrowserCommand::GoBack),
            Key::Right if mods.alt => on_active(BrowserCommand::GoForward),
            Key::Char(c) if mods.primary && !mods.alt => match (c, mods.shift) {
                ('t', false) => Some(self.activate(Target::NewTab, model, now)),
                ('w', false) => on_active(BrowserCommand::CloseTab),
                ('r', _) => on_active(BrowserCommand::Reload),
                ('l', false) => {
                    self.close_popover(now);
                    self.focus_on(Target::Address, false, model, now);
                    self.state.address.select_all();
                    Some(Vec::new())
                }
                ('d', false) => Some(self.activate(Target::Star, model, now)),
                ('i', false) => Some(self.activate(Target::Ai, model, now)),
                ('j', false) => {
                    self.popover_trigger = Some(Target::Downloads);
                    self.open_popover(PopoverKind::Downloads, now);
                    Some(Vec::new())
                }
                ('h' | 'y', false) => {
                    self.popover_trigger = Some(Target::Menu);
                    self.open_popover(PopoverKind::History, now);
                    Some(Vec::new())
                }
                ('b', true) => Some(vec![UiCommand::ShowBookmarksBar(!model.show_bookmarks_bar)]),
                ('1'..='9', false) => {
                    let index = c.to_digit(10)? as usize - 1;
                    // Ctrl+9 jumps to the last tab, as in other browsers.
                    let tab = if index == 8 {
                        model.tabs.last()
                    } else {
                        model.tabs.get(index)
                    };
                    let id = tab?.id;
                    Some(self.activate(Target::Tab(id), model, now))
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn edit(
        &mut self,
        target: Target,
        key: Key,
        mods: Modifiers,
        model: &UiModel,
        now: Instant,
    ) -> Option<Vec<UiCommand>> {
        self.caret_since = now;
        let word = if cfg!(target_os = "macos") {
            mods.alt
        } else {
            mods.primary
        };
        let mut commands = Vec::new();
        match key {
            Key::Up | Key::Down if matches!(target, Target::Address | Target::Search) => {
                if let Some(suggestions) = &self.scene.suggestions
                    && !suggestions.rows.is_empty()
                {
                    let len = suggestions.rows.len();
                    if key == Key::Down {
                        self.state.selected_suggestion =
                            (self.state.selected_suggestion + 1).min(len - 1);
                    } else {
                        self.state.selected_suggestion =
                            self.state.selected_suggestion.saturating_sub(1);
                    }
                    return Some(Vec::new());
                }
                return None;
            }
            Key::Escape if matches!(target, Target::Address | Target::Search) => {
                if self.scene.suggestions.is_some() {
                    self.state.suggestions_dismissed = true;
                } else {
                    self.blur();
                }
                return Some(Vec::new());
            }
            Key::Left if word => self.field_mut(target).go(Motion::WordLeft, mods.shift),
            Key::Right if word => self.field_mut(target).go(Motion::WordRight, mods.shift),
            Key::Left => self.field_mut(target).go(Motion::Left, mods.shift),
            Key::Right => self.field_mut(target).go(Motion::Right, mods.shift),
            Key::Home => self.field_mut(target).go(Motion::Start, mods.shift),
            Key::End => self.field_mut(target).go(Motion::End, mods.shift),
            Key::Backspace if word => {
                self.field_mut(target).delete(Motion::WordLeft);
                self.state.selected_suggestion = 0;
            }
            Key::Backspace => {
                self.field_mut(target).delete(Motion::Left);
                self.state.selected_suggestion = 0;
            }
            Key::Delete if word => {
                self.field_mut(target).delete(Motion::WordRight);
                self.state.selected_suggestion = 0;
            }
            Key::Delete => {
                self.field_mut(target).delete(Motion::Right);
                self.state.selected_suggestion = 0;
            }
            Key::Char('a') if mods.primary => self.field_mut(target).select_all(),
            Key::Char(c @ ('c' | 'x')) if mods.primary => {
                let selected = self.field(target).selected_text().to_string();
                if !selected.is_empty() {
                    if c == 'x' {
                        self.field_mut(target).delete(Motion::Left);
                    }
                    commands.push(UiCommand::Copy(selected));
                }
            }
            Key::Enter if target == Target::Prompt => {
                if model.ai_connected {
                    self.send_prompt(model);
                }
            }
            Key::Enter => {
                if let Some(suggestions) = &self.scene.suggestions
                    && !self.state.suggestions_dismissed
                    && let Some(row) = suggestions.rows.get(self.state.selected_suggestion)
                {
                    let action = row.action.clone();
                    commands = self.run_row(action, model, now);
                } else {
                    let input = self.field(target).text().trim().to_string();
                    if !input.is_empty() {
                        commands = self.navigate(input, model);
                    }
                }
            }
            _ => return None,
        }
        Some(commands)
    }

    fn move_focus(&mut self, backwards: bool, model: &UiModel, now: Instant) {
        // While a popover is open, Tab stays inside it.
        let popover = self.scene.popover.as_ref().map(|p| p.rect);
        let stops: Vec<Target> = self
            .scene
            .regions
            .iter()
            .filter(|r| r.enabled)
            .filter(|r| popover.is_none_or(|p| p.contains(r.rect.center().0, r.rect.center().1)))
            .filter_map(|r| r.target)
            .filter(|t| popover.is_none() || in_popover(*t))
            .collect();
        if stops.is_empty() {
            return;
        }
        let current = self.focus.and_then(|t| stops.iter().position(|s| *s == t));
        let next = match (current, backwards) {
            (None, false) => 0,
            (None, true) => stops.len() - 1,
            (Some(i), false) => (i + 1) % stops.len(),
            (Some(i), true) => (i + stops.len() - 1) % stops.len(),
        };
        self.focus_on(stops[next], true, model, now);
    }

    // --- Actions -------------------------------------------------------------------------------

    /// Perform a control's action, however it was triggered.
    pub fn activate(&mut self, target: Target, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        let browser = |command| vec![UiCommand::Browser(command)];
        let on_active = |make: fn(TabId) -> BrowserCommand| {
            model
                .active_tab
                .map(make)
                .map(UiCommand::Browser)
                .into_iter()
                .collect()
        };
        match target {
            Target::Tab(id) => {
                self.leave_page(now);
                browser(BrowserCommand::ActivateTab(id))
            }
            Target::CloseTab(id) => browser(BrowserCommand::CloseTab(id)),
            Target::NewTab => {
                self.leave_page(now);
                browser(open_tab(NEW_TAB_URL, Some("New tab"), true))
            }
            Target::Minimize => vec![UiCommand::Window(WindowCommand::Minimize)],
            Target::Maximize => vec![UiCommand::Window(WindowCommand::ToggleMaximize)],
            Target::CloseWindow => vec![UiCommand::Window(WindowCommand::Close)],
            Target::Back => on_active(BrowserCommand::GoBack),
            Target::Forward => on_active(BrowserCommand::GoForward),
            Target::Reload | Target::RetryPage => on_active(BrowserCommand::Reload),
            Target::Address | Target::Search | Target::Prompt => {
                self.focus_on(target, false, model, now);
                Vec::new()
            }
            Target::Star => model
                .active()
                .filter(|tab| tab.url != NEW_TAB_URL)
                .map(|tab| {
                    UiCommand::Browser(BrowserCommand::ToggleBookmark {
                        url: tab.url.clone(),
                        title: tab_title(tab).to_string(),
                        folder: BOOKMARKS_BAR_FOLDER.to_string(),
                    })
                })
                .into_iter()
                .collect(),
            Target::Shield => self.toggle_popover(PopoverKind::Shield, target, now),
            Target::Downloads => self.toggle_popover(PopoverKind::Downloads, target, now),
            Target::Menu => self.toggle_popover(PopoverKind::Menu, target, now),
            Target::Folder(index) => self.toggle_popover(PopoverKind::Folder(index), target, now),
            Target::MoreBookmarks => self.toggle_popover(PopoverKind::MoreBookmarks, target, now),
            Target::EditStartPage => self.toggle_popover(PopoverKind::EditStartPage, target, now),
            Target::AddTab => self.toggle_popover(PopoverKind::TabPicker, target, now),
            Target::ClosePopover => {
                let trigger = self.popover_trigger;
                self.close_popover(now);
                if self.focus_visible
                    && let Some(t) = trigger
                {
                    self.focus_on(t, true, model, now);
                }
                Vec::new()
            }
            Target::Ai | Target::CloseAi => {
                self.set_ai_open(!self.state.ai_open, now);
                Vec::new()
            }
            Target::AiClearChat => {
                // Clear chat removes the conversation and keeps your shared tabs.
                self.state.conversation.clear();
                self.state.ai_notices.clear();
                self.state.ai_status = AiStatus::Idle;
                self.copied_until = None;
                Vec::new()
            }
            Target::AiTabCheck(id) => {
                self.toggle_shared_tab(id, model, now);
                Vec::new()
            }
            Target::AiRemoveTab(id) => {
                self.state.shared_tabs.retain(|t| *t != id);
                Vec::new()
            }
            Target::AiDockedTab(index) => {
                let open_picker = self.state.shared_tabs.is_empty()
                    || self.state.shared_tabs.len() >= 3
                    || self
                        .scene
                        .ai
                        .as_ref()
                        .and_then(|ai| ai.docked_tabs.get(index))
                        .is_some_and(|d| d.overflow);
                if open_picker {
                    return self.toggle_popover(PopoverKind::TabPicker, target, now);
                }
                Vec::new()
            }
            Target::Bookmark(index) => match model.bar_bookmarks().nth(index) {
                Some(bookmark) => self.navigate(bookmark.url.clone(), model),
                None => Vec::new(),
            },
            Target::Shortcut(index) => match SHORTCUTS.get(index) {
                Some(shortcut) => self.navigate(shortcut.url.to_string(), model),
                None => Vec::new(),
            },
            Target::SuggestionRow(index) => {
                let action = self
                    .scene
                    .suggestions
                    .as_ref()
                    .and_then(|s| s.rows.get(index))
                    .map(|r| r.action.clone());
                match action {
                    Some(action) => self.run_row(action, model, now),
                    None => Vec::new(),
                }
            }
            Target::ToggleMotion => {
                self.state.motion_paused = !self.state.motion_paused;
                Vec::new()
            }
            Target::ToggleBlocking => {
                self.state.blocking_paused = !self.state.blocking_paused;
                let on = if self.state.blocking_paused { 0.0 } else { 1.0 };
                let duration = self.motion_duration(motion::MOVE);
                self.switch_motion.go(on, duration, Easing::InOut, now);
                Vec::new()
            }
            Target::Row(index) => match self.row_action(index) {
                Some(action) => self.run_row(action, model, now),
                None => Vec::new(),
            },
            Target::DownloadAction(index) => {
                let action = self
                    .scene
                    .popover
                    .as_ref()
                    .and_then(|p| p.downloads.get(index))
                    .map(|d| d.action.clone());
                match action {
                    Some(action) => self.run_row(action, model, now),
                    None => Vec::new(),
                }
            }
            Target::AiSuggestion(index) => {
                self.use_suggestion(index, model, now);
                Vec::new()
            }
            Target::AiQuote(index) => {
                if let Some(tab_id) = self
                    .state
                    .conversation
                    .get(index)
                    .and_then(|m| m.quote.as_ref())
                    .and_then(|q| q.tab_id)
                {
                    return browser(BrowserCommand::ActivateTab(tab_id));
                }
                Vec::new()
            }
            Target::AiCopy(index) => {
                if let Some(msg) = self.state.conversation.get(index) {
                    let mut text = msg.text.clone();
                    if let Some(q) = &msg.quote {
                        text.push_str("\n\n");
                        text.push_str(&q.quote);
                    }
                    if let Some(f) = &msg.follow_up {
                        text.push_str("\n\n");
                        text.push_str(f);
                    }
                    self.copied_until = Some((index, now + motion::COPIED_FEEDBACK));
                    return vec![UiCommand::Copy(text)];
                }
                Vec::new()
            }
            Target::AiRetry(index) => {
                if self.state.conversation.get(index).is_some() {
                    self.state.ai_status = AiStatus::Idle;
                }
                Vec::new()
            }
            Target::AiNoticeAction(notice_idx, action_idx) => {
                match self.state.ai_notices.get(notice_idx).cloned() {
                    Some(AiNotice::TabClosed { title, url }) => {
                        self.state.ai_notices.remove(notice_idx);
                        browser(open_tab(&url, Some(&title), true))
                    }
                    Some(AiNotice::SignedOut { tab_id, .. }) => {
                        if action_idx == 0 {
                            browser(BrowserCommand::ActivateTab(tab_id))
                        } else {
                            self.state.ai_notices.remove(notice_idx);
                            Vec::new()
                        }
                    }
                    Some(AiNotice::ConnectionLost) => {
                        self.state.ai_notices.remove(notice_idx);
                        Vec::new()
                    }
                    None => Vec::new(),
                }
            }
            Target::Send => {
                if matches!(self.state.ai_status, AiStatus::Reading | AiStatus::Writing) {
                    self.state.ai_status = AiStatus::Stopped;
                } else if model.ai_connected {
                    self.send_prompt(model);
                }
                Vec::new()
            }
        }
    }

    fn toggle_shared_tab(&mut self, id: TabId, model: &UiModel, now: Instant) {
        let was_empty = self.state.shared_tabs.is_empty();
        if let Some(at) = self.state.shared_tabs.iter().position(|t| *t == id) {
            self.state.shared_tabs.remove(at);
        } else {
            self.state.shared_tabs.push(id);
            if !self.state.reduced_motion
                && let Some(ai) = &self.scene.ai
                && let Some(row) = ai.check_rows.iter().find(|r| r.tab_id == id)
                && let Some(tab) = model.tab(id)
            {
                let end = ai.docked_tabs.first().map_or(ai.docked_strip, |d| d.rect);
                self.tab_flight = Some(TabFlight {
                    start: row.rect,
                    end,
                    icon: site_icon(&tab.url),
                    title: tab_title(tab).to_string(),
                    started: now,
                });
            }
            if was_empty && !self.state.reduced_motion {
                self.ai_suggestion_stagger = Some(now);
            }
        }
    }

    fn row_action(&self, index: usize) -> Option<RowAction> {
        let popover = self.scene.popover.as_ref()?;
        popover.rows.get(index).map(|row| row.action.clone())
    }

    fn run_row(&mut self, action: RowAction, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        match action {
            RowAction::NewTab => return self.activate(Target::NewTab, model, now),
            RowAction::ShowHistory => self.open_popover(PopoverKind::History, now),
            RowAction::ShowDownloads => self.open_popover(PopoverKind::Downloads, now),
            RowAction::ToggleBookmarksBar => {
                return vec![UiCommand::ShowBookmarksBar(!model.show_bookmarks_bar)];
            }
            RowAction::ToggleReducedMotion => {
                self.state.reduced_motion = !self.state.reduced_motion;
            }
            RowAction::ToggleMinimalShortcuts => {
                self.state.minimal_shortcuts = !self.state.minimal_shortcuts;
            }
            RowAction::ToggleWallpaper => self.state.wallpaper = !self.state.wallpaper,
            RowAction::Quit => return vec![UiCommand::Window(WindowCommand::Close)],
            RowAction::Open(url) => {
                self.close_popover(now);
                return self.navigate(url, model);
            }
            RowAction::SwitchTab(id) => {
                self.leave_page(now);
                return vec![UiCommand::Browser(BrowserCommand::ActivateTab(id))];
            }
            RowAction::ShareTab(id) => self.toggle_shared_tab(id, model, now),
            RowAction::CancelDownload(id) => return vec![UiCommand::CancelDownload(id)],
            RowAction::OpenDownload(id) => return vec![UiCommand::OpenDownload(id)],
            RowAction::RetryDownload(id) => return vec![UiCommand::RetryDownload(id)],
        }
        Vec::new()
    }

    fn navigate(&mut self, input: String, model: &UiModel) -> Vec<UiCommand> {
        self.blur();
        self.state.search.clear();
        self.state.suggestions_dismissed = false;
        self.state.selected_suggestion = 0;
        let command = match model.active_tab {
            Some(tab_id) => BrowserCommand::Navigate { tab_id, input },
            None => open_tab(&input, None, true),
        };
        vec![UiCommand::Browser(command)]
    }

    /// Drop transient state that belongs to the tab being left.
    fn leave_page(&mut self, now: Instant) {
        self.close_popover(now);
        self.blur();
        self.state.search.clear();
        self.state.suggestions_dismissed = false;
        self.state.selected_suggestion = 0;
    }

    fn toggle_popover(
        &mut self,
        kind: PopoverKind,
        trigger: Target,
        now: Instant,
    ) -> Vec<UiCommand> {
        if self.state.popover == Some(kind) {
            self.close_popover(now);
        } else {
            self.popover_trigger = Some(trigger);
            self.open_popover(kind, now);
        }
        Vec::new()
    }

    /// Open a popover, replacing any other one.
    pub fn open_popover(&mut self, kind: PopoverKind, now: Instant) {
        self.closing = None;
        self.tooltip_target = None;
        self.scene.tooltip = None;
        self.state.popover = Some(kind);
        self.popover_motion = Transition::at(0.0);
        let duration = self.fade_duration(motion::ENTER);
        self.popover_motion.go(1.0, duration, Easing::Out, now);
    }

    fn close_popover(&mut self, now: Instant) {
        if self.state.popover.take().is_some() {
            let duration = self.fade_duration(motion::EXIT);
            self.closing = self.scene.popover.take().filter(|_| !duration.is_zero());
            self.popover_motion.go(0.0, duration, Easing::Out, now);
        }
    }

    /// Show or hide the AI panel. Closing it stops sharing every tab.
    pub fn set_ai_open(&mut self, open: bool, now: Instant) {
        self.state.ai_open = open;
        if !open {
            self.state.shared_tabs.clear();
            self.state.ai_status = AiStatus::Idle;
            self.tab_flight = None;
            if self.state.popover == Some(PopoverKind::TabPicker) {
                self.close_popover(now);
            }
        }
        // The page resizes at once; only the panel's own content eases in.
        self.ai_motion = Transition::at(0.0);
        let duration = self.fade_duration(motion::MOVE);
        self.ai_motion.go(1.0, duration, Easing::InOut, now);
    }

    /// Choosing a suggestion fills the message box without sending or adding tabs.
    fn use_suggestion(&mut self, index: usize, model: &UiModel, now: Instant) {
        let chips = ai_chips(self.state.shared_tabs.len());
        let Some(suggestion) = chips.get(index) else {
            return;
        };
        self.state.prompt.set(*suggestion);
        self.focus_on(Target::Prompt, false, model, now);
    }

    fn send_prompt(&mut self, model: &UiModel) {
        if !model.ai_connected || self.state.shared_tabs.is_empty() {
            return;
        }
        let text = self.state.prompt.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.state.prompt.clear();
        self.state.conversation.push(Message {
            from_user: true,
            text,
            quote: None,
            follow_up: None,
            show_actions: false,
        });
        self.state.ai_status = AiStatus::Idle;
        // Say plainly when no real model reply stream is wired yet.
        self.state.conversation.push(Message {
            from_user: false,
            text: "No model is connected yet, so Blitz AI can’t answer. \
                   Your message and shared tabs stayed on this PC."
                .to_string(),
            quote: None,
            follow_up: None,
            show_actions: false,
        });
    }
}

/// Line height of the prompt field.
pub(crate) const PROMPT_LINE: f32 = 21.0;
const PROMPT_VISIBLE_LINES: usize = 5;

/// First line to draw so the caret's line is visible.
pub(crate) const fn first_visible_line(caret_line: usize) -> usize {
    (caret_line + 1).saturating_sub(PROMPT_VISIBLE_LINES)
}

/// Index of the wrapped line containing `byte`.
pub(crate) fn line_of(lines: &[std::ops::Range<usize>], byte: usize) -> usize {
    lines
        .iter()
        .position(|line| byte < line.end)
        .unwrap_or(lines.len().saturating_sub(1))
}

const fn opens_popover(target: Target) -> bool {
    matches!(
        target,
        Target::Shield
            | Target::Downloads
            | Target::Menu
            | Target::Folder(_)
            | Target::MoreBookmarks
            | Target::EditStartPage
            | Target::AddTab
    )
}

const fn in_popover(target: Target) -> bool {
    matches!(
        target,
        Target::ClosePopover | Target::ToggleBlocking | Target::Row(_) | Target::DownloadAction(_)
    )
}

fn open_tab(url: &str, title: Option<&str>, activate: bool) -> BrowserCommand {
    BrowserCommand::OpenTab {
        url: url.to_string(),
        title: title.map(str::to_string),
        activate,
    }
}
