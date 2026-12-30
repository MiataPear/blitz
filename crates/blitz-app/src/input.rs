//! Translates `winit` input, cursors, and clipboard operations into Servo embedding types.

use std::sync::Mutex;

use blitz_runtime::blitz_engine::PageCursor;
use blitz_runtime::blitz_engine::servo::{
    ClipboardAction, ClipboardDelegate, Code, CompositionEvent, CompositionState, DevicePoint,
    ImeEvent, InputEvent, Key as ServoKey, KeyState, KeyboardEvent, Location,
    Modifiers as ServoModifiers, MouseButton as ServoMouseButton, MouseButtonAction,
    MouseButtonEvent, MouseMoveEvent, NamedKey as ServoNamedKey, StringRequest, WebView,
    WheelDelta, WheelEvent, WheelMode,
};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta};
use winit::keyboard::{Key, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey};
use winit::window::CursorIcon;

/// System clipboard bridge backed by `arboard` for Copy/Cut/Paste inside Servo web pages.
pub struct ArboardClipboardDelegate {
    clipboard: Mutex<Option<arboard::Clipboard>>,
}

impl Default for ArboardClipboardDelegate {
    fn default() -> Self {
        Self {
            clipboard: Mutex::new(None),
        }
    }
}

impl ArboardClipboardDelegate {
    fn with_clipboard<T>(&self, op: impl FnOnce(&mut arboard::Clipboard) -> T) -> Option<T> {
        let mut guard = self.clipboard.lock().ok()?;
        if guard.is_none() {
            *guard = arboard::Clipboard::new().ok();
        }
        guard.as_mut().map(op)
    }
}

impl ClipboardDelegate for ArboardClipboardDelegate {
    fn clear(&self, _webview: WebView) {
        let _ = self.with_clipboard(arboard::Clipboard::clear);
    }

    fn get_text(&self, _webview: WebView, request: StringRequest) {
        match self.with_clipboard(arboard::Clipboard::get_text) {
            Some(Ok(text)) => request.success(text),
            _ => request.failure("clipboard unavailable".to_string()),
        }
    }

    fn set_text(&self, _webview: WebView, new_contents: String) {
        let _ = self.with_clipboard(|clip| clip.set_text(new_contents));
    }
}

#[must_use]
pub const fn map_page_cursor(cursor: PageCursor) -> CursorIcon {
    match cursor {
        PageCursor::Default => CursorIcon::Default,
        PageCursor::Pointer => CursorIcon::Pointer,
        PageCursor::Text => CursorIcon::Text,
        PageCursor::Wait => CursorIcon::Wait,
        PageCursor::Crosshair => CursorIcon::Crosshair,
        PageCursor::Move => CursorIcon::Move,
        PageCursor::NotAllowed => CursorIcon::NotAllowed,
        PageCursor::Grab => CursorIcon::Grab,
        PageCursor::Grabbing => CursorIcon::Grabbing,
        PageCursor::ResizeEW => CursorIcon::EwResize,
        PageCursor::ResizeNS => CursorIcon::NsResize,
        PageCursor::ResizeNESW => CursorIcon::NeswResize,
        PageCursor::ResizeNWSE => CursorIcon::NwseResize,
    }
}

#[must_use]
pub fn mouse_move(x_phys: f32, y_phys: f32) -> InputEvent {
    InputEvent::MouseMove(MouseMoveEvent::new(DevicePoint::new(x_phys, y_phys).into()))
}

#[must_use]
pub fn mouse_button(
    button: MouseButton,
    state: ElementState,
    x_phys: f32,
    y_phys: f32,
) -> InputEvent {
    let mapped = match button {
        MouseButton::Left => ServoMouseButton::Primary,
        MouseButton::Right => ServoMouseButton::Secondary,
        MouseButton::Middle => ServoMouseButton::Auxiliary,
        MouseButton::Back => ServoMouseButton::Back,
        MouseButton::Forward => ServoMouseButton::Forward,
        MouseButton::Other(n) => ServoMouseButton::Other(n),
    };
    let action = match state {
        ElementState::Pressed => MouseButtonAction::Down,
        ElementState::Released => MouseButtonAction::Up,
    };
    InputEvent::MouseButton(MouseButtonEvent::new(
        action,
        mapped,
        DevicePoint::new(x_phys, y_phys).into(),
    ))
}

#[must_use]
pub fn wheel(
    delta: MouseScrollDelta,
    x_phys: f32,
    y_phys: f32,
    modifiers: ModifiersState,
) -> InputEvent {
    let (dx, dy, mode) = match delta {
        MouseScrollDelta::LineDelta(x, y) => (
            f64::from(x) * 76.0,
            f64::from(y) * 76.0,
            WheelMode::DeltaLine,
        ),
        MouseScrollDelta::PixelDelta(pos) => (pos.x, pos.y, WheelMode::DeltaPixel),
    };
    InputEvent::Wheel(WheelEvent::new(
        WheelDelta {
            x: dx,
            y: dy,
            z: 0.0,
            mode,
        },
        DevicePoint::new(x_phys, y_phys).into(),
        servo_modifiers(modifiers),
    ))
}

