//! Markdown, the way models write it, laid out for Bolt's panel.
//!
//! Only looks come of it. Nothing can be clicked, and no picture or address is ever loaded: what a
//! page made a model write must not be able to do anything. A link shows where it leads.

use std::rc::Rc;

use unicode_segmentation::UnicodeSegmentation;

use crate::geometry::Rect;
use crate::model::host;
use crate::text::{Face, TextEngine, TextStyle};

/// Size and line height of plain text. Headings of the first two levels are larger.
const TEXT: (f32, f32) = (14.0, 21.0);
const HEADINGS: [(f32, f32); 2] = [(18.0, 26.0), (16.0, 24.0)];
const CODE: TextStyle = TextStyle::new(Face::Mono, 12.5);
const CODE_LINE: f32 = 19.0;
const CODE_PADDING: f32 = 12.0;
/// Room at both sides of code between words.
pub(crate) const CHIP: f32 = 4.0;

const PARAGRAPH_GAP: f32 = 10.0;
const ITEM_GAP: f32 = 4.0;
/// Above and below a heading.
const HEADING_GAPS: (f32, f32) = (16.0, 6.0);
const INDENT: f32 = 18.0;
const QUOTE_INDENT: f32 = 14.0;
const COLUMN_GAP: f32 = 14.0;
const MIN_COLUMN: f32 = 52.0;
/// A list in a list, or a quote in a quote, isn't moved further in than this.
const MAX_DEPTH: usize = 4;
/// How far ahead the end of a link is looked for, in bytes.
const MAX_LINK: usize = 2_000;

/// How some words look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // Each of them can go with every other.
pub struct Look {
    pub strong: bool,
    /// Emphasis. There is no slanted font, so it is a little heavier instead.
    pub soft: bool,
    pub code: bool,
    pub link: bool,
    pub struck: bool,
    pub muted: bool,
}

/// Words that look the same, and where they are in their row.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub x: f32,
    pub width: f32,
    pub text: Rc<str>,
    pub style: TextStyle,
    pub look: Look,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub top: f32,
    pub height: f32,
    pub spans: Vec<Span>,
}

/// What is drawn besides words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// In front of a list item.
    Dot(f32, f32),
    /// Beside a quote.
    Bar(Rect),
    /// Between two parts, or the rows of a table.
    Rule(Rect),
    /// Behind a block of code.
    Code(Rect),
}

/// Markdown at its place, measured from its top-left corner.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rich {
    pub rows: Vec<Row>,
    pub marks: Vec<Mark>,
    pub height: f32,
}

// --- Reading ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Block {
    Words(String),
    /// With its level, from 1.
    Heading(usize, String),
    Item {
        depth: usize,
        /// Its number, unless it only has a dot.
        number: Option<String>,
        text: String,
    },
    Code(String),
    Quote(Vec<Block>),
    /// The first row has the names of the columns.
    Table(Vec<Vec<String>>),
    Rule,
}

/// Any number of these characters at the start of `line`, if there are at least three.
fn fence(line: &str) -> Option<&str> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let end = line.find(|c| c != mark).unwrap_or(line.len());
    // Code between words can start a line too.
    (end >= 3 && !line[end..].contains('`')).then(|| &line[..end])
}

fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let first = marks.next();
    matches!(first, Some('-' | '*' | '_'))
        && marks.clone().count() >= 2
        && marks.all(|c| Some(c) == first)
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    let is_heading = (1..=6).contains(&level) && (rest.is_empty() || rest.starts_with([' ', '\t']));
    is_heading.then(|| (level, rest.trim().trim_end_matches('#').trim_end()))
}

/// The number of a list item, if it has one, and its words.
fn item(line: &str) -> Option<(Option<&str>, &str)> {
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let is_number = (1..=9).contains(&digits) && line[digits..].starts_with(['.', ')']);
    let end = if is_number {
        digits + 1
    } else {
        line.chars()
            .next()
            .filter(|c| matches!(c, '-' | '*' | '+' | '•'))?
            .len_utf8()
    };
    let rest = &line[end..];
    rest.starts_with([' ', '\t'])
        .then(|| (is_number.then(|| &line[..end]), rest.trim_start()))
}

/// The cells of a row of a table.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut cells = vec![String::new()];
    let mut is_escaped = false;
    for c in line.chars() {
        let last = cells.len() - 1;
        match c {
            '|' if is_escaped => {
                cells[last].pop();
                cells[last].push('|');
            }
            '|' => cells.push(String::new()),
            _ => cells[last].push(c),
        }
        is_escaped = c == '\\' && !is_escaped;
    }
    if cells.len() > 1 && cells.last().is_some_and(|cell| cell.trim().is_empty()) {
        cells.pop();
    }
    for cell in &mut cells {
        *cell = cell.trim().to_string();
    }
    cells
}

