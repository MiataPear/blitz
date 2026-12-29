//! Layout of the sample expenses page.

use blitz_runtime::blitz_core::TabId;

use crate::expenses::ExpensesPage;
use crate::geometry::Rect;
use crate::scene::BODY_TEXT;
use crate::text::TextEngine;

/// Narrower pages drop the category and date columns and put the buttons under the title.
const NARROW: f32 = 620.0;
const ROW: f32 = 40.0;
/// Columns: merchant, category, date, receipts, amount.
const WIDE_COLUMNS: [f32; 5] = [0.32, 0.23, 0.14, 0.13, 0.18];
const NARROW_COLUMNS: [f32; 5] = [0.48, 0.0, 0.0, 0.24, 0.28];

#[derive(Debug, Clone)]
pub struct ExpensesView {
    pub tab: TabId,
    /// Part of the page Bolt's panel does not cover.
    pub visible: Rect,
    /// Left and right edges of the content.
    pub content: Rect,
    pub export: Rect,
    pub submit: Rect,
    pub divider: f32,
    /// Total, receipts matched, flagged.
    pub cards: [Rect; 3],
    pub table: Rect,
    pub columns: [Rect; 5],
    pub rows: Vec<[Rect; 5]>,
}

impl ExpensesView {
    pub(super) fn build(
        tab: TabId,
        visible: Rect,
        page: &ExpensesPage,
        text: &mut TextEngine,
    ) -> Self {
        let margin = (visible.w * 0.07).clamp(20.0, 64.0);
        let w = (visible.w - 2.0 * margin).clamp(0.0, 1040.0);
        let x = visible.x + (visible.w - w) / 2.0;
        let narrow = w < NARROW;
        let content = Rect::new(x, visible.y, w, visible.h);

        let mut top = visible.y + if narrow { 24.0 } else { 40.0 };
        let button =
            |label: &str, text: &mut TextEngine| text.width(label, BODY_TEXT).ceil() + 36.0;
        let submit_w = button("Submit 12 expenses", text);
        let export_w = button("Export CSV", text);
        let (submit, export);
        if narrow {
            submit = Rect::new(x, top + 58.0, submit_w, 38.0);
            export = Rect::new(submit.right() + 8.0, submit.y, export_w, 38.0);
            top += 112.0;
        } else {
            submit = Rect::new(x + w - submit_w, top + 6.0, submit_w, 40.0);
            export = Rect::new(submit.x - 8.0 - export_w, submit.y, export_w, 40.0);
            top += 70.0;
        }
        let divider = top;
        top += if narrow { 16.0 } else { 28.0 };

        let gap = if narrow { 8.0 } else { 16.0 };
        let card_w = (w - 2.0 * gap) / 3.0;
        let card_h = if narrow { 62.0 } else { 78.0 };
        let cards =
            [0.0, 1.0, 2.0].map(|n: f32| Rect::new(x + n * (card_w + gap), top, card_w, card_h));
        top += card_h + if narrow { 16.0 } else { 24.0 };

        let shares = if narrow { NARROW_COLUMNS } else { WIDE_COLUMNS };
        let cells = |y: f32| {
            let mut left = x;
            shares.map(|share| {
                let cell = Rect::new(left, y, share * w, ROW);
                left += cell.w;
                cell
            })
        };
        let columns = cells(top);
        let rows: Vec<_> = (1_u8..)
            .take(page.rows.len())
            .map(|n| cells(top + f32::from(n) * ROW))
            .collect();
        let table = Rect::new(x, top, w, ROW * (rows.len() + 1) as f32);
        Self {
            tab,
            visible,
            content,
            export,
            submit,
            divider,
            cards,
            table,
            columns,
            rows,
        }
    }

    /// Where an element is. `amount:1` is the amount in the second row.
    #[must_use]
    pub fn element(&self, name: &str) -> Option<Rect> {
        match name {
            "export" => return Some(self.export),
            "submit" => return Some(self.submit),
            "total" => return Some(self.cards[0]),
            _ => {}
        }
        let (column, row) = name.split_once(':')?;
        let cells = self.rows.get(row.parse::<usize>().ok()?)?;
        let cell = match column {
            "category" => cells[1],
            "receipts" => cells[3],
            "amount" => cells[4],
            _ => return None,
        };
        // Columns hidden on a narrow page fold into the merchant.
        Some(if cell.w > 0.0 { cell } else { cells[0] })
    }
}
