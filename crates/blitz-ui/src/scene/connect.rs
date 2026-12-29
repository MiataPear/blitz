//! Layout of the form that connects a model.

use accesskit::Role;

use super::ai::{TextBlock, block};
use super::{AiPanel, BODY_TEXT, CAPTION_TEXT, Scene, Target};
use crate::chat::ConnectStatus;
use crate::geometry::Rect;
use crate::model::UiModel;
use crate::state::UiState;
use crate::text::TextEngine;

const FIELD: f32 = 44.0;
const FIELD_GAP: f32 = 8.0;
const LINE: f32 = 18.0;
/// Lines kept free for the status, so the form does not move when it changes.
const STATUS_LINES: usize = 3;

/// One labelled field.
#[derive(Debug, Clone)]
pub struct ConnectField {
    pub target: Target,
    pub rect: Rect,
    pub label: &'static str,
    pub placeholder: &'static str,
}

/// The connect form's positions.
#[derive(Debug, Clone)]
pub struct ConnectView {
    pub fields: [ConnectField; 3],
    /// Missing while a connection is being checked.
    pub connect: Option<Rect>,
    pub cancel: Option<Rect>,
    pub status: TextBlock,
    pub checking: bool,
}

/// Space for the labels, so the fields' text lines up.
pub(super) const LABEL_WIDTH: f32 = 82.0;

impl ConnectView {
    /// Stack the form up from `bottom`.
    pub(super) fn build(
        (x, bottom, w): (f32, f32, f32),
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) -> Self {
        let form = &state.connect;
        let checking = form.is_checking();
        let status = match &form.status {
            ConnectStatus::Idle => "Connect sends one short test message to your endpoint.",
            ConnectStatus::Checking => "Checking the connection",
            ConnectStatus::Failed(why) => why,
        };
        let indent = if checking { 26.0 } else { 0.0 };
        let mut status = block(text, status, CAPTION_TEXT, (x + indent, 0.0, w - indent));
        status.top = bottom - status.lines.len().max(STATUS_LINES) as f32 * LINE;

        let buttons = status.top - 8.0 - FIELD;
        let button = |text: &mut TextEngine, label, x| {
            let w = (text.width(label, BODY_TEXT) + 36.0).ceil();
            Rect::new(x, buttons, w, FIELD)
        };
        let connect = (!checking).then(|| button(text, "Connect", x));
        let after = connect.map_or(x, |rect| rect.right() + 8.0);
        let cancel = (checking || form.editing).then(|| button(text, "Cancel", after));

        let keeps_key = form.editing && model.assistant.as_ref().is_some_and(|i| i.has_key);
        let fields = [
            (
                Target::ConnectAddress,
                "Address",
                "https://api.example.com/v1",
            ),
            (
                Target::ConnectKey,
                "API key",
                if keeps_key {
                    "Saved. Type to replace it"
                } else {
                    "Leave empty if it needs none"
                },
            ),
            (Target::ConnectModel, "Model", "As your endpoint names it"),
        ];
        let top = buttons - 10.0 - 3.0 * FIELD - 2.0 * FIELD_GAP;
        let mut row = 0.0;
        let fields = fields.map(|(target, label, placeholder)| {
            let rect = Rect::new(x, top + row * (FIELD + FIELD_GAP), w, FIELD);
            row += 1.0;
            ConnectField {
                target,
                rect,
                label,
                placeholder,
            }
        });
        Self {
            fields,
            connect,
            cancel,
            status,
            checking,
        }
    }

    pub(super) const fn top(&self) -> f32 {
        self.fields[0].rect.y
    }
}

impl Scene {
    pub(super) fn add_connect_regions(&mut self, panel: &AiPanel) {
        let Some(view) = &panel.connect else {
            return;
        };
        for field in &view.fields {
            let role = if field.target == Target::ConnectKey {
                Role::PasswordInput
            } else {
                Role::TextInput
            };
            self.add(field.target, field.rect, role, field.label);
            self.set_last(!view.checking, None);
        }
        if let Some(rect) = view.connect {
            self.add(Target::Connect, rect, Role::Button, "Connect");
        }
        if let Some(rect) = view.cancel {
            self.add(Target::ConnectCancel, rect, Role::Button, "Cancel");
        }
    }
}
