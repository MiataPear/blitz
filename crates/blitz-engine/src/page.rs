//! Builds the calls to the built-in page script, and checks what comes back.
//!
//! The script runs in the page's own world, so a page can answer anything. Every size is limited
//! here again, and an answer of the wrong shape is [`PageFailure::Broken`].

use std::hash::{BuildHasher, Hasher, RandomState};

use blitz_core::page::{
    Item, ItemKind, ItemRef, PageFailure, PageReading, PageRect, Seen, Submits,
};
use serde_json::Value;

const SCRIPT: &str = include_str!("page.js");

/// The longest answer taken from a page, in bytes.
const MAX_ANSWER: usize = 2 * 1024 * 1024;
/// The most text in one reading, in characters.
const MAX_TEXT: usize = 24_000;
const MAX_NAME: usize = 120;
/// Addresses, titles and values.
const MAX_LONG: usize = 2_000;
const MAX_ITEMS: usize = 5_000;
const MAX_OPTIONS: usize = 500;
const MAX_FIELDS: usize = 200;
const MAX_FRAMES: usize = 50;
/// The furthest a position can be from the top left, in logical pixels.
const MAX_PLACE: f64 = 10_000_000.0;

/// The script that makes `call` with `argument`, which reaches it only as JSON.
#[must_use]
pub fn script(call: &str, argument: &Value) -> String {
    let call = Value::from(call);
    // JSON allows these two in strings. JavaScript took them as line ends until 2019.
    let argument = argument
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!("{}({call}, {argument})", SCRIPT.trim_end())
}

/// A number for a page that has none yet. Hard to guess, so that a page can't pass for another one.
#[must_use]
pub fn fresh_document() -> u64 {
    // Scripts hold whole numbers up to 53 bits.
    (RandomState::new().build_hasher().finish() >> 11).max(1)
}

/// The script's answer as JSON, or why the page could not give one.
pub fn answer(raw: &str) -> Result<Value, PageFailure> {
    if raw.len() > MAX_ANSWER {
        return Err(PageFailure::Broken);
    }
    let value: Value = serde_json::from_str(raw).map_err(|_| PageFailure::Broken)?;
    match value.get("fail") {
        None => Ok(value),
        Some(why) => Err(match why.as_str() {
            Some("Gone") => PageFailure::Gone,
            Some("Hidden") => PageFailure::Hidden,
            _ => PageFailure::Broken,
        }),
    }
}

/// Check an answer to `read`.
pub fn reading(value: &Value) -> Result<PageReading, PageFailure> {
    let document = document(value)?;
    Ok(PageReading {
        document,
        url: text(value, "url", MAX_LONG)?,
        title: text(value, "title", MAX_LONG)?,
        text: text(value, "text", MAX_TEXT)?,
        items: items(value, document)?,
        next: match field(value, "next")? {
            Value::Null => None,
            next => Some(whole(next)?),
        },
        hidden_frames: list(value, "hidden_frames", MAX_FRAMES)?
            .iter()
            .map(|frame| string(frame, MAX_LONG))
            .collect::<Result<_, _>>()?,
    })
}

/// Check an answer to `find`.
pub fn found(value: &Value) -> Result<Vec<Item>, PageFailure> {
    items(value, document(value)?)
}

/// Check an answer to `locate`.
pub fn located(value: &Value) -> Result<(Seen, PageRect), PageFailure> {
    let item = item(field(value, "item")?, document(value)?)?;
    let form = list(value, "form", MAX_FIELDS)?
        .iter()
        .map(|entry| match entry.as_array().map(Vec::as_slice) {
            Some([name, value]) => Ok((string(name, MAX_NAME)?, string(value, MAX_LONG)?)),
            _ => Err(PageFailure::Broken),
        })
        .collect::<Result<_, _>>()?;
    let rect = field(value, "rect")?;
    let rect = PageRect {
        x: place(rect, "x")?,
        y: place(rect, "y")?,
        w: place(rect, "w")?,
        h: place(rect, "h")?,
    };
    if rect.w < 0.0 || rect.h < 0.0 {
        return Err(PageFailure::Broken);
    }
    Ok((Seen { item, form }, rect))
}

