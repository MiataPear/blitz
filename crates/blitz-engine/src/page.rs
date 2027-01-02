//! Builds the calls to the built-in page script, and checks what comes back.
//!
//! The script runs in the page's own world, so a page can answer anything. Every size is limited
//! here again, and an answer of the wrong shape is [`PageFailure::Broken`].

use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::LazyLock;

use blitz_core::page::{
    Item, ItemKind, ItemRef, PageFailure, PageReading, PageRect, Seen, Submits,
};
use blitz_core::secrets::{CARD_EXPIRY, TWINS, field_entries, field_substrings, is_secret_field};
use serde_json::{Value, json};

/// What agents need, with the words for secrets that [`is_secret_field`] also goes by.
static SCRIPT: LazyLock<String> = LazyLock::new(|| {
    let entries: Vec<_> = field_entries().collect();
    let anywhere: Vec<_> = field_substrings().collect();
    let twins: Vec<_> = TWINS.iter().collect();
    let secrets = json!({
        "entries": entries, "expiry": CARD_EXPIRY, "anywhere": anywhere, "twins": twins,
    });
    whole_script(include_str!("page.js")).replacen("\"THE SECRETS\"", &secrets.to_string(), 1)
});

/// What dropdowns need. Small, as it is sent whenever a person presses something.
static DROPDOWNS: LazyLock<String> = LazyLock::new(|| whole_script(include_str!("dropdowns.js")));

/// The parts that all scripts have, with `calls` in their place.
fn whole_script(calls: &str) -> String {
    include_str!("common.js")
        .trim_end()
        .replacen("  \"THE CALLS\";", calls.trim_end(), 1)
}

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
    calling(&SCRIPT, call, argument)
}

/// What a page has to run before its own scripts to answer messages like `{ id, call, argument }`.
/// It answers with the `id`, a space, and what [`script`] gives. In frames too, it posts the
/// `typing_sign` when a key is pressed.
#[cfg(all(windows, feature = "webview2-backend"))]
#[must_use]
pub fn listener(typing_sign: &str) -> String {
    include_str!("listener.js")
        .replacen("THE SIGN", typing_sign, 1)
        .replacen("\"THE SCRIPT\"", &SCRIPT, 1)
}

/// [`script`], for the calls that listen for dropdowns and answer them.
#[must_use]
pub fn dropdown_script(call: &str, argument: &Value) -> String {
    calling(&DROPDOWNS, call, argument)
}

fn calling(script: &str, call: &str, argument: &Value) -> String {
    let call = Value::from(call);
    // JSON allows these two in strings. JavaScript took them as line ends until 2019.
    let argument = argument
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!("{script}({call}, {argument})")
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
            Some("NotReady") => PageFailure::NotReady,
            Some("Gone") => PageFailure::Gone,
            Some("Hidden") => PageFailure::Hidden,
            Some("Changed") => PageFailure::Changed,
            Some("Covered") => PageFailure::Covered(text(&value, "by", MAX_NAME)?),
            Some("NoSuchOption") => PageFailure::NoSuchOption,
            Some("Secret") => PageFailure::Secret,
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
            Some([name, value]) => {
                let (name, value) = (string(name, MAX_NAME)?, string(value, MAX_LONG)?);
                // A tick box can be called "Show password", and says only whether it is ticked.
                let is_harmless = ["", "checked", "unchecked"].contains(&value.as_str());
                if !is_harmless && is_secret_field(&name) {
                    return Ok((name, "hidden".to_string()));
                }
                Ok((name, value))
            }
            _ => Err(PageFailure::Broken),
        })
        .collect::<Result<_, _>>()?;
    let rect = rect(field(value, "rect")?)?;
    let form_action = match value.get("form_action") {
        None | Some(Value::Null) => None,
        Some(text) => Some(bare_string(text, MAX_LONG)?),
    };
    Ok((
        Seen {
            item,
            form,
            form_action,
        },
        rect,
    ))
}