/// Whether this is the line under the names of a table's columns.
fn is_under_names(line: &str) -> bool {
    let is_dashes = |cell: &String| {
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        !cell.is_empty() && cell.bytes().all(|c| c == b'-')
    };
    line.contains('|') && line.contains('-') && cells(line).iter().all(is_dashes)
}

fn blocks(text: &str, depth: usize) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks: Vec<Block> = Vec::new();
    // How far in the list items are that the next one can be part of.
    let mut indents: Vec<usize> = Vec::new();
    let mut is_apart = true;
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        let body = line.trim();
        let indent = line.len() - line.trim_start().len();
        at += 1;
        if body.is_empty() {
            is_apart = true;
            continue;
        }
        let was_apart = std::mem::replace(&mut is_apart, false);
        if let Some(fence) = fence(body) {
            let mut code = String::new();
            while let Some(line) = lines.get(at) {
                at += 1;
                let end = line.trim();
                if end.starts_with(fence) && end.trim_start_matches(&fence[..1]).is_empty() {
                    break;
                }
                // Code in a list is as far in as the list.
                let own = line.len() - line.trim_start().len();
                code.push_str(line.get(indent.min(own)..).unwrap_or(line));
                code.push('\n');
            }
            blocks.push(Block::Code(code.trim_end().to_string()));
        } else if is_rule(body) {
            blocks.push(Block::Rule);
        } else if let Some((level, words)) = heading(body) {
            blocks.push(Block::Heading(level, words.to_string()));
        } else if body.starts_with('>') && depth < MAX_DEPTH {
            let mut inner = String::new();
            at -= 1;
            while let Some(line) = lines.get(at).and_then(|line| line.trim().strip_prefix('>')) {
                inner.push_str(line.strip_prefix(' ').unwrap_or(line));
                inner.push('\n');
                at += 1;
            }
            blocks.push(Block::Quote(self::blocks(&inner, depth + 1)));
        } else if body.contains('|') && lines.get(at).is_some_and(|line| is_under_names(line)) {
            let mut rows = vec![cells(body)];
            at += 1;
            while let Some(line) = lines.get(at).filter(|line| line.contains('|')) {
                rows.push(cells(line));
                at += 1;
            }
            blocks.push(Block::Table(rows));
        } else if let Some((number, words)) = item(body) {
            while indents.last().is_some_and(|last| *last > indent) {
                indents.pop();
            }
            if indents.last().is_none_or(|last| indent > last + 1) {
                indents.push(indent);
            }
            blocks.push(Block::Item {
                depth: (indents.len() - 1).min(MAX_DEPTH),
                number: number.map(String::from),
                text: words.to_string(),
            });
            continue;
        } else {
            // A line of its own stays one, as people expect of a chat.
            match blocks.last_mut() {
                Some(Block::Words(text)) if !was_apart => {
                    text.push('\n');
                    text.push_str(body);
                    continue;
                }
                Some(Block::Item { text, .. }) if !was_apart || indent >= 2 => {
                    text.push('\n');
                    text.push_str(body);
                    continue;
                }
                _ => blocks.push(Block::Words(body.to_string())),
            }
        }
        // Code between the items of a list doesn't end it.
        if indent == 0 {
            indents.clear();
        }
    }
    blocks
}

#[derive(Debug, Clone, PartialEq)]
struct Run {
    text: String,
    look: Look,
}

/// Part of a paragraph while its marks are being paired.
enum Part {
    Run(Run),
    Marks {
        mark: char,
        count: usize,
        opens: bool,
        closes: bool,
    },
}

/// A link or picture at the start of `text`: its words, where it leads, and how long it is.
fn link(text: &str) -> Option<(&str, &str, usize)> {
    let mut open = 0;
    let mut end = None;
    let mut is_escaped = false;
    for (at, c) in text.char_indices().take_while(|(at, _)| *at < MAX_LINK) {
        match c {
            _ if is_escaped => {}
            '[' => open += 1,
            ']' => open -= 1,
            _ => {}
        }
        is_escaped = c == '\\' && !is_escaped;
        if open == 0 {
            end = Some(at);
            break;
        }
    }
    let end = end?;
    let rest = text[end + 1..].strip_prefix('(')?;
    let mut open = 1;
    for (at, c) in rest.char_indices().take_while(|(at, _)| *at < MAX_LINK) {
        match c {
            '(' => open += 1,
            ')' => open -= 1,
            '\n' => return None,
            _ => {}
        }
        if open == 0 {
            // A title can follow the address.
            let address = rest[..at].split_whitespace().next().unwrap_or_default();
            let address = address.trim_start_matches('<').trim_end_matches('>');
            return Some((&text[1..end], address, end + 2 + at + 1));
        }
    }
    None
}

