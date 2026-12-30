//! What agents are called.
//!
//! A model chooses the names, perhaps after reading a hostile page, and they stand in the middle of
//! what Blitz says on its cards. There they are set apart, see [`crate::card::called`], and little is
//! left of them that could look like a sentence.

use std::collections::HashSet;

use crate::words::{fold, is_part_of_letter, latin_twin, plain, unpiled, visible};

const MAX_WORDS: usize = 3;
const MAX_NAME: usize = 24;

/// Names that only Blitz itself has, as [`skeleton`] gives them.
const OURS: [&str; 2] = ["blltz", "bolt"];

/// The names to show for those that a model chose. No two are the same.
pub(crate) fn agent_names<'a>(chosen: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut used = HashSet::new();
    let kept: Vec<Option<String>> = chosen
        .into_iter()
        .map(|name| name_from(name).filter(|name| used.insert(name.to_lowercase())))
        .collect();
    let mut names = Vec::new();
    for (index, name) in kept.into_iter().enumerate() {
        names.push(name.unwrap_or_else(|| {
            let mut number = index + 1;
            while !used.insert(format!("agent {number}")) {
                number += 1;
            }
            format!("Agent {number}")
        }));
    }
    names
}

/// Up to three words of letters and digits, with spaces or hyphens between them. Marks stay with
/// their letters, as Hindi and Thai words fall apart without them.
fn name_from(chosen: &str) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    // Before each word but the first.
    let mut hyphens: Vec<bool> = Vec::new();
    let mut gap = Some(false);
    let seen: String = chosen.chars().filter_map(visible).map(plain).collect();
    for c in unpiled(&seen).chars() {
        if is_part_of_letter(c) {
            if gap.is_none()
                && let Some(word) = words.last_mut()
            {
                word.push(c);
            }
        } else if c.is_alphabetic() || c.is_ascii_digit() {
            if let Some(is_hyphen) = gap.take() {
                hyphens.push(is_hyphen);
                words.push(String::new());
            }
            if let Some(word) = words.last_mut() {
                word.push(c);
            }
        } else {
            gap = Some(c == '-' && gap.is_none());
        }
    }
    if is_ours(&words) {
        return None;
    }
    let mut name = String::new();
    for (word, is_hyphen) in words.iter().zip(hyphens).take(MAX_WORDS) {
        if !name.is_empty() {
            name.push(if is_hyphen { '-' } else { ' ' });
        }
        name.push_str(word);
    }
    let name = cut(&name);
    let name = name.trim_end_matches([' ', '-']);
    (!name.is_empty()).then(|| name.to_string())
}

/// The start of a name, up to a letter that still fits with all its marks.
fn cut(name: &str) -> &str {
    let ends = name
        .char_indices()
        .filter(|(_, c)| !is_part_of_letter(*c))
        .map(|(at, _)| at)
        .chain([name.len()]);
    let fitting = ends.take_while(|end| name[..*end].chars().count() <= MAX_NAME);
    &name[..fitting.last().unwrap_or(0)]
}

/// Whether it can be read as Blitz or Bolt, also in pieces: "B olt".
fn is_ours(words: &[String]) -> bool {
    let words: Vec<String> = words.iter().map(|word| skeleton(word)).collect();
    (0..words.len()).any(|start| {
        let rest = words[start..].concat();
        OURS.iter()
            .any(|ours| words[start].contains(ours) || rest.starts_with(ours))
    })
}

/// Letters and digits that look alike become the same.
fn skeleton(word: &str) -> String {
    let letters = word.chars().filter(|c| !is_part_of_letter(*c));
    let latin: String = letters.map(latin_twin).collect();
    fold(&latin)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| match c {
            'i' | '1' | 'ӏ' | 'ꓡ' | 'ꓲ' | 'Ꮮ' | 'ꮮ' | 'Ꮖ' | 'ꮖ' => 'l',
            '0' | 'օ' | 'ꓳ' => 'o',
            '8' | 'в' | 'β' | 'ƅ' | 'ɓ' | 'ꓐ' | 'Ᏼ' | 'ᏼ' => 'b',
            '7' | 'т' | 'τ' | 'ꓔ' | 'Ꭲ' | 'ꭲ' => 't',
            '2' | 'ζ' | 'ƶ' | 'ʐ' | 'ꓜ' | 'Ꮓ' | 'ꮓ' => 'z',
            _ => c,
        })
        .collect()
}
