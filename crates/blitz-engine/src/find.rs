//! Finding text in a page. Servo has no search of its own, so a script does it.

/// Pages with more matches than this only have the first ones counted.
pub const MAX_MATCHES: u32 = 1000;

/// Which match to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindStep {
    /// The one that shows already, or the first after it. For text that is still being typed.
    Stay,
    Next,
    Previous,
}

/// What a search found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// The match that shows, counted from 1, or 0 if there is none.
    pub current: u32,
    pub total: u32,
}

impl Found {
    /// The numbers come from the page, so they can be anything.
    #[cfg(any(feature = "servo-backend", test))]
    pub(crate) fn from_page(current: f64, total: f64) -> Self {
        // Casting stops at the limits of the type and turns NaN into 0.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let total = (total as u32).min(MAX_MATCHES);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let current = (current as u32).min(total);
        Self { current, total }
    }
}

/// The script that looks for `text` and answers with the two numbers of [`Found`].
#[cfg(any(feature = "servo-backend", test))]
pub(crate) fn script(text: &str, step: FindStep) -> String {
    let step = match step {
        FindStep::Stay => "stay",
        FindStep::Next => "next",
        FindStep::Previous => "previous",
    };
    let function = include_str!("find.js").trim_end();
    format!("{function}({}, \"{step}\", {MAX_MATCHES})", quoted(text))
}

/// `text` as a string of `JavaScript`. Only letters and digits stay as they are, so nothing in it
/// can end the string and run as code.
#[cfg(any(feature = "servo-backend", test))]
fn quoted(text: &str) -> String {
    use std::fmt::Write;

    let mut quoted = String::from("\"");
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            quoted.push(c);
        } else {
            let _ = write!(quoted, "\\u{{{:x}}}", u32::from(c));
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_can_not_break_out_of_the_script() {
        assert_eq!(quoted("a\"\\\n"), r#""a\u{22}\u{5c}\u{a}""#);
        assert_eq!(quoted("é😀"), r#""\u{e9}\u{1f600}""#);
        let script = script("\"); alert(1); (\"", FindStep::Next);
        assert!(!script.contains("alert(1)"));
        assert!(script.ends_with(", \"next\", 1000)"));
    }

    #[test]
    fn a_page_can_not_report_impossible_numbers() {
        let found = |current, total| {
            let found = Found::from_page(current, total);
            (found.current, found.total)
        };
        assert_eq!(found(3.0, 12.0), (3, 12));
        assert_eq!(found(9.0, 2.0), (2, 2));
        assert_eq!(found(-1.0, f64::NAN), (0, 0));
        assert_eq!(found(f64::INFINITY, 1e300), (1000, 1000));
    }
}