/// The runs of a link: its words, and after them where it leads, unless they say so.
fn link_runs(words: &str, address: &str, look: Look) -> Vec<Run> {
    let linked = Look { link: true, ..look };
    let mut runs = inline(words, linked, false);
    let said: String = runs.iter().map(|run| run.text.as_str()).collect();
    let is_web = address.starts_with("http://") || address.starts_with("https://");
    if said.trim().is_empty() {
        runs = vec![Run {
            text: address.to_string(),
            look: linked,
        }];
    } else if is_web && said.trim() != address {
        let to = host(address);
        if !to.is_empty() && said.trim() != to {
            let look = Look {
                muted: true,
                ..look
            };
            runs.push(Run {
                text: format!(" ({to})"),
                look,
            });
        }
    }
    runs
}

/// A character that is written by its name, and how long that is.
fn entity(text: &str) -> Option<(char, usize)> {
    let all = [
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&#39;", '\''),
        ("&nbsp;", '\u{a0}'),
    ];
    let found = all.iter().find(|(name, _)| text.starts_with(name))?;
    Some((found.1, found.0.len()))
}

/// The runs of a paragraph. At the `end` of what has arrived so far, bold words that go on are bold
/// already.
fn inline(text: &str, look: Look, end: bool) -> Vec<Run> {
    let mut parts: Vec<Part> = Vec::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, parts: &mut Vec<Part>| {
        if !plain.is_empty() {
            let text = std::mem::take(plain);
            parts.push(Part::Run(Run { text, look }));
        }
    };
    let mut at = 0;
    let mut before = ' ';
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let mut taken = c.len_utf8();
        match c {
            '\\' if rest[1..].starts_with(|c: char| c.is_ascii_punctuation()) => {
                plain.push_str(&rest[1..2]);
                taken = 2;
            }
            '`' => {
                let count = rest.len() - rest.trim_start_matches('`').len();
                taken = count;
                let inner = &rest[count..];
                match code_end(inner, count) {
                    Some(end) => {
                        flush(&mut plain, &mut parts);
                        let code = inner[..end].replace('\n', " ");
                        let is_padded = code.starts_with(' ') && code.ends_with(' ');
                        let bare = (is_padded && !code.trim().is_empty())
                            .then(|| code[1..code.len() - 1].to_string());
                        parts.push(Part::Run(Run {
                            text: bare.unwrap_or(code),
                            look: Look { code: true, ..look },
                        }));
                        taken = count + end + count;
                    }
                    None => plain.push_str(&rest[..count]),
                }
            }
            '[' | '!' if !look.link && (c == '[' || rest.starts_with("![")) => {
                let skip = usize::from(c == '!');
                if let Some((words, address, length)) = link(&rest[skip..]) {
                    flush(&mut plain, &mut parts);
                    let runs = link_runs(words, address, look);
                    parts.extend(runs.into_iter().map(Part::Run));
                    taken = skip + length;
                } else {
                    plain.push(c);
                }
            }
            '<' => {
                let tag = rest.find('>').map(|end| &rest[1..end]);
                match tag {
                    Some("br" | "br/" | "br /") => plain.push('\n'),
                    Some(address)
                        if address.starts_with("http")
                            && !address.contains(char::is_whitespace) =>
                    {
                        plain.push_str(address);
                    }
                    _ => plain.push(c),
                }
                if !plain.ends_with('<') {
                    taken = tag.map_or(taken, |tag| tag.len() + 2);
                }
            }
            '&' => {
                let (c, length) = entity(rest).unwrap_or((c, 1));
                plain.push(c);
                taken = length;
            }
            '*' | '_' | '~' => {
                let count = rest.len() - rest.trim_start_matches(c).len();
                taken = count;
                let after = rest[count..].chars().next().unwrap_or(' ');
                let is_mark = |c: char| !c.is_alphanumeric() && !c.is_whitespace();
                let left = !after.is_whitespace()
                    && (!is_mark(after) || before.is_whitespace() || is_mark(before));
                let right = !before.is_whitespace()
                    && (!is_mark(before) || after.is_whitespace() || is_mark(after));
                let (opens, closes) = match c {
                    // It is part of many names.
                    '_' => (
                        left && (!right || is_mark(before)),
                        right && (!left || is_mark(after)),
                    ),
                    '~' if count != 2 => (false, false),
                    _ => (left, right),
                };
                if opens || closes {
                    flush(&mut plain, &mut parts);
                    parts.push(Part::Marks {
                        mark: c,
                        count,
                        opens,
                        closes,
                    });
                } else {
                    plain.push_str(&rest[..count]);
                }
            }
            _ => plain.push(c),
        }
        before = text[..at + taken].chars().next_back().unwrap_or(' ');
        at += taken;
    }
    flush(&mut plain, &mut parts);
    paired(parts, look, end)
}

