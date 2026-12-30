//! The form that connects a model.

use crate::chat::ConnectStatus;
use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::paint::Painter;
use crate::scene::{BODY_TEXT, CAPTION_TEXT, ConnectView, FormField, LABEL, Target, form_text};
use crate::theme;

impl Painter<'_> {
    /// A field with its label inside.
    pub(crate) fn form_field(&mut self, field: &FormField, enabled: bool) {
        let rect = field.rect;
        let fill = if enabled {
            theme::SURFACE_TOOLBAR
        } else {
            theme::SURFACE_PANEL
        };
        self.shape(rect, theme::RADIUS_ROW, Corner::Round, fill);
        if self.ui.editing() == Some(field.target) && enabled {
            let radius = theme::RADIUS_ROW;
            self.border(rect, radius, Corner::Round, theme::ACCENT_MAIN, 2.0);
        }
        let (x, top) = (rect.x + 14.0, rect.y + 14.0);
        self.text(field.label, LABEL, theme::TEXT_SECONDARY, x, top);
        let place = form_text(rect);
        self.field_line(
            field.target,
            field.placeholder,
            place,
            (rect.y + 13.0, 18.0),
        );
    }

    /// A button that is only text.
    pub(crate) fn quiet_button(&mut self, target: Target, rect: Rect, label: &str) {
        let color = if self.hovered(target) {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        let (cx, top) = (rect.center().0, rect.y + 13.0);
        self.text_centered(label, BODY_TEXT, color, cx, top);
    }

    pub(crate) fn connect_form(&mut self, view: &ConnectView) {
        for field in &view.fields {
            self.form_field(field, !view.checking);
        }
        if let Some(rect) = view.connect {
            self.primary_button(Target::Connect, rect, "Connect");
        }
        if let Some(rect) = view.cancel {
            self.quiet_button(Target::ConnectCancel, rect, "Cancel");
        }
        if view.checking {
            let place = Rect::new(view.status.x - 26.0, view.status.top + 1.0, 16.0, 16.0);
            let angle = self.spinner_angle();
            self.icon_rotated(Icon::Loading, place, angle, Some(theme::TEXT_SECONDARY));
        }
        let failed = matches!(self.ui.state.connect.status, ConnectStatus::Failed(_));
        let color = if failed {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        self.text_block(&view.status, CAPTION_TEXT, color, 18.0);
    }
}
