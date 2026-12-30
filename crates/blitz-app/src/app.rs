//! Window event loop: translates winit events for the interface and the web page, runs what the
//! interface asks for, and lays it over the page the engine paints.

mod agents;
mod chat;
#[cfg(all(test, feature = "servo-backend"))]
mod end_to_end;
mod pages;
#[cfg(test)]
mod tests;

use std::error::Error;
#[cfg(feature = "servo-backend")]
use std::rc::Rc;
use std::time::{Duration, Instant};

use accesskit::{Action, ActionRequest};
use accesskit_winit::Adapter;
use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_engine::ViewportRect;
#[cfg(feature = "capture")]
use blitz_ui::{AgentCommand, AgentEvent};
use blitz_ui::{
    Artwork, ContextMenu, Key as UiKey, MIN_WINDOW, Modifiers, PageDialog, Target, Ui, UiCommand,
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

use self::agents::{Bolt, Runner};
use crate::backend::Backend;
use crate::gl::Gpu;
#[cfg(feature = "servo-backend")]
use crate::input;

/// Width of the invisible resize border on windows that draw their own frame.
const RESIZE_BORDER: f32 = 5.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(450);
const DOUBLE_CLICK_DISTANCE: f32 = 4.0;
/// Pixels scrolled by one notch of the mouse wheel.
const WHEEL_NOTCH: f32 = 64.0;
/// Frame interval while an active web page is running CSS/RAF animations (~60 fps).
#[cfg(feature = "servo-backend")]
const ENGINE_ANIMATION_FRAME: Duration = Duration::from_millis(16);

/// Messages delivered to the event loop from other threads.
#[derive(Debug)]
pub enum UserEvent {
    Access(accesskit_winit::Event),
    /// News from the model Bolt is connected to.
    Assistant(blitz_assistant::News),
    /// Files chosen in the system picker.
    #[cfg(feature = "capture")]
    Picked(Vec<std::path::PathBuf>),
    /// Something happened in the recording with this number.
    #[cfg(feature = "voice")]
    Voice(u64, blitz_voice::VoiceEvent),
    /// The engine has work to do.
    #[cfg(feature = "servo-backend")]
    ServoWake,
    /// The engine has a new frame of the page.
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

/// The running browser.
#[allow(clippy::struct_excessive_bools)] // Unrelated facts, not one state.
pub struct App {
    backend: Backend,
    ui: Ui,
    assistant: blitz_assistant::Assistant,
    /// The tasks of Bolt's agents.
    runner: Runner,
    /// Pop-ups of web pages that wait to be shown, in the order they came up.
    dialogs: Vec<PageDialog>,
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
    /// A press that began on the page: it gets the moves and the release wherever they happen.
    page_drag: bool,
    clicks: Option<Clicks>,
    last_frame: Instant,
    next_minute: Instant,
    visible: bool,
    viewport: Option<ViewportRect>,
    error: Option<Box<dyn Error>>,
    #[cfg(feature = "capture")]
    pub capture: Option<crate::capture::Capture>,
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
            runner: Runner::default(),
            dialogs: Vec::new(),
            stale: false,
            ime_allowed: true,
            proxy,
            shell: None,
            clipboard: None,
            modifiers: ModifiersState::empty(),
            pointer: (-1.0, -1.0),
            pointer_in_page: false,
            page_drag: false,
            clicks: None,
            last_frame: now,
            next_minute: now,
            visible: true,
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
        app.bolt().resume_chat();
        app.tick_minute(now);
        app
    }

    fn bolt(&mut self) -> Bolt<'_> {
        Bolt {
            backend: &mut self.backend,
            ui: &mut self.ui,
            assistant: &mut self.assistant,
            runner: &mut self.runner,
            dialogs: &mut self.dialogs,
            stale: &mut self.stale,
            now: Instant::now(),
        }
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

    /// Whether the window never shows, because all this does is to write a picture.
    #[cfg_attr(not(feature = "capture"), allow(clippy::unused_self))]
    fn is_windowless(&self) -> bool {
        #[cfg(feature = "capture")]
        if let Some(capture) = &self.capture {
            return capture.is_windowless();
        }
        false
    }

    #[cfg(feature = "servo-backend")]
    fn is_static_capture(&self) -> bool {
        #[cfg(feature = "capture")]
        if let Some(capture) = &self.capture {
            return capture.is_static_screenshot();
        }
        false
    }

    /// Once a minute: update the clock and let the backend hibernate idle tabs.
    fn tick_minute(&mut self, now: Instant) {
        let time = chrono::Local::now();
        self.backend.model.clock = format!("{:02}:{:02}", time.hour(), time.minute());
        self.backend.model.now_unix_secs = time.timestamp();
        let left = 60 - u64::from(time.second().min(59));
        self.next_minute = now + Duration::from_secs(left);
        self.backend.dispatch(BrowserCommand::TickHibernation);
    }

    /// Pump Servo and refresh chrome / request redraw when page state or frames update.
    fn sync_engine(&mut self) {
        let mut sync = self.backend.spin_and_sync();
        if sync.ui_changed {
            // First, so that what the page asks for is placed on what is on screen now.
            self.refresh();
        }
        let has_news = !sync.page.is_empty();
        self.bolt().take_in(&mut sync);
        if has_news {
            self.refresh();
        } else if !sync.ui_changed {
            if sync.cursor.is_some() {
                self.update_cursor();
            }
            if sync.frame_ready
                && let Some(shell) = &self.shell
            {
                shell.window.request_redraw();
            }
        }
    }

    /// Let pages and tasks answer each other until there is nothing new. What the engine has to say
    /// comes first, so that nobody is taken to be late who isn't.
    fn catch_up(&mut self) {
        // The page may have more to say each time, and the window has to go on too.
        for _ in 0..8 {
            if self.backend.needs_sync() {
                self.sync_engine();
            }
            self.bolt().catch_up();
            if !self.backend.needs_sync() {
                break;
            }
        }
        if self.stale {
            self.refresh();
        }
    }

    fn update_cursor(&self) {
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
        shell.window.set_cursor(cursor);
    }

    /// Lay out again, tell the engine and screen readers what moved, and schedule a repaint.
    fn refresh(&mut self) {
        self.stale = false;
        let scale = self.scale();
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.bolt().choose_dialog();
        let model = &self.backend.model;
        let (width, height) = (size.width as f32 / scale, size.height as f32 / scale);
        let had_dialog = self.ui.scene().dialog.is_some();
        self.ui.layout(width, height, model);
        let dialog_changed = self.ui.scene().dialog.is_some() != had_dialog;
        if self.bolt().settle_dropdown() || dialog_changed {
            self.backend.set_page_focused(self.page_owns_keyboard());
        }
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        let model = &self.backend.model;

        let ui = &self.ui;
        shell
            .access
            .update_if_active(|| access_tree(ui, model, f64::from(scale)));
        let ime_allowed = self.ui.focused() != Some(Target::ConnectKey);
        if self.ime_allowed != ime_allowed {
            self.ime_allowed = ime_allowed;
            shell.window.set_ime_allowed(ime_allowed);
        }
        shell.window.request_redraw();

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

    fn paint(&mut self, event_loop: &ActiveEventLoop) {
        let scale = self.scale();
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let now = Instant::now();
        self.ui.tick(&self.backend.model, now);
        let live_page = self.ui.scene().shows_web_page() && self.backend.has_live_webview();

        // 1. Render Blitz chrome & popovers (or Start Page) into FemtoVG's target.
        let target = shell.gpu.chrome_target(size.width, size.height);
        let canvas = &mut shell.gpu.canvas;
        canvas.set_size(size.width, size.height, scale);
        self.ui.paint_to(
            canvas,
            &mut shell.artwork,
            &self.backend.model,
            scale,
            now,
            target,
        );
        canvas.flush();

        // 2. Composite live Servo page (when active) and FemtoVG chrome onto the window FBO.
        let painted = live_page && self.backend.paint_active_webview();
        shell.gpu.prepare_window_composite(size.width, size.height);
        if painted && let Some(vp) = self.viewport {
            let gl_x = vp.x.cast_signed();
            let gl_y = size.height.cast_signed() - (vp.y.cast_signed() + vp.height.cast_signed());
            self.backend.blit_active_webview((
                gl_x,
                gl_y,
                vp.width.cast_signed(),
                vp.height.cast_signed(),
            ));
        }
        shell.gpu.composite_chrome(size.width, size.height);
        self.last_frame = now;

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
                let result = capture.save(&mut shell.gpu.canvas);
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
            #[cfg(feature = "capture")]
            if self.backend.model.agents_ready
                && let UiCommand::Agent(command) = &command
            {
                self.demo_command(command);
                continue;
            }
            let Some(command) = self.bolt().run(command) else {
                if self.backend.model.tabs.is_empty() {
                    // Closing the last tab closes the browser.
                    self.quit(event_loop);
                    return;
                }
                continue;
            };
            match command {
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
                UiCommand::PickFiles => self.pick_files(),
                UiCommand::Voice(command) => self.voice_command(command),
                // Bolt took these.
                UiCommand::Browser(_)
                | UiCommand::Agent(_)
                | UiCommand::Chat(_)
                | UiCommand::Page(_) => {}
            }
        }
        // Sharing a tab gives no command.
        self.bolt().tabs_changed();
        self.refresh();
    }

    #[cfg(feature = "capture")]
    fn demo_command(&mut self, command: &AgentCommand) {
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
            self.demo.stop();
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
        self.bolt().put_chat_away();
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

    /// Whether a page painted by the engine is showing.
    fn page_is_live(&self) -> bool {
        agents::page_is_live(&self.ui, &self.backend)
    }

    /// Physical pixel coordinates relative to `Scene::page` when the pointer targets a live web page.
    fn page_point(&self) -> Option<(f32, f32)> {
        // A dropdown's list opens while the button that asked for it is still down, and the page
        // must see it come up.
        let popover = self.ui.state.open_popover().is_some() && !self.page_drag;
        if !self.page_is_live() || popover {
            return None;
        }
        let (x, y) = self.pointer;
        let scene = self.ui.scene();
        let page = scene.visible_page();
        if !self.page_drag && (scene.hit(x, y).is_some() || !page.contains(x, y)) {
            return None;
        }
        let scale = self.scale();
        Some(((x - page.x) * scale, (y - page.y) * scale))
    }

    /// Whether typing goes to the web page instead of the interface.
    fn page_owns_keyboard(&self) -> bool {
        self.page_is_live() && self.ui.leaves_keyboard_to_page()
    }

    /// Pass on what the person does to the page. Bolt's agents let go of it first.
    #[cfg(feature = "servo-backend")]
    fn act_on_page(&mut self, event: blitz_runtime::blitz_engine::servo::InputEvent) {
        if let Some(tab) = self.backend.model.active_tab {
            self.bolt().person_acts(tab);
        }
        self.backend.send_page_input(event);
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
        if changed && let Some(shell) = &self.shell {
            shell.window.request_redraw();
        }
    }

    fn pointer_pressed(&mut self, button: MouseButton, event_loop: &ActiveEventLoop) {
        if cfg!(target_os = "macos") && button == MouseButton::Left && self.modifiers.control_key()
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

        // The secondary button opens Blitz's own menu, on release.
        if button != MouseButton::Right
            && let Some((px, py)) = self.page_point()
        {
            // Clicking web page content blurs any focused Blitz chrome field and focuses Servo.
            let now = Instant::now();
            let commands =
                self.ui
                    .pointer_down(1, self.modifiers.shift_key(), &self.backend.model, now);
            self.page_drag = button == MouseButton::Left;
            self.backend.set_page_focused(true);
            #[cfg(feature = "servo-backend")]
            {
                let ev = input::mouse_button(button, ElementState::Pressed, px, py);
                self.act_on_page(ev);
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
        self.backend.set_page_focused(self.page_owns_keyboard());
    }

    fn pointer_released(&mut self, button: MouseButton, event_loop: &ActiveEventLoop) {
        if button != MouseButton::Right
            && let Some((px, py)) = self.page_point()
        {
            #[cfg(feature = "servo-backend")]
            {
                let ev = input::mouse_button(button, ElementState::Released, px, py);
                self.backend.send_page_input(ev);
                self.sync_engine();
            }
            #[cfg(not(feature = "servo-backend"))]
            let _ = (px, py);
        }
        if button == MouseButton::Left {
            self.page_drag = false;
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
            MouseButton::Right => self.right_click(),
            _ => {}
        }
    }

    fn mouse_wheel(&mut self, delta: MouseScrollDelta) {
        #[cfg(feature = "servo-backend")]
        if let Some((px, py)) = self.page_point() {
            self.backend
                .send_page_input(input::wheel(delta, px, py, self.modifiers));
            self.sync_engine();
            return;
        }
        // Scrolling down reports a negative distance.
        let distance = match delta {
            MouseScrollDelta::LineDelta(_, lines) => -lines * WHEEL_NOTCH,
            MouseScrollDelta::PixelDelta(by) => -(by.y as f32) / self.scale(),
        };
        if self.ui.scroll(distance) {
            self.refresh();
        }
    }

    fn key_event(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        if event.state == ElementState::Released {
            if ui_key(event, false).is_some_and(|key| self.ui.key_released(key)) {
                return;
            }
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
        if key.is_some_and(|key| self.ui.key_is_spent(key, event.repeat)) {
            return;
        }
        if event.repeat && key == Some(UiKey::ContextMenu) {
            return; // Holding the key would open and close the menu over and over.
        }
        // A key still held from the page, or from the pop-up before, must not answer this one.
        let answers = matches!(key, Some(UiKey::Enter | UiKey::Escape | UiKey::Space));
        let focused = self.ui.focused().filter(|target| target.is_in_dialog());
        let types_space = key == Some(UiKey::Space) && focused == Some(Target::DialogField);
        if event.repeat && answers && focused.is_some() && !types_space {
            return;
        }
        // The page gets everything but the browser's own shortcuts.
        if self.page_owns_keyboard() {
            let commands = key.and_then(|key| {
                self.ui
                    .browser_shortcut(key, mods, &self.backend.model, now)
            });
            if let Some(commands) = commands {
                self.run(commands, event_loop);
                self.backend.set_page_focused(self.page_owns_keyboard());
                return;
            }
            #[cfg(feature = "servo-backend")]
            {
                let ev = input::clipboard_shortcut(event, self.modifiers)
                    .unwrap_or_else(|| input::keyboard(event, self.modifiers));
                if is_modifier(event) {
                    self.backend.send_page_input(ev);
                } else {
                    self.act_on_page(ev);
                }
                self.sync_engine();
            }
            return;
        }
        // Space can choose a row, which gives focus back to a field. It must not type there too.
        let in_menu = self.ui.context_menu().is_some();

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
        self.backend.set_page_focused(self.page_owns_keyboard());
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

/// Whether a key does nothing by itself.
#[cfg(feature = "servo-backend")]
const fn is_modifier(event: &KeyEvent) -> bool {
    matches!(
        event.logical_key,
        Key::Named(
            NamedKey::Shift
                | NamedKey::Control
                | NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::Super
                | NamedKey::CapsLock
                | NamedKey::NumLock
                | NamedKey::Fn
        )
    )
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
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '[' | ']'))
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
            if now >= self.next_minute {
                self.tick_minute(now);
                self.refresh();
            } else {
                self.sync_engine();
                if let Some(shell) = &self.shell {
                    shell.window.request_redraw();
                }
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_some() {
            return;
        }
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
                }
                #[cfg(not(feature = "servo-backend"))]
                let _ = scale;

                self.refresh();

                #[cfg(feature = "capture")]
                if let Some(url) = self
                    .capture
                    .as_ref()
                    .and_then(crate::capture::Capture::live_url)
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
                if !self.is_windowless()
                    && let Some(shell) = &self.shell
                {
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
        let event = match event {
            UserEvent::Access(event) => event,
            UserEvent::Assistant(news) => {
                self.bolt().chat_news(news);
                return;
            }
            #[cfg(feature = "capture")]
            UserEvent::Picked(files) => {
                self.picking = false;
                self.ui.attach(files);
                self.refresh();
                return;
            }
            #[cfg(feature = "voice")]
            UserEvent::Voice(recording, event) => {
                self.voice_event(recording, event);
                return;
            }
            #[cfg(feature = "servo-backend")]
            UserEvent::ServoWake => {
                self.sync_engine();
                return;
            }
            #[cfg(feature = "servo-backend")]
            UserEvent::ServoRedraw => {
                #[cfg(feature = "capture")]
                if self.live_capture_deadline.is_some() && self.live_capture_ready.is_none() {
                    // Wait 1.5s after first Servo frame so async fonts/images/JS settle cleanly.
                    self.live_capture_ready = Some(Instant::now() + Duration::from_millis(1500));
                }
                if let Some(shell) = &self.shell {
                    shell.window.request_redraw();
                }
                return;
            }
        };
        match event.window_event {
            accesskit_winit::WindowEvent::InitialTreeRequested => self.refresh(),
            accesskit_winit::WindowEvent::ActionRequested(request) => {
                self.access_action(&request, event_loop);
            }
            accesskit_winit::WindowEvent::AccessibilityDeactivated => {}
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        shell.access.process_event(&shell.window, &event);
        let now = Instant::now();
        match event {
            WindowEvent::CloseRequested => self.quit(event_loop),
            WindowEvent::Resized(PhysicalSize { width, height }) => {
                shell.gpu.resize(width, height);
                self.backend.model.maximized = shell.window.is_maximized();
                self.refresh();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let scale = self.scale();
                self.backend.set_scale_factor(scale);
                self.refresh();
            }
            WindowEvent::RedrawRequested => self.paint(event_loop),
            WindowEvent::Focused(focused) => {
                self.ui.window_focus(focused, now);
                self.page_drag = false;
                self.backend
                    .set_page_focused(focused && self.page_owns_keyboard());
                self.refresh();
            }
            WindowEvent::Occluded(occluded) => {
                self.visible = !occluded;
                if occluded {
                    self.ui.trim_memory();
                    shell.artwork.release_wallpaper(&mut shell.gpu.canvas);
                    self.backend.reclaim_memory();
                }
                self.refresh();
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => self.pointer_moved(position),
            WindowEvent::CursorLeft { .. } => {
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
                if let Some(shell) = &self.shell {
                    shell.window.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match state {
                ElementState::Pressed => self.pointer_pressed(button, event_loop),
                ElementState::Released => self.pointer_released(button, event_loop),
            },
            WindowEvent::MouseWheel { delta, .. } => self.mouse_wheel(delta),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => self.key_event(&event, event_loop),
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                if self.page_owns_keyboard() {
                    #[cfg(feature = "servo-backend")]
                    {
                        let ev = input::ime_preedit(&text);
                        if text.is_empty() {
                            self.backend.send_page_input(ev);
                        } else {
                            self.act_on_page(ev);
                        }
                        self.sync_engine();
                    }
                } else {
                    self.ui.preedit(&text, now);
                    self.refresh();
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                if self.page_owns_keyboard() {
                    #[cfg(feature = "servo-backend")]
                    {
                        self.act_on_page(input::ime_commit(&text));
                        self.sync_engine();
                    }
                } else {
                    self.ui.text_input(&text, &self.backend.model, now);
                    self.refresh();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(feature = "capture")]
        self.play_demo();
        self.catch_up();
        let mut wake = self.next_minute;
        let bolt = self.runner.next_wake();
        for at in [self.backend.wakes_at(), bolt].into_iter().flatten() {
            wake = wake.min(at);
        }
        if self.backend.needs_sync() {
            wake = Instant::now();
        }
        #[cfg(feature = "capture")]
        if let Some(cue) = self.demo.next() {
            wake = wake.min(cue);
        }
        if self.visible
            && let Some(frame) = self.ui.next_frame(self.last_frame)
        {
            if frame <= Instant::now() {
                if let Some(shell) = &self.shell {
                    shell.window.request_redraw();
                }
            } else {
                wake = wake.min(frame);
            }
        }
        #[cfg(feature = "servo-backend")]
        if self.visible && self.backend.is_engine_animating() {
            wake = wake.min(self.last_frame + ENGINE_ANIMATION_FRAME);
        }
        #[cfg(feature = "capture")]
        if let Some(target) = self.live_capture_ready.or(self.live_capture_deadline) {
            if target <= Instant::now() && self.is_windowless() {
                // A window that isn't visible is never asked to paint.
                self.paint(event_loop);
                return;
            }
            wake = wake.min(target);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}
