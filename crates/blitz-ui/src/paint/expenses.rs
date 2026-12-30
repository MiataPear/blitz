//! The sample expenses page.

use femtovg::{Color, Renderer};

use crate::cursor::PageCursor;
use crate::expenses::{ExpensesPage, dollars};
use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::paint::Painter;
use crate::paint::cursors::grey;
use crate::scene::{BODY_TEXT, CAPTION_TEXT, ExpensesView, LABEL, PANEL_HEADING, PANEL_TITLE};
use crate::theme::mix;

// A website brings its own colours; this one is light, as most are.
const PAPER: Color = Color::white();
const INK: Color = grey(0.07);
const QUIET: Color = grey(0.38);
const RULE: Color = grey(0.85);
const TINT: Color = grey(0.96);
const MARKED: Color = grey(0.91);

impl<R: Renderer> Painter<'_, R> {
    pub(crate) fn expenses_page(&mut self, view: &ExpensesView, page: &ExpensesPage) {
        self.rect(self.scene.page, PAPER);
        let (x, top) = (view.content.x, view.divider);
        let narrow = view.submit.x <= x;
        let title_top = if narrow { top - 112.0 } else { top - 70.0 };
        let caption = "Brex · Expense drafts · Sample page";
        self.text(caption, CAPTION_TEXT, QUIET, x, title_top);
        let room = if narrow {
            view.content.w
        } else {
            view.export.x - x - 16.0
        };
        let title = self
            .ui
            .text
            .fit("Q4 travel and software receipts", PANEL_HEADING, room);
        self.text(&title, PANEL_HEADING, INK, x, title_top + 22.0);
        self.page_buttons(view, page);
        self.rect(Rect::new(x, view.divider, view.content.w, 1.0), RULE);

        let (matched, receipts) = page.receipts();
        let flagged = match page.flagged() {
            0 => "None yet".to_string(),
            n => format!("{n} over $400"),
        };
        let cards = [
            ("Total ready", dollars(page.total_cents())),
            ("Matched", format!("{matched} of {receipts}")),
            ("Flagged", flagged),
        ];
        for (rect, (label, value)) in view.cards.iter().zip(cards) {
            self.card(*rect, 10.0, TINT, RULE, 1.0);
            let pad = if narrow { 12.0 } else { 16.0 };
            let middle = rect.center().1;
            self.text(label, CAPTION_TEXT, QUIET, rect.x + pad, middle - 22.0);
            let style = if narrow { BODY_TEXT } else { PANEL_TITLE };
            self.text(&value, style, INK, rect.x + pad, middle + 1.0);
        }
        self.expenses_table(view, page);
    }

    fn page_buttons(&mut self, view: &ExpensesView, page: &ExpensesPage) {
        let label = if page.exported {
            "Exported"
        } else {
            "Export CSV"
        };
        let pressed = self.page_press("export");
        let fill = mix(PAPER, INK, 0.12 * pressed);
        self.card(view.export, 19.0, fill, grey(0.72), 1.0);
        let (cx, cy) = view.export.center();
        self.text_centered(label, BODY_TEXT, INK, cx, cy - 9.0);

        let (cx, cy) = view.submit.center();
        if page.submitted {
            self.shape(view.submit, 19.0, Corner::Round, MARKED);
            self.text_centered("Submitted", BODY_TEXT, INK, cx, cy - 9.0);
        } else {
            let fill = mix(INK, PAPER, 0.3 * self.page_press("submit"));
            self.shape(view.submit, 19.0, Corner::Round, fill);
            self.text_centered("Submit 12 expenses", BODY_TEXT, PAPER, cx, cy - 9.0);
        }
    }

    /// How far an agent is pressing `element` right now, in `0.0..=1.0`.
    fn page_press(&self, element: &str) -> f32 {
        let press = |c: &PageCursor| {
            let ring = c.click(self.now).filter(|_| c.element == element)?;
            Some(1.0 - ring)
        };
        self.ui.state.cursors.iter().find_map(press).unwrap_or(0.0)
    }

    fn expenses_table(&mut self, view: &ExpensesView, page: &ExpensesPage) {
        let table = view.table;
        self.card(table, 10.0, PAPER, RULE, 1.0);
        let head = Rect::new(table.x + 1.0, table.y + 1.0, table.w - 2.0, 38.0);
        self.shape_corners(head, [9.0, 9.0, 0.0, 0.0], Corner::Round, TINT);
        let names = ["Merchant", "Category", "Date", "Receipts", "Amount"];
        for (column, (rect, name)) in view.columns.iter().zip(names).enumerate() {
            self.page_cell(*rect, name, column == 4, QUIET);
        }
        let last = page.rows.len().saturating_sub(1);
        for (index, (cells, row)) in view.rows.iter().zip(&page.rows).enumerate() {
            let top = cells[0].y;
            if row.flagged {
                let marked = Rect::new(table.x + 1.0, top, table.w - 2.0, cells[0].h - 1.0);
                let low = if index == last { 9.0 } else { 0.0 };
                self.shape_corners(marked, [0.0, 0.0, low, low], Corner::Round, MARKED);
            }
            self.rect(Rect::new(table.x + 1.0, top, table.w - 2.0, 1.0), RULE);
            let receipts = row.receipts.to_string();
            let amount = dollars(row.cents);
            let values = [row.merchant, row.category, row.date, &receipts, &amount];
            for (column, (rect, value)) in cells.iter().zip(values).enumerate() {
                self.page_cell(*rect, value, column == 4, INK);
            }
            let after = |text: f32, cell: Rect| {
                Rect::new(cell.x + 16.0 + text + 6.0, cell.y + 12.0, 16.0, 16.0)
            };
            if row.matched {
                let place = after(self.ui.text.width(&receipts, LABEL), cells[3]);
                self.icon(Icon::CheckSmall, place, Some(INK));
            }
            if row.flagged {
                let name = self.ui.text.width(row.merchant, LABEL);
                self.icon(Icon::Flag, after(name, cells[0]), Some(INK));
            }
        }
    }

    fn page_cell(&mut self, rect: Rect, value: &str, right: bool, color: Color) {
        if rect.w <= 0.0 {
            return;
        }
        let value = self.ui.text.fit(value, LABEL, rect.w - 32.0);
        let x = if right {
            rect.right() - 16.0 - self.ui.text.width(&value, LABEL)
        } else {
            rect.x + 16.0
        };
        self.text(&value, LABEL, color, x, rect.y + 12.0);
    }
}
