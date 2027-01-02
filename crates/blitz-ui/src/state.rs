//! Interface state and input handling. Input goes in, [`UiCommand`]s for the app come out.

mod chat;
mod context;
mod page_controls;
mod shortcuts;
mod tabs;
mod task;
pub use shortcuts::ShortcutForm;
pub(crate) use shortcuts::ShownTile;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_config::{SearchEngine, Shortcut};
use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::{ControlId, DialogAnswer};

use crate::agent::{self, AgentCommand, AgentEvent, StepState, Task, TaskStatus};
use crate::butterfly::{self, Mood};
use crate::chat::{ChatCommand, ConnectForm, ConnectStatus};
use crate::cursor::{PageCursor, Roam, Start};
use crate::field::{Motion, TextField};
use crate::flock::Flock;
use crate::geometry::Rect;
use crate::model::{BOOKMARKS_BAR_FOLDER, NEW_TAB_URL, UiModel, is_doubtful, site_icon, tab_title};
use crate::motion::{self, Easing, RollingCounter, TabFlight, Transition};
use crate::rich::spoken;
use crate::scene::{ContextMenu, PROMPT_TEXT, RowAction, Scene, Target, ai_chips, can_list_chats};
use crate::text::TextEngine;
use crate::voice::{Attachment, VoiceCommand, VoiceInput, VoicePhase};

/// Wallpaper frame interval: 20 fps. The butterflies move in whole characters, and showing a frame
/// costs far more than drawing them does.
const WALLPAPER_FRAME: Duration = Duration::from_millis(50);
/// Small spinners turn at 60 fps, however fast the screen is.
const SPINNER_FRAME: Duration = Duration::from_micros(16_667);
const FULL_SCREEN_NOTICE: Duration = Duration::from_secs(4);
const CARET_BLINK: Duration = Duration::from_millis(530);
const MAX_PROMPT_BYTES: usize = 32 * 1024;

/// Popovers the chrome can show. Only one is open at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    Shield,
    Downloads,
    Menu,
    History,
    SearchEngines,
    Folder(usize),
    MoreBookmarks,
    EditStartPage,
    /// The form for the shortcut at this place, or for a new one.
    Shortcut(Option<usize>),
    TabPicker,
    /// The model menu on Bolt's name.
    Assistant,
    /// A right-click menu.
    Context(ContextMenu),
    /// The list of a page's dropdown.
    PageDropdown,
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
    /// Pass the clipboard's text to [`Ui::text_input`], or to [`Ui::paste_and_go`].
    Paste {
        go: bool,
    },
    ShowBookmarksBar(bool),
    /// Replace the shortcuts on the new tab page, and remember them.
    SetShortcuts(Vec<Shortcut>),
    CancelDownload(u64),
    OpenDownload(u64),
    RetryDownload(u64),
    /// Something for whoever runs Bolt's agents.
    Agent(AgentCommand),
    /// Something for whoever talks to Bolt's model.
    Chat(ChatCommand),
    Voice(VoiceCommand),
    /// Open the system file picker and pass the result to [`Ui::attach`].
    PickFiles,
    SetSearchEngine(SearchEngine),
    /// Something a page is waiting for.
    Page(PageCommand),
}

/// Answers to what a page asks of the person.
#[derive(Debug, Clone, PartialEq)]
pub enum PageCommand {
    /// The choice for [`UiModel::dropdown`]; `None` keeps its value.
    Choose {
        id: ControlId,
        chosen: Option<Vec<usize>>,
    },
    /// The answer to [`UiModel::dialog`].
    Answer { id: ControlId, answer: DialogAnswer },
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
    PageUp,
    PageDown,
    F5,
    /// The Menu key, or Shift+F10.
    ContextMenu,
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

/// Current state of Bolt generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiStatus {
    #[default]
    Idle,
    /// Reading the shared tabs.
    Reading,
    /// Sent, but nothing has come back yet.
    Waiting,
    Writing,
    Stopped,
}

impl AiStatus {
    /// Whether an answer is on its way, so Send means Stop.
    #[must_use]
    pub const fn is_answering(self) -> bool {
        matches!(self, Self::Reading) || self.is_composing()
    }

    /// Whether the model is thinking or writing, which the butterfly shows.
    #[must_use]
    pub const fn is_composing(self) -> bool {
        matches!(self, Self::Waiting | Self::Writing)
    }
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Message {
    pub from_user: bool,
    pub text: String,
    /// Names of files sent with it.
    pub attachments: Vec<String>,
    pub quote: Option<AiQuote>,
    pub follow_up: Option<String>,
    pub show_actions: bool,
    /// Another answer can't take its place, because this one says what a task did.
    pub is_final: bool,
}

/// Recoverable notice card shown inside the Bolt panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiNotice {
    TabClosed {
        title: String,
        url: String,
    },
    SignedOut {
        tab_id: TabId,
        title: String,
    },
    ConnectionLost,
    /// The model did not answer.
    Failed {
        title: String,
        detail: String,
        needs_edit: bool,
    },
}

/// Interface state that layout depends on.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // Independent switches, each visible in the interface.
pub struct UiState {
    /// Device pixels per logical pixel.
    pub scale: f32,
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
    /// Tasks in the order they were given. Only the last can be active.
    pub tasks: Vec<Task>,
    /// A task has been given before, so Bolt no longer needs an introduction.
    pub had_task: bool,
    /// Scroll position from the top, or `None` to follow the newest entry.
    pub ai_scroll: Option<f32>,
    /// The saved chats are shown in place of the conversation.
    pub chats_open: bool,
    pub chats_scroll: f32,
    /// The saved chat that asks whether to delete it.
    pub deleting_chat: Option<i64>,
    pub voice: Option<VoiceInput>,
    pub attachments: Vec<Attachment>,
    /// First visible row of attachments.
    pub attachment_row: usize,
    /// One-off message above the chat bar.
    pub composer_note: Option<String>,
    pub address: TextField,
    pub search: TextField,
    pub prompt: TextField,
    pub connect: ConnectForm,
    pub shortcut: ShortcutForm,
    pub selected_suggestion: usize,
    pub suggestions_dismissed: bool,
    pub(crate) address_active: bool,
    pub(crate) search_active: bool,
    pub(crate) popover: Option<PopoverKind>,
    /// The agents' question, while it shows.
    pub(crate) card: Option<task::Card>,
    pub(crate) dropdown: Option<page_controls::DropdownList>,
    pub(crate) dialog: Option<page_controls::DialogState>,
    /// The answer being typed in a pop-up.
    pub(crate) dialog_answer: TextField,
    /// What the right-click menu opens next to: the pointer, or the focused control.
    pub(crate) menu_anchor: Rect,
    /// The clipboard has text. The app checks when a text field's menu opens.
    pub can_paste: bool,
    /// Agents' cursors, at most one each.
    pub(crate) cursors: Vec<PageCursor>,
    /// How far the tab strip has slid, so it only moves again when it has to.
    pub(crate) tab_scroll: f32,
    /// Set while the mouse is closing tabs, so the next close button comes to the pointer.
    pub(crate) tab_hold: Option<tabs::TabHold>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            scale: 1.0,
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
            tasks: Vec::new(),
            had_task: false,
            ai_scroll: None,
            chats_open: false,
            chats_scroll: 0.0,
            deleting_chat: None,
            voice: None,
            attachments: Vec::new(),
            attachment_row: 0,
            composer_note: None,
            address: TextField::default(),
            search: TextField::default(),
            prompt: TextField::default(),
            connect: ConnectForm::default(),
            shortcut: ShortcutForm::default(),
            selected_suggestion: 0,
            suggestions_dismissed: false,
            address_active: false,
            search_active: false,
            popover: None,
            card: None,
            dropdown: None,
            dialog: None,
            dialog_answer: TextField::default(),
            menu_anchor: Rect::default(),
            can_paste: true,
            cursors: Vec::new(),
            tab_scroll: 0.0,
            tab_hold: None,
        }
    }
}