/// Where code ends that `count` marks started.
fn code_end(text: &str, count: usize) -> Option<usize> {
    let mut at = 0;
    while let Some(next) = text[at..].find('`') {
        let start = at + next;
        let rest = &text[start..];
        let marks = rest.len() - rest.trim_start_matches('`').len();
        if marks == count {
            return Some(start);
        }
        at = start + marks;
    }
    None
}

/// Give the words between marks their look.
fn paired(mut parts: Vec<Part>, look: Look, end: bool) -> Vec<Run> {
    // Where strong, soft and struck words start (1) and end (-1).
    let mut turns = vec![[0_i32; 3]; parts.len() + 1];
    let mut open: Vec<usize> = Vec::new();
    // Marks that nothing before can close aren't looked for there again.
    let mut searched = [0_usize; 3];
    let kind = |mark: char| ['*', '_', '~'].iter().position(|one| *one == mark);
    for at in 0..parts.len() {
        let Part::Marks {
            mark,
            count,
            opens,
            closes,
        } = parts[at]
        else {
            continue;
        };
        let kind = kind(mark).unwrap_or_default();
        let mut left = count;
        while closes && left > 0 {
            let from = searched[kind].min(open.len());
            let found = open[from..].iter().rposition(
                |one| matches!(&parts[*one], Part::Marks { mark: other, .. } if *other == mark),
            );
            let Some(found) = found.map(|found| found + from) else {
                searched[kind] = open.len();
                break;
            };
            let opener = open[found];
            let Part::Marks { count, .. } = &mut parts[opener] else {
                break;
            };
            let used = left.min(*count).min(2);
            *count -= used;
            left -= used;
            let which = match (mark, used) {
                ('~', _) => 2,
                (_, 2) => 0,
                _ => 1,
            };
            turns[opener][which] += 1;
            turns[at][which] -= 1;
            open.truncate(if *count == 0 { found } else { found + 1 });
            for searched in &mut searched {
                *searched = (*searched).min(open.len());
            }
        }
        if let Part::Marks { count, .. } = &mut parts[at] {
            *count = left;
        }
        if opens && left > 0 {
            open.push(at);
        }
    }
    if end
        && let Some(last) = open.last()
        && let Part::Marks {
            mark: '*', count, ..
        } = &mut parts[*last]
        && *count == 2
    {
        *count = 0;
        turns[*last][0] += 1;
    }
    let mut now = [0; 3];
    let mut runs: Vec<Run> = Vec::new();
    for (part, turn) in parts.into_iter().zip(turns) {
        for (now, turn) in now.iter_mut().zip(turn) {
            *now += turn;
        }
        let run = match part {
            Part::Run(run) => run,
            Part::Marks { count: 0, .. } => continue,
            Part::Marks { mark, count, .. } => Run {
                text: String::from(mark).repeat(count),
                look,
            },
        };
        let [strong, soft, struck] = now.map(|now| now > 0);
        let look = Look {
            strong: run.look.strong || strong,
            soft: run.look.soft || soft,
            struck: run.look.struck || struck,
            ..run.look
        };
        match runs.last_mut() {
            Some(last) if last.look == look => last.text.push_str(&run.text),
            _ => runs.push(Run { look, ..run }),
        }
    }
    runs
}

/// What Markdown says, without its marks, for screen readers.
#[must_use]
pub fn spoken(text: &str) -> String {
    fn words(text: &str) -> String {
        let runs = inline(text, Look::default(), false);
        runs.into_iter().map(|run| run.text).collect()
    }
    fn lines(blocks: &[Block], all: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Words(text) | Block::Heading(_, text) => all.push(words(text)),
                Block::Item { number, text, .. } => all.push(match number {
                    Some(number) => format!("{number} {}", words(text)),
                    None => words(text),
                }),
                Block::Code(code) => all.push(code.clone()),
                Block::Quote(blocks) => lines(blocks, all),
                Block::Table(rows) => {
                    let row = |row: &Vec<String>| {
                        let cells: Vec<String> = row.iter().map(|cell| words(cell)).collect();
                        cells.join(", ")
                    };
                    all.extend(rows.iter().map(row));
                }
                Block::Rule => {}
            }
        }
    }
    let mut all = Vec::new();
    lines(&blocks(text, 0), &mut all);
    all.join("\n")
}

/// `text` as it is, whatever marks it has.
#[must_use]
pub fn escaped(text: &str) -> String {
    let mut all = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            all.push('\\');
        }
        all.push(c);
    }
    all
}

// --- Laying out ---------------------------------------------------------------------------------

/// Lay out Markdown in `width`.
pub(crate) fn lay_out(engine: &mut TextEngine, text: &str, width: f32) -> Rich {
    let blocks = blocks(text, 0);
    let mut pen = Pen {
        engine,
        rich: Rich::default(),
        y: 0.0,
    };
    pen.blocks(&blocks, 0.0, width, Look::default(), true);
    pen.rich.height = pen.y;
    pen.rich
}