fn items(value: &Value, document: u64) -> Result<Vec<Item>, PageFailure> {
    list(value, "items", MAX_ITEMS)?
        .iter()
        .map(|entry| item(entry, document))
        .collect()
}

fn item(value: &Value, document: u64) -> Result<Item, PageFailure> {
    let kind = match field(value, "kind")?.as_str() {
        Some("link") => ItemKind::Link,
        Some("button") => ItemKind::Button,
        Some("field") => ItemKind::Field,
        Some("area") => ItemKind::Area,
        Some("checkbox") => ItemKind::Checkbox,
        Some("radio") => ItemKind::Radio,
        Some("dropdown") => ItemKind::Dropdown,
        Some("other") => ItemKind::Other,
        _ => return Err(PageFailure::Broken),
    };
    let submits = match field(value, "submits")?.as_str() {
        Some("no") => Submits::No,
        Some("search") => Submits::Search,
        Some("form") => Submits::Form,
        _ => return Err(PageFailure::Broken),
    };
    let secret = field(value, "secret")?
        .as_bool()
        .ok_or(PageFailure::Broken)?;
    let content = optional(value, "value")?;
    Ok(Item {
        at: ItemRef {
            document,
            number: whole(field(value, "number")?)?,
        },
        kind,
        name: text(value, "name", MAX_NAME)?,
        value: if secret { None } else { content },
        options: list(value, "options", MAX_OPTIONS)?
            .iter()
            .map(|option| string(option, MAX_NAME))
            .collect::<Result<_, _>>()?,
        secret,
        submits,
        destination: optional(value, "destination")?,
    })
}

fn document(value: &Value) -> Result<u64, PageFailure> {
    whole(field(value, "document")?)
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a Value, PageFailure> {
    value.get(name).ok_or(PageFailure::Broken)
}

fn list<'a>(value: &'a Value, name: &str, max: usize) -> Result<&'a [Value], PageFailure> {
    field(value, name)?
        .as_array()
        .filter(|list| list.len() <= max)
        .map(Vec::as_slice)
        .ok_or(PageFailure::Broken)
}

fn text(value: &Value, name: &str, max: usize) -> Result<String, PageFailure> {
    string(field(value, name)?, max)
}

fn optional(value: &Value, name: &str) -> Result<Option<String>, PageFailure> {
    match field(value, name)? {
        Value::Null => Ok(None),
        text => string(text, MAX_LONG).map(Some),
    }
}

/// A string, cut at `max` characters.
fn string(value: &Value, max: usize) -> Result<String, PageFailure> {
    let text = value.as_str().ok_or(PageFailure::Broken)?;
    Ok(text.chars().take(max).collect())
}

fn whole<T: TryFrom<u64>>(value: &Value) -> Result<T, PageFailure> {
    value
        .as_u64()
        .and_then(|number| T::try_from(number).ok())
        .ok_or(PageFailure::Broken)
}