/// What the script compares an item with before acting on it, in the words of its own answers.
#[must_use]
pub fn seen(seen: &Seen) -> Value {
    let item = &seen.item;
    let kind = match item.kind {
        ItemKind::Link => "link",
        ItemKind::Button => "button",
        ItemKind::Field => "field",
        ItemKind::Area => "area",
        ItemKind::Checkbox => "checkbox",
        ItemKind::Radio => "radio",
        ItemKind::Dropdown => "dropdown",
        ItemKind::Other => "other",
    };
    let submits = match item.submits {
        Submits::No => "no",
        Submits::Search => "search",
        Submits::Form => "form",
    };
    json!({
        "document": item.at.document, "number": item.at.number, "kind": kind, "name": item.name,
        "visible_name": item.visible_name, "name_truncated": item.name_truncated,
        "value": item.value, "options": item.options, "secret": item.secret, "submits": submits,
        "destination": item.destination, "form": seen.form, "form_action": seen.form_action,
    })
}

/// Check an answer to `target`: where to click, in logical pixels from the top left, and the item's
/// box. The point has to be the middle of that box, where the cursor shows, and inside the web view,
/// whose size is `view`.
pub fn target(value: &Value, view: (f32, f32)) -> Result<((f32, f32), PageRect), PageFailure> {
    let point = field(value, "point")?;
    let (x, y) = (place(point, "x")?, place(point, "y")?);
    let at = rect(field(value, "box")?)?;
    let is_middle = |at: f32, start: f32, length: f32| {
        (start..=start + length).contains(&at) && (at - start - length / 2.0).abs() <= 1.0
    };
    let is_in_box = is_middle(x, at.x, at.w) && is_middle(y, at.y, at.h);
    let is_in_view = (0.0..view.0).contains(&x) && (0.0..view.1).contains(&y);
    if is_in_box && is_in_view {
        Ok(((x, y), at))
    } else {
        Err(PageFailure::Changed)
    }
}

