//! Window event loop: translates winit events for the interface and live web engine,
//! and composites Servo web pages beneath Blitz's native FemtoVG chrome.

mod chat;

use std::error::Error;
#[cfg(feature = "servo-backend")]
use std::rc::Rc;
use std::time::{Duration, Instant};

use accesskit::{Action, ActionRequest};
use accesskit_winit::Adapter;
use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_adblock::FilterUpdate;
use blitz_runtime::blitz_engine::ViewportRect;
#[cfg(feature = "capture")]
use blitz_ui::AgentEvent;
use blitz_ui::{
    AgentCommand, Artwork, ContextMenu, Key as UiKey, MIN_WINDOW, Modifiers, Target, Ui, UiCommand,
    VoiceCommand, WindowCommand, access_tree, target_for_node,
};
use chrono::Timelike;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{
    ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

use crate::backend::Backend;
#[cfg(feature = "capture")]
use crate::capture::Capture;
use crate::gl::Gpu;
#[cfg(feature = "servo-backend")]
use crate::input;
use crate::pace::Pace;

/// Width of the invisible resize border on non-macOS borderless windows.
const RESIZE_BORDER: f32 = 5.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(450);
const DOUBLE_CLICK_DISTANCE: f32 = 4.0;
/// Pixels scrolled by one notch of the mouse wheel.
const WHEEL_NOTCH: f32 = 64.0;
/// Periodic sweep interval for hibernating idle background tabs.
const HIBERNATION_SWEEP_INTERVAL: Duration = Duration::from_secs(30);

/// How long a page has to stay the same before the memory used to draw it is freed.
#[cfg(feature = "servo-backend")]
const PAGE_QUIET: Duration = Duration::from_secs(5);
/// Shortest time between two of those, for pages that change every few seconds.
#[cfg(feature = "servo-backend")]
const RELEASE_INTERVAL: Duration = Duration::from_secs(30);

/// How long the window has to stay the same before the buffers it was drawn with are freed.
#[cfg(feature = "servo-backend")]
const WINDOW_QUIET: Duration = Duration::from_secs(5);

/// Messages delivered to the event loop from other threads.
#[derive(Debug)]
pub enum UserEvent {
    Access(accesskit_winit::Event),
    Filters(FilterUpdate),
    /// News from the model Bolt is connected to.
    Assistant(blitz_assistant::News),
    /// Files chosen in the system picker.
    #[cfg(feature = "capture")]
    Picked(Vec<std::path::PathBuf>),
    /// Something happened in the recording with this number.
    #[cfg(feature = "voice")]
    Voice(u64, blitz_voice::VoiceEvent),
    #[cfg(feature = "servo-backend")]
    ServoWake,
    #[cfg(feature = "servo-backend")]
    ServoRedraw,
}

impl From<accesskit_winit::Event> for UserEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Access(event)
    }
}

#[cfg(feature = "servo-backend")]
#[derive(Clone)]
struct ServoWaker(EventLoopProxy<UserEvent>);

#[cfg(feature = "servo-backend")]
impl blitz_runtime::blitz_engine::servo::EventLoopWaker for ServoWaker {
    fn clone_box(&self) -> Box<dyn blitz_runtime::blitz_engine::servo::EventLoopWaker> {
        Box::new(Self(self.0.clone()))
    }

    fn wake(&self) {
        let _ = self.0.send_event(UserEvent::ServoWake);
    }
}

// Field order matters: GPU resources drop before the window they belong to.
struct Shell {
    gpu: Gpu,
    artwork: Artwork,
    access: Adapter,
    window: Window,
}

struct Clicks {
    at: Instant,
    position: (f32, f32),
    count: u32,
}

/// When to free the memory used to draw a page that changed `now`.
#[cfg(feature = "servo-backend")]
fn release_after(now: Instant, last: Option<Instant>) -> Instant {
    let quiet = now + PAGE_QUIET;
    last.map_or(quiet, |last| quiet.max(last + RELEASE_INTERVAL))
}

/// Where `area` is in a window of this height for OpenGL, which counts from the bottom.
const fn from_bottom(area: ViewportRect, window_height: u32) -> (i32, i32, i32, i32) {
    (
        area.x.cast_signed(),
        window_height.cast_signed() - (area.y.cast_signed() + area.height.cast_signed()),
        area.width.cast_signed(),
        area.height.cast_signed(),
    )
}

/// How often to look at the memory in use while pages are busy.
#[cfg(feature = "servo-backend")]
const MEMORY_CHECK: Duration = Duration::from_secs(1);
/// How long a tab that was put to sleep takes to give its memory back.
#[cfg(feature = "servo-backend")]
const TAB_FALLS_ASLEEP: Duration = Duration::from_secs(4);

/// The running browser.
#[allow(clippy::struct_excessive_bools)] // Unrelated facts, not one state.
pub struct App {
    backend: Backend,
    ui: Ui,
    assistant: blitz_assistant::Assistant,
    /// Something changed that is not on screen yet.
    stale: bool,
    /// Whether input methods may see what is typed. They may not see keys.
    ime_allowed: bool,
    proxy: EventLoopProxy<UserEvent>,
    shell: Option<Shell>,
    clipboard: Option<arboard::Clipboard>,
    modifiers: ModifiersState,
    pointer: (f32, f32),
    pointer_in_page: bool,
    cursor: CursorIcon,
    clicks: Option<Clicks>,
    pace: Pace,
    next_minute: Instant,
    next_hibernation: Instant,
    /// When to free the memory used to draw the page. `None` if nothing was drawn since.
    next_release: Option<Instant>,
    last_release: Option<Instant>,
    /// When to free the buffers the window is drawn with. `None` if that is done.
    #[cfg(feature = "servo-backend")]
    next_buffer_release: Option<Instant>,
    #[cfg(feature = "servo-backend")]
    next_memory_check: Instant,
    visible: bool,
    /// The last frame showed a live web page.
    live_page: bool,
    viewport: Option<ViewportRect>,
    error: Option<Box<dyn Error>>,
    #[cfg(feature = "capture")]
    pub capture: Option<Capture>,
    #[cfg(feature = "capture")]
    live_capture_ready: Option<Instant>,
    #[cfg(feature = "capture")]
    live_capture_deadline: Option<Instant>,
    #[cfg(feature = "capture")]
    demo: crate::demo::Demo,
    #[cfg(feature = "capture")]
    picking: bool,
    /// Created when the mic is first used.
    #[cfg(feature = "voice")]
    recorder: Option<blitz_voice::Recorder>,
    /// The recording the pill belongs to.
    #[cfg(feature = "voice")]
    recording: u64,
}

