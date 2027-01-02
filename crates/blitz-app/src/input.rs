//! What people do to a web page, in the same words for every engine.

use blitz_runtime::blitz_engine::PageCursor;
#[cfg(servo)]
use blitz_runtime::blitz_engine::servo::InputEvent;
#[cfg(webview2)]
use blitz_runtime::blitz_engine::{MouseButton as PageMouseButton, MouseInput};
use winit::event::{ElementState, MouseButton, MouseScrollDelta};
#[cfg(servo)]
use winit::keyboard::ModifiersState;
use winit::window::CursorIcon;

/// Something that a person does to a page. Places are in physical pixels from its top left.
#[derive(Debug)]
pub enum PageInput {
    Move {
        at: (f32, f32),
    },
    Leave,
    Button {
        button: MouseButton,
        state: ElementState,
        at: (f32, f32),
    },
    Wheel {
        delta: MouseScrollDelta,
        at: (f32, f32),
        /// `WebView2` looks at the keyboard itself.
        #[cfg(servo)]
        modifiers: ModifiersState,
    },
    /// Keys and text. `WebView2`'s pages have the keyboard themselves.
    #[cfg(servo)]
    Servo(InputEvent),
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

/// What the mouse does, for `WebView2`. Keys go to its pages by themselves.
#[cfg(webview2)]
#[must_use]
#[allow(clippy::needless_pass_by_value)] // It is the last to need it.
pub fn for_webview2(input: PageInput) -> Option<(MouseInput, (f32, f32))> {
    Some(match input {
        PageInput::Move { at } => (MouseInput::Move, at),
        PageInput::Leave => (MouseInput::Leave, (0.0, 0.0)),
        PageInput::Button { button, state, at } => {
            let button = match button {
                MouseButton::Left => PageMouseButton::Left,
                MouseButton::Right => PageMouseButton::Right,
                MouseButton::Middle => PageMouseButton::Middle,
                MouseButton::Back => PageMouseButton::Back,
                MouseButton::Forward => PageMouseButton::Forward,
                MouseButton::Other(_) => return None,
            };
            let input = match state {
                ElementState::Pressed => MouseInput::Press(button),
                ElementState::Released => MouseInput::Release(button),
            };
            (input, at)
        }
        PageInput::Wheel { delta, at, .. } => {
            // Windows counts 120 for a notch.
            let (x, y) = match delta {
                MouseScrollDelta::LineDelta(x, y) => (
                    (f64::from(x) * 120.0).round() as i32,
                    (f64::from(y) * 120.0).round() as i32,
                ),
                MouseScrollDelta::PixelDelta(by) => (by.x.round() as i32, by.y.round() as i32),
            };
            let input = if y == 0 {
                MouseInput::WheelSideways(-x)
            } else {
                MouseInput::Wheel(y)
            };
            (input, at)
        }
        #[cfg(servo)]
        PageInput::Servo(_) => return None,
    })
}
