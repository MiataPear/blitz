//! The form that connects a model.

use femtovg::Renderer;

use crate::chat::ConnectStatus;
use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::paint::Painter;
use crate::scene::{BODY_TEXT, CAPTION_TEXT, ConnectView, LABEL, Target};
use crate::theme;

impl<R: Renderer> Painter<'_, R> {
    pub(crate) fn connect_form(&mut self, view: &ConnectView) {
        for field in &view.fields {
            let rect = field.rect;
            let fill = if view.checking {
                theme::SURFACE_PANEL
            } else {
                theme::SURFACE_TOOLBAR
            };
            self.shape(rect, theme::RADIUS_ROW, Corner::Round, fill);
            if self.ui.editing() == Some(field.target) && !view.checking {
                let radius = theme::RADIUS_ROW;
                self.border(rect, radius, Corner::Round, theme::ACCENT_MAIN, 2.0);
            }
            let (x, top) = (rect.x + 14.0, rect.y + 14.0);
            self.text(field.label, LABEL, theme::TEXT_SECONDARY, x, top);
            self.single_line_field(field.target, field.placeholder, rect.y + 13.0, 18.0);
        }
        if let Some(rect) = view.connect {
            self.primary_button(Target::Connect, rect, "Connect");
        }
        if let Some(rect) = view.cancel {
            let color = if self.hovered(Target::ConnectCancel) {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_SECONDARY
            };
            let (cx, top) = (rect.center().0, rect.y + 13.0);
            self.text_centered("Cancel", BODY_TEXT, color, cx, top);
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