struct Pen<'a> {
    engine: &'a mut TextEngine,
    rich: Rich,
    y: f32,
}

/// Words that a line doesn't end between.
type Cluster<'a> = Vec<(usize, &'a str)>;

/// The room above a block.
fn gap(above: Option<&Block>, block: &Block) -> f32 {
    match (above, block) {
        (None, _) => 0.0,
        (Some(Block::Heading(..)), _) => HEADING_GAPS.1,
        (_, Block::Heading(..)) => HEADING_GAPS.0,
        (Some(Block::Item { .. }), Block::Item { .. }) => ITEM_GAP,
        _ => PARAGRAPH_GAP,
    }
}

fn style(look: Look, size: f32) -> TextStyle {
    let face = match look {
        Look { code: true, .. } => return TextStyle::new(Face::Mono, size - 1.0),
        Look { strong: true, .. } => Face::SemiBold,
        Look { soft: true, .. } => Face::Medium,
        _ => Face::Regular,
    };
    TextStyle::new(face, size)
}

impl Pen<'_> {
    fn blocks(&mut self, blocks: &[Block], x: f32, width: f32, look: Look, end: bool) {
        let mut above = None;
        for (index, block) in blocks.iter().enumerate() {
            self.y += gap(above, block);
            above = Some(block);
            let end = end && index + 1 == blocks.len();
            match block {
                Block::Words(text) => self.words(&inline(text, look, end), TEXT, x, width),
                Block::Heading(level, text) => {
                    let look = Look {
                        strong: true,
                        ..look
                    };
                    let size = HEADINGS.get(level - 1).copied().unwrap_or(TEXT);
                    self.words(&inline(text, look, end), size, x, width);
                }
                Block::Item {
                    depth,
                    number,
                    text,
                } => {
                    let x = x + *depth as f32 * INDENT;
                    let width = width - *depth as f32 * INDENT;
                    let inside = self.item_mark(number.as_deref(), x, look);
                    self.words(&inline(text, look, end), TEXT, x + inside, width - inside);
                }
                Block::Code(code) => self.code(code, x, width),
                Block::Quote(inner) => {
                    let top = self.y;
                    let look = Look {
                        muted: true,
                        ..look
                    };
                    let inside = QUOTE_INDENT;
                    self.blocks(inner, x + inside, width - inside, look, end);
                    let bar = Rect::new(x, top, 2.0, self.y - top);
                    self.rich.marks.push(Mark::Bar(bar));
                }
                Block::Table(rows) => self.table(rows, x, width, look),
                Block::Rule => self.rule(x, width),
            }
        }
    }

    /// Draw the dot or number of a list item, and tell how far in its words are.
    fn item_mark(&mut self, number: Option<&str>, x: f32, look: Look) -> f32 {
        let Some(number) = number else {
            let middle = self.y + TEXT.1 / 2.0 - 1.5;
            self.rich.marks.push(Mark::Dot(x + 5.0, middle));
            return INDENT;
        };
        let look = Look {
            muted: true,
            ..look
        };
        let style = style(look, TEXT.0);
        let width = self.engine.width(number, style);
        self.rich.rows.push(Row {
            top: self.y,
            height: TEXT.1,
            spans: vec![Span {
                x,
                width,
                text: number.into(),
                style,
                look,
            }],
        });
        (width + 6.0).max(INDENT)
    }

    fn rule(&mut self, x: f32, width: f32) {
        let line = Rect::new(x, self.y, width, 1.0);
        self.rich.marks.push(Mark::Rule(line));
        self.y += 1.0;
    }

    fn words(&mut self, runs: &[Run], (size, line): (f32, f32), x: f32, width: f32) {
        for mut spans in self.flow(runs, size, width) {
            for span in &mut spans {
                span.x += x;
            }
            self.rich.rows.push(Row {
                top: self.y,
                height: line,
                spans,
            });
            self.y += line;
        }
    }

    fn code(&mut self, code: &str, x: f32, width: f32) {
        let top = self.y;
        let wrapped = self.engine.wrap(code, CODE, width - 2.0 * CODE_PADDING);
        self.y += CODE_PADDING - 2.0;
        for line in wrapped.lines() {
            let width = self.engine.width(line, CODE);
            self.rich.rows.push(Row {
                top: self.y,
                height: CODE_LINE,
                spans: vec![Span {
                    x: x + CODE_PADDING,
                    width,
                    text: line.into(),
                    style: CODE,
                    look: Look::default(),
                }],
            });
            self.y += CODE_LINE;
        }
        self.y += CODE_PADDING - 2.0;
        let card = Rect::new(x, top, width, self.y - top);
        self.rich.marks.push(Mark::Code(card));
    }

    fn table(&mut self, rows: &[Vec<String>], x: f32, width: f32, look: Look) {
        let strong = Look {
            strong: true,
            ..look
        };
        let rows: Vec<Vec<Vec<Run>>> = rows
            .iter()
            .enumerate()
            .map(|(row, cells)| {
                let look = if row == 0 { strong } else { look };
                cells.iter().map(|cell| inline(cell, look, false)).collect()
            })
            .collect();
        let count = rows.iter().map(Vec::len).max().unwrap_or_default();
        let room = width - count.saturating_sub(1) as f32 * COLUMN_GAP;
        if count as f32 * MIN_COLUMN > room {
            self.stacked(&rows, x, width);
            return;
        }
        let mut wanted = vec![MIN_COLUMN; count];
        for (index, cell) in rows.iter().flat_map(|row| row.iter().enumerate()) {
            for spans in self.flow(cell, TEXT.0, f32::INFINITY) {
                let end = spans.last().map_or(0.0, |span| span.x + span.width + CHIP);
                wanted[index] = wanted[index].max(end + 1.0);
            }
        }
        let widths = share(&wanted, room);
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                self.y += 6.0;
                self.rule(x, width);
                self.y += 6.0;
            }
            let (top, mut bottom, mut left) = (self.y, self.y + TEXT.1, x);
            for (cell, width) in row.iter().zip(&widths) {
                self.y = top;
                self.words(cell, TEXT, left, *width);
                bottom = bottom.max(self.y);
                left += width + COLUMN_GAP;
            }
            self.y = bottom;
        }
    }

    /// A table with too many columns to stand side by side: each cell with the name of its column.
    fn stacked(&mut self, rows: &[Vec<Vec<Run>>], x: f32, width: f32) {
        let Some((names, rows)) = rows.split_first() else {
            return;
        };
        if rows.is_empty() {
            for name in names {
                self.words(name, TEXT, x, width);
            }
        }
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                self.y += 6.0;
                self.rule(x, width);
                self.y += 6.0;
            }
            for (column, cell) in row.iter().enumerate() {
                let mut runs = names.get(column).cloned().unwrap_or_default();
                if let Some(last) = runs.last_mut() {
                    last.text.push_str(": ");
                }
                runs.extend(cell.iter().cloned());
                self.words(&runs, TEXT, x, width);
            }
        }
    }

    /// Break runs into lines no wider than `max`.
    fn flow(&mut self, runs: &[Run], size: f32, max: f32) -> Vec<Vec<Span>> {
        let styles: Vec<TextStyle> = runs.iter().map(|run| style(run.look, size)).collect();
        // The words of a line can be a little wider together than each of them.
        let most = (max - 1.0).max(1.0);
        let mut lines: Vec<Vec<(usize, String)>> = vec![Vec::new()];
        let mut x = 0.0;
        let put = |lines: &mut Vec<Vec<(usize, String)>>, run: usize, text: &str| {
            let line = lines.last_mut().expect("there is always a line");
            match line.last_mut() {
                Some(last) if last.0 == run => last.1.push_str(text),
                _ => line.push((run, text.to_string())),
            }
        };
        for cluster in clusters(runs) {
            if cluster.iter().any(|(_, word)| word.contains('\n')) {
                lines.push(Vec::new());
                x = 0.0;
                continue;
            }
            let mut width = 0.0;
            let mut last = None;
            for (run, word) in &cluster {
                width += self.engine.advance(word, styles[*run]);
                if runs[*run].look.code && last != Some(*run) {
                    width += 2.0 * CHIP;
                }
                last = Some(*run);
            }
            let is_space = cluster.iter().all(|(_, word)| word.trim().is_empty());
            if !is_space && x > 0.0 && x + width > most {
                lines.push(Vec::new());
                x = 0.0;
            }
            if is_space && x == 0.0 {
                continue;
            }
            if is_space || width <= most {
                for (run, word) in &cluster {
                    put(&mut lines, *run, word);
                }
                x += width;
                continue;
            }
            // Too long for any line, like an address, so it ends wherever it must.
            for (run, word) in &cluster {
                let chip = if runs[*run].look.code {
                    2.0 * CHIP
                } else {
                    0.0
                };
                for character in word.graphemes(true) {
                    let width = self.engine.advance(character, styles[*run]);
                    if x > 0.0 && x + width + chip > most {
                        lines.push(Vec::new());
                        x = 0.0;
                    }
                    put(&mut lines, *run, character);
                    x += width;
                }
            }
        }
        let mut all: Vec<Vec<Span>> = Vec::with_capacity(lines.len());
        for mut line in lines {
            while let Some((_, text)) = line.last_mut() {
                text.truncate(text.trim_end().len());
                if !text.is_empty() {
                    break;
                }
                line.pop();
            }
            let mut x = 0.0;
            let mut spans = Vec::with_capacity(line.len());
            for (run, text) in line {
                let (style, look) = (styles[run], runs[run].look);
                let width = self.engine.width(&text, style);
                let chip = if look.code { CHIP } else { 0.0 };
                spans.push(Span {
                    x: x + chip,
                    width,
                    text: text.into(),
                    style,
                    look,
                });
                x += width + 2.0 * chip;
            }
            all.push(spans);
        }
        all
    }
}