impl App {
    pub fn new(backend: Backend, proxy: EventLoopProxy<UserEvent>) -> Self {
        let now = Instant::now();
        let mut app = Self {
            backend,
            ui: Ui::new(),
            assistant: chat::assistant(proxy.clone()),
            stale: false,
            ime_allowed: true,
            proxy,
            shell: None,
            clipboard: None,
            modifiers: ModifiersState::empty(),
            pointer: (-1.0, -1.0),
            pointer_in_page: false,
            cursor: CursorIcon::Default,
            clicks: None,
            pace: Pace::new(now),
            next_minute: now,
            next_hibernation: now + HIBERNATION_SWEEP_INTERVAL,
            next_release: None,
            last_release: None,
            #[cfg(feature = "servo-backend")]
            next_buffer_release: None,
            #[cfg(feature = "servo-backend")]
            next_memory_check: Instant::now(),
            visible: true,
            live_page: false,
            viewport: None,
            error: None,
            #[cfg(feature = "capture")]
            capture: None,
            #[cfg(feature = "capture")]
            live_capture_ready: None,
            #[cfg(feature = "capture")]
            live_capture_deadline: None,
            #[cfg(feature = "capture")]
            demo: crate::demo::Demo::default(),
            #[cfg(feature = "capture")]
            picking: false,
            #[cfg(feature = "voice")]
            recorder: None,
            #[cfg(feature = "voice")]
            recording: 0,
        };
        app.resume_chat();
        app.tick_minute(now);
        app
    }

    /// Report a failure that ended the event loop.
    pub fn finish(self) -> Result<(), Box<dyn Error>> {
        self.error.map_or(Ok(()), Err)
    }

    fn scale(&self) -> f32 {
        self.shell
            .as_ref()
            .map_or(1.0, |s| s.window.scale_factor() as f32)
    }

    #[cfg(feature = "servo-backend")]
    fn is_static_capture(&self) -> bool {
        #[cfg(feature = "capture")]
        if let Some(capture) = &self.capture {
            return capture.is_static_screenshot();
        }
        false
    }

    /// Once a minute: update the Start Page clock.
    fn tick_minute(&mut self, now: Instant) {
        let time = chrono::Local::now();
        self.backend.model.clock = format!("{:02}:{:02}", time.hour(), time.minute());
        self.backend.model.now_unix_secs = time.timestamp();
        let left = Duration::from_secs(60 - u64::from(time.second().min(59)));
        let begun = Duration::from_millis(time.timestamp_subsec_millis().min(999).into());
        self.next_minute = now + left.saturating_sub(begun);
    }

    /// Run scheduled clock and tab-hibernation ticks even when input/engine wakes arrive early.
    fn run_scheduled_ticks(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if now >= self.next_minute {
            self.tick_minute(now);
            changed = true;
        }
        if now >= self.next_hibernation {
            self.next_hibernation = now + HIBERNATION_SWEEP_INTERVAL;
            self.backend.dispatch(BrowserCommand::TickHibernation);
            changed = true;
        }
        if self.next_release.is_some_and(|at| now >= at) {
            self.release_idle_memory(now);
        }
        #[cfg(feature = "servo-backend")]
        if self.next_buffer_release.is_some_and(|at| now >= at) {
            self.release_drawing_buffers();
        }
        changed
    }

    /// Free the buffers the window is drawn with. It goes on showing the last frame without them.
    #[cfg(feature = "servo-backend")]
    fn release_drawing_buffers(&mut self) {
        self.next_buffer_release = None;
        if let Some(shell) = &mut self.shell {
            shell.artwork.release(&mut shell.gpu.canvas);
            shell.gpu.release_drawing_buffers();
        }
    }

    fn release_idle_memory(&mut self, now: Instant) {
        self.next_release = None;
        self.last_release = Some(now);
        self.backend.release_idle_memory();
    }

    /// Put a background tab to sleep if Blitz uses too much memory. Runs when the engine has done
    /// something, so a browser at rest is not woken for it.
    #[cfg(feature = "servo-backend")]
    fn keep_to_memory_budget(&mut self, now: Instant) {
        if now < self.next_memory_check {
            return;
        }
        self.next_memory_check = now + MEMORY_CHECK;
        if self.backend.sleep_tab_over_budget() {
            self.next_memory_check = now + TAB_FALLS_ASLEEP;
            self.next_release = Some(release_after(now, self.last_release));
            self.stale = true;
        }
    }

    /// Pump Servo and refresh chrome / request redraw when page state or frames update.
    fn sync_engine(&mut self) {
        let sync = self.backend.spin_and_sync();
        #[cfg(feature = "servo-backend")]
        self.keep_to_memory_budget(Instant::now());
        if sync.ui_changed {
            self.refresh();
        } else {
            if sync.cursor.is_some() {
                self.update_cursor();
            }
            if sync.frame_ready {
                self.redraw();
            }
        }
    }

    /// Draw now, not when the next frame is due. While the window is being moved or resized,
    /// nothing else is drawn.
    fn redraw(&mut self) {
        if let Some(shell) = &self.shell {
            self.pace.ask();
            shell.window.request_redraw();
        }
    }

    /// Draw everything again. What the window showed may be gone.
    fn repaint(&mut self) {
        if let Some(shell) = &mut self.shell {
            shell.artwork.repaint();
        }
        self.redraw();
    }

    /// Keep up with the screen the window is on.
    fn follow_screen(&mut self) {
        let window = self.shell.as_ref().map(|shell| &shell.window);
        let screen = window.and_then(Window::current_monitor);
        #[cfg(feature = "servo-backend")]
        if let (Some(window), Some(screen)) = (window, &screen) {
            // The window's place counts from the corner of this screen.
            let corner = screen.position();
            let at = window.outer_position().unwrap_or(corner);
            self.backend.set_screen(
                screen.size(),
                PhysicalPosition::new(at.x - corner.x, at.y - corner.y),
                window.outer_size(),
            );
        }
        self.pace
            .follow(screen.and_then(|screen| screen.refresh_rate_millihertz()));
    }

