//! What agents are called.
//!
//! A model chooses the names, perhaps after reading a hostile page, and they stand in the middle of
//! what Blitz says on its cards. So little is left of them that they can't change its meaning.

use std::collections::HashSet;

use crate::words::{fold, is_mark, latin_twin, plain, visible};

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

/// Up to three words of letters and digits, with spaces or hyphens between them.
fn name_from(chosen: &str) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    // Before each word but the first.
    let mut hyphens: Vec<bool> = Vec::new();
    let mut gap = Some(false);
    let seen = chosen.chars().filter_map(visible).map(plain);
    for c in seen.filter(|c| !is_mark(*c)) {
        if c.is_alphabetic() || c.is_ascii_digit() {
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
    let name: String = name.chars().take(MAX_NAME).collect();
    let name = name.trim_end_matches([' ', '-']);
    (!name.is_empty()).then(|| name.to_string())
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
    let latin: String = word.chars().map(latin_twin).collect();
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