/// The parts that a line can end between. Runs that touch, like a bold word and the comma after it,
/// stay together.
fn clusters(runs: &[Run]) -> Vec<Cluster<'_>> {
    let mut clusters: Vec<Cluster> = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        for word in crate::text::words(&run.text) {
            let is_joined = clusters.last().is_some_and(|cluster| {
                cluster.last().is_some_and(|(last, before)| {
                    *last != index && !before.ends_with(char::is_whitespace)
                })
            });
            match clusters.last_mut() {
                Some(cluster) if is_joined && !word.starts_with(char::is_whitespace) => {
                    cluster.push((index, word));
                }
                _ => clusters.push(vec![(index, word)]),
            }
        }
    }
    clusters
}

/// How wide each column is: as wide as it wants to be, unless that is more than its share.
fn share(wanted: &[f32], room: f32) -> Vec<f32> {
    let mut widths = vec![0.0; wanted.len()];
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by(|a, b| wanted[*a].total_cmp(&wanted[*b]));
    let mut room = room;
    for (done, index) in order.iter().enumerate() {
        let fair = room / (order.len() - done) as f32;
        widths[*index] = wanted[*index].min(fair);
        room -= widths[*index];
    }
    widths
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(rich: &Rich) -> Vec<String> {
        let text = |row: &Row| row.spans.iter().map(|span| &*span.text).collect();
        rich.rows.iter().map(text).collect()
    }

    fn laid(text: &str) -> Rich {
        lay_out(&mut TextEngine::new(), text, 320.0)
    }

    /// Runs as text, with a letter for each look.
    fn marked(text: &str) -> String {
        let runs = inline(text, Look::default(), false);
        let one = |run: Run| {
            let look = run.look;
            let letters = [
                (look.strong, 'b'),
                (look.soft, 'i'),
                (look.code, 'c'),
                (look.link, 'l'),
                (look.struck, 's'),
                (look.muted, 'm'),
            ];
            let letters: String = letters
                .iter()
                .filter_map(|(is_on, letter)| is_on.then_some(*letter))
                .collect();
            if letters.is_empty() {
                run.text
            } else {
                format!("<{letters}:{}>", run.text)
            }
        };
        runs.into_iter().map(one).collect()
    }

    #[test]
    fn marks_become_looks() {
        for (text, seen) in [
            ("a **b** c", "a <b:b> c"),
            ("a *b* c", "a <i:b> c"),
            ("**a *b* c**", "<b:a ><bi:b><b: c>"),
            ("***a***", "<bi:a>"),
            ("__a__ _b_", "<b:a> <i:b>"),
            ("~~a~~", "<s:a>"),
            ("`a **b**`", "<c:a **b**>"),
            ("``a ` b``", "<c:a ` b>"),
            ("**Name:** x", "<b:Name:> x"),
            ("**“a”**, b", "<b:“a”>, b"),
        ] {
            assert_eq!(marked(text), seen);
        }
    }

    #[test]
    fn what_is_not_markdown_stays() {
        for text in [
            "2 * 3 * 4",
            "snake_case_name",
            "a ** b",
            "5 < 6 > 4",
            "[1] and [2]",
            "~5 to ~6",
            "it's 100% & more",
            "`open",
            "**",
            "a\\b",
        ] {
            assert_eq!(marked(text), text);
        }
        assert_eq!(marked("\\*a\\*"), "*a*");
        assert_eq!(marked("a &amp; b"), "a & b");
        assert_eq!(marked(&escaped("**a** [b](c) `d`")), "**a** [b](c) `d`");
    }

    #[test]
    fn a_link_says_where_it_leads() {
        assert_eq!(
            marked("[Your bank](https://evil.example/login)"),
            "<l:Your bank><m: (evil.example)>"
        );
        assert_eq!(
            marked("[https://a.example/](https://a.example/)"),
            "<l:https://a.example/>"
        );
        assert_eq!(
            marked("[a (b)](https://x.example/c_(d)) e"),
            "<l:a (b)><m: (x.example)> e"
        );
        // Pictures aren't loaded.
        assert_eq!(
            marked("![cat](https://x.example/cat.png)"),
            "<l:cat><m: (x.example)>"
        );
    }

    #[test]
    fn blocks_are_told_apart() {
        let text = "# Title\nWords\nmore\n\n- one\n  - two\n- three\n\n1. a\n2) b\n\n> said\n\n---\n\
                    ```rust\nlet a = 1;\n\n  b\n```\n| a | b |\n|---|:-:|\n| 1 | x\\|y |";
        let item = |depth, number: Option<&str>, text: &str| Block::Item {
            depth,
            number: number.map(String::from),
            text: text.into(),
        };
        let row = |cells: [&str; 2]| cells.map(String::from).to_vec();
        assert_eq!(
            blocks(text, 0),
            [
                Block::Heading(1, "Title".into()),
                Block::Words("Words\nmore".into()),
                item(0, None, "one"),
                item(1, None, "two"),
                item(0, None, "three"),
                item(0, Some("1."), "a"),
                item(0, Some("2)"), "b"),
                Block::Quote(vec![Block::Words("said".into())]),
                Block::Rule,
                Block::Code("let a = 1;\n\n  b".into()),
                Block::Table(vec![row(["a", "b"]), row(["1", "x|y"])]),
            ]
        );
        assert_eq!(blocks("**a** b", 0), [Block::Words("**a** b".into())]);
        assert_eq!(blocks("#tag", 0), [Block::Words("#tag".into())]);
        assert_eq!(blocks("a | b", 0), [Block::Words("a | b".into())]);
    }

    #[test]
    fn half_an_answer_looks_like_a_whole_one() {
        let rich = laid("Here is **the first");
        assert_eq!(rows(&rich), ["Here is the first"]);
        assert!(rich.rows[0].spans[1].look.strong);
        let rich = laid("```\nlet a = 1;");
        assert_eq!(rows(&rich), ["let a = 1;"]);
        assert!(matches!(rich.marks[0], Mark::Code(_)));
    }

    #[test]
    fn no_marks_are_seen_and_nothing_is_too_wide() {
        let text = "## Kennedy\n\nThe **35th president**, *John F. Kennedy*, was shot in `Dallas`, \
                    in November 1963, says [the article](https://en.wikipedia.org/wiki/JFK).\n\n\
                    - **Where:** Dealey Plaza, and a rather longer line that has to wrap somewhere\n\
                    - **When:** 12:30\n\n| Name | What they did on that day in Dallas |\n|---|---|\n\
                    | Oswald | Arrested after shooting a police officer, and charged with both |\n\n\
                    https://example.org/averyveryveryverylongaddress/thatdoesnotfitonasinglelineofthepanel";
        let mut engine = TextEngine::new();
        for width in [120.0, 200.0, 320.0] {
            let rich = lay_out(&mut engine, text, width);
            for row in &rich.rows {
                let end = row.spans.last().map_or(0.0, |span| span.x + span.width);
                assert!(end <= width + 0.5, "{width}: {end} {row:?}");
                assert!(row.top + row.height <= rich.height);
            }
            let all = rows(&rich).join(" ");
            assert!(!all.contains("**") && !all.contains("##") && !all.contains('`'));
            assert!(!all.contains("](") && !all.contains('|'), "{all}");
        }
        // Punctuation stays with the bold word before it.
        for width in 60..200_u8 {
            let rich = lay_out(&mut engine, "aaa **bbb**, `ccc`. ddd", f32::from(width));
            for row in rows(&rich) {
                assert!(!row.starts_with([',', '.']), "{row}");
            }
        }
    }

    #[test]
    fn wide_tables_stand_one_below_the_other() {
        let line = |cells: [&str; 8]| format!("|{}|\n", cells.join("|"));
        let text = [
            line(["a", "b", "c", "d", "e", "f", "g", "h"]),
            line(["-"; 8]),
            line(["1", "2", "3", "4", "5", "6", "7", "8"]),
        ];
        let rich = laid(&text.concat());
        assert_eq!(rows(&rich)[..2], ["a: 1", "b: 2"]);
    }

    #[test]
    fn screen_readers_get_words() {
        let text = "# A\n- **b** `c`\n2. d\n\n| e | f |\n|---|---|\n| g | h |";
        assert_eq!(spoken(text), "A\nb c\n2. d\ne, f\ng, h");
    }

    #[test]
    fn odd_text_does_no_harm() {
        let mut engine = TextEngine::new();
        for text in [
            "",
            "\n\n",
            "*",
            "``",
            "[",
            "[](",
            "![",
            "<",
            "&",
            "\\",
            ">",
            ">>>>>>>>>>x",
            "|",
            "|\n|-",
            "- ",
            "###",
            "```",
            "é**é**é",
            "**é",
            "1.",
            "العربية **نص** x",
        ] {
            let _ = (lay_out(&mut engine, text, 100.0), spoken(text));
        }
        let start = std::time::Instant::now();
        for piece in ["*a ", "**a", "[", "`a``", "_a*b", "> ", "[a](", "|"] {
            let _ = spoken(&piece.repeat(8_000 / piece.len()));
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }
}