    /// Draw nothing and hold little memory while the window can't be seen.
    fn set_visible(&mut self, visible: bool) {
        let before = std::mem::replace(&mut self.visible, visible);
        if visible || !before {
            return;
        }
        self.ui.trim_memory();
        #[cfg(feature = "servo-backend")]
        self.release_drawing_buffers();
        #[cfg(not(feature = "servo-backend"))]
        if let Some(shell) = &mut self.shell {
            shell.artwork.release(&mut shell.gpu.canvas);
        }
        self.backend.reclaim_memory();
        self.release_idle_memory(Instant::now());
    }

    fn update_cursor(&mut self) {
        let Some(shell) = &self.shell else {
            return;
        };
        let cursor = match self.resize_direction() {
            Some(direction) => direction.into(),
            None if self.ui.wants_text_cursor() => CursorIcon::Text,
            None if self.pointer_in_page => {
                #[cfg(feature = "servo-backend")]
                {
                    input::map_page_cursor(self.backend.page_cursor())
                }
                #[cfg(not(feature = "servo-backend"))]
                {
                    CursorIcon::Default
                }
            }
            None => CursorIcon::Default,
        };
        if self.cursor != cursor {
            self.cursor = cursor;
            shell.window.set_cursor(cursor);
        }
    }

    /// Lay out again, tell the engine and screen readers what moved, and schedule a repaint.
    fn refresh(&mut self) {
        self.stale = false;
        if let Some(search) = self.ui.changed_search() {
            self.backend.dispatch(search);
        }
        let scale = self.scale();
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 || shell.window.is_minimized() == Some(true) {
            return;
        }
        let model = &self.backend.model;
        let (width, height) = (size.width as f32 / scale, size.height as f32 / scale);
        self.ui.set_scale(scale);
        self.ui.layout(width, height, model);

        let ui = &self.ui;
        shell
            .access
            .update_if_active(|| access_tree(ui, model, f64::from(scale)));
        let ime_allowed = self.ui.focused() != Some(Target::ConnectKey);
        if self.ime_allowed != ime_allowed {
            self.ime_allowed = ime_allowed;
            shell.window.set_ime_allowed(ime_allowed);
        }
        self.pace.want();

        let page = self.ui.scene().page;
        let physical = |value: f32| (value * scale).round() as u32;
        let viewport = ViewportRect {
            x: physical(page.x),
            y: physical(page.y),
            width: physical(page.w),
            height: physical(page.h),
        };
        if self.viewport != Some(viewport) {
            self.viewport = Some(viewport);
            self.backend
                .dispatch(BrowserCommand::ResizeViewport(viewport));
        }
        self.update_cursor();
    }

    /// When to draw again, unless something happens before that.
    fn next_frame(&self) -> Option<Instant> {
        let last = self.pace.last();
        let due = [
            self.ui.next_frame(last),
            #[cfg(feature = "capture")]
            self.live_capture_ready.or(self.live_capture_deadline),
        ];
        self.pace.next(due.into_iter().flatten().min())
    }

    fn paint(&mut self, event_loop: &ActiveEventLoop) {
        let scale = self.scale();
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 || shell.window.is_minimized() == Some(true) {
            return;
        }
        let now = Instant::now();
        let ours = self.pace.start(now);
        #[cfg(feature = "capture")]
        let ours = ours && !self.capture.as_ref().is_some_and(Capture::saves_a_picture);
        if !ours {
            shell.artwork.repaint();
        }
        self.ui.tick(&self.backend.model, now);
        let live_page = self.backend.model.engine_paints_page
            && !self.backend.model.on_new_tab_page()
            && self.ui.scene().page_error.is_none()
            && self.backend.model.expenses.is_none()
            && self.backend.has_live_webview();

        #[cfg(feature = "servo-backend")]
        {
            self.next_buffer_release = Some(now + WINDOW_QUIET);
        }

        // 1. Render Blitz chrome & popovers (or Start Page) into FemtoVG's target.
        let window = (size.width, size.height);
        // The start page has a layer of its own, and needs no other between it and the window.
        let direct = self.ui.scene().start.is_some() && shell.artwork.only_copies(window);
        let target = if direct {
            shell.gpu.window_target()
        } else {
            shell.gpu.chrome_target(size.width, size.height)
        };
        let surface = shell.gpu.surface_size(size.width, size.height);
        let canvas = &mut shell.gpu.canvas;
        if (canvas.width(), canvas.height()) != surface {
            canvas.set_size(surface.0, surface.1, scale);
        }
        let changed = self.ui.paint_to(
            canvas,
            &mut shell.artwork,
            &self.backend.model,
            scale,
            now,
            target,
        );
        if changed {
            canvas.flush();
        }
        let live_before = std::mem::replace(&mut self.live_page, live_page);
        if !(changed || live_page || live_before) {
            return; // The window already shows this.
        }

        // 2. Composite live Servo page (when active) and FemtoVG chrome onto the window FBO.
        if live_page {
            shell.gpu.prepare_page();
        }
        let painted = live_page && self.backend.paint_active_webview();
        if !direct {
            shell.gpu.prepare_window_composite(size.width, size.height);
        }
        if painted && let Some(vp) = self.viewport {
            self.backend
                .blit_active_webview(from_bottom(vp, size.height));
        }
        if !direct {
            shell.gpu.composite_chrome(size.width, size.height);
        }

        #[cfg(feature = "capture")]
        if let Some(capture) = &self.capture {
            let ready = if capture.live_url().is_some() {
                let elapsed = self.live_capture_ready.is_some_and(|at| now >= at);
                let timed_out = self
                    .live_capture_deadline
                    .is_some_and(|deadline| now >= deadline);
                elapsed || timed_out
            } else {
                true
            };
            if ready {
                #[cfg(feature = "servo-backend")]
                let result = shell
                    .gpu
                    .read_composited_rgb(size.width, size.height)
                    .and_then(|(w, h, rgb)| capture.save_rgb(w, h, &rgb));
                #[cfg(not(feature = "servo-backend"))]
                let result = capture.save(&mut shell.gpu.canvas, (size.width, size.height));
                if let Some(result) = result {
                    self.error = result.err();
                    event_loop.exit();
                    return;
                }
            }
        }

        shell.window.pre_present_notify();
        if let Err(error) = shell.gpu.present() {
            self.error = Some(error);
            event_loop.exit();
        }
    }