#[must_use]
pub fn ime_preedit(text: &str) -> InputEvent {
    let state = if text.is_empty() {
        CompositionState::End
    } else {
        CompositionState::Update
    };
    InputEvent::Ime(ImeEvent::Composition(CompositionEvent {
        state,
        data: text.to_string(),
    }))
}

#[must_use]
pub fn ime_commit(text: &str) -> InputEvent {
    InputEvent::Ime(ImeEvent::Commit(text.to_string()))
}

/// Map standard Copy/Cut/Paste shortcuts to Servo editing actions when page content has focus.
#[must_use]
pub fn clipboard_shortcut(event: &KeyEvent, modifiers: ModifiersState) -> Option<InputEvent> {
    if event.state != ElementState::Pressed {
        return None;
    }
    let primary = if cfg!(target_os = "macos") {
        modifiers.super_key() && !modifiers.alt_key() && !modifiers.control_key()
    } else {
        modifiers.control_key() && !modifiers.alt_key() && !modifiers.super_key()
    };
    if !primary {
        return None;
    }
    let ch = match &event.logical_key {
        Key::Character(s) => s.chars().next().map(|c| c.to_ascii_lowercase()),
        _ => None,
    };
    match ch {
        Some('c') => Some(InputEvent::EditingAction(ClipboardAction::Copy)),
        Some('x') => Some(InputEvent::EditingAction(ClipboardAction::Cut)),
        Some('v') => Some(InputEvent::EditingAction(ClipboardAction::Paste)),
        _ => None,
    }
}

#[must_use]
pub fn keyboard(event: &KeyEvent, modifiers: ModifiersState) -> InputEvent {
    let state = match event.state {
        ElementState::Pressed => KeyState::Down,
        ElementState::Released => KeyState::Up,
    };
    let key = map_key(&event.logical_key);
    let code = map_code(event.physical_key);
    let location = match event.location {
        KeyLocation::Left => Location::Left,
        KeyLocation::Right => Location::Right,
        KeyLocation::Numpad => Location::Numpad,
        KeyLocation::Standard => Location::Standard,
    };
    InputEvent::Keyboard(KeyboardEvent::new_without_event(
        state,
        key,
        code,
        location,
        servo_modifiers(modifiers),
        event.repeat,
        false,
    ))
}

fn servo_modifiers(m: ModifiersState) -> ServoModifiers {
    let mut out = ServoModifiers::empty();
    if m.shift_key() {
        out |= ServoModifiers::SHIFT;
    }
    if m.control_key() {
        out |= ServoModifiers::CONTROL;
    }
    if m.alt_key() {
        out |= ServoModifiers::ALT;
    }
    if m.super_key() {
        out |= ServoModifiers::META;
    }
    out
}

fn map_key(key: &Key) -> ServoKey {
    match key {
        Key::Character(text) => ServoKey::Character(text.to_string()),
        Key::Named(named) => ServoKey::Named(match named {
            NamedKey::Enter => ServoNamedKey::Enter,
            NamedKey::Tab => ServoNamedKey::Tab,
            NamedKey::Space => return ServoKey::Character(" ".to_string()),
            NamedKey::Backspace => ServoNamedKey::Backspace,
            NamedKey::Delete => ServoNamedKey::Delete,
            NamedKey::Escape => ServoNamedKey::Escape,
            NamedKey::ArrowDown => ServoNamedKey::ArrowDown,
            NamedKey::ArrowLeft => ServoNamedKey::ArrowLeft,
            NamedKey::ArrowRight => ServoNamedKey::ArrowRight,
            NamedKey::ArrowUp => ServoNamedKey::ArrowUp,
            NamedKey::End => ServoNamedKey::End,
            NamedKey::Home => ServoNamedKey::Home,
            NamedKey::PageDown => ServoNamedKey::PageDown,
            NamedKey::PageUp => ServoNamedKey::PageUp,
            NamedKey::Shift => ServoNamedKey::Shift,
            NamedKey::Control => ServoNamedKey::Control,
            NamedKey::Alt => ServoNamedKey::Alt,
            NamedKey::AltGraph => ServoNamedKey::AltGraph,
            NamedKey::Super => ServoNamedKey::Meta,
            NamedKey::CapsLock => ServoNamedKey::CapsLock,
            NamedKey::NumLock => ServoNamedKey::NumLock,
            NamedKey::Fn => ServoNamedKey::Fn,
            NamedKey::F1 => ServoNamedKey::F1,
            NamedKey::F2 => ServoNamedKey::F2,
            NamedKey::F3 => ServoNamedKey::F3,
            NamedKey::F4 => ServoNamedKey::F4,
            NamedKey::F5 => ServoNamedKey::F5,
            NamedKey::F6 => ServoNamedKey::F6,
            NamedKey::F7 => ServoNamedKey::F7,
            NamedKey::F8 => ServoNamedKey::F8,
            NamedKey::F9 => ServoNamedKey::F9,
            NamedKey::F10 => ServoNamedKey::F10,
            NamedKey::F11 => ServoNamedKey::F11,
            NamedKey::F12 => ServoNamedKey::F12,
            _ => ServoNamedKey::Unidentified,
        }),
        _ => ServoKey::Named(ServoNamedKey::Unidentified),
    }
}