fn place(value: &Value, name: &str) -> Result<f32, PageFailure> {
    field(value, name)?
        .as_f64()
        .filter(|place| place.abs() <= MAX_PLACE)
        .map(|place| place as f32)
        .ok_or(PageFailure::Broken)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(number: &Value) -> Value {
        json!({
            "number": number, "kind": "field", "name": "Name", "value": "Ada", "options": [],
            "secret": false, "submits": "form", "destination": null,
        })
    }

    fn page(items: &Value) -> Value {
        json!({
            "document": 7, "url": "https://a.test/", "title": "A", "text": "[1 field] Name",
            "items": items, "next": null, "hidden_frames": [],
        })
    }

    #[test]
    fn text_can_not_break_out_of_the_script() {
        let hostile = "\"); alert(1); //\u{2028}</script>";
        let script = script("find", &json!(hostile));
        let argument = script
            .strip_prefix(SCRIPT.trim_end())
            .and_then(|call| call.strip_prefix("(\"find\", "))
            .and_then(|call| call.strip_suffix(')'))
            .expect("the script, then one call");
        assert!(argument.contains("\\u2028") && !script.contains('\u{2028}'));
        assert_eq!(
            serde_json::from_str::<Value>(argument).expect("one JSON value"),
            json!(hostile)
        );
        assert_eq!(script.matches("alert(1)").count(), 1);
    }

    #[test]
    fn junk_from_a_page_is_refused() {
        let many: Vec<Value> = (1..=5_001).map(|number| entry(&json!(number))).collect();
        let mut no_items = page(&json!([]));
        no_items.as_object_mut().expect("object").remove("items");
        for junk in [
            json!(null),
            json!("x"),
            no_items,
            page(&json!([entry(&json!(-1))])),
            page(&json!([entry(&json!(4_294_967_296_u64))])),
            page(&json!(many)),
        ] {
            assert_eq!(reading(&junk), Err(PageFailure::Broken));
        }
        assert!(reading(&page(&json!(many[..5_000]))).is_ok());
    }

    #[test]
    fn long_text_from_a_page_is_cut() {
        let mut long = page(&json!([entry(&json!(1))]));
        long["text"] = json!("é".repeat(30_000));
        long["items"][0]["name"] = json!("n".repeat(500));
        let reading = reading(&long).expect("a reading");
        assert_eq!(reading.text.chars().count(), MAX_TEXT);
        assert_eq!(reading.items[0].name.len(), MAX_NAME);
    }

    #[test]
    fn a_secret_value_is_dropped_even_if_the_page_sends_it() {
        let mut secret = page(&json!([entry(&json!(1))]));
        secret["items"][0]["secret"] = json!(true);
        let reading = reading(&secret).expect("a reading");
        assert_eq!(reading.items[0].value, None);
    }

    #[test]
    fn answers_say_why_they_failed() {
        assert_eq!(answer("{\"fail\":\"Gone\"}"), Err(PageFailure::Gone));
        assert_eq!(answer("{\"fail\":\"Hidden\"}"), Err(PageFailure::Hidden));
        assert_eq!(answer("{\"fail\":[1]}"), Err(PageFailure::Broken));
        assert_eq!(answer("not JSON"), Err(PageFailure::Broken));
        let huge = format!("\"{}\"", "a".repeat(MAX_ANSWER));
        assert_eq!(answer(&huge), Err(PageFailure::Broken));
        assert_eq!(answer("{\"a\":1}"), Ok(json!({ "a": 1 })));
    }

    #[test]
    fn a_place_must_be_a_sensible_number() {
        let answer = |rect: Value| {
            json!({
                "document": 7, "item": entry(&json!(3)), "form": [["Name", "Ada"]], "rect": rect,
            })
        };
        let (seen, rect) =
            located(&answer(json!({ "x": -4.5, "y": 2, "w": 10, "h": 5 }))).expect("a place");
        assert_eq!((rect.x, rect.w), (-4.5, 10.0));
        assert_eq!(seen.form, [("Name".to_string(), "Ada".to_string())]);
        for rect in [
            json!(null),
            json!({ "x": 0, "y": 0, "w": -1, "h": 5 }),
            json!({ "x": 1e300, "y": 0, "w": 1, "h": 5 }),
            json!({ "x": null, "y": 0, "w": 1, "h": 5 }),
        ] {
            assert_eq!(located(&answer(rect)), Err(PageFailure::Broken));
        }
    }

    #[test]
    fn document_numbers_survive_a_script() {
        for _ in 0..100 {
            let number = fresh_document();
            assert!(number > 0 && number < 1 << 53);
        }
    }
}