    fn run(&mut self, commands: Vec<UiCommand>, event_loop: &ActiveEventLoop) {
        for command in commands {
            match command {
                UiCommand::Browser(command) => {
                    self.backend.dispatch(command);
                    if self.backend.model.tabs.is_empty() {
                        // Closing the last tab closes the browser.
                        self.quit(event_loop);
                        return;
                    }
                }
                UiCommand::Window(command) => self.window_command(command, event_loop),
                UiCommand::Copy(text) => {
                    if let Some(Err(error)) = self.clipboard().map(|c| c.set_text(text)) {
                        eprintln!("blitz: could not copy: {error}");
                    }
                }
                UiCommand::Paste { go } => {
                    let now = Instant::now();
                    if let Some(text) = self.clipboard_text() {
                        if go {
                            let go = self.ui.paste_and_go(&text, &self.backend.model, now);
                            self.run(go, event_loop);
                        } else {
                            self.ui.text_input(&text, &self.backend.model, now);
                        }
                    }
                }
                UiCommand::ShowBookmarksBar(show) => self.backend.show_bookmarks_bar(show),
                UiCommand::SetShortcuts(shortcuts) => self.backend.set_shortcuts(shortcuts),
                UiCommand::SetSearchEngine(engine) => self.backend.set_search_engine(engine),
                UiCommand::CancelDownload(id) => {
                    eprintln!("blitz: cancel download {id} (not connected yet)");
                }
                UiCommand::OpenDownload(id) => {
                    eprintln!("blitz: open download {id} (not connected yet)");
                }
                UiCommand::RetryDownload(id) => {
                    eprintln!("blitz: retry download {id} (not connected yet)");
                }
                // The panel only offers these when something can carry them out.
                UiCommand::Agent(command) => self.agent_command(&command),
                UiCommand::Chat(command) => self.chat_command(command),
                UiCommand::PickFiles => self.pick_files(),
                UiCommand::Voice(command) => self.voice_command(command),
            }
        }
        self.refresh();
    }

    #[cfg(not(feature = "capture"))]
    #[allow(clippy::unused_self)] // Real agents will plug in here.
    const fn agent_command(&self, _: &AgentCommand) {}

    #[cfg(feature = "capture")]
    fn agent_command(&mut self, command: &AgentCommand) {
        if let AgentCommand::OpenFile(name) = command {
            self.ui.show_note(format!(
                "{name} is a sample from the demo, so there’s no file to open."
            ));
        }
        let now = Instant::now();
        let tab = self.demo_tab();
        if let Some(reply) = self.demo.command(command, tab, now) {
            self.ui.agent_event(reply, now);
        }
    }

    /// The sample page's tab, if Bolt may use it.
    #[cfg(feature = "capture")]
    fn demo_tab(&self) -> Option<blitz_runtime::blitz_core::TabId> {
        let shared = &self.ui.state.shared_tabs;
        let tabs = &self.backend.model.tabs;
        let tab = tabs
            .iter()
            .find(|tab| tab.url == blitz_ui::EXPENSES_URL && shared.contains(&tab.id));
        tab.map(|tab| tab.id)
    }

    /// Show whatever the demo script has reached.
    #[cfg(feature = "capture")]
    fn play_demo(&mut self) {
        use crate::demo::{Cue, TAB_GONE};
        let now = Instant::now();
        let working = self.ui.state.active_task().is_some();
        if working && self.demo.tab().is_some() && self.demo.tab() != self.demo_tab() {
            // Closed, taken to another address, or no longer shared.
            self.demo = crate::demo::Demo::default();
            let result = TAB_GONE.to_string();
            self.ui.agent_event(AgentEvent::Finished { result }, now);
            self.refresh();
            return;
        }
        let cues = self.demo.poll(now);
        if !cues.is_empty() {
            for cue in cues {
                match cue {
                    Cue::Agent(event) => self.ui.agent_event(event, now),
                    Cue::Page(change) => {
                        if let Some(page) = &mut self.backend.model.expenses {
                            change.apply(page);
                        }
                    }
                }
            }
            self.refresh();
        }
    }

    #[cfg(not(feature = "capture"))]
    #[allow(clippy::unused_self)] // Attaching needs agents that can use the files.
    const fn pick_files(&self) {}

    #[cfg(feature = "capture")]
    fn pick_files(&mut self) {
        if self.picking {
            return;
        }
        if let Some(shell) = &self.shell {
            self.picking = true;
            let proxy = self.proxy.clone();
            crate::picker::pick_files(&shell.window, move |files| {
                // Fails only when the browser is closing.
                let _ = proxy.send_event(UserEvent::Picked(files));
            });
        }
    }

    #[cfg(not(feature = "voice"))]
    #[allow(clippy::unused_self)] // The mic is dimmed in builds without voice.
    const fn voice_command(&self, _: VoiceCommand) {}

    #[cfg(feature = "voice")]
    fn voice_command(&mut self, command: VoiceCommand) {
        let proxy = std::sync::Mutex::new(self.proxy.clone());
        let recorder = self.recorder.get_or_insert_with(|| {
            blitz_voice::Recorder::new(move |recording, event| {
                if let Ok(proxy) = proxy.lock() {
                    let _ = proxy.send_event(UserEvent::Voice(recording, event));
                }
            })
        });
        match command {
            VoiceCommand::Start => self.recording = recorder.start(),
            VoiceCommand::Finish => recorder.finish(),
            VoiceCommand::Cancel => recorder.cancel(),
        }
    }

    #[cfg(feature = "voice")]
    fn voice_event(&mut self, recording: u64, event: blitz_voice::VoiceEvent) {
        use blitz_voice::VoiceEvent;
        if recording != self.recording {
            return; // Late news from a recording that was cancelled.
        }
        let now = Instant::now();
        match event {
            VoiceEvent::Level(level) => {
                // The pill already redraws while it is open.
                self.ui.voice_level(level);
                return;
            }
            VoiceEvent::Transcribing => self.ui.voice_transcribing(),
            VoiceEvent::Text(text) => self.ui.voice_text(&text, now),
            VoiceEvent::Failed(error) => self.ui.voice_failed(voice_problem(error), now),
        }
        self.refresh();
    }

