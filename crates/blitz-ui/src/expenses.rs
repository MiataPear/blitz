//! A sample expenses page for Bolt's agents to work on until the engine shows real ones.

/// Address of the sample page. `.example` never belongs to anyone.
pub const EXPENSES_URL: &str = "https://dashboard.brex.example/expenses/drafts";

/// One merchant on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expense {
    pub merchant: &'static str,
    pub category: &'static str,
    pub date: &'static str,
    pub receipts: u32,
    pub cents: u32,
    pub matched: bool,
    pub flagged: bool,
}

/// What the sample page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpensesPage {
    pub rows: Vec<Expense>,
    pub exported: bool,
    pub submitted: bool,
}

impl Default for ExpensesPage {
    fn default() -> Self {
        let row = |merchant, category, date, receipts, cents| Expense {
            merchant,
            category,
            date,
            receipts,
            cents,
            matched: false,
            flagged: false,
        };
        Self {
            rows: vec![
                row("Linear Orbit", "Software", "Dec 22", 2, 12_800),
                row("United Airlines", "Travel", "Dec 19", 1, 41_250),
                row("Cloudflare", "Infrastructure", "Dec 18", 3, 21_000),
                row("Blue Bottle Coffee", "Team meals", "Dec 16", 6, 9_200),
            ],
            exported: false,
            submitted: false,
        }
    }
}

impl ExpensesPage {
    #[must_use]
    pub fn total_cents(&self) -> u32 {
        self.rows.iter().map(|row| row.cents).sum()
    }

    /// Receipts matched so far, and all of them.
    #[must_use]
    pub fn receipts(&self) -> (u32, u32) {
        let matched = self.rows.iter().filter(|row| row.matched);
        (
            matched.map(|row| row.receipts).sum(),
            self.rows.iter().map(|row| row.receipts).sum(),
        )
    }

    #[must_use]
    pub fn flagged(&self) -> usize {
        self.rows.iter().filter(|row| row.flagged).count()
    }
}

/// `$412.50`
#[must_use]
pub fn dollars(cents: u32) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_agrees_with_what_bolt_says() {
        let page = ExpensesPage::default();
        assert_eq!(dollars(page.total_cents()), "$842.50");
        assert_eq!(page.receipts(), (0, 12));
        let over: Vec<_> = page.rows.iter().filter(|r| r.cents > 40_000).collect();
        assert_eq!(over.len(), 1);
        assert_eq!(
            (over[0].merchant, dollars(over[0].cents).as_str()),
            ("United Airlines", "$412.50")
        );
    }
}
