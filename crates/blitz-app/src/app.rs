//! Window event loop: translates winit events for the interface and runs what it asks for.

use std::error::Error;
use std::time::{Duration, Instant};

use accesskit::{Action, ActionRequest};
use accesskit_winit::Adapter;
use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_adblock::FilterUpdate;
use blitz_runtime::blitz_engine::ViewportRect;
use blitz_ui::{
    Artwork, Key as UiKey, MIN_WINDOW, Modifiers, Ui, UiCommand, WindowCommand, access_tree,
    target_for_node,
};
use chrono::Timelike;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

use crate::backend::Backend;
use crate::gl::Gpu;

/// Width of the invisible resize border, since the window draws its own frame.
const RESIZE_BORDER: f32 = 5.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(450);
const DOUBLE_CLICK_DISTANCE: f32 = 4.0;

/// Messages delivered to the event loop from other threads.
#[derive(Debug)]
pub enum UserEvent {
    Access(accesskit_winit::Event),
    Filters(FilterUpdate),
}

impl From<accesskit_winit::Event> for UserEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Access(event)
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
pub struct App {
    backend: Backend,
    ui: Ui,
    proxy: EventLoopProxy<UserEvent>,
    shell: Option<Shell>,
    clipboard: Option<arboard::Clipboard>,
    modifiers: ModifiersState,
    pointer: (f32, f32),
    clicks: Option<Clicks>,
    last_frame: Instant,
    next_minute: Instant,
    visible: bool,
    viewport: Option<ViewportRect>,
    error: Option<Box<dyn Error>>,
    #[cfg(feature = "capture")]
    pub capture: Option<crate::capture::Capture>,
}

impl App {
    pub fn new(backend: Backend, proxy: EventLoopProxy<UserEvent>) -> Self {
        let now = Instant::now();
        let mut app = Self {
            backend,
            ui: Ui::new(),
            proxy,
            shell: None,
            clipboard: None,
            modifiers: ModifiersState::empty(),
            pointer: (-1.0, -1.0),
            clicks: None,
            last_frame: now,
            next_minute: now,
            visible: true,
            viewport: None,
            error: None,
            #[cfg(feature = "capture")]
            capture: None,
        };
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

    /// Once a minute: update the clock and let the backend hibernate idle tabs.
    fn tick_minute(&mut self, now: Instant) {
        let time = chrono::Local::now();
        self.backend.model.clock = format!("{:02}:{:02}", time.hour(), time.minute());
        let left = 60 - u64::from(time.second().min(59));
        self.next_minute = now + Duration::from_secs(left);
        self.backend.dispatch(BrowserCommand::TickHibernation);
    }

    /// Lay out again, tell the engine and screen readers what moved, and schedule a repaint.
    fn refresh(&mut self) {
        let scale = self.scale();
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let model = &self.backend.model;
        let (width, height) = (size.width as f32 / scale, size.height as f32 / scale);
        self.ui.layout(width, height, model);

        let ui = &self.ui;
        shell
            .access
            .update_if_active(|| access_tree(ui, model, f64::from(scale)));
        let cursor = if self.ui.wants_text_cursor() {
            CursorIcon::Text
        } else {
            CursorIcon::Default
        };
        shell.window.set_cursor(cursor);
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
        let canvas = &mut shell.gpu.canvas;
        canvas.set_size(size.width, size.height, scale);
        self.ui
            .paint(canvas, &mut shell.artwork, &self.backend.model, scale, now);
        canvas.flush();
        self.last_frame = now;

        #[cfg(feature = "capture")]
        if let Some(capture) = &self.capture
            && let Some(result) = capture.save(&mut shell.gpu.canvas)
        {
            self.error = result.err();
            event_loop.exit();
            return;
        }

        shell.window.pre_present_notify();
        if let Err(error) = shell.gpu.present() {
            self.error = Some(error.into());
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
                UiCommand::ShowBookmarksBar(show) => self.backend.show_bookmarks_bar(show),
            }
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

    fn pointer_moved(&mut self, position: PhysicalPosition<f64>) {
        let scale = f64::from(self.scale());
        self.pointer = ((position.x / scale) as f32, (position.y / scale) as f32);
        let (x, y) = self.pointer;
        let changed = self.ui.pointer_moved(x, y, Instant::now());
        let Some(shell) = &self.shell else {
            return;
        };
        let cursor = match self.resize_direction() {
            Some(direction) => direction.into(),
            None if self.ui.wants_text_cursor() => CursorIcon::Text,
            None => CursorIcon::Default,
        };
        shell.window.set_cursor(cursor);
        if changed {
            shell.window.request_redraw();
        }
    }

    fn pointer_pressed(&mut self, event_loop: &ActiveEventLoop) {
        if let (Some(direction), Some(shell)) = (self.resize_direction(), &self.shell) {
            let _ = shell.window.drag_resize_window(direction);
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
    }

    fn key_pressed(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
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
        let key = ui_key(event, shortcut);

        if shortcut && key == Some(UiKey::Char('v')) {
            if let Some(Ok(text)) = self.clipboard().map(arboard::Clipboard::get_text) {
                self.ui.text_input(&text, &self.backend.model, now);
            }
            self.refresh();
            return;
        }
        let commands = key.map_or_else(Vec::new, |key| {
            self.ui.key(key, mods, &self.backend.model, now)
        });
        let types_text = !shortcut && !matches!(key, Some(k) if k != UiKey::Space);
        if commands.is_empty()
            && types_text
            && let Some(text) = &event.text
        {
            self.ui.text_input(text, &self.backend.model, now);
        }
        self.run(commands, event_loop);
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
            NamedKey::Home => Some(UiKey::Home),
            NamedKey::End => Some(UiKey::End),
            NamedKey::F5 => Some(UiKey::F5),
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
            } else if let Some(shell) = &self.shell {
                shell.window.request_redraw();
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
                self.backend.model.maximized = window.is_maximized();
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
                self.refresh();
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
        let event = match event {
            UserEvent::Access(event) => event,
            UserEvent::Filters(update) => {
                self.backend.apply_filter_update(update);
                self.refresh();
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
            WindowEvent::ScaleFactorChanged { .. } => self.refresh(),
            WindowEvent::RedrawRequested => self.paint(event_loop),
            WindowEvent::Focused(focused) => {
                self.ui.window_focus(focused, now);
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
                shell.window.request_redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => self.pointer_pressed(event_loop),
                (MouseButton::Left, ElementState::Released) => {
                    let commands = self.ui.pointer_up(&self.backend.model, now);
                    self.run(commands, event_loop);
                }
                (MouseButton::Middle, ElementState::Released) => {
                    let commands = self.ui.middle_click(&self.backend.model);
                    self.run(commands, event_loop);
                }
                _ => {}
            },
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => self.key_pressed(&event, event_loop),
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                self.ui.preedit(&text, now);
                self.refresh();
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                self.ui.text_input(&text, &self.backend.model, now);
                self.refresh();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let mut wake = self.next_minute;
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
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}