    fn window_command(&mut self, command: WindowCommand, event_loop: &ActiveEventLoop) {
        if command == WindowCommand::Close {
            self.quit(event_loop);
            return;
        }
        let Some(shell) = &self.shell else {
            return;
        };
        match command {
            WindowCommand::Minimize => shell.window.set_minimized(true),
            WindowCommand::ToggleMaximize => {
                let next = !shell.window.is_maximized();
                shell.window.set_maximized(next);
                self.backend.model.maximized = next;
            }
            WindowCommand::Drag => {
                // Some platforms refuse when the button is already up; nothing to do then.
                let _ = shell.window.drag_window();
            }
            WindowCommand::Close => {}
        }
    }

    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        self.put_chat_away();
        if let Some(shell) = &self.shell
            && !self.backend.model.maximized
        {
            let size: LogicalSize<u32> = shell
                .window
                .inner_size()
                .to_logical(shell.window.scale_factor());
            if size.width >= MIN_WINDOW.0 as u32 && size.height >= MIN_WINDOW.1 as u32 {
                self.backend.save_window_size(size.width, size.height);
            }
        }
        event_loop.exit();
    }

    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()
    }

    fn clipboard_text(&mut self) -> Option<String> {
        let text = self.clipboard()?.get_text().ok()?;
        (!text.is_empty()).then_some(text)
    }

    /// Whether Paste works is only looked up when a menu is about to offer it.
    fn check_paste(&mut self) {
        if let Some(ContextMenu::Field(_)) = self.ui.context_menu() {
            self.ui.state.can_paste = self.clipboard_text().is_some();
        }
    }

    fn right_click(&mut self) {
        self.ui.right_click(&self.backend.model, Instant::now());
        self.check_paste();
        self.refresh();
    }

    // --- Input ---------------------------------------------------------------------------------

    fn resize_direction(&self) -> Option<ResizeDirection> {
        // On macOS AppKit handles native window edge resizing directly on the full-size window,
        // and winit's `drag_resize_window` is unsupported there.
        if cfg!(target_os = "macos") || self.backend.model.maximized {
            return None;
        }
        let _ = self.shell.as_ref()?;
        let (width, height) = self.ui.scene().size;
        let (x, y) = self.pointer;
        let (left, right) = (x < RESIZE_BORDER, x >= width - RESIZE_BORDER);
        let (top, bottom) = (y < RESIZE_BORDER, y >= height - RESIZE_BORDER);
        match (left, right, top, bottom) {
            (true, _, true, _) => Some(ResizeDirection::NorthWest),
            (_, true, true, _) => Some(ResizeDirection::NorthEast),
            (true, _, _, true) => Some(ResizeDirection::SouthWest),
            (_, true, _, true) => Some(ResizeDirection::SouthEast),
            (true, ..) => Some(ResizeDirection::West),
            (_, true, ..) => Some(ResizeDirection::East),
            (_, _, true, _) => Some(ResizeDirection::North),
            (_, _, _, true) => Some(ResizeDirection::South),
            _ => None,
        }
    }

    /// Physical pixel coordinates relative to `Scene::page` when the pointer targets a live web page.
    fn page_point(&self) -> Option<(f32, f32)> {
        if self.backend.model.on_new_tab_page()
            || !self.backend.has_live_webview()
            || self.ui.state.open_popover().is_some()
        {
            return None;
        }
        let (x, y) = self.pointer;
        if self.ui.scene().hit(x, y).is_some() {
            return None;
        }
        let page = self.ui.scene().page;
        if !page.contains(x, y) {
            return None;
        }
        let scale = self.scale();
        Some(((x - page.x) * scale, (y - page.y) * scale))
    }

    fn page_owns_keyboard(&self) -> bool {
        !self.backend.model.on_new_tab_page()
            && self.backend.has_live_webview()
            && self.ui.focused().is_none()
            && self.ui.state.open_popover().is_none()
    }

    /// Pages without focus show their selection in a faint gray, and a match is a selection.
    fn page_looks_focused(&self) -> bool {
        self.page_owns_keyboard() || self.ui.state.find_open()
    }

    fn pointer_moved(&mut self, position: PhysicalPosition<f64>) {
        let scale = f64::from(self.scale());
        self.pointer = ((position.x / scale) as f32, (position.y / scale) as f32);
        let (x, y) = self.pointer;
        let changed = self.ui.pointer_moved(x, y, Instant::now());

        if let Some((px, py)) = self.page_point() {
            self.pointer_in_page = true;
            #[cfg(feature = "servo-backend")]
            self.backend.send_page_input(input::mouse_move(px, py));
            #[cfg(not(feature = "servo-backend"))]
            let _ = (px, py);
        } else if self.pointer_in_page {
            self.pointer_in_page = false;
            #[cfg(feature = "servo-backend")]
            self.backend.send_page_input(
                blitz_runtime::blitz_engine::servo::InputEvent::MouseLeftViewport(
                    blitz_runtime::blitz_engine::servo::MouseLeftViewportEvent::default(),
                ),
            );
        }

        self.update_cursor();
        if self.ui.wants_layout() {
            self.refresh();
        } else if changed {
            self.pace.want();
        }
    }

    fn pointer_left(&mut self) {
        self.ui.pointer_left();
        if self.pointer_in_page {
            self.pointer_in_page = false;
            #[cfg(feature = "servo-backend")]
            self.backend.send_page_input(
                blitz_runtime::blitz_engine::servo::InputEvent::MouseLeftViewport(
                    blitz_runtime::blitz_engine::servo::MouseLeftViewportEvent::default(),
                ),
            );
        }
        if self.ui.wants_layout() {
            self.refresh();
        } else {
            self.pace.want();
        }
    }

    fn pointer_pressed(&mut self, button: MouseButton, event_loop: &ActiveEventLoop) {
        if button == MouseButton::Left && cfg!(target_os = "macos") && self.modifiers.control_key()
        {
            self.right_click();
            return;
        }
        if button == MouseButton::Left
            && let (Some(direction), Some(shell)) = (self.resize_direction(), &self.shell)
        {
            let _ = shell.window.drag_resize_window(direction);
            return;
        }

        if let Some((px, py)) = self.page_point() {
            // Clicking web page content blurs any focused Blitz chrome field and focuses Servo.
            let now = Instant::now();
            let commands =
                self.ui
                    .pointer_down(1, self.modifiers.shift_key(), &self.backend.model, now);
            self.backend.set_page_focused(true);
            #[cfg(feature = "servo-backend")]
            {
                let ev = input::mouse_button(button, ElementState::Pressed, px, py);
                self.backend.send_page_input(ev);
                self.sync_engine();
            }
            #[cfg(not(feature = "servo-backend"))]
            let _ = (px, py);
            if commands.is_empty() {
                self.refresh();
            } else {
                self.run(commands, event_loop);
            }
            return;
        }

        if button != MouseButton::Left {
            return;
        }
        let now = Instant::now();
        let near = |a: (f32, f32), b: (f32, f32)| {
            (a.0 - b.0).abs() <= DOUBLE_CLICK_DISTANCE && (a.1 - b.1).abs() <= DOUBLE_CLICK_DISTANCE
        };
        let count = match &self.clicks {
            Some(last)
                if now.saturating_duration_since(last.at) <= DOUBLE_CLICK
                    && near(last.position, self.pointer) =>
            {
                last.count + 1
            }
            _ => 1,
        };
        self.clicks = Some(Clicks {
            at: now,
            position: self.pointer,
            count,
        });
        let shift = self.modifiers.shift_key();
        let commands = self.ui.pointer_down(count, shift, &self.backend.model, now);
        self.run(commands, event_loop);
        self.backend.set_page_focused(self.page_looks_focused());
    }

    fn pointer_released(&mut self, button: MouseButton, event_loop: &ActiveEventLoop) {
        if let Some((px, py)) = self.page_point() {
            #[cfg(feature = "servo-backend")]
            {
                let ev = input::mouse_button(button, ElementState::Released, px, py);
                self.backend.send_page_input(ev);
                self.sync_engine();
            }
            #[cfg(not(feature = "servo-backend"))]
            let _ = (px, py);
        }
        let now = Instant::now();
        match button {
            MouseButton::Left => {
                let commands = self.ui.pointer_up(&self.backend.model, now);
                self.run(commands, event_loop);
            }
            MouseButton::Middle => {
                let commands = self.ui.middle_click(&self.backend.model);
                self.run(commands, event_loop);
            }
            _ => {}
        }
    }

    #[cfg(feature = "servo-backend")]
    fn mouse_wheel(&mut self, delta: MouseScrollDelta) {
        if let Some((px, py)) = self.page_point() {
            self.backend
                .send_page_input(input::wheel(delta, px, py, self.modifiers));
            self.sync_engine();
        }
    }

    fn key_event(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        if event.state == ElementState::Released {
            #[cfg(feature = "servo-backend")]
            if self.page_owns_keyboard() {
                self.backend
                    .send_page_input(input::keyboard(event, self.modifiers));
                self.sync_engine();
            }
            return;
        }

        let held = self.modifiers;
        let mac = cfg!(target_os = "macos");
        let mods = Modifiers {
            primary: if mac {
                held.super_key()
            } else {
                held.control_key()
            },
            shift: held.shift_key(),
            alt: held.alt_key(),
            ctrl: held.control_key(),
        };
        let now = Instant::now();
        // AltGr reports as Ctrl+Alt on Windows and types characters, so it is not a shortcut.
        let shortcut = mods.primary && !mods.alt;
        let key = match event.logical_key {
            Key::Named(NamedKey::F10) if mods.shift => Some(UiKey::ContextMenu),
            _ => ui_key(event, shortcut),
        };
        if event.repeat && key == Some(UiKey::ContextMenu) {
            return; // Holding the key would open and close the menu over and over.
        }
        // Space can choose a row, which gives focus back to a field. It must not type there too.
        let in_menu = self.ui.context_menu().is_some();

        // When page content owns keyboard focus, only global browser shortcuts stay in Blitz chrome.
        if self.page_owns_keyboard() {
            if let Some(ui_k) = key {
                let is_browser_shortcut = (mods.ctrl && ui_k == UiKey::Tab)
                    || ui_k == UiKey::F5
                    || (mods.alt && matches!(ui_k, UiKey::Left | UiKey::Right | UiKey::Home))
                    || (shortcut
                        && matches!(
                            ui_k,
                            UiKey::Char(
                                't' | 'w'
                                    | 'f'
                                    | 'g'
                                    | 'r'
                                    | 'l'
                                    | 'd'
                                    | 'i'
                                    | 'h'
                                    | 'y'
                                    | 'b'
                                    | '['
                                    | ']'
                                    | '+'
                                    | '='
                                    | '-'
                                    | '_'
                                    | '0'..='9'
                            )
                        ));
                if is_browser_shortcut {
                    let commands = self.ui.key(ui_k, mods, &self.backend.model, now);
                    self.run(commands, event_loop);
                    self.backend.set_page_focused(self.page_looks_focused());
                    return;
                }
            }
            #[cfg(feature = "servo-backend")]
            {
                let ev = input::clipboard_shortcut(event, self.modifiers)
                    .unwrap_or_else(|| input::keyboard(event, self.modifiers));
                self.backend.send_page_input(ev);
                self.sync_engine();
            }
            return;
        }

        if shortcut && key == Some(UiKey::Char('v')) {
            if let Some(text) = self.clipboard_text() {
                self.ui.text_input(&text, &self.backend.model, now);
            }
            self.refresh();
            return;
        }
        let commands = key.map_or_else(Vec::new, |key| {
            self.ui.key(key, mods, &self.backend.model, now)
        });
        self.check_paste();
        let types_text = !shortcut && !in_menu && !matches!(key, Some(k) if k != UiKey::Space);
        if commands.is_empty()
            && types_text
            && let Some(text) = &event.text
        {
            self.ui.text_input(text, &self.backend.model, now);
        }
        self.run(commands, event_loop);
        self.backend.set_page_focused(self.page_looks_focused());
    }

    fn access_action(&mut self, request: &ActionRequest, event_loop: &ActiveEventLoop) {
        let Some(target) = target_for_node(&self.ui, request.target_node) else {
            return;
        };
        let now = Instant::now();
        match request.action {
            Action::Click => {
                let commands = self.ui.activate(target, &self.backend.model, now);
                self.run(commands, event_loop);
            }
            Action::Focus => {
                self.ui.focus_on(target, true, &self.backend.model, now);
                self.refresh();
            }
            _ => {}
        }
    }
}