impl UiState {
    pub(crate) const fn field(&self, target: Target) -> &TextField {
        match target {
            Target::Address => &self.address,
            Target::Search => &self.search,
            Target::ConnectAddress => &self.connect.address,
            Target::ConnectKey => &self.connect.key,
            Target::ConnectModel => &self.connect.model,
            Target::DialogField => &self.dialog_answer,
            Target::ShortcutName => &self.shortcut.name,
            Target::ShortcutAddress => &self.shortcut.address,
            _ => &self.prompt,
        }
    }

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

    /// The task agents are working on or that is paused, if any.
    #[must_use]
    pub fn active_task(&self) -> Option<&Task> {
        self.tasks.last().filter(|task| task.is_active())
    }

    fn active_task_mut(&mut self) -> Option<&mut Task> {
        self.tasks.last_mut().filter(|task| task.is_active())
    }

    /// Whether there is anything to show in place of the start view.
    #[must_use]
    pub fn has_conversation(&self) -> bool {
        !(self.conversation.is_empty() && self.ai_notices.is_empty() && self.tasks.is_empty())
    }

    /// Whether the saved chats are on screen instead of the conversation.
    #[must_use]
    pub fn shows_chats(&self, model: &UiModel) -> bool {
        self.chats_open && can_list_chats(model) && !self.connect.is_shown(model)
    }

    /// What Bolt's butterfly expresses right now.
    #[must_use]
    pub fn mood(&self, connected: bool) -> Mood {
        if !connected {
            return Mood::Resting;
        }
        if let Some(voice) = &self.voice
            && voice.phase == VoicePhase::Listening
        {
            return Mood::Listening(voice.level(0));
        }
        if self.ai_status.is_composing() {
            return Mood::Working;
        }
        match self.active_task().map(Task::status) {
            Some(TaskStatus::Working) => Mood::Working,
            Some(TaskStatus::NeedsApproval) => Mood::Asking,
            Some(TaskStatus::Paused) => Mood::Folded,
            Some(TaskStatus::Finished) | None => Mood::Ready,
        }
    }

    /// Short status for screen readers, spoken whenever it changes.
    #[must_use]
    pub fn announcement(&self) -> Option<String> {
        if !self.ai_open {
            return None;
        }
        // Nothing else matters as much as a question that waits.
        if let Some(approval) = self.card.as_ref().map(|card| &card.approval) {
            return Some(format!(
                "Bolt needs your OK. {} {}",
                approval.title, approval.detail
            ));
        }
        if let Some(note) = &self.composer_note {
            return Some(note.clone());
        }
        if let Some(voice) = &self.voice {
            let text = match voice.phase {
                VoicePhase::Listening => "Listening",
                VoicePhase::Transcribing => "Turning speech into text",
            };
            return Some(text.to_string());
        }
        match &self.connect.status {
            ConnectStatus::Idle => {}
            ConnectStatus::Checking => return Some("Checking the connection".to_string()),
            ConnectStatus::Failed(why) => return Some(why.clone()),
        }
        let Some(task) = self.tasks.last() else {
            return self.chat_announcement();
        };
        if let Some(result) = &task.result {
            return Some(spoken(result));
        }
        if task.status() == TaskStatus::Paused {
            return Some("Task paused".to_string());
        }
        let step = task.steps.iter().find(|s| s.state == StepState::Running);
        let working = task
            .agents
            .iter()
            .find(|a| !a.activity.is_empty())
            .map(|a| format!("{}: {}", a.name, a.activity));
        Some(match (step, working) {
            (Some(step), Some(agent)) => format!("Bolt is working: {}. {agent}", step.label),
            (Some(step), None) => format!("Bolt is working: {}", step.label),
            (None, Some(agent)) => format!("Bolt is working: {agent}"),
            (None, None) => "Bolt is working".to_string(),
        })
    }

    fn chat_announcement(&self) -> Option<String> {
        if let Some(AiNotice::Failed { title, detail, .. }) = self.ai_notices.last() {
            return Some(format!("{title}. {detail}"));
        }
        match self.ai_status {
            AiStatus::Waiting => Some("Bolt is thinking".to_string()),
            AiStatus::Writing => Some("Bolt is answering".to_string()),
            // Spoken once it is complete, not word by word.
            AiStatus::Idle => self
                .conversation
                .last()
                .filter(|message| !message.from_user)
                .map(|message| spoken(&message.text)),
            AiStatus::Reading | AiStatus::Stopped => None,
        }
    }
}