/// Check an answer to `select`: what to type.
pub fn typed(value: &Value) -> Result<String, PageFailure> {
    field(value, "text")?
        .as_str()
        .map(ToString::to_string)
        .ok_or(PageFailure::Broken)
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
    let says_secret = field(value, "secret")?
        .as_bool()
        .ok_or(PageFailure::Broken)?;
    let content = optional(value, "value")?;
    let (name, name_cut) = bounded_string(field(value, "name")?, MAX_NAME)?;
    let (visible_name, visible_cut) = match value.get("visible_name") {
        None | Some(Value::Null) => (None, false),
        Some(text) => {
            let (vis, cut) = bounded_string(text, MAX_NAME)?;
            (Some(vis), cut)
        }
    };
    let name_truncated = field(value, "name_truncated")?
        .as_bool()
        .ok_or(PageFailure::Broken)?
        || name_cut
        || visible_cut;
    // The page can answer for the script, so its word counts only for secret, never for harmless.
    let holds_text = matches!(kind, ItemKind::Field | ItemKind::Area | ItemKind::Dropdown);
    let secret = says_secret
        || holds_text
            && [Some(&name), visible_name.as_ref()]
                .into_iter()
                .flatten()
                .any(|name| is_secret_field(name));
    let options = list(value, "options", MAX_OPTIONS)?
        .iter()
        .map(|option| string(option, MAX_NAME))
        .collect::<Result<_, _>>()?;
    Ok(Item {
        at: ItemRef {
            document,
            number: whole(field(value, "number")?)?,
        },
        kind,
        name,
        visible_name,
        name_truncated,
        value: if secret { None } else { content },
        options: if secret { Vec::new() } else { options },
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

/// A string, cut at `max` characters, reporting whether it was cut.
fn bounded_string(value: &Value, max: usize) -> Result<(String, bool), PageFailure> {
    let text = value.as_str().ok_or(PageFailure::Broken)?;
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max).collect();
    let was_cut = chars.next().is_some();
    Ok((taken, was_cut))
}

/// A string stripped of any `?` query or `#` fragment, cut at `max` characters.
fn bare_string(value: &Value, max: usize) -> Result<String, PageFailure> {
    let text = value.as_str().ok_or(PageFailure::Broken)?;
    let bare = text.split(['?', '#']).next().unwrap_or("");
    Ok(bare.chars().take(max).collect())
}

/// A string, cut at `max` characters.
fn string(value: &Value, max: usize) -> Result<String, PageFailure> {
    Ok(bounded_string(value, max)?.0)
}

fn whole<T: TryFrom<u64>>(value: &Value) -> Result<T, PageFailure> {
    value
        .as_u64()
        .and_then(|number| T::try_from(number).ok())
        .ok_or(PageFailure::Broken)
}

fn rect(value: &Value) -> Result<PageRect, PageFailure> {
    let rect = PageRect {
        x: place(value, "x")?,
        y: place(value, "y")?,
        w: place(value, "w")?,
        h: place(value, "h")?,
    };
    if rect.w < 0.0 || rect.h < 0.0 {
        return Err(PageFailure::Broken);
    }
    Ok(rect)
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
    use blitz_core::secrets::{CARD_EXPIRY, field_entries, field_substrings};
    use serde_json::json;

    #[test]
    fn only_the_middle_of_the_items_box_is_pressed() {
        let view = (800.0, 600.0);
        let ask = |x: f64, y: f64, at: [f64; 4]| {
            let [left, top, w, h] = at;
            let answer = json!({
                "point": { "x": x, "y": y }, "box": { "x": left, "y": top, "w": w, "h": h },
            });
            target(&answer, view)
        };
        let button = [100.0, 40.0, 60.0, 20.0];
        let rect = PageRect {
            x: 100.0,
            y: 40.0,
            w: 60.0,
            h: 20.0,
        };
        assert_eq!(ask(130.0, 50.0, button), Ok(((130.0, 50.0), rect)));
        for (x, y, at) in [
            // Beside the box, and in it but not where the cursor is.
            (400.0, 50.0, button),
            (130.0, 61.0, button),
            (105.0, 50.0, button),
            // Outside the web view, though it is the middle of the box.
            (-10.0, 50.0, [-40.0, 40.0, 60.0, 20.0]),
            (800.0, 50.0, [770.0, 40.0, 60.0, 20.0]),
            (130.0, 600.0, [100.0, 590.0, 60.0, 20.0]),
        ] {
            assert_eq!(ask(x, y, at), Err(PageFailure::Changed), "{x} {y} {at:?}");
        }
        assert_eq!(
            ask(1.0, 1.0, [2.0, 2.0, -2.0, -2.0]),
            Err(PageFailure::Broken)
        );
        for wrong in [
            json!({ "x": 1, "y": 1 }),
            json!({ "point": { "x": 1, "y": 1 } }),
        ] {
            assert_eq!(target(&wrong, view), Err(PageFailure::Broken));
        }
    }

    #[test]
    fn a_press_sends_only_what_dropdowns_need() {
        let small = dropdown_script("watchDropdowns", &json!({}));
        assert!(small.len() < 16 * 1024, "{}", small.len());
        assert!(small.len() * 3 < script("read", &json!({})).len());
        for (script, call) in [(&*SCRIPT, "locate"), (&*DROPDOWNS, "takeDropdown")] {
            assert!(script.starts_with("//") && script.ends_with("})"));
            assert!(script.contains(&format!("const {call} = ")), "{call}");
            for left in ["THE CALLS", "THE SECRETS"] {
                assert!(!script.contains(left), "{left}");
            }
        }
        assert!(!DROPDOWNS.contains(CARD_EXPIRY[0]));
    }

    fn entry(number: &Value) -> Value {
        json!({
            "number": number, "kind": "field", "name": "Name",
            "visible_name": null, "name_truncated": false,
            "value": "Ada", "options": [],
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
            .strip_prefix(SCRIPT.as_str())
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
    fn a_field_with_a_secret_name_is_secret_whatever_the_page_says() {
        for (key, name) in [("name", "One-time code"), ("visible_name", "Card no.")] {
            let mut lying = page(&json!([entry(&json!(1))]));
            lying["items"][0][key] = json!(name);
            let item = reading(&lying).expect("a reading").items.remove(0);
            assert_eq!((item.secret, item.value), (true, None), "{name}");
        }
        // A button or tick box holds nothing.
        for kind in ["button", "checkbox", "radio", "link"] {
            let mut page = page(&json!([entry(&json!(1))]));
            page["items"][0]["kind"] = json!(kind);
            page["items"][0]["name"] = json!("Forgot password");
            assert!(
                !reading(&page).expect("a reading").items[0].secret,
                "{kind}"
            );
        }
        let form = json!([
            ["Name", "Ada"],
            ["Password", "hunter2"],
            ["Show password", "checked"],
            ["PIN", ""],
        ]);
        let answer = json!({
            "document": 7, "item": entry(&json!(3)), "form": form,
            "rect": { "x": 0, "y": 0, "w": 1, "h": 1 },
        });
        let (seen, _) = located(&answer).expect("a place");
        let values: Vec<_> = seen.form.iter().map(|(_, value)| value.as_str()).collect();
        assert_eq!(values, ["Ada", "hidden", "checked", ""]);
    }

    #[test]
    fn the_script_has_the_one_list_of_secrets() {
        let argument = json!({});
        let script = script("read", &argument);
        for entry in field_entries()
            .map(|(entry, _)| entry)
            .chain(CARD_EXPIRY.iter().copied())
        {
            assert!(
                script.contains(&format!("\"{entry}\"")),
                "{entry} is missing"
            );
        }
        for entry in field_substrings() {
            assert!(
                script.contains(&format!("\"{entry}\"")),
                "{entry} is missing"
            );
        }
    }

    #[test]
    fn answers_say_why_they_failed() {
        assert_eq!(answer("{\"fail\":\"Gone\"}"), Err(PageFailure::Gone));
        assert_eq!(answer("{\"fail\":\"Hidden\"}"), Err(PageFailure::Hidden));
        assert_eq!(answer("{\"fail\":[1]}"), Err(PageFailure::Broken));
        let covered = json!({ "fail": "Covered", "by": "x".repeat(500) }).to_string();
        let by = "x".repeat(MAX_NAME);
        assert_eq!(answer(&covered), Err(PageFailure::Covered(by)));
        assert_eq!(answer("{\"fail\":\"Covered\"}"), Err(PageFailure::Broken));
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
    fn what_was_seen_goes_back_as_it_came() {
        for (kind, submits) in [
            ("link", "no"),
            ("button", "form"),
            ("field", "search"),
            ("area", "form"),
            ("checkbox", "no"),
            ("radio", "no"),
            ("dropdown", "no"),
            ("other", "no"),
        ] {
            let mut item = entry(&json!(3));
            item["kind"] = json!(kind);
            item["submits"] = json!(submits);
            let answer = json!({
                "document": 7, "item": item, "form": [["Name", "Ada"]],
                "rect": { "x": 0, "y": 0, "w": 1, "h": 1 },
            });
            let (was_seen, _) = located(&answer).expect("a place");
            item["document"] = json!(7);
            item["form"] = json!([["Name", "Ada"]]);
            item["form_action"] = Value::Null;
            assert_eq!(seen(&was_seen), item);
        }
    }

    #[test]
    fn overlong_names_set_truncated_and_form_action_is_stripped() {
        let mut entry = entry(&json!(3));
        entry["name"] = json!("a".repeat(200));
        entry["visible_name"] = json!("Buy now");
        let answer = json!({
            "document": 7,
            "item": entry,
            "form": [["Name", "Ada"]],
            "form_action": "https://shop.test/order?secret=1#frag",
            "rect": { "x": 0, "y": 0, "w": 1, "h": 1 },
        });
        let (was_seen, _) = located(&answer).expect("a place");
        assert_eq!(was_seen.item.name.chars().count(), MAX_NAME);
        assert!(was_seen.item.name_truncated);
        assert_eq!(was_seen.item.visible_name.as_deref(), Some("Buy now"));
        assert_eq!(
            was_seen.form_action.as_deref(),
            Some("https://shop.test/order")
        );
    }

    #[test]
    fn document_numbers_survive_a_script() {
        for _ in 0..100 {
            let number = fresh_document();
            assert!(number > 0 && number < 1 << 53);
        }
    }
}