const fn map_code(physical: PhysicalKey) -> Code {
    let PhysicalKey::Code(code) = physical else {
        return Code::Unidentified;
    };
    match code {
        KeyCode::KeyA => Code::KeyA,
        KeyCode::KeyB => Code::KeyB,
        KeyCode::KeyC => Code::KeyC,
        KeyCode::KeyD => Code::KeyD,
        KeyCode::KeyE => Code::KeyE,
        KeyCode::KeyF => Code::KeyF,
        KeyCode::KeyG => Code::KeyG,
        KeyCode::KeyH => Code::KeyH,
        KeyCode::KeyI => Code::KeyI,
        KeyCode::KeyJ => Code::KeyJ,
        KeyCode::KeyK => Code::KeyK,
        KeyCode::KeyL => Code::KeyL,
        KeyCode::KeyM => Code::KeyM,
        KeyCode::KeyN => Code::KeyN,
        KeyCode::KeyO => Code::KeyO,
        KeyCode::KeyP => Code::KeyP,
        KeyCode::KeyQ => Code::KeyQ,
        KeyCode::KeyR => Code::KeyR,
        KeyCode::KeyS => Code::KeyS,
        KeyCode::KeyT => Code::KeyT,
        KeyCode::KeyU => Code::KeyU,
        KeyCode::KeyV => Code::KeyV,
        KeyCode::KeyW => Code::KeyW,
        KeyCode::KeyX => Code::KeyX,
        KeyCode::KeyY => Code::KeyY,
        KeyCode::KeyZ => Code::KeyZ,
        KeyCode::Digit0 => Code::Digit0,
        KeyCode::Digit1 => Code::Digit1,
        KeyCode::Digit2 => Code::Digit2,
        KeyCode::Digit3 => Code::Digit3,
        KeyCode::Digit4 => Code::Digit4,
        KeyCode::Digit5 => Code::Digit5,
        KeyCode::Digit6 => Code::Digit6,
        KeyCode::Digit7 => Code::Digit7,
        KeyCode::Digit8 => Code::Digit8,
        KeyCode::Digit9 => Code::Digit9,
        KeyCode::Enter => Code::Enter,
        KeyCode::Escape => Code::Escape,
        KeyCode::Backspace => Code::Backspace,
        KeyCode::Tab => Code::Tab,
        KeyCode::Space => Code::Space,
        KeyCode::Minus => Code::Minus,
        KeyCode::Equal => Code::Equal,
        KeyCode::BracketLeft => Code::BracketLeft,
        KeyCode::BracketRight => Code::BracketRight,
        KeyCode::Backslash => Code::Backslash,
        KeyCode::Semicolon => Code::Semicolon,
        KeyCode::Quote => Code::Quote,
        KeyCode::Backquote => Code::Backquote,
        KeyCode::Comma => Code::Comma,
        KeyCode::Period => Code::Period,
        KeyCode::Slash => Code::Slash,
        KeyCode::Delete => Code::Delete,
        KeyCode::Home => Code::Home,
        KeyCode::End => Code::End,
        KeyCode::PageUp => Code::PageUp,
        KeyCode::PageDown => Code::PageDown,
        KeyCode::ArrowLeft => Code::ArrowLeft,
        KeyCode::ArrowRight => Code::ArrowRight,
        KeyCode::ArrowUp => Code::ArrowUp,
        KeyCode::ArrowDown => Code::ArrowDown,
        KeyCode::ShiftLeft => Code::ShiftLeft,
        KeyCode::ShiftRight => Code::ShiftRight,
        KeyCode::ControlLeft => Code::ControlLeft,
        KeyCode::ControlRight => Code::ControlRight,
        KeyCode::AltLeft => Code::AltLeft,
        KeyCode::AltRight => Code::AltRight,
        KeyCode::SuperLeft => Code::MetaLeft,
        KeyCode::SuperRight => Code::MetaRight,
        _ => Code::Unidentified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_keys_map_to_named_servo_keys() {
        let cases = [
            (NamedKey::Shift, ServoNamedKey::Shift),
            (NamedKey::Control, ServoNamedKey::Control),
            (NamedKey::Alt, ServoNamedKey::Alt),
            (NamedKey::AltGraph, ServoNamedKey::AltGraph),
            (NamedKey::Super, ServoNamedKey::Meta),
            (NamedKey::CapsLock, ServoNamedKey::CapsLock),
            (NamedKey::NumLock, ServoNamedKey::NumLock),
            (NamedKey::Fn, ServoNamedKey::Fn),
        ];
        for (winit_key, expected) in cases {
            assert_eq!(
                map_key(&Key::Named(winit_key)),
                ServoKey::Named(expected),
                "unexpected mapping for {winit_key:?}"
            );
        }
    }
}