/// What to tell people when recording did not work.
#[cfg(feature = "voice")]
const fn voice_problem(error: blitz_voice::VoiceError) -> &'static str {
    use blitz_voice::VoiceError;
    match error {
        VoiceError::NoMicrophone => "No microphone found. Plug one in, then try again.",
        VoiceError::NoPermission => {
            "Blitz isn’t allowed to use the microphone. Allow it in your system’s privacy settings."
        }
        VoiceError::Busy => "Another app is using the microphone. Close it, then try again.",
        VoiceError::Interrupted => "The microphone was disconnected. Nothing was added.",
        VoiceError::Failed => "Voice input didn’t work this time. Try again.",
    }
}

/// Map a winit key to one the interface understands.
fn ui_key(event: &KeyEvent, shortcut: bool) -> Option<UiKey> {
    match &event.logical_key {
        Key::Named(named) => match named {
            NamedKey::Enter => Some(UiKey::Enter),
            NamedKey::Escape => Some(UiKey::Escape),
            NamedKey::Tab => Some(UiKey::Tab),
            NamedKey::Space => Some(UiKey::Space),
            NamedKey::Backspace => Some(UiKey::Backspace),
            NamedKey::Delete => Some(UiKey::Delete),
            NamedKey::ArrowLeft => Some(UiKey::Left),
            NamedKey::ArrowRight => Some(UiKey::Right),
            NamedKey::ArrowUp => Some(UiKey::Up),
            NamedKey::ArrowDown => Some(UiKey::Down),
            NamedKey::Home => Some(UiKey::Home),
            NamedKey::End => Some(UiKey::End),
            NamedKey::PageUp => Some(UiKey::PageUp),
            NamedKey::PageDown => Some(UiKey::PageDown),
            NamedKey::F5 => Some(UiKey::F5),
            NamedKey::ContextMenu => Some(UiKey::ContextMenu),
            _ => None,
        },
        Key::Character(text) if shortcut => {
            let typed = text.chars().next().map(|c| c.to_ascii_lowercase());
            // On layouts without Latin letters, fall back to the key's US position.
            typed
                .filter(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '[' | ']' | '+' | '=' | '-' | '_')
                })
                .or_else(|| physical_letter(event.physical_key))
                .map(UiKey::Char)
        }
        _ => None,
    }
}