/// The Blitz chrome: state, layout, and input. Painting lives in `paint/`.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // Independent facts about the focus, window and pointer.
pub struct Ui {
    pub state: UiState,
    pub(crate) text: TextEngine,
    pub(crate) scene: Scene,
    pub(crate) hovered: Option<Target>,
    pub(crate) pressed: Option<Target>,
    pub(crate) focus: Option<Target>,
    /// The key that answered a question and has not come up since.
    answered_with: Option<Key>,
    /// Focus came from the keyboard, so it needs a visible outline.
    pub(crate) focus_visible: bool,
    popover_trigger: Option<Target>,
    menu_focus: context::MenuFocus,
    pub(crate) press: Transition,
    pub(crate) popover_motion: Transition,
    /// The last popover's layout, kept while it animates out.
    pub(crate) closing: Option<crate::scene::PopoverView>,
    pub(crate) ai_motion: Transition,
    pub(crate) switch_motion: Transition,
    pub(crate) reload_motion: Transition,
    pub(crate) tab_slide: Option<tabs::TabSlide>,
    pub(crate) shortcut_slide: Option<shortcuts::ShortcutSlide>,
    pub(crate) tab_hover: Vec<tabs::HoverFade>,
    /// The page the star belongs to, and whether it is bookmarked.
    star: Option<(String, bool)>,
    pub(crate) star_motion: Transition,
    /// How long people are told how to leave full screen.
    pub(crate) full_screen_until: Option<Instant>,
    pub(crate) ads_counter: RollingCounter,
    pub(crate) trackers_counter: RollingCounter,
    pub(crate) tab_flight: Option<TabFlight>,
    pub(crate) ai_suggestion_stagger: Option<Instant>,
    pub(crate) copied_until: Option<(usize, Instant)>,
    tooltip_target: Option<Target>,
    tooltip_since: Option<Instant>,
    tooltip_warm_until: Option<Instant>,
    /// The butterflies on the new tab page.
    pub(crate) flock: Flock,
    wallpaper_tick: Option<Instant>,
    pub(crate) voice_motion: Transition,
    pub(crate) bolt_time: f32,
    /// What spinners measure their turn from.
    pub(crate) started: Instant,
    /// Drawn wing width, easing towards the current mood's. `None` until first drawn.
    pub(crate) bolt_wings: Option<f32>,
    bolt_tick: Option<Instant>,
    pub(crate) caret_since: Instant,
    pub(crate) window_focused: bool,
    selecting: bool,
    pointer: (f32, f32),
    /// The last press was on a control, so the next one there does not make a double click.
    pressed_control: bool,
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
            answered_with: None,
            focus_visible: false,
            popover_trigger: None,
            menu_focus: context::MenuFocus::default(),
            press: Transition::at(1.0),
            popover_motion: Transition::at(0.0),
            closing: None,
            ai_motion: Transition::at(0.0),
            switch_motion: Transition::at(1.0),
            reload_motion: Transition::at(0.0),
            tab_slide: None,
            shortcut_slide: None,
            tab_hover: Vec::new(),
            star: None,
            star_motion: Transition::at(0.0),
            full_screen_until: None,
            ads_counter: RollingCounter::default(),
            trackers_counter: RollingCounter::default(),
            tab_flight: None,
            ai_suggestion_stagger: None,
            copied_until: None,
            tooltip_target: None,
            tooltip_since: None,
            tooltip_warm_until: None,
            flock: Flock::default(),
            wallpaper_tick: None,
            voice_motion: Transition::at(0.0),
            bolt_time: 0.0,
            started: Instant::now(),
            bolt_wings: None,
            bolt_tick: None,
            caret_since: Instant::now(),
            window_focused: true,
            selecting: false,
            pointer: (-1.0, -1.0),
            pressed_control: false,
            last_shared_metadata: Vec::new(),
        }
    }

    /// Reclaim cached UI text-shaping memory when the window is occluded or minimized.
    pub fn trim_memory(&mut self) {
        self.text.trim_memory();
    }

    /// Device pixels per logical pixel. The bars start and end between two of them.
    pub const fn set_scale(&mut self, scale: f32) {
        self.state.scale = scale;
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
        let gone = self.context_menu().is_some_and(|menu| !menu.applies(model));
        if gone || self.scene.size != (width, height) {
            self.close_context_menu(Instant::now());
        }
        self.sync_dialog(width, model);
        self.sync_card(width, model);
        self.state.address_active = self.editing() == Some(Target::Address);
        self.state.search_active = self.editing() == Some(Target::Search);

        // Emit a notice if a shared tab was closed while a conversation is active.
        let mut closed_notices = Vec::new();
        self.state.shared_tabs.retain(|id| {
            if model.tab(*id).is_some() {
                true
            } else {
                if model.agents_ready
                    && !self.state.conversation.is_empty()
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

        let let_go = self.let_go_of_tabs((width, height), model);
        let scene = Scene::build(width, height, model, &self.state, &mut self.text);
        if !scene.full_screen {
            self.full_screen_until = None;
        } else if self.full_screen_until.is_none() {
            self.full_screen_until = Some(Instant::now() + FULL_SCREEN_NOTICE);
        }
        let before = std::mem::replace(&mut self.scene, scene);
        // Known only now, as it is the new frame that says where the page is.
        if self.dropdown_is_stale(model) {
            self.close_popover(now);
            self.scene = Scene::build(width, height, model, &self.state, &mut self.text);
        }
        self.state.tab_scroll = self.scene.tab_scroll;
        self.slide_tabs(&before, let_go);
        self.slide_shortcuts(&before, now);
        self.fill_star(model, now);
        if let Some(ContextMenu::Field(field)) = self.context_menu()
            && self
                .scene
                .region(field)
                .is_none_or(|region| !region.enabled)
        {
            self.close_context_menu(now);
            self.scene = Scene::build(width, height, model, &self.state, &mut self.text);
        }
        self.focus_first_row();
        if let Some(ai) = &self.scene.ai {
            // Back at the end: follow new entries again.
            if ai.chats.is_none()
                && self.state.ai_scroll.is_some()
                && ai.max_scroll - ai.scroll < 0.5
            {
                self.state.ai_scroll = None;
            }
            let last_row = ai.attachment_rows.saturating_sub(ATTACHMENT_ROWS);
            self.state.attachment_row = self.state.attachment_row.min(last_row);
        }
        // Focus must not linger on something that is no longer there.
        self.leave_gone_focus();
        self.focus_dialog();
        let (x, y) = self.pointer;
        self.hovered = self.hit(x, y);
        self.fade_tab_hover(now);
        self.update_tooltip(model, now);
    }

    /// Fill the star when the page on screen is bookmarked, and empty it when that is undone.
    /// Going to another page shows that page's star at once.
    fn fill_star(&mut self, model: &UiModel, now: Instant) {
        let saved = self.scene.region(Target::Star).and_then(|r| r.selected);
        let star = saved.and_then(|saved| Some((model.active()?.url.clone(), saved)));
        if star == self.star {
            return;
        }
        let fill = if saved == Some(true) { 1.0 } else { 0.0 };
        let same_page = matches!((&self.star, &star), (Some((a, _)), Some((b, _))) if a == b);
        if same_page {
            let duration = self.motion_duration(motion::MOVE);
            self.star_motion.go(fill, duration, Easing::Out, now);
        } else {
            self.star_motion = Transition::at(fill);
        }
        self.star = star;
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
        if !self.wallpaper_playing() {
            self.wallpaper_tick = None;
            return;
        }
        let last = *self.wallpaper_tick.get_or_insert(now);
        let step = now.saturating_duration_since(last);
        // It keeps its own pace while something else needs more frames.
        if step >= WALLPAPER_FRAME {
            self.flock.advance(step.as_secs_f32());
            self.wallpaper_tick = Some(now);
        }
    }

    /// The mood of a butterfly that is on screen.
    fn visible_mood(&self) -> Option<Mood> {
        let ai = self.scene.ai.as_ref()?;
        ai.butterfly?;
        Some(self.state.mood(ai.connected))
    }

    /// Advance the butterfly and ease its wings, so changing mood does not make it jump.
    pub(crate) fn advance_butterfly(&mut self, now: Instant) {
        let Some(mood) = self.visible_mood() else {
            self.bolt_tick = None;
            self.bolt_wings = None;
            return;
        };
        if self.state.reduced_motion {
            self.bolt_wings = Some(mood.still_wings());
            return;
        }
        if self.butterfly_awake() {
            if let Some(last) = self.bolt_tick {
                let step = now.saturating_duration_since(last);
                // While listening it goes with the waveform. Nothing makes it faster than that.
                if step < VOICE_FRAME {
                    return;
                }
                self.bolt_time += step.as_secs_f32().min(0.2);
            }
            self.bolt_tick = Some(now);
        } else {
            self.bolt_tick = None;
        }
        let target = mood.wings(self.bolt_time);
        self.bolt_wings = Some(match self.bolt_wings {
            Some(wings) if (target - wings).abs() > 0.01 => wings + (target - wings) * 0.5,
            _ => target,
        });
    }

    /// It rests in the background, except while an answer is coming: then it is the only sign
    /// of progress.
    const fn butterfly_awake(&self) -> bool {
        self.window_focused || self.state.ai_status.is_composing()
    }

    fn butterfly_moving(&self) -> bool {
        let Some(mood) = self.visible_mood() else {
            return false;
        };
        let settled = self
            .bolt_wings
            .is_none_or(|wings| (wings - mood.wings(self.bolt_time)).abs() <= 0.01);
        self.butterfly_awake() && !self.state.reduced_motion && (mood.moves() || !settled)
    }

    pub(crate) fn is_tooltip_visible(&self, target: Target, now: Instant) -> bool {
        if self.tooltip_target != Some(target) || self.state.popover.is_some() {
            return false;
        }
        self.tooltip_since
            .is_some_and(|since| now.saturating_duration_since(since) >= motion::TOOLTIP_DELAY)
    }

    /// Follow the pointer to another control. While the last tooltip is fresh in mind, the next
    /// one does not wait.
    fn point_tooltip(&mut self, now: Instant) {
        let pointed = self.hovered.filter(|target| has_tooltip(*target));
        if pointed == self.tooltip_target {
            return;
        }
        if let Some(prev) = self.tooltip_target
            && self.is_tooltip_visible(prev, now)
        {
            self.tooltip_warm_until = Some(now + motion::TOOLTIP_GRACE);
        }
        let warm = self.tooltip_warm_until.is_some_and(|until| now <= until);
        let waited = now.checked_sub(motion::TOOLTIP_DELAY).filter(|_| warm);
        self.tooltip_target = pointed;
        self.tooltip_since = pointed.map(|_| waited.unwrap_or(now));
    }

    fn update_tooltip(&mut self, model: &UiModel, now: Instant) {
        self.point_tooltip(now);
        self.scene.tooltip = self
            .tooltip_target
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
            &self.star_motion,
            &self.voice_motion,
            &self.reload_motion,
        ];
        if transitions.iter().any(|t| t.is_active(now))
            || self.closing.is_some()
            || self.ads_counter.is_active(now)
            || self.trackers_counter.is_active(now)
            || self.tab_flight.as_ref().is_some_and(|f| f.is_active(now))
            || self.tab_slide.is_some()
            || self
                .shortcut_slide
                .as_ref()
                .is_some_and(|s| s.is_active(now))
            || self.tab_hover.iter().any(|fade| fade.is_active(now))
            || self
                .ai_suggestion_stagger
                .is_some_and(|s| now.saturating_duration_since(s) < motion::STAGGER_MAX)
            || self.cursors_move(now).is_some_and(|at| at <= now)
        {
            return Some(now);
        }

        let mut next: Option<Instant> = None;
        let mut consider = |t: Instant| {
            next = Some(next.map_or(t, |cur| cur.min(t)));
        };

        if self.has_spinner() {
            consider(now + SPINNER_FRAME);
        }
        if let Some(until) = self.full_screen_until
            && now < until
        {
            consider(until);
        }
        if let Some(at) = self.cursors_move(now) {
            consider(at);
        }
        if self.wallpaper_playing() {
            consider(self.wallpaper_tick.unwrap_or(now) + WALLPAPER_FRAME);
        }
        if self.butterfly_moving() {
            consider(self.bolt_tick.unwrap_or(now) + butterfly::FRAME);
        }
        if let Some(voice) = &self.state.voice {
            // The timer keeps counting while another window has focus; the waveform rests.
            consider(if self.window_focused {
                now + VOICE_FRAME
            } else {
                now + Duration::from_secs(1)
            });
            if voice.phase == VoicePhase::Transcribing && !self.state.reduced_motion {
                consider(now + VOICE_FRAME);
            }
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

    /// Whether something on screen turns until it is done.
    fn has_spinner(&self) -> bool {
        let checking = self.state.connect.is_checking();
        let reading = checking || self.state.ai_status == AiStatus::Reading;
        let loading = self.scene.tabs.iter().any(|tab| tab.loading);
        !self.state.reduced_motion && (loading || reading && self.scene.ai.is_some())
    }

    pub(crate) fn caret_visible(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.caret_since).as_millis();
        self.window_focused && (elapsed / CARET_BLINK.as_millis()).is_multiple_of(2)
    }

    /// The window gained or lost focus.
    pub fn window_focus(&mut self, focused: bool, now: Instant) {
        self.window_focused = focused;
        self.caret_since = now;
        if !focused {
            self.release(now);
            self.close_context_menu(now);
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
            self.fade_tab_hover(now);
            self.point_tooltip(now);
        }
        changed
    }

    /// Whether the pointer has just let go of the tabs it was closing, so that they need a new
    /// layout to get their usual size back.
    #[must_use]
    pub fn wants_layout(&self) -> bool {
        let (x, y) = self.pointer;
        self.state.tab_hold.is_some() && !self.scene.title_bar.contains(x, y)
    }

    pub fn pointer_left(&mut self) {
        self.pointer = (-1.0, -1.0);
        self.hovered = None;
        self.fade_tab_hover(Instant::now());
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
        let target = target.map(|target| self.meant(target, now));
        let after_control = std::mem::replace(&mut self.pressed_control, region.is_some());

        // A press outside an open popover closes it. Its own button toggles it in `activate`.
        let inside = self
            .scene
            .popover
            .as_ref()
            .is_some_and(|p| p.rect.contains(x, y));
        let mut commands = Vec::new();
        if self.state.popover.is_some() && !inside && target.is_none_or(|t| !opens_popover(t)) {
            match self.press_outside_dropdown(now) {
                // Pressing another control is no way of saying yes to what was ticked.
                Some(answer) if region.is_none() => commands = answer,
                _ => self.close_popover(now),
            }
        }

        if target.is_some_and(Target::is_in_dialog) && self.dialog_is_new(now) {
            return commands; // Meant for the page.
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
                // Words would give away the shape of a hidden key.
                2 if field != Target::ConnectKey => {
                    field_mut.place(byte, false);
                    field_mut.go(Motion::WordLeft, false);
                    field_mut.go(Motion::WordRight, true);
                }
                _ => field_mut.select_all(),
            }
            self.selecting = clicks == 1;
            return commands;
        }

        if region.is_none() {
            self.blur();
            if self.wallpaper_playing() && self.scene.visible_page().contains(x, y) {
                let page = self.scene.page;
                self.flock.startle(x - page.x, y - page.y);
            }
            if self.scene.title_bar.contains(x, y) {
                commands.push(UiCommand::Window(if clicks == 2 && !after_control {
                    WindowCommand::ToggleMaximize
                } else {
                    WindowCommand::Drag
                }));
            }
            return commands;
        }

        if let Some(target) = target {
            self.pressed = Some(target);
            let press = self.motion_duration(motion::PRESS);
            self.press.go(motion::PRESS_SCALE, press, Easing::Out, now);
            // Tabs switch on press, which feels faster than waiting for the release.
            if let Target::Tab(_) = target {
                commands.extend(self.activate(target, model, now));
            }
        }
        commands
    }

    /// Release the primary button, activating the control if it is still under the pointer.
    pub fn pointer_up(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        self.selecting = false;
        let (x, y) = self.pointer;
        let pressed = self.pressed;
        self.release(now);
        match pressed {
            Some(Target::Tab(_)) | None => Vec::new(),
            Some(target) if self.hit(x, y) == Some(target) => {
                if let Target::CloseTab(id) = target {
                    self.hold_tabs(id);
                }
                self.activate(target, model, now)
            }
            Some(_) => Vec::new(),
        }
    }

    /// Middle click closes a tab, or opens a link in a background tab.
    pub fn middle_click(&mut self, model: &UiModel) -> Vec<UiCommand> {
        let open = |url: &str| open_tab(url, None, false);
        self.close_context_menu(Instant::now());
        let command = match self.hovered {
            Some(Target::Tab(id) | Target::CloseTab(id)) => {
                self.hold_tabs(id);
                Some(BrowserCommand::CloseTab(id))
            }
            Some(Target::Shortcut(i)) => model.shortcuts.get(i).map(|s| open(&s.url)),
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
            Target::ConnectAddress => &mut self.state.connect.address,
            Target::ConnectKey => &mut self.state.connect.key,
            Target::ConnectModel => &mut self.state.connect.model,
            Target::DialogField => &mut self.state.dialog_answer,
            Target::ShortcutName => &mut self.state.shortcut.name,
            Target::ShortcutAddress => &mut self.state.shortcut.address,
            _ => &mut self.state.prompt,
        }
    }

    pub(crate) const fn field(&self, target: Target) -> &TextField {
        self.state.field(target)
    }

    /// A field as people and screen readers may see it: keys are dots.
    pub(crate) fn shown_field(&self, target: Target) -> TextField {
        if target == Target::ConnectKey {
            self.field(target).masked()
        } else {
            self.field(target).clone()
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
        if let Target::AiRemoveAttachment(index) = target {
            self.reveal_attachment(index);
        }
        self.focus = Some(target);
        self.state.address_active = target == Target::Address;
        self.state.search_active = target == Target::Search;
        self.focus_visible = visible;
        self.caret_since = now;
    }

    /// Scroll the attachments so the one at `index` shows.
    fn reveal_attachment(&mut self, index: usize) {
        let chips = self.scene.ai.as_ref().map(|ai| &ai.attachments);
        if let Some(chip) = chips.and_then(|chips| chips.get(index)) {
            let first = self.state.attachment_row;
            self.state.attachment_row =
                first.clamp((chip.row + 1).saturating_sub(ATTACHMENT_ROWS), chip.row);
        }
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
            let lines = &self.text.wrap(&text, PROMPT_TEXT, area.w).ranges;
            let caret_line = line_of(lines, self.state.prompt.caret());
            let first = first_visible_line(caret_line);
            let row = ((y - area.y) / PROMPT_LINE).max(0.0) as usize;
            let range = lines[(first + row).min(lines.len() - 1)].clone();
            let line = self.text.line(&text[range.clone()], PROMPT_TEXT);
            return range.start + line.byte_at(x - area.x);
        }
        let (left, room, style) = self.scene.field_text(target);
        let field = self.shown_field(target);
        let (text, caret) = (field.text().to_string(), field.caret());
        let line = self.text.line(&text, style);
        let scroll = Self::scroll_for(line.caret_x(caret), room);
        let byte = line.byte_at(x - left + scroll);
        if target == Target::ConnectKey {
            self.field(target).unmasked(byte)
        } else {
            byte
        }
    }

    /// Insert typed or pasted text. On the new tab page, typing with nothing focused searches.
    pub fn text_input(&mut self, text: &str, model: &UiModel, now: Instant) {
        if text.chars().all(char::is_control) || self.context_menu().is_some() {
            return;
        }
        if self.is_in_dialog() && self.dialog_is_new(now) {
            return;
        }
        if self.focus.is_none() && self.state.popover.is_none() && self.scene.start.is_some() {
            self.focus_on(Target::Search, false, model, now);
        }
        let Some(target) = self.focused_field() else {
            return;
        };
        if target == Target::Prompt && !model.ai_connected
            || target.is_connect_field() && self.state.connect.is_checking()
        {
            return;
        }
        let field = self.field_mut(target);
        if field.text().len() + text.len() <= MAX_PROMPT_BYTES {
            field.insert(text);
        }
        if target == Target::ShortcutAddress {
            self.state.shortcut.problem = None;
        }
        if matches!(target, Target::Address | Target::Search) {
            self.state.suggestions_dismissed = false;
            self.state.selected_suggestion = 0;
        }
        self.caret_since = now;
    }

    /// Show in-progress IME composition.
    pub fn preedit(&mut self, text: &str, now: Instant) {
        if let Some(target) = self.focused_field()
            && self.context_menu().is_none()
        {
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
        if key == Key::ContextMenu {
            self.context_menu_key(now);
            return Vec::new();
        }
        if let Some(commands) = self.shortcut(key, mods, model, now) {
            self.close_context_menu(now);
            return commands;
        }
        if let Some(commands) = self.dropdown_key(key, model, now) {
            return commands;
        }
        if let Some(commands) = self.dialog_key(key, now) {
            return commands;
        }
        if self.context_menu().is_none()
            && let Some(target) = self.focused_field()
            && let Some(commands) = self.edit(target, key, mods, model, now)
        {
            return commands;
        }
        if self.card_key(key) {
            return Vec::new();
        }
        match key {
            Key::PageUp | Key::PageDown => {
                if let Some(ai) = &self.scene.ai {
                    let page = ai.conversation.h * 0.85;
                    self.scroll_conversation(if key == Key::PageDown { page } else { -page });
                }
                Vec::new()
            }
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
                } else if self.state.voice.is_some() {
                    return self.activate(Target::AiVoiceCancel, model, now);
                } else if self.state.deleting_chat.is_some() {
                    self.state.deleting_chat = None;
                } else if self.state.shows_chats(model) {
                    self.state.chats_open = false;
                } else if self.focus.is_some() {
                    self.blur();
                } else if self.state.ai_open {
                    return self.set_ai_open(false, now);
                }
                Vec::new()
            }
            Key::Enter | Key::Space => match self.focus {
                Some(target) if target.is_answer() => self.answer_by_key(key, target, model, now),
                Some(target) if !target.is_field() => self.activate(target, model, now),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn move_arrow(&mut self, down: bool, model: &UiModel, now: Instant) {
        if self.move_in_chats(down, model, now) {
            return;
        }
        if self.state.popover.is_some() {
            let rows = self
                .scene
                .popover
                .iter()
                .flat_map(|p| p.rows.iter().enumerate());
            let rows: Vec<usize> = rows.filter(|(_, r)| r.enabled).map(|(i, _)| i).collect();
            let count = rows.len();
            if count == 0 {
                return;
            }
            let current = match self.focus {
                Some(Target::Row(i)) => rows.iter().position(|row| *row == i),
                _ => None,
            };
            let next = match (current, down) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(i), true) => (i + 1).min(count - 1),
                (Some(i), false) => i.saturating_sub(1),
            };
            self.focus_on(Target::Row(rows[next]), true, model, now);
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

    fn reload(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        if !model.on_new_tab_page() {
            self.reload_motion = Transition::at(0.0);
            let duration = self.motion_duration(motion::MOVE);
            self.reload_motion.go(1.0, duration, Easing::Out, now);
        }
        let reload = model.active_tab.map(BrowserCommand::Reload);
        reload.map(UiCommand::Browser).into_iter().collect()
    }

    /// Handle a shortcut that works everywhere, also while a web page has the keyboard. Returns
    /// `None` if the key is not one, so the page should get it.
    pub fn browser_shortcut(
        &mut self,
        key: Key,
        mods: Modifiers,
        model: &UiModel,
        now: Instant,
    ) -> Option<Vec<UiCommand>> {
        let cancels_voice = key == Key::Escape && self.state.voice.is_some();
        if key == Key::ContextMenu || cancels_voice {
            return Some(self.key(key, mods, model, now));
        }
        let commands = self.shortcut(key, mods, model, now)?;
        self.close_context_menu(now);
        Some(commands)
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
            Key::F5 => Some(self.reload(model, now)),
            Key::Left if mods.alt => on_active(BrowserCommand::GoBack),
            Key::Right if mods.alt => on_active(BrowserCommand::GoForward),
            Key::Home if mods.alt => Some(self.go_start_page(model, now)),
            Key::Char(c) if mods.primary && !mods.alt => match (c, mods.shift) {
                ('t', false) => Some(self.activate(Target::NewTab, model, now)),
                ('w', false) => on_active(BrowserCommand::CloseTab),
                ('r', _) => Some(self.reload(model, now)),
                ('[', false) => on_active(BrowserCommand::GoBack),
                (']', false) => on_active(BrowserCommand::GoForward),
                ('l', false) => {
                    self.close_popover(now);
                    self.focus_on(Target::Address, false, model, now);
                    self.state.address.select_all();
                    Some(Vec::new())
                }
                ('d', false) => Some(self.activate(Target::Star, model, now)),
                ('i', false) => Some(self.panel_by_key(model, now)),
                ('j', false) => {
                    self.popover_trigger = Some(Target::Downloads);
                    self.open_popover(PopoverKind::Downloads, now);
                    Some(Vec::new())
                }
                ('h', true) => Some(self.go_start_page(model, now)),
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

    /// Take the keyboard into Bolt's panel, which opens if need be. If it is in there already, close
    /// the panel.
    fn panel_by_key(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        if self.state.ai_open && self.focus.is_some_and(Target::is_in_panel) {
            self.blur();
            return self.set_ai_open(false, now);
        }
        self.close_popover(now);
        let commands = if self.state.ai_open {
            Vec::new()
        } else {
            self.set_ai_open(true, now)
        };
        // Never an answer to the agents, as nobody has read the question yet.
        let first = if self.state.connect.is_checking() {
            Target::ConnectCancel
        } else if self.state.connect.is_shown(model) {
            Target::ConnectAddress
        } else if self.state.voice.is_some() {
            Target::AiPanel
        } else {
            Target::Prompt
        };
        self.focus_on(first, true, model, now);
        commands
    }

    fn edit(
        &mut self,
        target: Target,
        key: Key,
        mods: Modifiers,
        model: &UiModel,
        now: Instant,
    ) -> Option<Vec<UiCommand>> {
        if target.is_connect_field() && self.state.connect.is_checking() {
            return None;
        }
        if target == Target::ConnectKey && matches!(key, Key::Char('c' | 'x')) {
            return Some(Vec::new()); // Keys can be replaced, but not copied back out.
        }
        self.caret_since = now;
        let word = target != Target::ConnectKey;
        let word = word
            && if cfg!(target_os = "macos") {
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
            Key::Enter if target.is_connect_field() => commands = self.connect(model),
            Key::Enter if target == Target::DialogField => commands = self.answer_dialog(true),
            Key::Enter if target.is_shortcut_field() => commands = self.save_shortcut(model, now),
            Key::Enter if target == Target::Prompt => {
                commands = self.send_prompt(model);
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
            // Only a place to go on from.
            .filter(|t| *t != Target::AiPanel || self.focus == Some(*t))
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
        if !matches!(target, Target::AiDeleteChat(_)) {
            self.state.deleting_chat = None;
        }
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
            Target::Reload if model.active_tab.is_some_and(|id| model.is_tab_loading(id)) => {
                on_active(BrowserCommand::Stop)
            }
            Target::Reload | Target::RetryPage => self.reload(model, now),
            Target::AiPanel => Vec::new(),
            Target::Address
            | Target::Search
            | Target::Prompt
            | Target::DialogField
            | Target::ConnectAddress
            | Target::ConnectKey
            | Target::ConnectModel
            | Target::ShortcutName
            | Target::ShortcutAddress => {
                self.focus_on(target, false, model, now);
                Vec::new()
            }
            Target::DialogOk => self.answer_dialog(true),
            Target::DialogCancel => self.answer_dialog(false),
            Target::Star => model
                .active()
                .filter(|tab| tab.url != NEW_TAB_URL && !is_doubtful(tab))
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
            Target::Ai | Target::CloseAi => self.set_ai_open(!self.state.ai_open, now),
            Target::AiMenu => self.toggle_model_menu(model, now),
            Target::Connect => self.connect(model),
            Target::ConnectCancel => self.cancel_connect(),
            Target::AiPause | Target::PagePause => self.toggle_pause(),
            Target::AiStop => {
                // Real agents may have sent something already, with an OK.
                let why = if model.agents_ready {
                    "You stopped this task. Nothing was submitted."
                } else {
                    STOPPED
                };
                self.state.stop_task(why).into_iter().collect()
            }
            Target::AiApprove(id) => {
                let task = self.state.active_task_mut();
                task.is_some_and(|task| task.approve(id))
                    .then_some(UiCommand::Agent(AgentCommand::Approve(id)))
                    .into_iter()
                    .collect()
            }
            Target::AiDecline(id) => {
                let task = self.state.active_task_mut();
                task.is_some_and(|task| task.decline(id))
                    .then_some(UiCommand::Agent(AgentCommand::Decline(id)))
                    .into_iter()
                    .collect()
            }
            Target::AiTaskFile(task, file) => self
                .state
                .tasks
                .get(task)
                .and_then(|task| task.files.get(file))
                .map(|file| UiCommand::Agent(AgentCommand::OpenFile(file.name.clone())))
                .into_iter()
                .collect(),
            Target::AiAttach => {
                self.state.composer_note = None;
                vec![UiCommand::PickFiles]
            }
            Target::AiRemoveAttachment(index) => {
                if index < self.state.attachments.len() {
                    self.state.attachments.remove(index);
                }
                Vec::new()
            }
            Target::AiMic => self.start_voice(now),
            Target::AiVoiceCancel => {
                self.close_voice(now);
                vec![UiCommand::Voice(VoiceCommand::Cancel)]
            }
            Target::AiChats => {
                self.toggle_chats();
                Vec::new()
            }
            Target::AiChat(index) => self.choose_chat(index, model),
            Target::AiDeleteChat(index) => {
                self.ask_to_delete(index, model);
                Vec::new()
            }
            Target::AiConfirmDelete(index) => self.delete_chat(index, model),
            Target::AiNewChat => {
                // Shared tabs stay shared.
                self.clear_chat();
                if model.agents_ready {
                    return Vec::new();
                }
                vec![UiCommand::Chat(ChatCommand::New)]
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
            Target::Shortcut(index) => match model.shortcuts.get(index) {
                Some(shortcut) => self.navigate(shortcut.url.clone(), model),
                None => Vec::new(),
            },
            Target::AddShortcut => self.open_shortcut_form(None, model, now),
            Target::SaveShortcut => self.save_shortcut(model, now),
            Target::RemoveShortcut => match self.state.popover {
                Some(PopoverKind::Shortcut(Some(index))) => self.remove_shortcut(index, model, now),
                _ => Vec::new(),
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
                vec![UiCommand::Browser(BrowserCommand::SetBlockingPaused(
                    self.state.blocking_paused,
                ))]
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
            Target::AiRetry(_) if !model.agents_ready => self.retry_chat(),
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
                    Some(AiNotice::Failed { needs_edit, .. }) => {
                        if needs_edit && action_idx == 0 {
                            return self.edit_connection(model, now);
                        }
                        self.retry_chat()
                    }
                    Some(AiNotice::ConnectionLost) => {
                        self.state.ai_notices.remove(notice_idx);
                        Vec::new()
                    }
                    None => Vec::new(),
                }
            }
            Target::Send => {
                if let Some(voice) = &mut self.state.voice {
                    if voice.phase == VoicePhase::Transcribing {
                        return Vec::new();
                    }
                    voice.phase = VoicePhase::Transcribing;
                    return vec![UiCommand::Voice(VoiceCommand::Finish)];
                }
                if self.state.ai_status.is_answering() {
                    self.state.ai_status = AiStatus::Stopped;
                    if model.agents_ready {
                        return Vec::new();
                    }
                    return vec![UiCommand::Chat(ChatCommand::Stop)];
                }
                self.send_prompt(model)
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
        let row = popover.rows.get(index).filter(|row| row.enabled)?;
        Some(row.action.clone())
    }

    fn run_row(&mut self, action: RowAction, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        // Switches keep the menu open, so people can see them change.
        if action != RowAction::ToggleBookmarksBar {
            self.close_context_menu(now);
        }
        match action {
            RowAction::NewTab => return self.activate(Target::NewTab, model, now),
            RowAction::StartPage => return self.go_start_page(model, now),
            RowAction::ShowHistory => self.open_popover(PopoverKind::History, now),
            RowAction::ShowDownloads => self.open_popover(PopoverKind::Downloads, now),
            RowAction::ShowSearchEngines => self.open_popover(PopoverKind::SearchEngines, now),
            RowAction::SetSearchEngine(engine) => {
                return vec![UiCommand::SetSearchEngine(engine)];
            }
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
            RowAction::UseModel(name) => {
                self.close_popover(now);
                return vec![UiCommand::Chat(ChatCommand::UseModel(name))];
            }
            RowAction::EditConnection => return self.edit_connection(model, now),
            RowAction::Disconnect => return self.disconnect(model, now),
            RowAction::Run(commands) => return self.run_all(commands, now),
            RowAction::Copy(text) => return vec![UiCommand::Copy(text)],
            RowAction::ShareWithBolt(id) => return self.share_with_bolt(id, model, now),
            RowAction::Edit(field, action) => {
                return self.edit_from_menu(field, action, model, now);
            }
            RowAction::EditStartPage => return self.activate(Target::EditStartPage, model, now),
            RowAction::ToggleMotion => return self.activate(Target::ToggleMotion, model, now),
            RowAction::Choice(index) => return self.choose(index, model, now),
            RowAction::EditShortcut(index) => return self.open_shortcut_form(index, model, now),
            RowAction::RemoveShortcut(index) => return self.remove_shortcut(index, model, now),
        }
        Vec::new()
    }

    fn go_start_page(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        self.leave_page(now);
        self.navigate(NEW_TAB_URL.to_string(), model)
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
        self.leave_context_menu();
        self.leave_dropdown();
        self.closing = None;
        self.tooltip_target = None;
        self.scene.tooltip = None;
        self.state.popover = Some(kind);
        self.popover_motion = Transition::at(0.0);
        let duration = self.fade_duration(motion::ENTER);
        self.popover_motion.go(1.0, duration, Easing::Out, now);
    }

    fn close_popover(&mut self, now: Instant) {
        self.leave_context_menu();
        self.leave_dropdown();
        if self.state.popover.take().is_some() {
            let duration = self.fade_duration(motion::EXIT);
            self.closing = self.scene.popover.take().filter(|_| !duration.is_zero());
            self.popover_motion.go(0.0, duration, Easing::Out, now);
        }
    }

    /// Show or hide the AI panel. Closing it stops sharing every tab.
    ///
    /// Agents never work unseen: closing pauses an active task, which then keeps its tabs. It
    /// also closes the microphone and stops an answer being written.
    pub fn set_ai_open(&mut self, open: bool, now: Instant) -> Vec<UiCommand> {
        let mut commands = Vec::new();
        self.state.ai_open = open;
        if !open {
            if self.state.voice.is_some() {
                self.close_voice(now);
                self.voice_motion = Transition::at(0.0);
                commands.push(UiCommand::Voice(VoiceCommand::Cancel));
            }
            self.state.composer_note = None;
            commands.extend(self.close_chat());
            commands.extend(self.state.pause_task());
            if self.state.active_task().is_none() {
                self.state.shared_tabs.clear();
            }
            self.state.ai_status = AiStatus::Idle;
            self.tab_flight = None;
            if matches!(
                self.state.popover,
                Some(PopoverKind::TabPicker | PopoverKind::Assistant)
            ) {
                self.close_popover(now);
            }
        }
        // The page resizes at once; only the panel's own content eases in.
        self.ai_motion = Transition::at(0.0);
        let duration = self.fade_duration(motion::MOVE);
        self.ai_motion.go(1.0, duration, Easing::InOut, now);
        commands
    }

    fn toggle_pause(&mut self) -> Vec<UiCommand> {
        let Some(task) = self.state.active_task_mut() else {
            return Vec::new();
        };
        let pause = task.status() != TaskStatus::Paused;
        task.set_paused(pause);
        vec![UiCommand::Agent(if pause {
            AgentCommand::Pause
        } else {
            AgentCommand::Resume
        })]
    }

    /// Show progress from whoever runs the agents.
    pub fn agent_event(&mut self, event: AgentEvent, now: Instant) {
        if let AgentEvent::Said(text) = event {
            self.state.conversation.push(Message {
                text: agent::words(&text),
                ..Message::default()
            });
        } else if let AgentEvent::Point {
            agent,
            tab,
            element,
            click,
        } = event
        {
            self.point(agent, tab, element, click, now);
        } else if let AgentEvent::Left { agent } = event {
            for cursor in &mut self.state.cursors {
                if cursor.agent == agent {
                    cursor.leave(now);
                }
            }
        } else if let AgentEvent::Roam { agent, tab, how } = event {
            self.roam(agent, tab, how, now);
        } else if let Some(task) = self.state.active_task_mut() {
            task.apply(event);
        }
        self.sync_cursors(now);
    }

    /// Whether an agent's cursor may be in a tab.
    fn may_point(&self, agent: usize, tab: TabId) -> bool {
        let task = self.state.active_task();
        task.is_some_and(|task| agent < task.agents.len()) && self.state.shared_tabs.contains(&tab)
    }

    /// Whether the page of a tab is on screen.
    fn shows_page(&self, tab: TabId) -> bool {
        let sample = self.scene.expenses.as_ref();
        self.scene.web_tab == Some(tab) || sample.is_some_and(|page| page.tab == tab)
    }

    /// Take an agent's cursor away to send it elsewhere in `tab`, with where it sets off from.
    fn take_cursor(
        &mut self,
        agent: usize,
        tab: TabId,
        now: Instant,
    ) -> (Option<PageCursor>, Option<Start>) {
        let mut cursors = self.state.cursors.iter();
        let old = cursors.position(|cursor| cursor.agent == agent);
        let old = old.map(|at| self.state.cursors.remove(at));
        let old = old.filter(|old| old.tab == tab && !old.is_leaving());
        let page = self.scene.page_size();
        let from = match &old {
            Some(old) => old.motion(
                self.scene.cursor_goal(old),
                page,
                self.state.reduced_motion,
                now,
            ),
            // New cursors come from Bolt's side of the page, if there is someone to see it.
            None => self.shows_page(tab).then(|| Start {
                at: (page.0 + 20.0, page.1 * 0.5),
                ..Start::default()
            }),
        };
        (old, from)
    }

    /// Send an agent's cursor to an element, from wherever it is now.
    fn point(&mut self, agent: usize, tab: TabId, element: String, click: bool, now: Instant) {
        if !self.may_point(agent, tab) {
            return;
        }
        let (old, from) = self.take_cursor(agent, tab, now);
        let mut cursor = PageCursor::to_element(agent, tab, element, click, from, now);
        if let Some(old) = &old {
            cursor = cursor.after(old);
        }
        self.state.cursors.push(cursor);
    }

    /// Let an agent's cursor go over the page.
    fn roam(&mut self, agent: usize, tab: TabId, how: Roam, now: Instant) {
        if !self.may_point(agent, tab) {
            return;
        }
        let mut cursors = self.state.cursors.iter();
        let old = cursors.find(|cursor| cursor.agent == agent && cursor.tab == tab);
        // Reading is over long before anyone could see it, so it goes on while the model thinks.
        let goes_on = matches!(
            (old.and_then(PageCursor::roams), how),
            (Some(Roam::Reading), Roam::Thinking | Roam::Reading)
                | (Some(Roam::Thinking), Roam::Thinking)
        );
        if goes_on && old.is_some_and(|old| !old.is_leaving()) {
            return;
        }
        let page = self.scene.page_size();
        let (old, from) = self.take_cursor(agent, tab, now);
        // The first time, each agent has a place of its own.
        let own = agent as f32;
        let home = (page.0 * (0.62 - 0.14 * own), page.1 * (0.32 + 0.16 * own));
        let anchor = from.filter(|_| old.is_some()).map_or(home, |from| from.at);
        let mut cursor = PageCursor::roaming(agent, tab, how, anchor, from, now);
        if let Some(old) = &old {
            cursor = cursor.after(old);
        }
        self.state.cursors.push(cursor);
    }

    /// Keep cursors in step with their task: frozen while it is paused, gone once it is over or
    /// their tab is no longer shared.
    pub(crate) fn sync_cursors(&mut self, now: Instant) {
        let status = self.state.active_task().map(Task::status);
        let goals: Vec<_> = self
            .state
            .cursors
            .iter()
            .map(|one| self.scene.cursor_goal(one))
            .collect();
        for (cursor, goal) in self.state.cursors.iter_mut().zip(goals) {
            if status.is_none() || !self.state.shared_tabs.contains(&cursor.tab) {
                cursor.leave(now);
            }
            cursor.hold(status == Some(TaskStatus::Paused), now);
            if let Some(goal) = goal {
                cursor.see(goal);
            }
        }
        self.state.cursors.retain(|cursor| !cursor.is_gone(now));
    }

    /// When a cursor on screen needs its next frame.
    fn cursors_move(&self, now: Instant) -> Option<Instant> {
        let still = self.state.reduced_motion;
        let cursors = self.state.cursors.iter();
        cursors
            .filter(|cursor| self.shows_page(cursor.tab))
            .filter_map(|cursor| cursor.next_frame(still, now))
            .min()
    }

    /// The agents' cursors.
    #[must_use]
    pub fn cursors(&self) -> &[PageCursor] {
        &self.state.cursors
    }

    /// Show a one-off message above the chat bar.
    pub fn show_note(&mut self, note: impl Into<String>) {
        self.state.composer_note = Some(note.into());
    }

    // --- Attachments and voice -----------------------------------------------------------------

    /// Add picked files to the next message, skipping ones already there.
    pub fn attach(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if !self.state.attachments.iter().any(|a| a.path == path) {
                self.state.attachments.push(Attachment::new(path));
                // Clamped to the last row by the next layout.
                self.state.attachment_row = usize::MAX;
            }
        }
    }

    fn start_voice(&mut self, now: Instant) -> Vec<UiCommand> {
        if self.state.voice.is_some() {
            return Vec::new();
        }
        self.state.composer_note = None;
        self.state.voice = Some(VoiceInput::new(now));
        let duration = self.motion_duration(motion::VOICE_MORPH);
        self.voice_motion.go(1.0, duration, Easing::Out, now);
        // Enter and Space finish the recording.
        self.focus = Some(Target::Send);
        vec![UiCommand::Voice(VoiceCommand::Start)]
    }

    fn close_voice(&mut self, now: Instant) {
        self.state.voice = None;
        let duration = self.motion_duration(motion::VOICE_MORPH);
        self.voice_motion.go(0.0, duration, Easing::Out, now);
        // The message box is usable again once the next layout enables it.
        self.focus = Some(Target::Prompt);
        self.caret_since = now;
    }

    /// Show how loud the microphone is, in `0.0..=1.0`.
    pub fn voice_level(&mut self, level: f32) {
        if let Some(voice) = &mut self.state.voice
            && voice.phase == VoicePhase::Listening
        {
            voice.push_level(level);
        }
    }

    /// The recording ended by itself and is being turned into text.
    pub const fn voice_transcribing(&mut self) {
        if let Some(voice) = &mut self.state.voice {
            voice.phase = VoicePhase::Transcribing;
        }
    }

    /// Add recognized speech after any text already typed. It is never sent by itself.
    pub fn voice_text(&mut self, text: &str, now: Instant) {
        if self.state.voice.is_none() {
            return;
        }
        self.close_voice(now);
        let text = text.trim();
        if text.is_empty() {
            self.show_note(
                "Bolt didn’t hear anything. Try again a little closer to the microphone.",
            );
            return;
        }
        let prompt = &mut self.state.prompt;
        prompt.go(Motion::End, false);
        let gap = if prompt.text().is_empty() || prompt.text().ends_with(' ') {
            ""
        } else {
            " "
        };
        let mut room = MAX_PROMPT_BYTES.saturating_sub(prompt.text().len() + gap.len());
        room = room.min(text.len());
        while !text.is_char_boundary(room) {
            room -= 1;
        }
        prompt.insert(&format!("{gap}{}", &text[..room]));
    }

    /// Recording could not start or was interrupted; say why.
    pub fn voice_failed(&mut self, reason: &str, now: Instant) {
        if self.state.voice.is_some() {
            self.close_voice(now);
            self.show_note(reason);
        }
    }

    // --- Scrolling -----------------------------------------------------------------------------

    /// Scroll whatever is under the pointer by `delta` pixels, positive towards the end.
    /// Returns `true` when something moved.
    pub fn scroll(&mut self, delta: f32) -> bool {
        let closed = self.close_context_menu(Instant::now());
        self.scroll_under_pointer(delta) || closed
    }

    fn scroll_under_pointer(&mut self, delta: f32) -> bool {
        if self.scroll_dropdown(delta) || self.scroll_dialog_under_pointer(delta) {
            return true;
        }
        let (x, y) = self.pointer;
        let Some(ai) = &self.scene.ai else {
            return false;
        };
        if self.state.popover.is_some() || !ai.rect.contains(x, y) {
            return false;
        }
        if let Some(moved) = self.scroll_card_under_pointer(delta) {
            return moved;
        }
        let Some(ai) = &self.scene.ai else {
            return false;
        };
        if ai.composer.contains(x, y) {
            let before = self.state.attachment_row;
            let last = ai.attachment_rows.saturating_sub(ATTACHMENT_ROWS);
            self.state.attachment_row = if delta > 0.0 {
                (before + 1).min(last)
            } else {
                before.saturating_sub(1)
            };
            return self.state.attachment_row != before;
        }
        self.scroll_conversation(delta)
    }

    fn scroll_conversation(&mut self, delta: f32) -> bool {
        let Some(ai) = &self.scene.ai else {
            return false;
        };
        let to = (ai.scroll + delta).clamp(0.0, ai.max_scroll);
        if (to - ai.scroll).abs() < 0.5 {
            return false;
        }
        if ai.chats.is_some() {
            self.state.chats_scroll = to;
        } else {
            self.state.ai_scroll = Some(to);
        }
        true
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

    /// Send the message box: it steers the active task, or starts a new one.
    fn send_prompt(&mut self, model: &UiModel) -> Vec<UiCommand> {
        let steering = self.state.active_task().is_some();
        let needs_tabs = model.agents_ready && self.state.shared_tabs.is_empty() && !steering;
        if !model.ai_connected || needs_tabs || self.state.ai_status.is_answering() {
            return Vec::new();
        }
        let text = self.state.prompt.text().trim().to_string();
        if text.is_empty() {
            return Vec::new();
        }
        self.state.prompt.clear();
        self.state.composer_note = None;
        self.state.ai_scroll = None;
        self.state.ai_status = AiStatus::Idle;
        let attachments = std::mem::take(&mut self.state.attachments);
        self.state.conversation.push(Message {
            from_user: true,
            text: text.clone(),
            attachments: attachments.iter().map(|a| a.name.clone()).collect(),
            ..Message::default()
        });
        if !model.agents_ready && !steering {
            self.state.had_task = true;
            self.start_waiting();
            let tabs = self.state.shared_tabs.clone();
            return vec![UiCommand::Chat(ChatCommand::Ask { text, tabs })];
        }
        let command = if steering {
            AgentCommand::Steer { text, attachments }
        } else {
            self.state.had_task = true;
            self.state
                .tasks
                .push(Task::new(self.state.conversation.len()));
            AgentCommand::Start {
                text,
                tabs: self.state.shared_tabs.clone(),
                attachments,
            }
        };
        vec![UiCommand::Agent(command)]
    }
}

/// Line height of the prompt field.
pub(crate) const PROMPT_LINE: f32 = 21.0;
const PROMPT_VISIBLE_LINES: usize = 5;

/// Said in place of a result once the person has stopped a real task.
const STOPPED: &str = "You stopped this task.";

/// Rows of attachments shown at once.
const ATTACHMENT_ROWS: usize = 2;
/// Waveform redraw interval.
const VOICE_FRAME: Duration = Duration::from_millis(50);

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

/// Whether a control says what it is when the pointer rests on it.
const fn has_tooltip(target: Target) -> bool {
    matches!(
        target,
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
            | Target::AddShortcut
            | Target::AddTab
            | Target::AiMenu
    )
}

const fn in_popover(target: Target) -> bool {
    matches!(
        target,
        Target::ClosePopover
            | Target::ToggleBlocking
            | Target::Row(_)
            | Target::DownloadAction(_)
            | Target::ShortcutName
            | Target::ShortcutAddress
            | Target::SaveShortcut
            | Target::RemoveShortcut
    )
}

fn open_tab(url: &str, title: Option<&str>, activate: bool) -> BrowserCommand {
    BrowserCommand::OpenTab {
        url: url.to_string(),
        title: title.map(str::to_string),
        activate,
    }
}