const fn physical_letter(key: PhysicalKey) -> Option<char> {
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    Some(match code {
        KeyCode::KeyA => 'a',
        KeyCode::KeyB => 'b',
        KeyCode::KeyC => 'c',
        KeyCode::KeyD => 'd',
        KeyCode::KeyH => 'h',
        KeyCode::KeyI => 'i',
        KeyCode::KeyJ => 'j',
        KeyCode::KeyL => 'l',
        KeyCode::KeyR => 'r',
        KeyCode::KeyT => 't',
        KeyCode::KeyV => 'v',
        KeyCode::KeyW => 'w',
        KeyCode::KeyX => 'x',
        KeyCode::KeyY => 'y',
        KeyCode::BracketLeft => '[',
        KeyCode::BracketRight => ']',
        _ => return None,
    })
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            let now = Instant::now();
            if self.run_scheduled_ticks(now) {
                self.refresh();
            } else {
                self.sync_engine();
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_some() {
            return;
        }
        // The graphics driver takes a while to start, and needs only this thread for that.
        blitz_ui::warm_up();
        let (width, height) = self.backend.window_size();
        let attributes = Window::default_attributes()
            .with_title("Blitz")
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(LogicalSize::new(MIN_WINDOW.0, MIN_WINDOW.1))
            // AccessKit has to attach before the window is first shown.
            .with_visible(false);
        #[cfg(target_os = "macos")]
        let attributes = {
            // Keep Titled|Resizable so winit's `is_maximized()` never mutates `NSWindow.styleMask`
            // (which breaks macOS mouse click tracking) and native macOS edge resizing works.
            use winit::platform::macos::WindowAttributesExtMacOS;
            attributes
                .with_decorations(true)
                .with_fullsize_content_view(true)
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_titlebar_buttons_hidden(true)
        };
        #[cfg(not(target_os = "macos"))]
        let attributes = attributes.with_decorations(false);
        #[cfg(target_os = "windows")]
        let attributes = {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attributes
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round)
        };

        match Gpu::create(event_loop, attributes, self.ui.text_context()) {
            Ok((window, gpu)) => {
                let access =
                    Adapter::with_event_loop_proxy(event_loop, &window, self.proxy.clone());
                window.set_ime_allowed(true);
                let scale = window.scale_factor() as f32;
                self.backend.model.maximized = window.is_maximized();
                #[cfg(feature = "servo-backend")]
                let offscreen = gpu.offscreen_context();
                self.shell = Some(Shell {
                    gpu,
                    artwork: Artwork::default(),
                    access,
                    window,
                });

                #[cfg(feature = "capture")]
                if let Some(capture) = &self.capture {
                    capture.stage(&mut self.ui, &mut self.backend);
                }

                // Upgrade to live Servo + SpiderMonkey rendering for interactive desktop sessions.
                #[cfg(feature = "servo-backend")]
                if !self.is_static_capture() {
                    let redraw_proxy = self.proxy.clone();
                    let on_frame_ready = Rc::new(move || {
                        let _ = redraw_proxy.send_event(UserEvent::ServoRedraw);
                    });
                    let clipboard = Rc::new(input::ArboardClipboardDelegate::default());
                    self.backend.attach_servo(
                        offscreen,
                        Box::new(ServoWaker(self.proxy.clone())),
                        scale,
                        on_frame_ready,
                        clipboard,
                    );
                    let updates = self.proxy.clone();
                    self.backend.start_filter_updates(move |update| {
                        let _ = updates.send_event(UserEvent::Filters(update));
                    });
                }
                #[cfg(not(feature = "servo-backend"))]
                let _ = scale;

                self.follow_screen();
                self.refresh();

                #[cfg(feature = "capture")]
                if let Some(url) = self
                    .capture
                    .as_ref()
                    .and_then(Capture::live_url)
                    .map(str::to_owned)
                    && let Some(tab_id) = self.backend.model.active_tab
                {
                    self.backend
                        .dispatch(BrowserCommand::Navigate { tab_id, input: url });
                    self.live_capture_deadline = Some(Instant::now() + Duration::from_secs(10));
                    self.refresh();
                }

                // Paint before showing, so the first thing on screen is the finished interface.
                self.paint(event_loop);
                if let Some(shell) = &self.shell {
                    shell.window.set_visible(true);
                }
            }
            Err(error) => {
                self.error = Some(format!("could not start OpenGL: {error}").into());
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Access(event) => match event.window_event {
                accesskit_winit::WindowEvent::InitialTreeRequested => self.refresh(),
                accesskit_winit::WindowEvent::ActionRequested(request) => {
                    self.access_action(&request, event_loop);
                }
                accesskit_winit::WindowEvent::AccessibilityDeactivated => {}
            },
            UserEvent::Filters(update) => {
                self.backend.apply_filter_update(update);
                self.refresh();
            }
            UserEvent::Assistant(news) => self.chat_news(news),
            #[cfg(feature = "capture")]
            UserEvent::Picked(files) => {
                self.picking = false;
                self.ui.attach(files);
                self.refresh();
            }
            #[cfg(feature = "voice")]
            UserEvent::Voice(recording, event) => self.voice_event(recording, event),
            #[cfg(feature = "servo-backend")]
            UserEvent::ServoWake => self.sync_engine(),
            #[cfg(feature = "servo-backend")]
            UserEvent::ServoRedraw => {
                #[cfg(feature = "capture")]
                if self.live_capture_deadline.is_some() && self.live_capture_ready.is_none() {
                    // Wait 1.5s after first Servo frame so async fonts/images/JS settle cleanly.
                    self.live_capture_ready = Some(Instant::now() + Duration::from_millis(1500));
                }
                // Wait for the page to go quiet.
                self.next_release = Some(release_after(Instant::now(), self.last_release));
                self.redraw();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        if id != shell.window.id() {
            // The view inside the window. It only shows what is drawn for the window.
            return;
        }
        shell.access.process_event(&shell.window, &event);
        let now = Instant::now();
        match event {
            WindowEvent::CloseRequested => self.quit(event_loop),
            WindowEvent::Resized(PhysicalSize { width, height }) => {
                // Windows has no other sign that a window is minimized. It says so with a tiny size,
                // which is not worth a new layout.
                let minimized = shell.window.is_minimized() == Some(true);
                if minimized || width == 0 || height == 0 {
                    self.set_visible(false);
                    return;
                }
                shell.gpu.resize(width, height);
                self.backend.model.maximized = shell.window.is_maximized();
                self.set_visible(true);
                self.follow_screen();
                self.refresh();
                self.redraw();
            }
            WindowEvent::Moved(_) => self.follow_screen(),
            WindowEvent::ScaleFactorChanged { .. } => {
                let scale = self.scale();
                self.backend.set_scale_factor(scale);
                self.follow_screen();
                self.refresh();
                self.redraw();
            }
            WindowEvent::RedrawRequested => self.paint(event_loop),
            WindowEvent::Focused(focused) => {
                self.ui.window_focus(focused, now);
                self.backend
                    .set_page_focused(focused && self.page_looks_focused());
                self.refresh();
                if focused {
                    self.follow_screen();
                    // Some drivers lose images while the computer sleeps.
                    self.repaint();
                }
            }
            WindowEvent::Occluded(occluded) => {
                self.set_visible(!occluded);
                self.refresh();
                self.redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => self.pointer_moved(position),
            WindowEvent::CursorLeft { .. } => self.pointer_left(),
            WindowEvent::MouseWheel { delta, .. } => {
                // Scrolling down reports a negative distance.
                let distance = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => -lines * WHEEL_NOTCH,
                    MouseScrollDelta::PixelDelta(by) => {
                        -(by.y / shell.window.scale_factor()) as f32
                    }
                };
                if self.ui.scroll(distance) {
                    self.refresh();
                } else {
                    #[cfg(feature = "servo-backend")]
                    self.mouse_wheel(delta);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Right, ElementState::Released) => self.right_click(),
                (_, ElementState::Pressed) => self.pointer_pressed(button, event_loop),
                (_, ElementState::Released) => self.pointer_released(button, event_loop),
            },
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => self.key_event(&event, event_loop),
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                if self.ui.focused_field().is_some() {
                    self.ui.preedit(&text, now);
                    self.refresh();
                } else if self.page_owns_keyboard() {
                    #[cfg(feature = "servo-backend")]
                    {
                        self.backend.send_page_input(input::ime_preedit(&text));
                        self.sync_engine();
                    }
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                if self.ui.focused_field().is_some() {
                    self.ui.text_input(&text, &self.backend.model, now);
                    self.refresh();
                } else if self.page_owns_keyboard() {
                    #[cfg(feature = "servo-backend")]
                    {
                        self.backend.send_page_input(input::ime_commit(&text));
                        self.sync_engine();
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(feature = "capture")]
        self.play_demo();
        let now = Instant::now();
        if self.run_scheduled_ticks(now) {
            self.stale = true;
        }
        if self.stale {
            self.refresh();
        }
        let mut wake = self.next_minute.min(self.next_hibernation);
        if let Some(release) = self.next_release {
            wake = wake.min(release);
        }
        #[cfg(feature = "servo-backend")]
        if let Some(release) = self.next_buffer_release {
            wake = wake.min(release);
        }
        #[cfg(feature = "capture")]
        if let Some(cue) = self.demo.next() {
            wake = wake.min(cue);
        }
        if self.visible
            && let Some(frame) = self.next_frame()
        {
            if frame <= Instant::now() {
                self.redraw();
            } else {
                wake = wake.min(frame);
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}

#[cfg(all(test, feature = "servo-backend"))]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_keeps_changing_is_not_built_again_every_few_seconds() {
        let now = Instant::now();
        assert_eq!(release_after(now, None), now + PAGE_QUIET);
        assert_eq!(release_after(now, Some(now)), now + RELEASE_INTERVAL);
        let later = now + RELEASE_INTERVAL;
        assert_eq!(release_after(later, Some(now)), later + PAGE_QUIET);
    }
}
